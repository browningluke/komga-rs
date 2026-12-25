//! Listens for connections until the process is asked to stop.
use crate::state::{AppState, RemoteAddress};
use anyhow::Context;
use axum::extract::ConnectInfo;
use axum::serve::Listener;
use axum::{Extension, Router};
use hyper::server::conn::http1;
use hyper_util::rt::{TokioIo, TokioTimer};
use hyper_util::server::graceful::GracefulShutdown;
use hyper_util::service::TowerToHyperService;
use komga_core::config::Ssl;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;
use tokio::net::{TcpListener, TcpStream};
use tokio::signal::unix::{SignalKind, signal};
use tokio::sync::mpsc;
use tokio_rustls::TlsAcceptor;
use tokio_rustls::rustls::ServerConfig;
use tokio_rustls::rustls::crypto::aws_lc_rs;
use tokio_rustls::rustls::pki_types::pem::PemObject;
use tokio_rustls::rustls::pki_types::{CertificateDer, PrivateKeyDer};
use tokio_rustls::server::TlsStream;
use tokio_util::sync::CancellationToken;

/// `spring.lifecycle.timeout-per-shutdown-phase`
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(30);
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
/// For the headers of a request, and for the time between two requests of a connection. The value of Tomcat.
const HEADER_TIMEOUT: Duration = Duration::from_secs(60);
/// The first line of a request and its headers. Tomcat allows 8 KB.
const MAX_HEADER_SIZE: usize = 16 << 10;

pub async fn run(state: AppState) -> anyhow::Result<()> {
    let shutdown = state.shutdown.clone();
    let mut terminate = signal(SignalKind::terminate())?;
    let mut interrupt = signal(SignalKind::interrupt())?;
    tokio::spawn({
        let shutdown = shutdown.clone();
        async move {
            tokio::select! {
                _ = terminate.recv() => {}
                _ = interrupt.recv() => {}
            }
            tracing::info!("Commencing graceful shutdown. Waiting for active requests to complete");
            shutdown.cancel();
        }
    });

    let config = &state.config.server;
    let listener = bind(config.address, config.port).await?;
    let address = listener.local_addr()?;
    let tls = config.ssl.as_ref().map(tls_config).transpose()?;
    let scheme = if tls.is_some() { "https" } else { "http" };
    let context_path = config.context_path.as_deref().unwrap_or("/");
    tracing::info!("Komga started on {address} ({scheme}) with context path '{context_path}'");

    let app = crate::app(state.clone());
    let serve = async {
        match tls {
            Some(tls) => serve(TlsListener::start(listener, tls)?, app, shutdown.clone()).await,
            None => serve(listener, app, shutdown.clone()).await,
        }
        io::Result::Ok(())
    };
    tokio::select! {
        result = serve => result?,
        _ = async { shutdown.cancelled().await; tokio::time::sleep(SHUTDOWN_TIMEOUT).await } => {
            tracing::info!("Graceful shutdown aborted with one or more requests still active");
        }
    }
    Ok(())
}

/// Answers requests until `shutdown`, and then finishes those which were started.
///
/// `axum::serve` has no time limit for the headers: anyone could keep connections open for free. Nothing limits the time
/// of bodies and responses, which can be long uploads, downloads, and events.
async fn serve<L: Listener<Addr = SocketAddr>>(mut listener: L, app: Router, shutdown: CancellationToken) {
    let mut http = http1::Builder::new();
    http.timer(TokioTimer::new())
        .header_read_timeout(HEADER_TIMEOUT)
        .max_buf_size(MAX_HEADER_SIZE);
    let connections = GracefulShutdown::new();
    loop {
        let (stream, remote) = tokio::select! {
            connection = listener.accept() => connection,
            _ = shutdown.cancelled() => break,
        };
        let app = app.clone().layer(Extension(ConnectInfo(RemoteAddress(remote))));
        let connection = http.serve_connection(TokioIo::new(stream), TowerToHyperService::new(app));
        let connection = connections.watch(connection);
        tokio::spawn(async move {
            if let Err(e) = connection.await {
                tracing::debug!("Connection of {remote} ended: {e}");
            }
        });
    }
    drop(listener);
    connections.shutdown().await;
}

/// Without an address, listens on all of them for IPv4 and IPv6.
async fn bind(address: Option<IpAddr>, port: u16) -> anyhow::Result<TcpListener> {
    let addresses: Vec<SocketAddr> = match address {
        Some(address) => vec![(address, port).into()],
        // the second one is for systems without IPv6
        None => vec![
            (Ipv6Addr::UNSPECIFIED, port).into(),
            (Ipv4Addr::UNSPECIFIED, port).into(),
        ],
    };
    let listener = TcpListener::bind(&addresses[..]).await;
    listener.with_context(|| format!("Could not listen on port {port}"))
}

fn tls_config(ssl: &Ssl) -> anyhow::Result<TlsAcceptor> {
    let certificates = CertificateDer::pem_file_iter(&ssl.certificate)
        .and_then(|certificates| certificates.collect::<Result<Vec<_>, _>>())
        .with_context(|| format!("Could not read server.ssl.certificate: {}", ssl.certificate))?;
    let key = PrivateKeyDer::from_pem_file(&ssl.certificate_private_key).with_context(|| {
        let path = &ssl.certificate_private_key;
        format!("Could not read server.ssl.certificate-private-key: {path}")
    })?;
    let config = ServerConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
        .with_safe_default_protocol_versions()?
        .with_no_client_auth()
        .with_single_cert(certificates, key)
        .context("server.ssl.certificate and server.ssl.certificate-private-key can't be used together")?;
    Ok(TlsAcceptor::from(Arc::new(config)))
}

/// Handshakes run in their own tasks, so that a slow client doesn't block the others.
struct TlsListener {
    address: SocketAddr,
    connections: mpsc::Receiver<(TlsStream<TcpStream>, SocketAddr)>,
}

impl TlsListener {
    fn start(mut listener: TcpListener, acceptor: TlsAcceptor) -> io::Result<Self> {
        let address = listener.local_addr()?;
        let (sender, connections) = mpsc::channel(16);
        tokio::spawn(async move {
            loop {
                let (stream, remote) = tokio::select! {
                    connection = Listener::accept(&mut listener) => connection,
                    _ = sender.closed() => return,
                };
                let (sender, acceptor) = (sender.clone(), acceptor.clone());
                tokio::spawn(async move {
                    match tokio::time::timeout(HANDSHAKE_TIMEOUT, acceptor.accept(stream)).await {
                        Ok(Ok(stream)) => _ = sender.send((stream, remote)).await,
                        Ok(Err(e)) => tracing::debug!("TLS handshake with {remote} failed: {e}"),
                        Err(_) => tracing::debug!("TLS handshake with {remote} took too long"),
                    }
                });
            }
        });
        Ok(TlsListener { address, connections })
    }
}

impl Listener for TlsListener {
    type Io = TlsStream<TcpStream>;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Self::Io, SocketAddr) {
        match self.connections.recv().await {
            Some(connection) => connection,
            // the other side only stops after this one
            None => std::future::pending().await,
        }
    }

    fn local_addr(&self) -> io::Result<SocketAddr> {
        Ok(self.address)
    }
}

#[cfg(test)]
mod tests;

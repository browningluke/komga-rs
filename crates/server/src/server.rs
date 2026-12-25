//! Listens for connections until the process is asked to stop.
use crate::state::{AppState, RemoteAddress};
use anyhow::Context;
use axum::extract::connect_info::Connected;
use axum::serve::{IncomingStream, Listener};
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

/// `spring.lifecycle.timeout-per-shutdown-phase`
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(30);
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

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

    let service = crate::app(state.clone()).into_make_service_with_connect_info::<RemoteAddress>();
    let stop = shutdown.clone().cancelled_owned();
    let serve = async {
        match tls {
            Some(tls) => {
                let listener = TlsListener::start(listener, tls)?;
                axum::serve(listener, service).with_graceful_shutdown(stop).await
            }
            None => axum::serve(listener, service).with_graceful_shutdown(stop).await,
        }
    };
    tokio::select! {
        result = serve => result?,
        _ = async { shutdown.cancelled().await; tokio::time::sleep(SHUTDOWN_TIMEOUT).await } => {
            tracing::info!("Graceful shutdown aborted with one or more requests still active");
        }
    }
    Ok(())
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

impl Connected<IncomingStream<'_, TcpListener>> for RemoteAddress {
    fn connect_info(stream: IncomingStream<'_, TcpListener>) -> Self {
        RemoteAddress(*stream.remote_addr())
    }
}

impl Connected<IncomingStream<'_, TlsListener>> for RemoteAddress {
    fn connect_info(stream: IncomingStream<'_, TlsListener>) -> Self {
        RemoteAddress(*stream.remote_addr())
    }
}

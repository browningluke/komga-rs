use super::*;
use axum::body::Bytes;
use axum::extract::Request;
use axum::http::header;
use axum::routing::get;
use futures::{StreamExt, stream};
use http_body_util::BodyExt;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::time::{Instant, sleep, timeout};
use tokio_rustls::TlsConnector;
use tokio_rustls::rustls::{ClientConfig, RootCertStore};

const CERTIFICATE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/tls/certificate.pem");
const KEY: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/tls/key.pem");

trait Stream: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Stream for T {}

struct Server {
    address: SocketAddr,
    tls: Option<TlsConnector>,
    shutdown: CancellationToken,
    task: tokio::task::JoinHandle<()>,
}

/// `/` returns the address of the client and the size of the body, and `/slow` a part every 50 seconds.
async fn start(with_tls: bool) -> Server {
    let info = |ConnectInfo(address): ConnectInfo<RemoteAddress>, request: Request| async move {
        let body = request.into_body().collect().await.unwrap().to_bytes();
        format!("{} {}", address.0.ip(), body.len())
    };
    let slow = || async {
        let parts = stream::iter(0..4).then(|i| async move {
            sleep(Duration::from_secs(50)).await;
            io::Result::Ok(Bytes::from(format!("part{i} ")))
        });
        (
            [(header::CONTENT_TYPE, "text/event-stream")],
            axum::body::Body::from_stream(parts),
        )
    };
    let app = Router::new().route("/", get(info).post(info)).route("/slow", get(slow));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let shutdown = CancellationToken::new();
    let stop = shutdown.clone();
    let (task, tls) = if with_tls {
        let ssl = Ssl {
            certificate: CERTIFICATE.into(),
            certificate_private_key: KEY.into(),
        };
        let listener = TlsListener::start(listener, tls_config(&ssl).unwrap()).unwrap();
        let mut roots = RootCertStore::empty();
        roots.add(CertificateDer::from_pem_file(CERTIFICATE).unwrap()).unwrap();
        let client = ClientConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth();
        (
            tokio::spawn(serve(listener, app, stop)),
            Some(TlsConnector::from(Arc::new(client))),
        )
    } else {
        (tokio::spawn(serve(listener, app, stop)), None)
    };
    Server {
        address,
        tls,
        shutdown,
        task,
    }
}

impl Server {
    async fn connect(&self, text: &str) -> Box<dyn Stream> {
        let tcp = TcpStream::connect(self.address).await.unwrap();
        let mut stream: Box<dyn Stream> = match &self.tls {
            Some(tls) => Box::new(tls.connect("localhost".try_into().unwrap(), tcp).await.unwrap()),
            None => Box::new(tcp),
        };
        stream.write_all(text.as_bytes()).await.unwrap();
        stream.flush().await.unwrap();
        stream
    }
}

/// What is left until the server closes the connection.
async fn read(stream: &mut dyn Stream) -> String {
    let mut text = vec![];
    // clients which are closed without a TLS message get an error
    _ = stream.read_to_end(&mut text).await;
    String::from_utf8_lossy(&text).into_owned()
}

/// Time only advances when everything waits, so nothing else can be pending: connections are local.
async fn pass(seconds: u64) {
    tokio::time::pause();
    sleep(Duration::from_secs(seconds)).await;
    tokio::time::resume();
    // for the tasks which were woken up
    sleep(Duration::from_millis(50)).await;
}

#[tokio::test]
async fn connections_without_complete_headers_are_closed() {
    for with_tls in [false, true] {
        let server = start(with_tls).await;
        for text in ["", "G", "GET / HTTP/1.1\r\nHost: x\r\nX: "] {
            let mut stream = server.connect(text).await;
            sleep(Duration::from_millis(50)).await;
            pass(HEADER_TIMEOUT.as_secs() - 5).await;
            let mut byte = [0];
            let read = timeout(Duration::from_millis(50), stream.read(&mut byte)).await;
            assert!(read.is_err(), "closed too early: {text:?}");
            pass(10).await;
            let read = timeout(Duration::from_secs(5), stream.read(&mut byte)).await;
            let read = read.unwrap_or_else(|_| panic!("still open, TLS: {with_tls}, sent: {text:?}"));
            assert!(matches!(read, Ok(0) | Err(_)), "{read:?}");
        }
    }
}

#[tokio::test]
async fn slow_bodies_and_responses_are_not_limited() {
    for with_tls in [false, true] {
        let server = start(with_tls).await;
        let head = "POST / HTTP/1.1\r\nHost: x\r\nContent-Length: 4\r\nConnection: close\r\n\r\n";
        let mut upload = server.connect(head).await;
        for _ in 0..4 {
            sleep(Duration::from_millis(50)).await;
            pass(2 * HEADER_TIMEOUT.as_secs()).await;
            upload.write_all(b"x").await.unwrap();
            upload.flush().await.unwrap();
        }
        let answer = read(&mut *upload).await;
        assert!(
            answer.starts_with("HTTP/1.1 200") && answer.ends_with("127.0.0.1 4"),
            "{answer}"
        );

        let mut events = server
            .connect("GET /slow HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n")
            .await;
        sleep(Duration::from_millis(50)).await;
        for _ in 0..4 {
            pass(51).await;
        }
        let answer = read(&mut *events).await;
        assert!(answer.contains("part0 ") && answer.contains("part3 "), "{answer}");
    }
}

#[tokio::test]
async fn large_headers_are_refused() {
    let server = start(false).await;
    let request = |size: usize| {
        let value = "x".repeat(size);
        format!("GET / HTTP/1.1\r\nHost: x\r\nConnection: close\r\nUser-Agent: {value}\r\n\r\n")
    };
    let answer = read(&mut *server.connect(&request(8 << 10)).await).await;
    assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
    let answer = read(&mut *server.connect(&request(20 << 10)).await).await;
    assert!(answer.starts_with("HTTP/1.1 431"), "{answer}");
    // the limit is not for bodies
    let body = "x".repeat(3 << 20);
    let head = format!(
        "POST / HTTP/1.1\r\nHost: x\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
        body.len()
    );
    let answer = read(&mut *server.connect(&(head + &body)).await).await;
    assert!(answer.ends_with(&format!(" {}", body.len())), "{answer}");
}

#[tokio::test]
async fn requests_are_finished_when_the_server_stops() {
    for with_tls in [false, true] {
        let server = start(with_tls).await;
        let mut idle = server.connect("").await;
        let mut upload = server
            .connect("POST / HTTP/1.1\r\nHost: x\r\nContent-Length: 1\r\n\r\n")
            .await;
        sleep(Duration::from_millis(100)).await;
        let start = Instant::now();
        server.shutdown.cancel();
        assert_eq!(read(&mut *idle).await, "");
        sleep(Duration::from_millis(100)).await;
        assert!(!server.task.is_finished());
        upload.write_all(b"x").await.unwrap();
        upload.flush().await.unwrap();
        assert!(read(&mut *upload).await.ends_with("127.0.0.1 1"));
        timeout(Duration::from_secs(5), server.task).await.unwrap().unwrap();
        assert!(start.elapsed() < Duration::from_secs(5));
    }
}

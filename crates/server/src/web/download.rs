//! Archives made on request, for whole series and read lists.
use super::response::content_disposition;
use axum::body::Body;
use axum::http::header;
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use futures::stream;
use komga_media::zip_file::ZipStream;
use std::io;
use std::path::PathBuf;
use tokio::fs::File;
use tokio::io::AsyncReadExt;
use tokio::sync::mpsc;

const BUFFER_SIZE: usize = 64 << 10;

pub struct ZipEntry {
    pub name: String,
    pub path: PathBuf,
}

/// A download named `{name}.zip`. Files are read while the client receives them, and those which don't exist are left
/// out.
pub fn zip_archive(name: &str, entries: Vec<ZipEntry>) -> Response {
    // a slow client only makes the task wait, which doesn't hold a thread
    let (sender, receiver) = mpsc::channel(2);
    tokio::spawn(async move {
        if let Err(e) = write_archive(entries, &sender).await {
            // the client can't know otherwise that the archive is not complete
            _ = sender.send(Err(e)).await;
        }
    });
    let body = stream::unfold(receiver, |mut receiver| async {
        Some((receiver.recv().await?, receiver))
    });
    let headers = [
        (
            header::CONTENT_DISPOSITION,
            content_disposition("attachment", &format!("{name}.zip")),
        ),
        (
            header::CONTENT_TYPE,
            header::HeaderValue::from_static("application/zip"),
        ),
    ];
    (headers, Body::from_stream(body)).into_response()
}

async fn write_archive(entries: Vec<ZipEntry>, sender: &mpsc::Sender<io::Result<Bytes>>) -> io::Result<()> {
    let mut zip = ZipStream::default();
    let mut buffer = vec![0; BUFFER_SIZE];
    for entry in entries {
        let path = entry.path.display();
        let mut file = match File::open(&entry.path).await {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                tracing::warn!("Book file not found, skipping archive entry: {path}");
                continue;
            }
            Err(e) => {
                tracing::error!("Could not read {path}: {e}");
                return Err(e);
            }
        };
        tracing::debug!("Adding file to zip archive: {path}");
        let mut out = vec![];
        zip.start_entry(&entry.name, &mut out)?;
        loop {
            let len = file.read(&mut buffer).await?;
            if len == 0 {
                break;
            }
            zip.write_content(&buffer[..len], &mut out);
            // the client is gone when this fails
            if sender.send(Ok(std::mem::take(&mut out).into())).await.is_err() {
                return Ok(());
            }
        }
        zip.end_entry(&mut out);
        if sender.send(Ok(out.into())).await.is_err() {
            return Ok(());
        }
    }
    let mut out = vec![];
    zip.finish(&mut out);
    _ = sender.send(Ok(out.into())).await;
    Ok(())
}

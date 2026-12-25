//! Downloads of several files as one archive, which is written while it's sent.
use super::response::content_disposition;
use axum::body::Body;
use axum::http::{HeaderValue, header};
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use chrono::{Datelike, Local, Timelike};
use futures::stream;
use std::io::{self, ErrorKind};
use std::path::PathBuf;
use tokio::fs::File;
use tokio::io::AsyncReadExt;
use tokio::sync::mpsc::{Sender, channel};

/// The largest block of deflate without compression.
const MAX_BLOCK: usize = u16::MAX as usize;

/// `files` are the names in the archive, and the paths. Files which don't exist are left out. Like in the original,
/// the method is deflate without compressing, and all sizes are written with 64 bits.
pub fn zip_download(name: &str, files: Vec<(String, PathBuf)>) -> Response {
    let (sender, mut receiver) = channel(1);
    tokio::spawn(async move {
        let mut writer = Writer {
            sender: &sender,
            position: 0,
        };
        if let Err(e) = writer.write_all(files).await
            && !sender.is_closed()
        {
            tracing::error!("Could not write an archive: {e}");
            // closes the connection, so that the client knows that something is missing
            _ = sender.send(Err(e)).await;
        }
    });
    let headers = [
        (header::CONTENT_DISPOSITION, content_disposition("attachment", name)),
        (header::CONTENT_TYPE, HeaderValue::from_static("application/zip")),
    ];
    let body = Body::from_stream(stream::poll_fn(move |cx| receiver.poll_recv(cx)));
    (headers, body).into_response()
}

struct Writer<'a> {
    sender: &'a Sender<io::Result<Bytes>>,
    position: u64,
}

impl Writer<'_> {
    /// Waits for the client.
    async fn write(&mut self, bytes: Vec<u8>) -> io::Result<()> {
        self.position += bytes.len() as u64;
        let sent = self.sender.send(Ok(bytes.into())).await;
        sent.map_err(|_| ErrorKind::BrokenPipe.into())
    }

    async fn write_all(&mut self, files: Vec<(String, PathBuf)>) -> io::Result<()> {
        let (mut directory, mut count) = (vec![], 0u64);
        for (name, path) in files {
            let file = match File::open(&path).await {
                Ok(file) => file,
                Err(e) if e.kind() == ErrorKind::NotFound => {
                    tracing::warn!("Book file not found, skipping archive entry: {}", path.display());
                    continue;
                }
                Err(e) => return Err(e),
            };
            tracing::debug!("Adding file to zip archive: {}", path.display());
            directory.extend(self.write_entry(&name, file).await?);
            count += 1;
        }
        let (start, len) = (self.position, directory.len() as u64);
        self.write(directory).await?;
        let record = self.position;
        let mut end = b"PK\x06\x06".to_vec();
        push(&mut end, &44u64.to_le_bytes());
        push_u16(&mut end, &[45, 45, 0, 0, 0, 0]);
        push_u64(&mut end, &[count, count, len, start]);
        end.extend(b"PK\x06\x07\0\0\0\0");
        push_u64(&mut end, &[record]);
        push(&mut end, &1u32.to_le_bytes());
        end.extend(b"PK\x05\x06");
        let count = count.min(u16::MAX.into()) as u16;
        push_u16(&mut end, &[0, 0, count, count]);
        for value in [len, start] {
            push(&mut end, &(value.min(u32::MAX.into()) as u32).to_le_bytes());
        }
        push_u16(&mut end, &[0]);
        self.write(end).await
    }

    /// Returns the entry for the central directory.
    async fn write_entry(&mut self, name: &str, mut file: File) -> io::Result<Vec<u8>> {
        const TOO_BIG: [u8; 8] = [0xff; 8];
        let name_len = u16::try_from(name.len()).map_err(|_| ErrorKind::InvalidFilename)?;
        let offset = self.position;
        let mut common = vec![];
        // version, sizes follow the content and the name is UTF-8, deflate
        push_u16(&mut common, &[45, 0x0808, 8]);
        push_u16(&mut common, &dos_time());

        let mut header = [b"PK\x03\x04", common.as_slice(), &[0; 4], &TOO_BIG].concat();
        push_u16(&mut header, &[name_len, 20]);
        header.extend(name.as_bytes());
        push_u16(&mut header, &[1, 16]);
        push_u64(&mut header, &[0, 0]);
        self.write(header).await?;

        let (start, mut size, mut crc) = (self.position, 0, flate2::Crc::new());
        loop {
            // the header of the block comes first
            let mut block = Vec::with_capacity(5 + MAX_BLOCK + 64);
            block.extend([0; 5]);
            let mut limited = (&mut file).take(MAX_BLOCK as u64);
            while limited.read_buf(&mut block).await? > 0 {}
            let len = (block.len() - 5) as u16;
            crc.update(&block[5..]);
            size += u64::from(len);
            let is_last = len == 0;
            block[0] = is_last.into();
            block[1..3].copy_from_slice(&len.to_le_bytes());
            block[3..5].copy_from_slice(&(!len).to_le_bytes());
            self.write(block).await?;
            if is_last {
                break;
            }
        }
        let compressed_size = self.position - start;
        let sum = crc.sum().to_le_bytes();
        let mut descriptor = [b"PK\x07\x08", sum.as_slice()].concat();
        push_u64(&mut descriptor, &[compressed_size, size]);
        self.write(descriptor).await?;

        let mut entry = b"PK\x01\x02".to_vec();
        push_u16(&mut entry, &[45]);
        entry.extend(common);
        entry.extend(sum);
        entry.extend(TOO_BIG);
        push_u16(&mut entry, &[name_len, 28, 0, 0, 0, 0, 0]);
        entry.extend([0xff; 4]);
        entry.extend(name.as_bytes());
        push_u16(&mut entry, &[1, 24]);
        push_u64(&mut entry, &[size, compressed_size, offset]);
        Ok(entry)
    }
}

fn push(out: &mut Vec<u8>, bytes: &[u8]) {
    out.extend_from_slice(bytes);
}

fn push_u16(out: &mut Vec<u8>, values: &[u16]) {
    values.iter().for_each(|v| push(out, &v.to_le_bytes()));
}

fn push_u64(out: &mut Vec<u8>, values: &[u64]) {
    values.iter().for_each(|v| push(out, &v.to_le_bytes()));
}

/// The time and the date.
fn dos_time() -> [u16; 2] {
    let now = Local::now();
    let years = (now.year().clamp(1980, 2107) - 1980) as u32;
    [
        (now.hour() << 11 | now.minute() << 5 | (now.second() / 2)) as u16,
        (years << 9 | now.month() << 5 | now.day()) as u16,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use http_body_util::BodyExt;
    use komga_media::zip_file::ZipFile;

    #[tokio::test]
    async fn archives_can_be_read() {
        let directory = tempfile::tempdir().unwrap();
        // empty, exactly one block, and several
        let contents = [0, 10, MAX_BLOCK, MAX_BLOCK + 1, 300_000].map(|len| vec![len as u8 ^ 0x5a; len]);
        let mut files = vec![("missing".to_string(), directory.path().join("missing"))];
        for (i, content) in contents.iter().enumerate() {
            let path = directory.path().join(i.to_string());
            std::fs::write(&path, content).unwrap();
            files.push((format!("Éclair {i}.cbz"), path));
        }
        let response = zip_download("a.zip", files);
        assert_eq!(response.headers()["content-type"], "application/zip");
        assert!(response.headers().get("content-length").is_none());
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        let archive = directory.path().join("archive");
        std::fs::write(&archive, bytes).unwrap();
        let zip = ZipFile::open(&archive).unwrap();
        assert_eq!(zip.entries.len(), contents.len());
        for (i, (entry, content)) in zip.entries.iter().zip(&contents).enumerate() {
            assert_eq!(
                (entry.name.as_str(), entry.size),
                (&*format!("Éclair {i}.cbz"), content.len() as u64)
            );
            assert!(zip.read(entry).unwrap() == *content, "{i}");
        }
    }

    #[tokio::test]
    async fn a_file_which_cannot_be_read_breaks_the_download() {
        let directory = tempfile::tempdir().unwrap();
        let response = zip_download("a.zip", vec![("a".into(), directory.path().into())]);
        assert!(response.into_body().collect().await.is_err());
        let response = zip_download("a.zip", vec![]);
        assert!(response.into_body().collect().await.unwrap().to_bytes().len() > 22);
    }
}

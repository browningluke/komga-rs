//! ZIP archives. Ports `ZipFileUtils.kt`, and the behaviour of Commons Compress it relies on.
//!
//! Only the list of entries is kept in memory, and entries are read from their own position in the file.
use chrono::{Datelike, Timelike};
use komga_core::{Error, Result};
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::os::unix::fs::FileExt;
use std::path::Path;

/// Limits for what is loaded in memory. Compressed files can be a thousand times bigger than they look.
///
/// For images. An uncompressed one with 80 million pixels still fits.
pub const MAX_PAGE_SIZE: u64 = 256 << 20;
/// For the XML and HTML files of EPUB books. The biggest ones have images inside of them.
pub const MAX_DOCUMENT_SIZE: u64 = 64 << 20;
/// For anything else, like the videos of EPUB books.
pub const MAX_FILE_SIZE: u64 = 512 << 20;
/// Bigger entries can't be written.
const MAX_ENTRY_SIZE: u64 = i32::MAX as u64;
/// Contents above the size in the directory are errors, because decisions were made from this size. Up to here they
/// don't matter.
const MAX_UNDECLARED_SIZE: u64 = 8 << 20;
/// The list of entries is in memory.
pub(crate) const MAX_ENTRIES: usize = 100_000;
/// Entries can only add up to more than the whole file when they share their content, to waste the time of readers.
const MAX_SHARED_CONTENT: u64 = 10;

const END_LEN: u64 = 22;
const STORED: u16 = 0;
const SHRUNK: u16 = 1;
const IMPLODED: u16 = 6;
const DEFLATED: u16 = 8;
const DEFLATE64: u16 = 9;
const BZIP2: u16 = 12;

pub struct ZipFile {
    file: File,
    pub entries: Vec<ZipEntry>,
}

#[derive(Clone, Debug)]
pub struct ZipEntry {
    pub name: String,
    pub size: u64,
    pub compressed_size: u64,
    crc: u32,
    method: u16,
    is_encrypted: bool,
    header_offset: u64,
}

impl ZipEntry {
    pub fn is_directory(&self) -> bool {
        self.name.ends_with('/')
    }
}

impl ZipFile {
    pub fn open(path: &Path) -> io::Result<Self> {
        Self::open_with(path, true)
    }

    /// Without `read_local_headers` this is faster, but misses names which are only correct in the local headers.
    fn open_with(path: &Path, read_local_headers: bool) -> io::Result<Self> {
        let file = File::open(path)?;
        let mut zip = ZipFile { file, entries: vec![] };
        zip.read_central_directory(read_local_headers)?;
        Ok(zip)
    }

    /// The first entry with this name.
    pub fn entry(&self, name: &str) -> Option<&ZipEntry> {
        self.entries.iter().find(|e| e.name == name)
    }

    pub fn reader(&self, entry: &ZipEntry) -> io::Result<Box<dyn BufRead + '_>> {
        if entry.is_encrypted {
            return Err(unsupported(format!(
                "Unsupported feature encryption used in entry {}",
                entry.name
            )));
        }
        let mut lengths = [0; 4];
        self.file.read_exact_at(&mut lengths, entry.header_offset + 26)?;
        let position = entry.header_offset + 30 + u64::from(u16_at(&lengths, 0)) + u64::from(u16_at(&lengths, 2));
        let raw = BufReader::new(Section {
            file: &self.file,
            position,
            remaining: entry.compressed_size,
        });
        Ok(match entry.method {
            STORED => Box::new(raw),
            DEFLATED => Box::new(BufReader::new(flate2::bufread::DeflateDecoder::new(raw))),
            DEFLATE64 => Box::new(BufReader::new(deflate64::Deflate64Decoder::with_buffer(raw))),
            BZIP2 => Box::new(BufReader::new(bzip2::bufread::BzDecoder::new(raw))),
            SHRUNK | IMPLODED => Box::new(io::Cursor::new(self.read_legacy(entry)?)),
            method => {
                return Err(unsupported(format!(
                    "Unsupported compression method {method} used in entry {}",
                    entry.name
                )));
            }
        })
    }

    /// Fails if the content is above `max_size`, which is one of the limits of this module.
    pub fn read(&self, entry: &ZipEntry, max_size: u64) -> io::Result<Vec<u8>> {
        if entry.size > max_size {
            return Err(invalid(format!("entry {} is too big", entry.name)));
        }
        // the size is not trusted for more than a first guess
        let mut bytes = Vec::with_capacity(entry.size.min(64 * 1024 * 1024) as usize);
        let max_size = entry.size.max(MAX_UNDECLARED_SIZE).min(max_size);
        read_limited(&mut self.reader(entry)?, &mut bytes, max_size)?;
        Ok(bytes)
    }

    /// Fails if the content is damaged, which [`ZipFile::read`] doesn't notice.
    pub fn read_verified(&self, entry: &ZipEntry) -> io::Result<Vec<u8>> {
        let bytes = self.read(entry, MAX_FILE_SIZE)?;
        if bytes.len() as u64 != entry.size || crc32(&bytes) != entry.crc {
            return Err(invalid(format!("entry {} is damaged", entry.name)));
        }
        Ok(bytes)
    }

    /// Methods from before 1993.
    fn read_legacy(&self, entry: &ZipEntry) -> io::Result<Vec<u8>> {
        let mut archive = zip::ZipArchive::new(BufReader::new(self.file.try_clone()?))?;
        for i in 0..archive.len() {
            let mut file = archive.by_index(i)?;
            if file.header_start() == entry.header_offset {
                let mut bytes = vec![];
                read_limited(&mut file, &mut bytes, MAX_PAGE_SIZE)?;
                return Ok(bytes);
            }
        }
        Err(invalid("entry not found"))
    }

    fn read_central_directory(&mut self, read_local_headers: bool) -> io::Result<()> {
        let file_len = self.file.metadata()?.len();
        let end = find_end(&self.file, file_len)?;
        let mut record = [0; END_LEN as usize];
        self.file.read_exact_at(&mut record, end)?;

        let mut locator = [0; 20];
        let is_zip64 = end >= 20 && {
            self.file.read_exact_at(&mut locator, end - 20)?;
            locator.starts_with(b"PK\x06\x07")
        };
        // data before the archive, like the program of self-extracting ones, moves all offsets
        let (start, shift) = if is_zip64 {
            let mut record = [0; 56];
            self.file.read_exact_at(&mut record, u64_at(&locator, 8))?;
            if !record.starts_with(b"PK\x06\x06") {
                return Err(invalid("the ZIP64 end of central directory locator is corrupt"));
            }
            (u64_at(&record, 48), 0)
        } else {
            let (len, start) = (u64::from(u32_at(&record, 12)), u64::from(u32_at(&record, 16)));
            let shift = end.saturating_sub(len + start);
            (start + shift, shift)
        };

        let mut reader = BufReader::new(self.file.try_clone()?);
        reader.seek(SeekFrom::Start(start))?;
        let mut signature = [0; 4];
        reader.read_exact(&mut signature)?;
        if signature != *b"PK\x01\x02" {
            let mut first = [0; 4];
            self.file.read_exact_at(&mut first, shift)?;
            if first == *b"PK\x03\x04" {
                return Err(invalid("central directory is empty, can't expand corrupt archive"));
            }
        }
        let mut total_size = 0u64;
        while signature == *b"PK\x01\x02" {
            let mut entry = read_entry(&mut reader, shift, start)?;
            if read_local_headers {
                self.resolve_local_header(&mut entry, start)?;
            }
            total_size = total_size.saturating_add(entry.entry.compressed_size);
            if self.entries.len() >= MAX_ENTRIES || total_size / MAX_SHARED_CONTENT > file_len {
                return Err(invalid("archive has too many entries"));
            }
            self.entries.push(entry.entry);
            reader.read_exact(&mut signature)?;
        }
        Ok(())
    }

    /// Checks the position of the data, and applies the Unicode name when there is one.
    fn resolve_local_header(&self, central: &mut CentralEntry, directory_start: u64) -> io::Result<()> {
        let entry = &mut central.entry;
        let mut lengths = [0; 4];
        self.file.read_exact_at(&mut lengths, entry.header_offset + 26)?;
        let extra_offset = entry.header_offset + 30 + u64::from(u16_at(&lengths, 0));
        let mut extra = vec![0; usize::from(u16_at(&lengths, 2))];
        let data_end = (extra_offset + extra.len() as u64).checked_add(entry.compressed_size);
        if data_end.is_none_or(|end| end > directory_start) {
            return Err(invalid(format!(
                "data for {} overlaps with central directory",
                entry.name
            )));
        }
        self.file.read_exact_at(&mut extra, extra_offset)?;
        if let Some(raw_name) = &central.raw_name {
            let field = extra_field(&extra, 0x7075).or_else(|| extra_field(&central.extra, 0x7075));
            // version, CRC of the name it replaces, name
            if let Some([1, crc @ .., _]) = field.and_then(|f| f.first_chunk::<6>())
                && u32::from_le_bytes(*crc) == crc32(raw_name)
                && let Some(name) = field.and_then(|f| f.get(5..))
            {
                entry.name = decode_name(name);
            }
        }
        Ok(())
    }
}

struct CentralEntry {
    entry: ZipEntry,
    extra: Vec<u8>,
    /// Only for names not marked as UTF-8.
    raw_name: Option<Vec<u8>>,
}

fn read_entry(reader: &mut impl Read, shift: u64, directory_start: u64) -> io::Result<CentralEntry> {
    let mut header = [0; 42];
    reader.read_exact(&mut header)?;
    let mut read = |len: u16| {
        let mut bytes = vec![0; usize::from(len)];
        reader.read_exact(&mut bytes).map(|()| bytes)
    };
    let raw_name = read(u16_at(&header, 24))?;
    let extra = read(u16_at(&header, 26))?;
    read(u16_at(&header, 28))?;

    let made_by = header[1];
    let flags = u16_at(&header, 4);
    let mut name = decode_name(&raw_name);
    if made_by == 0 && !name.contains('/') {
        name = name.replace('\\', "/");
    }
    let mut entry = ZipEntry {
        name,
        method: u16_at(&header, 6),
        crc: u32_at(&header, 12),
        compressed_size: u32_at(&header, 16).into(),
        size: u32_at(&header, 20).into(),
        header_offset: u64::from(u32_at(&header, 38)) + shift,
        is_encrypted: flags & 1 != 0,
    };
    if let Some(field) = extra_field(&extra, 1) {
        // holds only the values which don't fit
        let mut values = field.as_chunks::<8>().0.iter().map(|v| u64::from_le_bytes(*v));
        let is_big = |value: u64| value == u64::from(u32::MAX);
        for value in [&mut entry.size, &mut entry.compressed_size, &mut entry.header_offset] {
            if is_big(*value) {
                *value = values.next().ok_or_else(|| invalid("ZIP64 extra field is too short"))?;
            }
        }
    }
    if entry.header_offset > directory_start {
        return Err(invalid(format!(
            "local file header for {} starts after central directory",
            entry.name
        )));
    }
    let is_utf8 = flags & 0x800 != 0;
    Ok(CentralEntry {
        entry,
        extra,
        raw_name: (!is_utf8).then_some(raw_name),
    })
}

/// Names in other encodings are not detected: invalid bytes become question marks, like in Komga.
fn decode_name(raw: &[u8]) -> String {
    raw.utf8_chunks()
        .flat_map(|c| [c.valid(), if c.invalid().is_empty() { "" } else { "?" }])
        .collect()
}

/// The record can be followed by a comment of up to 64 KiB.
fn find_end(file: &File, file_len: u64) -> io::Result<u64> {
    let tail_len = file_len.min(END_LEN + u64::from(u16::MAX));
    let mut tail = vec![0; tail_len as usize];
    file.read_exact_at(&mut tail, file_len - tail_len)?;
    let last = tail
        .len()
        .checked_sub(END_LEN as usize)
        .ok_or_else(|| invalid("archive is not a ZIP archive"))?;
    let found = (0..=last).rev().find(|i| tail[*i..].starts_with(b"PK\x05\x06"));
    found
        .map(|i| file_len - tail_len + i as u64)
        .ok_or_else(|| invalid("archive is not a ZIP archive"))
}

fn extra_field(mut extra: &[u8], id: u16) -> Option<&[u8]> {
    while let Some((header, rest)) = extra.split_first_chunk::<4>() {
        let (field, rest) = rest.split_at_checked(usize::from(u16_at(header, 2)))?;
        if u16_at(header, 0) == id {
            return Some(field);
        }
        extra = rest;
    }
    None
}

struct Section<'a> {
    file: &'a File,
    position: u64,
    remaining: u64,
}

impl Read for Section<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let len = buffer.len().min(usize::try_from(self.remaining).unwrap_or(usize::MAX));
        let read = self.file.read_at(&mut buffer[..len], self.position)?;
        self.position += read as u64;
        self.remaining -= read as u64;
        Ok(read)
    }
}

fn read_limited(reader: &mut dyn Read, bytes: &mut Vec<u8>, max_size: u64) -> io::Result<()> {
    let read = reader.take(max_size + 1).read_to_end(bytes)?;
    if read as u64 > max_size {
        Err(invalid("entry is too big"))
    } else {
        Ok(())
    }
}

fn u16_at(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from(u16_at(bytes, at)) | u32::from(u16_at(bytes, at + 2)) << 16
}

fn u64_at(bytes: &[u8], at: usize) -> u64 {
    u64::from(u32_at(bytes, at)) | u64::from(u32_at(bytes, at + 4)) << 32
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = flate2::Crc::new();
    crc.update(bytes);
    crc.sum()
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

fn unsupported(message: String) -> io::Error {
    io::Error::new(io::ErrorKind::Unsupported, message)
}

/// Reads one entry of an archive, up to `max_size`.
pub fn get_zip_entry_bytes(path: &Path, entry_name: &str, max_size: u64) -> Result<Vec<u8>> {
    // most names are found without reading the local header of every entry
    for read_local_headers in [false, true] {
        let zip = ZipFile::open_with(path, read_local_headers)?;
        if let Some(entry) = zip.entry(entry_name) {
            return Ok(zip.read(entry, max_size)?);
        }
    }
    Err(Error::EntryNotFound(format!("Entry does not exist: {entry_name}")))
}

/// Writes archives like Komga does when it converts books or removes pages: the method is deflate, but without
/// compressing. Sizes are written after the content, so that the output doesn't have to be seekable.
pub struct ZipWriter<W: Write> {
    writer: W,
    position: u64,
    directory: Vec<u8>,
    count: u64,
}

impl<W: Write> ZipWriter<W> {
    pub fn new(writer: W) -> Self {
        ZipWriter {
            writer,
            position: 0,
            directory: vec![],
            count: 0,
        }
    }

    pub fn add(&mut self, name: &str, mut content: impl Read) -> io::Result<()> {
        let name_len = u16::try_from(name.len()).map_err(|_| invalid("entry name is too long"))?;
        let offset = self.position;
        let mut common = vec![];
        push(&mut common, &[20, 0x0808, DEFLATED]); // version, sizes follow the content and UTF-8 name, method
        push(&mut common, &dos_time(chrono::Local::now().naive_local()));

        self.write(b"PK\x03\x04")?;
        self.write(&common)?;
        self.write(&[0; 12])?;
        self.write(&name_len.to_le_bytes())?;
        self.write(&[0; 2])?;
        self.write(name.as_bytes())?;

        let start = self.position;
        let mut encoder = flate2::write::DeflateEncoder::new(Counter(self), flate2::Compression::none());
        let mut crc = flate2::CrcReader::new(&mut content);
        io::copy(&mut crc, &mut encoder)?;
        encoder.finish()?;
        let (crc, size) = (crc.crc().sum(), u64::from(crc.crc().amount()));
        let compressed_size = self.position - start;
        if compressed_size > MAX_ENTRY_SIZE {
            return Err(invalid("entry is too big"));
        }

        let mut sizes = vec![];
        for value in [crc, compressed_size as u32, size as u32] {
            sizes.extend(value.to_le_bytes());
        }
        self.write(b"PK\x07\x08")?;
        self.write(&sizes)?;

        let is_far = offset >= u64::from(u32::MAX);
        let directory = &mut self.directory;
        directory.extend(b"PK\x01\x02");
        push(directory, &[if is_far { 45 } else { 20 }]);
        directory.extend(common);
        directory.extend(sizes);
        push(directory, &[name_len, if is_far { 12 } else { 0 }, 0, 0, 0, 0, 0]);
        directory.extend((offset.min(u32::MAX.into()) as u32).to_le_bytes());
        directory.extend(name.as_bytes());
        if is_far {
            push(directory, &[1, 8]);
            directory.extend(offset.to_le_bytes());
        }
        self.count += 1;
        Ok(())
    }

    /// Without this the archive is not valid.
    pub fn finish(mut self) -> io::Result<W> {
        let (start, len) = (self.position, self.directory.len() as u64);
        let directory = std::mem::take(&mut self.directory);
        self.write(&directory)?;
        if start + len >= u64::from(u32::MAX) || self.count >= u64::from(u16::MAX) {
            let record = self.position;
            let mut end = b"PK\x06\x06".to_vec();
            end.extend(44u64.to_le_bytes());
            push(&mut end, &[45, 45, 0, 0, 0, 0]);
            for value in [self.count, self.count, len, start] {
                end.extend(value.to_le_bytes());
            }
            end.extend(b"PK\x06\x07\0\0\0\0");
            end.extend(record.to_le_bytes());
            end.extend(1u32.to_le_bytes());
            self.write(&end)?;
        }
        let count = self.count.min(u16::MAX.into()) as u16;
        let mut end = b"PK\x05\x06".to_vec();
        push(&mut end, &[0, 0, count, count]);
        for value in [len, start] {
            end.extend((value.min(u32::MAX.into()) as u32).to_le_bytes());
        }
        push(&mut end, &[0]);
        self.write(&end)?;
        self.writer.flush()?;
        Ok(self.writer)
    }

    fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.writer.write_all(bytes)?;
        self.position += bytes.len() as u64;
        Ok(())
    }
}

struct Counter<'a, W: Write>(&'a mut ZipWriter<W>);

impl<W: Write> Write for Counter<'_, W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.write(bytes)?;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn push(out: &mut Vec<u8>, values: &[u16]) {
    values.iter().for_each(|v| out.extend(v.to_le_bytes()));
}

fn dos_time(time: chrono::NaiveDateTime) -> [u16; 2] {
    let year = time.year().clamp(1980, 2107) - 1980;
    [
        (time.hour() << 11 | time.minute() << 5 | (time.second() / 2)) as u16,
        (year as u32) as u16 * 512 + (time.month() << 5 | time.day()) as u16,
    ]
}

/// Writes an archive in pieces, for downloads: each call adds what has to be sent to `out`. Files are not compressed,
/// and can have any size.
///
/// Same format as `ZipArchiveOutputStream` with `Deflater.NO_COMPRESSION` and `Zip64Mode.Always`.
#[derive(Default)]
pub struct ZipStream {
    position: u64,
    directory: Vec<u8>,
    count: u64,
    entry: Option<StreamEntry>,
}

struct StreamEntry {
    name: String,
    time: [u16; 2],
    offset: u64,
    start: u64,
    crc: flate2::Crc,
    size: u64,
}

impl ZipStream {
    /// The version, the flags for sizes after the content and for a UTF-8 name, and the method.
    const COMMON: [u16; 3] = [45, 0x0808, DEFLATED];
    /// Real sizes are in the extra field.
    const IN_EXTRA_FIELD: [u8; 8] = [0xff; 8];

    pub fn start_entry(&mut self, name: &str, out: &mut Vec<u8>) -> io::Result<()> {
        let name_len = u16::try_from(name.len()).map_err(|_| invalid("entry name is too long"))?;
        let time = dos_time(chrono::Local::now().naive_local());
        let (offset, before) = (self.position, out.len());
        out.extend(b"PK\x03\x04");
        push(out, &Self::COMMON);
        push(out, &time);
        out.extend([0; 4]);
        out.extend(Self::IN_EXTRA_FIELD);
        push(out, &[name_len, 20]);
        out.extend(name.as_bytes());
        push(out, &[1, 16]);
        out.extend([0; 16]);
        self.position += (out.len() - before) as u64;
        self.entry = Some(StreamEntry {
            name: name.to_owned(),
            time,
            offset,
            start: self.position,
            crc: flate2::Crc::new(),
            size: 0,
        });
        Ok(())
    }

    pub fn write_content(&mut self, content: &[u8], out: &mut Vec<u8>) {
        let Some(entry) = &mut self.entry else { return };
        let before = out.len();
        entry.crc.update(content);
        entry.size += content.len() as u64;
        // blocks of deflate which are only stored
        for block in content.chunks(u16::MAX.into()) {
            let len = block.len() as u16;
            out.push(0);
            push(out, &[len, !len]);
            out.extend(block);
        }
        self.position += (out.len() - before) as u64;
    }

    pub fn end_entry(&mut self, out: &mut Vec<u8>) {
        let Some(entry) = self.entry.take() else { return };
        let before = out.len();
        // the last block, which is empty
        out.push(1);
        push(out, &[0, !0]);
        let compressed_size = self.position + 5 - entry.start;
        let mut sizes = compressed_size.to_le_bytes().to_vec();
        sizes.extend(entry.size.to_le_bytes());
        let crc = entry.crc.sum().to_le_bytes();
        out.extend(b"PK\x07\x08");
        out.extend(crc);
        out.extend(&sizes);
        self.position += (out.len() - before) as u64;

        let directory = &mut self.directory;
        directory.extend(b"PK\x01\x02");
        push(directory, &[45]);
        push(directory, &Self::COMMON);
        push(directory, &entry.time);
        directory.extend(crc);
        directory.extend(Self::IN_EXTRA_FIELD);
        push(directory, &[entry.name.len() as u16, 28, 0, 0, 0, 0, 0]);
        directory.extend([0xff; 4]);
        directory.extend(entry.name.as_bytes());
        push(directory, &[1, 24]);
        // the uncompressed size is first here
        directory.extend(entry.size.to_le_bytes());
        directory.extend(compressed_size.to_le_bytes());
        directory.extend(entry.offset.to_le_bytes());
        self.count += 1;
    }

    /// Without this the archive is not valid.
    pub fn finish(self, out: &mut Vec<u8>) {
        let len = self.directory.len() as u64;
        out.extend(self.directory);
        out.extend(b"PK\x06\x06");
        out.extend(44u64.to_le_bytes());
        push(out, &[45, 45, 0, 0, 0, 0]);
        for value in [self.count, self.count, len, self.position] {
            out.extend(value.to_le_bytes());
        }
        out.extend(b"PK\x06\x07\0\0\0\0");
        out.extend((self.position + len).to_le_bytes());
        out.extend(1u32.to_le_bytes());
        out.extend(b"PK\x05\x06");
        let count = self.count.min(u16::MAX.into()) as u16;
        push(out, &[0, 0, count, count]);
        for value in [len, self.position] {
            out.extend((value.min(u32::MAX.into()) as u32).to_le_bytes());
        }
        push(out, &[0]);
    }
}

//! Ports `RarExtractor.kt`. One file is in memory at a time.
use super::content_detector::{detect_media_type, is_image};
use super::divina::failed_entry;
use crate::image::analyzer::get_dimension;
use crate::natsort;
use crate::zip_file::{MAX_ENTRIES, MAX_PAGE_SIZE};
use komga_core::model::MediaContainerEntry;
use komga_core::{Error, Result};
use std::fs::File;
use std::io::{self, BufReader, Read};
use std::path::Path;
use unrar::error::{Code, UnrarError};
use unrar::{Archive, CursorBeforeHeader, FileHeader, OpenArchive, Process, VolumeInfo};

/// More than any version of WinRAR uses unless it's asked to.
const MAX_WINDOW_SIZE: u64 = 512 << 20;

type Rar = OpenArchive<Process, CursorBeforeHeader>;

pub fn get_entries(path: &Path, analyze_dimensions: bool) -> Result<Vec<MediaContainerEntry>> {
    let headers = read_headers(path)?;
    check_window(path)?;
    let names = Names::read(path)?;
    let mut entries = Vec::with_capacity(headers.len());
    let mut rar = Some(open(path)?);
    for (index, header) in headers.iter().enumerate() {
        // An error closes the archive. Files of solid archives depend on the previous ones, so there is no point
        // in trying again.
        let reopened = match rar.take() {
            None if !is_solid(path) => skip(open(path)?, index),
            None => Err("a previous file is damaged".to_owned()),
            Some(rar) => Ok(rar),
        };
        if header.is_directory() {
            rar = reopened.ok().and_then(|r| skip(r, 1).ok());
            continue;
        }
        let name = names.get(index, header);
        match reopened.and_then(|r| read_file(r, header)) {
            Ok((bytes, next)) => {
                rar = Some(next);
                let media_type = detect_media_type(&bytes);
                let with_dimension = analyze_dimensions && is_image(media_type);
                entries.push(MediaContainerEntry {
                    name,
                    media_type: Some(media_type.to_owned()),
                    comment: None,
                    dimension: if with_dimension { get_dimension(&bytes) } else { None },
                    file_size: Some(header.unpacked_size as i64),
                });
            }
            Err(e) => entries.push(failed_entry(&name, &e)),
        }
    }
    entries.sort_by(|a, b| natsort::compare(&a.name, &b.name));
    Ok(entries)
}

pub fn get_entry_names(path: &Path) -> Result<Vec<String>> {
    let headers = read_headers(path)?;
    let names = Names::read(path)?;
    let files = headers.iter().enumerate().filter(|(_, header)| !header.is_directory());
    Ok(files.map(|(index, header)| names.get(index, header)).collect())
}

pub fn get_entry_stream(path: &Path, entry_name: &str, max_size: u64) -> Result<Vec<u8>> {
    let names = Names::read(path)?;
    check_window(path)?;
    let mut rar = open(path)?;
    let mut index = 0;
    while let Some(file) = rar.read_header().map_err(to_error)? {
        if !file.entry().is_directory() && names.get(index, file.entry()) == entry_name {
            check_size(file.entry(), max_size).map_err(Error::Internal)?;
            return Ok(file.read().map_err(to_error)?.0);
        }
        rar = file.skip().map_err(to_error)?;
        index += 1;
    }
    Err(Error::EntryNotFound(format!("Entry does not exist: {entry_name}")))
}

/// Lists all entries, and refuses the archives which are not supported.
fn read_headers(path: &Path) -> Result<Vec<FileHeader>> {
    let encrypted = || unsupported("Encrypted RAR archives are not supported", "ERR_1002");
    let archive = Archive::new(path).open_for_listing_split().map_err(to_error)?;
    if archive.has_encrypted_headers() {
        return Err(encrypted());
    }
    // RAR 5 volumes are not recognized by Komga, which reads the files that are complete
    let is_multi_volume = archive.volume_info() != VolumeInfo::None && !is_rar5(path)?;
    let mut headers = vec![];
    for header in archive {
        if headers.len() >= MAX_ENTRIES {
            return Err(Error::Internal("archive has too many entries".to_owned()));
        }
        match header {
            Ok(header) if header.is_encrypted() => return Err(encrypted()),
            Ok(header) => headers.push(header),
            Err(_) if is_multi_volume => break,
            Err(e) if headers.is_empty() => return Err(to_error(e)),
            // keep what can be read of damaged archives
            Err(e) => {
                tracing::warn!("Stopped reading {} at a damaged header: {e}", path.display());
                break;
            }
        }
    }
    if is_multi_volume {
        return Err(unsupported("Multi-Volume RAR archives are not supported", "ERR_1004"));
    }
    Ok(headers)
}

fn open(path: &Path) -> Result<Rar> {
    Archive::new(path).open_for_processing().map_err(to_error)
}

fn is_rar5(path: &Path) -> Result<bool> {
    let mut marker = [0; 8];
    File::open(path)?.read_exact(&mut marker)?;
    Ok(marker == *b"Rar!\x1a\x07\x01\x00")
}

fn is_solid(path: &Path) -> bool {
    open(path).is_ok_and(|rar| rar.is_solid())
}

/// The files of a solid archive share a window with the last content, which can be up to 4 GB with RAR 5.
fn check_window(path: &Path) -> Result<()> {
    if !is_rar5(path)? || !is_solid(path) {
        return Ok(());
    }
    let window = read_rar5_window(&mut BufReader::new(File::open(path)?)).unwrap_or(0);
    // only what is written uses memory
    let content = Archive::new(path).open_for_listing_split().map_err(to_error)?;
    let content = content
        .map_while(Result::ok)
        .fold(0u64, |sum, h| sum.saturating_add(h.unpacked_size));
    match window.min(content) > MAX_WINDOW_SIZE {
        true => Err(Error::Internal("the dictionary of the archive is too big".to_owned())),
        false => Ok(()),
    }
}

/// Size of the biggest window in the headers of files, until the first header which can't be read.
fn read_rar5_window(reader: &mut BufReader<File>) -> io::Result<u64> {
    const FILE: u64 = 2;
    const SERVICE: u64 = 3;
    const HAS_TIME: u64 = 2;
    const HAS_CRC: u64 = 4;
    // numbers have 7 bits per byte, the lowest first
    fn number(reader: &mut dyn Read) -> io::Result<u64> {
        let mut value = 0;
        for shift in (0..64).step_by(7) {
            let mut byte = [0];
            reader.read_exact(&mut byte)?;
            value |= u64::from(byte[0] & 0x7f) << shift;
            if byte[0] & 0x80 == 0 {
                return Ok(value);
            }
        }
        Err(io::ErrorKind::InvalidData.into())
    }
    reader.seek_relative(8)?;
    let mut largest = 0;
    let mut next = || -> io::Result<()> {
        reader.seek_relative(4)?;
        let len = number(reader)?.min(2 << 20);
        let mut header = vec![0; len as usize];
        reader.read_exact(&mut header)?;
        let mut header = header.as_slice();
        let (kind, flags) = (number(&mut header)?, number(&mut header)?);
        if flags & 1 != 0 {
            number(&mut header)?;
        }
        let data_size = if flags & 2 != 0 { number(&mut header)? } else { 0 };
        if matches!(kind, FILE | SERVICE) {
            let flags = number(&mut header)?;
            // size and attributes
            number(&mut header)?;
            number(&mut header)?;
            let skipped = if flags & HAS_TIME != 0 { 4 } else { 0 } + if flags & HAS_CRC != 0 { 4 } else { 0 };
            header = header.get(skipped..).ok_or(io::ErrorKind::InvalidData)?;
            let compression = number(&mut header)?;
            // 128 KB doubled several times. Newer versions also add fractions.
            largest = largest.max((128 << 10) << (compression >> 10 & 0x1f));
        }
        reader.seek_relative(i64::try_from(data_size).map_err(|_| io::ErrorKind::InvalidData)?)
    };
    while next().is_ok() {}
    Ok(largest)
}

fn skip(mut rar: Rar, count: usize) -> Result<Rar, String> {
    for _ in 0..count {
        let file = rar
            .read_header()
            .map_err(|e| e.to_string())?
            .ok_or("unexpected end of archive")?;
        rar = file.skip().map_err(|e| e.to_string())?;
    }
    Ok(rar)
}

fn read_file(rar: Rar, header: &FileHeader) -> Result<(Vec<u8>, Rar), String> {
    check_size(header, MAX_PAGE_SIZE)?;
    let file = rar
        .read_header()
        .map_err(|e| e.to_string())?
        .ok_or("unexpected end of archive")?;
    file.read().map_err(|e| e.to_string())
}

fn check_size(header: &FileHeader, max_size: u64) -> Result<(), String> {
    if header.unpacked_size > max_size {
        Err("file is too big".to_owned())
    } else {
        Ok(())
    }
}

/// Names as Komga stores them: RAR 4 has backslashes between folders, and its names are either Unicode, UTF-8, or in
/// an unknown encoding which is read as ISO 8859-1.
struct Names(Option<Vec<Rar4Name>>);

struct Rar4Name {
    raw: Vec<u8>,
    is_unicode: bool,
}

impl Names {
    fn read(path: &Path) -> Result<Self> {
        let mut reader = BufReader::new(File::open(path)?);
        let mut marker = [0; 7];
        reader.read_exact(&mut marker)?;
        Ok(Names(
            (marker == *b"Rar!\x1a\x07\x00").then(|| read_rar4_names(&mut reader)),
        ))
    }

    fn get(&self, index: usize, header: &FileHeader) -> String {
        let name = header.filename.to_string_lossy();
        let Some(names) = &self.0 else { return name.into_owned() };
        match names.get(index) {
            Some(Rar4Name { raw, is_unicode: false }) => raw.iter().map(|b| char::from(*b)).collect(),
            Some(Rar4Name { raw, is_unicode: true }) if !raw.contains(&0) => String::from_utf8_lossy(raw).into_owned(),
            // libunrar decodes the compact Unicode form, and changes the separators
            _ => name.replace('/', "\\"),
        }
    }
}

/// Raw names of all files and folders, until the first damaged block.
fn read_rar4_names(reader: &mut BufReader<File>) -> Vec<Rar4Name> {
    const FILE: u8 = 0x74;
    const HAS_DATA: u16 = 0x8000;
    const HAS_HIGH_SIZE: u16 = 0x100;
    const IS_UNICODE: u16 = 0x200;
    let mut names = vec![];
    let mut next = || -> io::Result<Rar4Name> {
        loop {
            let mut start = [0; 7];
            reader.read_exact(&mut start)?;
            let flags = u16::from_le_bytes([start[3], start[4]]);
            let len = usize::from(u16::from_le_bytes([start[5], start[6]]));
            let mut header = vec![0; len.checked_sub(7).ok_or(io::ErrorKind::InvalidData)?];
            reader.read_exact(&mut header)?;
            let u32_at = |at: usize| header.get(at..)?.first_chunk().map(|b| u32::from_le_bytes(*b));
            let is_file = start[2] == FILE;
            let mut data_len = if is_file || flags & HAS_DATA != 0 {
                u32_at(0).unwrap_or(0).into()
            } else {
                0
            };
            if is_file && flags & HAS_HIGH_SIZE != 0 {
                data_len |= i64::from(u32_at(25).unwrap_or(0) & 0x7fff_ffff) << 32;
            }
            reader.seek_relative(data_len)?;
            if is_file {
                let name_len = u32_at(19).ok_or(io::ErrorKind::InvalidData)? as u16;
                let offset = if flags & HAS_HIGH_SIZE != 0 { 33 } else { 25 };
                let raw = header
                    .get(offset..offset + usize::from(name_len))
                    .ok_or(io::ErrorKind::InvalidData)?;
                return Ok(Rar4Name {
                    raw: raw.to_vec(),
                    is_unicode: flags & IS_UNICODE != 0,
                });
            }
        }
    };
    while let Ok(name) = next() {
        names.push(name);
    }
    names
}

fn to_error(e: UnrarError) -> Error {
    match e.code {
        Code::MissingPassword | Code::BadPassword => {
            unsupported("Encrypted RAR archives are not supported", "ERR_1002")
        }
        _ => Error::Internal(e.to_string()),
    }
}

fn unsupported(message: &str, code: &str) -> Error {
    Error::MediaUnsupported {
        message: message.to_owned(),
        code: code.to_owned(),
    }
}

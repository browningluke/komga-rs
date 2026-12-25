//! File URLs, as stored in the database: `file:/path/with%20escapes`, with a trailing slash for directories.
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};
use std::ffi::OsString;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

/// Characters kept as they are by `sun.nio.fs.UnixUriUtils`.
const PATH: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'!')
    .remove(b'~')
    .remove(b'*')
    .remove(b'\'')
    .remove(b'(')
    .remove(b')')
    .remove(b':')
    .remove(b'@')
    .remove(b'&')
    .remove(b'=')
    .remove(b'+')
    .remove(b'$')
    .remove(b',')
    .remove(b';')
    .remove(b'/');

/// Same as `path.toUri().toURL()`. Java checks the disk to add the trailing slash, here the caller decides.
pub fn path_to_url(path: &Path, is_dir: bool) -> String {
    let encoded = percent_encoding::percent_encode(path.as_os_str().as_bytes(), PATH).to_string();
    let slash = if is_dir && !encoded.ends_with('/') { "/" } else { "" };
    format!("file:{encoded}{slash}")
}

/// Same as `url.toURI().toPath()`. Returns `None` when it is not a file URL.
pub fn url_to_path(url: &str) -> Option<PathBuf> {
    let raw = url.strip_prefix("file:")?;
    let raw = raw.strip_prefix("//").unwrap_or(raw);
    let bytes: Vec<u8> = percent_decode_str(raw).collect();
    let path = PathBuf::from(OsString::from_vec(bytes));
    // removes the trailing slash
    Some(path.components().collect())
}

/// Path shown to users for a stored URL.
pub fn url_to_file_path(url: &str) -> String {
    url_to_path(url)
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|| url.to_string())
}

pub fn encode_path_segment(s: &str) -> String {
    utf8_percent_encode(s, PATH).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_as_reference_database() {
        let url = "file:/books/%C3%89clair/%C3%89clair%2001.cbz";
        let path = Path::new("/books/Éclair/Éclair 01.cbz");
        assert_eq!(path_to_url(path, false), url);
        assert_eq!(url_to_path(url).unwrap(), path);
        // all characters of ASCII which are not escaped
        let path = Path::new("/a;b&c=d+e$f,g:h@i!j~k*l'm(n)o-p_q.r");
        assert_eq!(path_to_url(path, false), format!("file:{}", path.display()));
        assert_eq!(
            path_to_url(Path::new("/a?#%[]{}|^`\"<>\\ \n"), false),
            "file:/a%3F%23%25%5B%5D%7B%7D%7C%5E%60%22%3C%3E%5C%20%0A"
        );
        assert_eq!(path_to_url(Path::new("/books"), true), "file:/books/");
        assert_eq!(url_to_path("file:/books/").unwrap(), Path::new("/books"));
        assert_eq!(url_to_path("file:/books/").unwrap().to_str(), Some("/books"));
    }
}

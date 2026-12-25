//! Ports `FileSystemScanner.kt`.
use crate::metadata::{local_artwork, mylar};
use crate::path::{extension, name, name_without_extension, updated_time};
use chrono::NaiveDateTime;
use komga_core::model::{Book, Library, ScanResult, Series, Sidecar, SidecarSource, SidecarType};
use komga_core::text::{equals_ignore_case, fold_case};
use komga_core::url::path_to_url;
use komga_core::{Error, Result};
use std::collections::HashMap;
use std::fs::{Metadata, ReadDir};
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

const BOOK_EXTENSIONS: [&str; 6] = ["cbz", "zip", "cbr", "rar", "pdf", "epub"];

#[derive(Clone, Debug)]
pub struct ScanOptions {
    /// A series is as recent as its latest book.
    pub force_directory_modified_time: bool,
    /// Books in directories containing this text become one series each.
    pub oneshots_dir: Option<String>,
    pub scan_cbx: bool,
    pub scan_pdf: bool,
    pub scan_epub: bool,
    /// Texts, not patterns. Case is ignored.
    pub directory_exclusions: Vec<String>,
}

impl Default for ScanOptions {
    fn default() -> Self {
        ScanOptions {
            force_directory_modified_time: false,
            oneshots_dir: None,
            scan_cbx: true,
            scan_pdf: true,
            scan_epub: true,
            directory_exclusions: vec![],
        }
    }
}

impl From<&Library> for ScanOptions {
    fn from(library: &Library) -> Self {
        ScanOptions {
            force_directory_modified_time: library.scan_force_modified_time,
            oneshots_dir: library.oneshots_directory.clone(),
            scan_cbx: library.scan_cbx,
            scan_pdf: library.scan_pdf,
            scan_epub: library.scan_epub,
            directory_exclusions: library.scan_directory_exclusions.clone(),
        }
    }
}

/// A file which could belong to a book. Books are only known at the end of the directory.
struct BookSidecar {
    name: String,
    url: String,
    last_modified_time: NaiveDateTime,
}

/// A directory being visited.
struct Directory {
    path: PathBuf,
    entries: ReadDir,
    /// Device and inode, to detect loops of links.
    key: (u64, u64),
    series: Series,
    books: Vec<Book>,
    series_sidecars: Vec<Sidecar>,
    book_sidecars: Vec<BookSidecar>,
}

/// Every directory which directly contains books is a series. The order is the one of the file system.
pub fn scan_root_folder(root: &Path, options: &ScanOptions) -> Result<ScanResult> {
    tracing::info!("Scanning folder: {} with {options:?}", root.display());
    if !root.is_dir() || std::fs::read_dir(root).is_err() {
        return Err(Error::DirectoryNotFound {
            message: format!("Folder is not accessible: {}", root.display()),
            code: "ERR_1016".to_owned(),
        });
    }
    let start = std::time::Instant::now();
    let mut extensions = vec![];
    if options.scan_cbx {
        extensions.extend(["cbz", "zip", "cbr", "rar"]);
    }
    if options.scan_pdf {
        extensions.push("pdf");
    }
    if options.scan_epub {
        extensions.push("epub");
    }
    let mut scanner = Scanner {
        extensions,
        exclusions: options.directory_exclusions.iter().map(|e| fold_case(e)).collect(),
        oneshots_dir: options
            .oneshots_dir
            .as_deref()
            .filter(|d| !d.trim().is_empty())
            .map(fold_case),
        force_directory_modified_time: options.force_directory_modified_time,
        open: vec![],
        result: ScanResult::default(),
    };
    scanner.visit(root.to_owned());
    while let Some(directory) = scanner.open.last_mut() {
        match directory.entries.next() {
            Some(Ok(entry)) => {
                let path = entry.path();
                scanner.visit(path);
            }
            Some(Err(e)) => {
                let url = path_to_url(&directory.path, false);
                tracing::warn!("Could not read all of {}: {e}", directory.path.display());
                scanner.result.unreadable.push(url);
                scanner.close_directory();
            }
            None => scanner.close_directory(),
        }
    }
    let result = scanner.result;
    let count_of_books: usize = result.series.iter().map(|(_, books)| books.len()).sum();
    tracing::info!(
        "Scanned {} series, {count_of_books} books, and {} sidecars in {:?}",
        result.series.len(),
        result.sidecars.len(),
        start.elapsed()
    );
    Ok(result)
}

struct Scanner {
    extensions: Vec<&'static str>,
    exclusions: Vec<String>,
    oneshots_dir: Option<String>,
    force_directory_modified_time: bool,
    /// From the root to the current directory.
    open: Vec<Directory>,
    result: ScanResult,
}

impl Scanner {
    fn visit(&mut self, path: PathBuf) {
        let visited = match std::fs::metadata(&path) {
            Ok(metadata) if metadata.is_dir() => self.open_directory(path.clone(), &metadata),
            Ok(metadata) => self.visit_file(&path, &metadata),
            // a broken link is not an error
            Err(e) if path.is_symlink() && is_broken(&e) => Ok(()),
            Err(e) => Err(e),
        };
        if let Err(e) = visited {
            tracing::warn!("Could not access: {}: {e}", path.display());
            // when it does not exist, it was deleted during the scan
            if e.kind() != io::ErrorKind::NotFound && !self.is_ignored(&path) {
                self.result.unreadable.push(path_to_url(&path, false));
            }
        }
    }

    fn open_directory(&mut self, path: PathBuf, metadata: &Metadata) -> io::Result<()> {
        let key = (metadata.dev(), metadata.ino());
        if self.open.iter().any(|d| d.key == key) {
            tracing::warn!("Could not access: {}: loop of links", path.display());
            return Ok(());
        }
        if self.is_ignored(&path) {
            return Ok(());
        }
        let entries = std::fs::read_dir(&path)?;
        let name = name(&path);
        let name = if name.trim().is_empty() {
            path.to_string_lossy().into_owned()
        } else {
            name
        };
        let series = Series::new(name, path_to_url(&path, true), updated_time(metadata)?);
        self.open.push(Directory {
            path,
            entries,
            key,
            series,
            books: vec![],
            series_sidecars: vec![],
            book_sidecars: vec![],
        });
        Ok(())
    }

    fn is_ignored(&self, directory: &Path) -> bool {
        let folded = fold_case(&directory.to_string_lossy());
        name(directory).starts_with('.') || self.exclusions.iter().any(|e| folded.contains(e.as_str()))
    }

    fn visit_file(&mut self, path: &Path, metadata: &Metadata) -> io::Result<()> {
        let Some(directory) = self.open.last_mut() else {
            return Ok(());
        };
        let name = name(path);
        let is_book = !name.starts_with('.') && self.extensions.contains(&extension(&name).to_lowercase().as_str());
        if is_book {
            directory.books.push(path_to_book(path, metadata)?);
        }
        if let Some(kind) = series_sidecar_type(&name) {
            directory.series_sidecars.push(Sidecar {
                url: path_to_url(path, false),
                parent_url: directory.series.url.clone(),
                last_modified_time: updated_time(metadata)?,
                kind,
                source: SidecarSource::Series,
            });
        }
        if local_artwork::could_be_book_sidecar(&name) {
            directory.book_sidecars.push(BookSidecar {
                url: path_to_url(path, false),
                last_modified_time: updated_time(metadata)?,
                name,
            });
        }
        Ok(())
    }

    fn close_directory(&mut self) {
        let Some(mut directory) = self.open.pop() else {
            return;
        };
        if directory.books.is_empty() {
            return;
        }
        let book_sidecars = match_book_sidecars(&directory.books, directory.book_sidecars);
        let folded = fold_case(&directory.path.to_string_lossy());
        if self.oneshots_dir.as_ref().is_some_and(|o| folded.contains(o.as_str())) {
            for mut book in directory.books {
                let mut series = Series::new(&book.name, &book.url, book.file_last_modified);
                series.oneshot = true;
                book.oneshot = true;
                self.result.series.push((series, vec![book]));
            }
        } else {
            if self.force_directory_modified_time {
                let dates = directory.books.iter().map(|b| b.file_last_modified);
                directory.series.file_last_modified = dates.fold(directory.series.file_last_modified, Ord::max);
            }
            directory.books.shrink_to_fit();
            self.result.series.push((directory.series, directory.books));
            self.result.sidecars.extend(directory.series_sidecars);
        }
        self.result.sidecars.extend(book_sidecars);
    }
}

/// A link to something which does not exist, or to itself.
fn is_broken(e: &io::Error) -> bool {
    e.kind() == io::ErrorKind::NotFound || e.raw_os_error() == Some(rustix::io::Errno::LOOP.raw_os_error())
}

fn series_sidecar_type(name: &str) -> Option<SidecarType> {
    if local_artwork::is_series_sidecar(name) {
        Some(SidecarType::Artwork)
    } else if equals_ignore_case(name, mylar::SERIES_JSON) {
        Some(SidecarType::Metadata)
    } else {
        None
    }
}

/// A sidecar belongs to the first book with a matching name.
fn match_book_sidecars(books: &[Book], candidates: Vec<BookSidecar>) -> Vec<Sidecar> {
    let mut by_name: HashMap<String, Vec<usize>> = HashMap::new();
    for (index, candidate) in candidates.iter().enumerate() {
        for name in local_artwork::sidecar_book_names(&candidate.name) {
            by_name.entry(name).or_default().push(index);
        }
    }
    let mut candidates: Vec<_> = candidates.into_iter().map(Some).collect();
    let mut sidecars = vec![];
    for book in books {
        for index in by_name.remove(&fold_case(&book.name)).unwrap_or_default() {
            if let Some(sidecar) = candidates[index].take() {
                sidecars.push(Sidecar {
                    url: sidecar.url,
                    parent_url: book.url.clone(),
                    last_modified_time: sidecar.last_modified_time,
                    kind: SidecarType::Artwork,
                    source: SidecarSource::Book,
                });
            }
        }
    }
    sidecars
}

/// Files next to a book which belong to it. Unlike in a full scan, their parent is the directory.
pub fn scan_book_sidecars(path: &Path) -> io::Result<Vec<Sidecar>> {
    let Some(parent) = path.parent() else {
        return Ok(vec![]);
    };
    let book_name = name(path);
    let book_name = fold_case(name_without_extension(&book_name));
    let mut sidecars = vec![];
    for entry in std::fs::read_dir(parent)? {
        let candidate = entry?.path();
        let name = name(&candidate);
        if local_artwork::could_be_book_sidecar(&name)
            && local_artwork::sidecar_book_names(&name).any(|n| n == book_name)
        {
            let metadata = std::fs::metadata(&candidate)?;
            sidecars.push(Sidecar {
                url: path_to_url(&candidate, metadata.is_dir()),
                parent_url: path_to_url(parent, true),
                last_modified_time: updated_time(&metadata)?,
                kind: SidecarType::Artwork,
                source: SidecarSource::Book,
            });
        }
    }
    Ok(sidecars)
}

/// Whether an image next to books belongs to one which is not in `books`. `Book-1.jpg` belongs to `Book` and `Book-1`.
pub(crate) fn belongs_to_another_book(image: &Path, books: &[PathBuf]) -> bool {
    let Some(entries) = image.parent().and_then(|p| std::fs::read_dir(p).ok()) else {
        return false;
    };
    let names: Vec<String> = local_artwork::sidecar_book_names(&name(image)).collect();
    entries.flatten().map(|e| e.path()).any(|path| {
        let file_name = name(&path);
        BOOK_EXTENSIONS.contains(&extension(&file_name).to_lowercase().as_str())
            && names.contains(&fold_case(name_without_extension(&file_name)))
            && !books.contains(&path)
    })
}

pub(crate) fn path_to_book(path: &Path, metadata: &Metadata) -> io::Result<Book> {
    let name = name(path);
    let url = path_to_url(path, metadata.is_dir());
    let mut book = Book::new(name_without_extension(&name), url, updated_time(metadata)?);
    book.file_size = metadata.len() as i64;
    Ok(book)
}

#[cfg(test)]
mod tests {
    use super::*;
    use komga_core::url::url_to_path;
    use std::os::unix::fs::{PermissionsExt, symlink};
    use tempfile::TempDir;

    /// Creates files. Names with a trailing slash are directories.
    fn library(files: &[&str]) -> TempDir {
        // the default name starts with a dot, and would be hidden
        let dir = tempfile::Builder::new().prefix("library").tempdir().unwrap();
        for file in files {
            let path = dir.path().join(file);
            if file.ends_with('/') {
                std::fs::create_dir_all(path).unwrap();
            } else {
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, file).unwrap();
            }
        }
        dir
    }

    fn scan(dir: &TempDir, options: ScanOptions) -> ScanResult {
        scan_root_folder(dir.path(), &options).unwrap()
    }

    /// Names of series and books, sorted.
    fn names(result: &ScanResult) -> Vec<(String, Vec<String>)> {
        let mut series: Vec<_> = result
            .series
            .iter()
            .map(|(series, books)| {
                let mut books: Vec<_> = books.iter().map(|b| b.name.clone()).collect();
                books.sort();
                (series.name.clone(), books)
            })
            .collect();
        series.sort();
        series
    }

    fn expected(series: &[(&str, &[&str])]) -> Vec<(String, Vec<String>)> {
        let books = |books: &[&str]| books.iter().map(|b| (*b).to_owned()).collect();
        series.iter().map(|(name, b)| ((*name).to_owned(), books(b))).collect()
    }

    /// Path from the root, path of the parent, and kind of each sidecar, sorted.
    fn sidecars(dir: &TempDir, sidecars: &[Sidecar]) -> Vec<(String, String, SidecarType, SidecarSource)> {
        let relative = |url: &str| {
            let path = url_to_path(url).unwrap();
            path.strip_prefix(dir.path()).unwrap().to_str().unwrap().to_owned()
        };
        let sidecars = sidecars.iter();
        let mut sidecars: Vec<_> = sidecars
            .map(|s| (relative(&s.url), relative(&s.parent_url), s.kind, s.source))
            .collect();
        sidecars.sort();
        sidecars
    }

    #[test]
    fn given_unavailable_root_directory_when_scanning_then_fails() {
        let dir = library(&["file"]);
        for path in ["missing", "file"] {
            let error = scan_root_folder(&dir.path().join(path), &ScanOptions::default()).unwrap_err();
            assert_eq!(error.code(), "ERR_1016");
        }
    }

    #[test]
    fn given_empty_root_directory_when_scanning_then_return_empty_list() {
        assert!(scan(&library(&["empty/"]), ScanOptions::default()).series.is_empty());
    }

    #[test]
    fn given_root_directory_with_only_files_when_scanning_then_return_1_series() {
        let dir = library(&[
            "file1.cbz",
            "file2.Cbz",
            "file3.txt",
            "file4",
            ".cbz",
            ".hidden.cbz",
            "a.b.CBR",
        ]);
        let result = scan(&dir, ScanOptions::default());
        let name = name(dir.path());
        assert_eq!(names(&result), expected(&[(&name, &["a.b", "file1", "file2"])]));
        let (series, books) = &result.series[0];
        assert_eq!(series.path(), dir.path());
        assert!(series.url.ends_with('/'));
        let book = books.iter().find(|b| b.name == "file1").unwrap();
        assert_eq!(book.path(), dir.path().join("file1.cbz"));
        assert_eq!(book.file_size, 9);
        assert!(!book.oneshot && !series.oneshot);
    }

    #[test]
    fn given_directory_when_scanning_excluding_some_files_then_these_are_excluded() {
        let dir = library(&["cbz.cbz", "cbr.cbr", "zip.zip", "rar.rar", "pdf.pdf", "epub.epub"]);
        let archives = ["cbr", "cbz", "rar", "zip"];
        for bits in 0..8 {
            let (scan_cbx, scan_pdf, scan_epub) = (bits & 1 != 0, bits & 2 != 0, bits & 4 != 0);
            let options = ScanOptions {
                scan_cbx,
                scan_pdf,
                scan_epub,
                ..Default::default()
            };
            let mut books: Vec<_> = archives.into_iter().filter(|_| scan_cbx).collect();
            books.extend(scan_epub.then_some("epub"));
            books.extend(scan_pdf.then_some("pdf"));
            books.sort();
            let actual = names(&scan(&dir, options)).pop().map(|(_, books)| books);
            assert_eq!(actual.unwrap_or_default(), books);
        }
    }

    #[test]
    fn given_sub_directories_when_scanning_then_return_1_series_per_folder() {
        let dir = library(&[
            "series1/volume1.cbz",
            "series1/volume2.cbz",
            "series2/book1.cbz",
            "series2/sub/book2.cbz",
            "x/",
        ]);
        let series = expected(&[
            ("series1", &["volume1", "volume2"]),
            ("series2", &["book1"]),
            ("sub", &["book2"]),
        ]);
        assert_eq!(names(&scan(&dir, ScanOptions::default())), series);

        // through a link
        let link = dir.path().join("link");
        let target = library(&["a/1.cbz"]);
        symlink(target.path(), &link).unwrap();
        let result = scan_root_folder(&link, &ScanOptions::default()).unwrap();
        assert_eq!(names(&result), expected(&[("a", &["1"])]));
        assert_eq!(result.series[0].0.path(), link.join("a"));
    }

    #[test]
    fn given_links_when_scanning_then_they_are_followed() {
        let dir = library(&["series/1.cbz", "series/sub/2.cbz"]);
        let at = |path: &str| dir.path().join(path);
        symlink(at("series"), at("series_link")).unwrap();
        symlink(at("series/1.cbz"), at("series/sub/3.cbz")).unwrap();
        symlink(at("missing"), at("series/broken.cbz")).unwrap();
        // loops
        symlink(at("series"), at("series/sub/loop")).unwrap();
        symlink(dir.path(), at("root")).unwrap();
        let sub: &[&str] = &["2", "3"];
        let series = expected(&[("series", &["1"]), ("series_link", &["1"]), ("sub", sub), ("sub", sub)]);
        assert_eq!(names(&scan(&dir, ScanOptions::default())), series);
    }

    #[test]
    fn given_excluded_or_hidden_directories_when_scanning_then_they_are_not_returned() {
        let dir = library(&[
            "dir1/comic.cbz",
            "dir1/subdir1/comic2.cbz",
            "dir1/subdir1/.comic2.cbz",
            "#Recycle/trash.cbz",
            "#Recycle/subtrash/trash2.cbz",
            "x/my #recycled/trash3.cbz",
            ".hidden/hidden.cbz",
            ".hidden/subhidden/hidden2.cbz",
        ]);
        let options = ScanOptions {
            directory_exclusions: vec!["#recycle".to_owned()],
            ..Default::default()
        };
        assert_eq!(
            names(&scan(&dir, options)),
            expected(&[("dir1", &["comic"]), ("subdir1", &["comic2"])])
        );
    }

    #[test]
    fn given_oneshot_directory_when_scanning_then_return_a_series_per_file() {
        let dir = library(&[
            "normal/comic.cbz",
            "normal/_Oneshots/single4.cbz",
            "_oneshots/single.cbz",
            "_oneshots/single.jpg",
            "_oneshots/cover.jpg",
        ]);
        let options = ScanOptions {
            oneshots_dir: Some("_oneshots".to_owned()),
            ..Default::default()
        };
        let result = scan(&dir, options);
        let series = expected(&[
            ("normal", &["comic"]),
            ("single", &["single"]),
            ("single4", &["single4"]),
        ]);
        assert_eq!(names(&result), series);
        for (series, books) in &result.series {
            assert_eq!(series.oneshot, series.name != "normal");
            assert_eq!(books[0].oneshot, series.oneshot);
            if series.oneshot {
                assert_eq!(
                    (&series.url, series.file_last_modified),
                    (&books[0].url, books[0].file_last_modified)
                );
            }
        }
        // no covers for one-shots, only for their books
        let book = ("_oneshots/single.jpg", "_oneshots/single.cbz");
        let book = (
            book.0.to_owned(),
            book.1.to_owned(),
            SidecarType::Artwork,
            SidecarSource::Book,
        );
        assert_eq!(sidecars(&dir, &result.sidecars), [book]);
    }

    #[test]
    fn given_sidecars_when_scanning_then_they_are_returned_with_their_parent() {
        let dir = library(&[
            "s/Book.cbz",
            "s/book.JPG",
            "s/Book-1.png",
            "s/Book-x.png",
            "s/Book.txt",
            "s/other.png",
            "s/Cover.PNG",
            "s/series.json",
            "no books/cover.png",
            "no books/series.json",
        ]);
        let result = scan(&dir, ScanOptions::default());
        let sidecar = |url: &str, parent: &str, kind, source| (url.to_owned(), parent.to_owned(), kind, source);
        assert_eq!(
            sidecars(&dir, &result.sidecars),
            [
                sidecar("s/Book-1.png", "s/Book.cbz", SidecarType::Artwork, SidecarSource::Book),
                sidecar("s/Cover.PNG", "s", SidecarType::Artwork, SidecarSource::Series),
                sidecar("s/book.JPG", "s/Book.cbz", SidecarType::Artwork, SidecarSource::Book),
                sidecar("s/series.json", "s", SidecarType::Metadata, SidecarSource::Series),
            ]
        );
        let of_book = scan_book_sidecars(&dir.path().join("s/Book.cbz")).unwrap();
        assert_eq!(
            sidecars(&dir, &of_book),
            [
                sidecar("s/Book-1.png", "s", SidecarType::Artwork, SidecarSource::Book),
                sidecar("s/book.JPG", "s", SidecarType::Artwork, SidecarSource::Book),
            ]
        );
        assert!(scan_book_sidecars(&dir.path().join("missing/a.cbz")).is_err());
    }

    #[test]
    fn dates() {
        let dir = library(&["s/1.cbz", "s/2.cbz"]);
        // creation dates can't be changed, so only the future is visible
        let future = std::time::SystemTime::now() + std::time::Duration::from_secs(1000);
        let file = std::fs::File::options()
            .write(true)
            .open(dir.path().join("s/1.cbz"))
            .unwrap();
        file.set_modified(future).unwrap();
        let future = chrono::DateTime::<chrono::Local>::from(future).naive_local();

        let result = scan(&dir, ScanOptions::default());
        let (series, books) = &result.series[0];
        let dates = |name: &str| books.iter().find(|b| b.name == name).unwrap().file_last_modified;
        assert_eq!(dates("1"), future);
        assert!(series.file_last_modified < future && dates("2") < future);

        let options = ScanOptions {
            force_directory_modified_time: true,
            ..Default::default()
        };
        assert_eq!(scan(&dir, options).series[0].0.file_last_modified, future);
    }

    #[test]
    fn unreadable_directories_are_skipped() {
        let dir = library(&["a/1.cbz", "b/2.cbz"]);
        let closed = dir.path().join("b");
        std::fs::set_permissions(&closed, PermissionsExt::from_mode(0o000)).unwrap();
        // nothing is unreadable for root
        if std::fs::read_dir(&closed).is_err() {
            assert_eq!(names(&scan(&dir, ScanOptions::default())), expected(&[("a", &["1"])]));
        }
        std::fs::set_permissions(&closed, PermissionsExt::from_mode(0o755)).unwrap();
    }
}

//! Ports the parts of `BookConverter.kt` which find the books to change.
use crate::services::Services;
use komga_core::Result;
use komga_core::model::{Book, Library, MediaType};
use komga_db::{Conn, dao};

const CONVERTIBLE_TYPES: [MediaType; 2] = [MediaType::Rar4, MediaType::Rar5];
const REPAIRABLE_TYPES: [MediaType; 5] = [
    MediaType::Rar4,
    MediaType::Rar5,
    MediaType::Zip,
    MediaType::Pdf,
    MediaType::Epub,
];

pub async fn get_convertible_books(s: &Services, library: &Library) -> Result<Vec<Book>> {
    if !library.convert_to_cbz {
        tracing::info!("CBZ conversion is not enabled, skipping");
        return Ok(vec![]);
    }
    let types = CONVERTIBLE_TYPES.map(MediaType::as_str);
    let mut c = s.read().await?;
    let books = dao::book::find_all_by_library_id_and_media_types(&mut c, &library.id, &types).await?;
    tracing::info!("Found {} books to convert", books.len());
    Ok(books)
}

pub async fn get_mismatched_extension_books(c: &mut Conn, library: &Library) -> Result<Vec<Book>> {
    let mut books = vec![];
    for t in REPAIRABLE_TYPES {
        let (media_type, extension) = (t.as_str(), t.file_extension());
        books.extend(
            dao::book::find_all_by_library_id_and_mismatched_extension(c, &library.id, media_type, extension).await?,
        );
    }
    Ok(books)
}

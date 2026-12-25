//! Ports `BookLifecycle.kt`.
use crate::book_analyzer::{self, AnalyzeOptions};
use crate::file_system_scanner::belongs_to_another_book;
use crate::memory_budget::Cancelled;
use crate::path::read_file;
use crate::services::{Services, blocking};
use komga_core::event::DomainEvent;
use komga_core::model::{
    Book, BookAction, BookProjection, BookWithMedia, HistoricalEvent, KEPUB_DEFAULT, KomgaUser, MarkSelectedPreference,
    Media, MediaExtensionEpub, MediaProfile, MediaStatus, R2Locator, R2Progression, ReadProgress, Thumbnail,
    ThumbnailType, TypedBytes, local_now, now,
};
use komga_core::url::url_to_path;
use komga_core::{Error, Result};
use komga_db::dao::thumbnail::ThumbnailOwner;
use komga_db::{Conn, dao};
use komga_media::image::ImageType;
use komga_media::image::converter::{can_convert_media_type, convert_image, resize_image};
use komga_media::mediacontainer::pdf_extractor::scale_dimension;
use komga_media::zip_file::{MAX_FILE_SIZE, MAX_PAGE_SIZE};
use rustix::fs::Access;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

const RESIZE_TARGET_FORMAT: ImageType = ImageType::Jpeg;

/// Books deleted in the same transaction.
const BATCH_SIZE: usize = 1000;

pub async fn analyze_and_persist(s: &Services, book: &Book) -> Result<Vec<BookAction>> {
    tracing::info!("Analyze and persist book: {}", book.url);
    let library = dao::library::find_by_id(&mut s.read().await?, &book.library_id).await?;
    let threshold = s.config.komga.epub_divina_letter_count_threshold as usize;
    let kepubify = s.kepub_converter.program();
    let analyzed = book.clone();
    let analysis = blocking(move || {
        let options = AnalyzeOptions {
            analyze_dimensions: library.analyze_dimensions,
            epub_divina_letter_count_threshold: threshold,
            kepubify: kepubify.as_deref(),
        };
        Ok(book_analyzer::analyze(&analyzed, options))
    })
    .await?;
    let media = analysis.media;

    let mut c = s.begin().await?;
    if find_if_same_file(&mut c, book).await?.is_none() {
        // a scan has found it, and it's analyzed again
        tracing::info!("Book has changed, skipping: {}", book.url);
        return Ok(vec![]);
    }
    // if the number of pages has changed, the read progress of the book has to change too. But not when the analysis
    // fails: the file can be incomplete because it's being copied, or on a drive which is not available.
    let previous = dao::media::find_by_id(&mut c, &book.id).await?;
    let is_outdated = previous.status == MediaStatus::Outdated && media.status == MediaStatus::Ready;
    if is_outdated && previous.page_count != media.page_count {
        let mut progress = dao::read_progress::find_all_by_book_id(&mut c, &book.id).await?;
        if !progress.is_empty() {
            tracing::info!("Number of pages differ, adjust read progress for book");
            for p in &mut progress {
                // without a previous number, because the last analysis failed, the page is only wrong if it does not exist
                let is_kept = previous.page_count == 0 && p.page <= media.page_count;
                p.page = match p.completed {
                    true => media.page_count,
                    false if is_kept => p.page,
                    false => 1,
                };
            }
            dao::read_progress::save_all(&mut c, &progress).await?;
        }
    }
    dao::media::update(&mut c, &media).await?;
    if let Some(size) = analysis.kepub_size {
        save_kepub_size(&mut c, &book.id, size).await?;
    }
    c.commit().await?;

    s.events.publish(DomainEvent::BookUpdated(book.clone()));
    Ok(match media.status {
        MediaStatus::Ready => vec![BookAction::GenerateThumbnail, BookAction::RefreshMetadata],
        _ => vec![],
    })
}

pub(crate) async fn save_kepub_size(c: &mut Conn, book_id: &str, size: u64) -> Result<()> {
    let now = now();
    let projection = BookProjection {
        book_id: book_id.to_owned(),
        profile: KEPUB_DEFAULT.to_owned(),
        file_size: size as i64,
        created_date: now,
        last_modified_date: now,
    };
    Ok(dao::book_projection::save(c, &projection).await?)
}

pub async fn hash_and_persist(s: &Services, book: &Book) -> Result<()> {
    let library = dao::library::find_by_id(&mut s.read().await?, &book.library_id).await?;
    if !library.hash_files {
        tracing::info!(
            "File hashing is disabled for the library, it may have changed since the task was submitted, skipping"
        );
        return Ok(());
    }
    if !book.file_hash.trim().is_empty() {
        tracing::info!("Book already has a hash, skipping");
        return Ok(());
    }
    tracing::info!("Hash and persist book: {}", book.url);
    let hash = compute_hash(book.path()).await?;
    update_if_same_file(s, book, |b| b.file_hash = hash).await
}

pub(crate) async fn compute_hash(path: PathBuf) -> Result<String> {
    blocking(move || Ok(komga_media::hash::compute_hash_file(&path)?)).await
}

pub async fn hash_koreader_and_persist(s: &Services, book: &Book) -> Result<()> {
    let library = dao::library::find_by_id(&mut s.read().await?, &book.library_id).await?;
    if !library.hash_koreader {
        tracing::info!(
            "File hashing for Koreader is disabled for the library, \
             it may have changed since the task was submitted, skipping"
        );
        return Ok(());
    }
    if !book.file_hash_koreader.trim().is_empty() {
        tracing::info!("Book already has a Koreader hash, skipping");
        return Ok(());
    }
    tracing::info!("Hash Koreader and persist book: {}", book.url);
    let path = book.path();
    let hash = blocking(move || Ok(komga_media::koreader::compute_hash(&path)?)).await?;
    update_if_same_file(s, book, |b| b.file_hash_koreader = hash).await
}

/// Reading the file takes time, and a scan can change the book meanwhile.
async fn find_if_same_file(c: &mut Conn, book: &Book) -> Result<Option<Book>> {
    let current = dao::book::find_by_id_or_null(c, &book.id).await?;
    Ok(current.filter(|b| {
        (&b.url, b.file_size, b.file_last_modified) == (&book.url, book.file_size, book.file_last_modified)
    }))
}

async fn update_if_same_file(s: &Services, book: &Book, change: impl FnOnce(&mut Book)) -> Result<()> {
    let mut c = s.begin().await?;
    let Some(mut current) = find_if_same_file(&mut c, book).await? else {
        tracing::info!("Book has changed, skipping: {}", book.url);
        return Ok(());
    };
    change(&mut current);
    dao::book::update(&mut c, &current).await?;
    Ok(c.commit().await?)
}

pub async fn hash_pages_and_persist(s: &Services, book: &Book) -> Result<()> {
    let library = dao::library::find_by_id(&mut s.read().await?, &book.library_id).await?;
    if !library.hash_pages {
        tracing::info!(
            "Page hashing is disabled for the library, it may have changed since the task was submitted, skipping"
        );
        return Ok(());
    }
    tracing::info!("Hash and persist pages for book: {}", book.url);
    let book = with_media(s, book).await?;
    let (id, analyzed) = (book.book.id.clone(), book.media.last_modified_date);
    let page_hashing = s.config.komga.page_hashing;
    let media = blocking(move || book_analyzer::hash_pages(&book, page_hashing)).await?;

    let mut c = s.begin().await?;
    if dao::media::find_by_id(&mut c, &id).await?.last_modified_date != analyzed {
        tracing::info!("Book was analyzed again, skipping");
        return Ok(());
    }
    dao::media::update(&mut c, &media).await?;
    Ok(c.commit().await?)
}

/// The extension of the media is not loaded.
pub async fn with_media(s: &Services, book: &Book) -> Result<BookWithMedia> {
    let media = dao::media::find_by_id(&mut s.read().await?, &book.id).await?;
    Ok(BookWithMedia {
        book: book.clone(),
        media,
    })
}

/// Only fails if the thumbnail can't be saved.
pub async fn generate_thumbnail_and_persist(s: &Services, book: &Book) -> Result<()> {
    tracing::info!("Generate thumbnail and persist for book: {}", book.url);
    let book = with_media(s, book).await?;
    let size = s.settings.get().thumbnail_size;
    match blocking(move || book_analyzer::generate_thumbnail(&book, size)).await {
        Ok(thumbnail) => add_thumbnail_for_book(s, thumbnail, MarkSelectedPreference::IfNoneOrGenerated)
            .await
            .map(drop),
        Err(Error::NoThumbnailFound) => {
            tracing::warn!("No thumbnail or poster found");
            Ok(())
        }
        Err(e) => {
            tracing::error!("Error while creating thumbnail: {e}");
            Ok(())
        }
    }
}

/// Returns the thumbnail without its bytes.
pub async fn add_thumbnail_for_book(
    s: &Services,
    mut thumbnail: Thumbnail,
    mark_selected: MarkSelectedPreference,
) -> Result<Thumbnail> {
    use dao::thumbnail as dao;
    const BOOK: ThumbnailOwner = ThumbnailOwner::Book;
    let id = thumbnail.owner_id.clone();
    thumbnail.selected = false;

    let mut c = s.begin().await?;
    match thumbnail.kind {
        // only one generated thumbnail is allowed
        ThumbnailType::Generated => {
            dao::delete_by_book_id_and_type(&mut c, &id, ThumbnailType::Generated).await?;
        }
        ThumbnailType::Sidecar => {
            let existing = dao::find_all_by_owner_id_and_type(&mut c, BOOK, &id, &[ThumbnailType::Sidecar]).await?;
            for same in existing.iter().filter(|t| t.url == thumbnail.url) {
                dao::delete(&mut c, BOOK, &same.id).await?;
            }
        }
        ThumbnailType::UserUploaded => {}
    }
    dao::insert(&mut c, BOOK, &thumbnail).await?;
    // the rest only needs to know what was added
    thumbnail.thumbnail = None;

    let selected = match mark_selected {
        MarkSelectedPreference::Yes => true,
        MarkSelectedPreference::IfNoneOrGenerated => dao::find_selected_by_owner_id_or_null(&mut c, BOOK, &id)
            .await?
            .is_none_or(|t| t.kind == ThumbnailType::Generated),
        MarkSelectedPreference::No => false,
    };
    if selected {
        dao::mark_selected(&mut c, BOOK, &thumbnail).await?;
    }
    c.commit().await?;
    if !selected {
        thumbnails_house_keeping(s, BOOK, &id).await?;
    }
    thumbnail.selected = selected;
    s.events.publish(DomainEvent::ThumbnailBookAdded(thumbnail.clone()));
    Ok(thumbnail)
}

pub async fn delete_thumbnail_for_book(s: &Services, mut thumbnail: Thumbnail) -> Result<()> {
    check_uploaded(&thumbnail)?;
    let mut c = s.begin().await?;
    dao::thumbnail::delete(&mut c, ThumbnailOwner::Book, &thumbnail.id).await?;
    c.commit().await?;
    thumbnails_house_keeping(s, ThumbnailOwner::Book, &thumbnail.owner_id).await?;
    thumbnail.thumbnail = None;
    s.events.publish(DomainEvent::ThumbnailBookDeleted(thumbnail));
    Ok(())
}

pub(crate) fn check_uploaded(thumbnail: &Thumbnail) -> Result<()> {
    if thumbnail.kind == ThumbnailType::UserUploaded {
        return Ok(());
    }
    let message = "Only uploaded thumbnails can be deleted";
    Err(Error::InvalidArgument(message.to_owned()))
}

/// The selected thumbnail. Another one is selected first if its file is missing.
pub async fn get_thumbnail(s: &Services, book_id: &str) -> Result<Option<Thumbnail>> {
    use dao::thumbnail::find_selected_by_owner_id_or_null as find_selected;
    const BOOK: ThumbnailOwner = ThumbnailOwner::Book;
    let selected = find_selected(&mut s.read().await?, BOOK, book_id).await?;
    if let Some(selected) = existing(selected).await? {
        return Ok(Some(selected));
    }
    thumbnails_house_keeping(s, BOOK, book_id).await?;
    find_available(s, BOOK, book_id).await
}

/// The selected thumbnail, or another one while its file is not available.
pub(crate) async fn find_available(s: &Services, owner: ThumbnailOwner, owner_id: &str) -> Result<Option<Thumbnail>> {
    let mut all = dao::thumbnail::find_all_by_owner_id(&mut s.read().await?, owner, owner_id).await?;
    all.sort_by_key(|t| !t.selected);
    blocking(move || Ok(all.into_iter().find(Thumbnail::exists))).await
}

/// None if the file is missing.
pub(crate) async fn existing(thumbnail: Option<Thumbnail>) -> Result<Option<Thumbnail>> {
    match thumbnail {
        Some(t) if t.url.is_some() => blocking(move || Ok(Some(t).filter(Thumbnail::exists))).await,
        t => Ok(t.filter(Thumbnail::exists)),
    }
}

pub async fn get_thumbnail_bytes(s: &Services, book_id: &str, resize_to: Option<u32>) -> Result<Option<TypedBytes>> {
    let Some(thumbnail) = get_thumbnail(s, book_id).await? else {
        return Ok(None);
    };
    let book_id = book_id.to_owned();
    blocking(move || {
        let Some(original) = read_thumbnail(thumbnail)? else {
            return Ok(None);
        };
        let Some(size) = resize_to else {
            return Ok(Some(original));
        };
        match resize_image(original.bytes.clone(), RESIZE_TARGET_FORMAT, size) {
            Ok(bytes) => Ok(Some(TypedBytes {
                bytes,
                media_type: RESIZE_TARGET_FORMAT.media_type().to_owned(),
            })),
            Err(e) => {
                tracing::error!("Resize thumbnail of book {book_id} to {size}: failed: {e}");
                Ok(Some(original))
            }
        }
    })
    .await
}

/// The bytes from the database or the file. Blocks.
pub(crate) fn read_thumbnail(thumbnail: Thumbnail) -> Result<Option<TypedBytes>> {
    let bytes = match (thumbnail.thumbnail, &thumbnail.url) {
        (Some(bytes), _) => bytes,
        (None, Some(url)) => read_file(&url_to_path(url).unwrap_or_default(), MAX_PAGE_SIZE)?,
        (None, None) => return Ok(None),
    };
    Ok(Some(TypedBytes {
        bytes,
        media_type: thumbnail.media_type,
    }))
}

/// Generated thumbnails are replaced by the image they were made from.
pub async fn get_thumbnail_bytes_original(s: &Services, book_id: &str) -> Result<Option<TypedBytes>> {
    let Some(thumbnail) = get_thumbnail(s, book_id).await? else {
        return Ok(None);
    };
    if thumbnail.kind != ThumbnailType::Generated {
        return blocking(move || read_thumbnail(thumbnail)).await;
    }
    let book = dao::book::find_by_id_or_null(&mut s.read().await?, book_id).await?;
    let Some(book) = book else {
        return Ok(None);
    };
    let book = with_media(s, &book).await?;
    let cost = page_cost(&book.media, 1, 0);
    s.memory_budget
        .run(cost, move |_| book_analyzer::get_poster(&book))
        .await
}

pub async fn get_thumbnail_bytes_by_thumbnail_id(s: &Services, thumbnail_id: &str) -> Result<Option<TypedBytes>> {
    let mut c = s.read().await?;
    let thumbnail = dao::thumbnail::find_by_id_or_null(&mut c, ThumbnailOwner::Book, thumbnail_id).await?;
    drop(c);
    match thumbnail {
        Some(thumbnail) => blocking(move || read_thumbnail(thumbnail)).await,
        None => Ok(None),
    }
}

/// Whether the file was deleted. When its directory is missing or empty, a drive is probably not mounted, and the next
/// scan would not find that the image has to be imported again.
fn is_deleted(thumbnail: &Thumbnail) -> bool {
    let Some(path) = thumbnail.url.as_deref().and_then(url_to_path) else {
        return !thumbnail.exists();
    };
    let is_missing = path.metadata().is_err_and(|e| e.kind() == ErrorKind::NotFound);
    let files = || std::fs::read_dir(path.parent()?).ok();
    is_missing && files().is_some_and(|mut f| f.next().is_some_and(|f| f.is_ok()))
}

/// Removes thumbnails whose file is missing, and makes sure that exactly one is selected. For all types of owners.
pub(crate) async fn thumbnails_house_keeping(s: &Services, owner: ThumbnailOwner, owner_id: &str) -> Result<()> {
    use dao::thumbnail as dao;
    tracing::info!("House keeping thumbnails for {owner:?}: {owner_id}");
    let all = dao::find_all_by_owner_id(&mut s.read().await?, owner, owner_id).await?;
    let missing = blocking(move || {
        let missing = all.into_iter().filter(is_deleted);
        Ok(missing.map(|t| t.id).collect::<Vec<_>>())
    })
    .await?;

    let mut c = s.begin().await?;
    for id in missing {
        tracing::warn!("Thumbnail doesn't exist, removing entry");
        dao::delete(&mut c, owner, &id).await?;
    }
    let all = dao::find_all_by_owner_id(&mut c, owner, owner_id).await?;
    let selected: Vec<&Thumbnail> = all.iter().filter(|t| t.selected).collect();
    match (selected.as_slice(), all.first()) {
        ([first, _, ..], _) => {
            tracing::info!("More than one thumbnail is selected, removing extra ones");
            dao::mark_selected(&mut c, owner, first).await?;
        }
        ([], Some(first)) => {
            tracing::info!("No thumbnail is selected, choosing one automatically");
            dao::mark_selected(&mut c, owner, first).await?;
        }
        _ => {}
    }
    Ok(c.commit().await?)
}

/// Ids of books.
pub async fn find_book_thumbnails_to_regenerate(s: &Services, for_bigger_result_only: bool) -> Result<Vec<String>> {
    let mut c = s.read().await?;
    Ok(if for_bigger_result_only {
        let size = s.settings.get().thumbnail_size.max_edge() as i32;
        let kind = ThumbnailType::Generated;
        dao::thumbnail::find_all_book_ids_by_thumbnail_type_and_dimension_smaller_than(&mut c, kind, size).await?
    } else {
        dao::book::find_all_ids_not_deleted(&mut c).await?
    })
}

/// Numbers start at 1. `convert_to` is ignored when the page is resized. The work waits for its share of memory, and
/// stops when the future is dropped.
pub async fn get_book_page(
    s: &Services,
    book: BookWithMedia,
    number: i32,
    convert_to: Option<ImageType>,
    resize_to: Option<u32>,
) -> Result<TypedBytes> {
    let bytes_per_pixel = match (resize_to, convert_to) {
        (Some(_), _) => 4,
        // the decoded image and the new file, which can be as big
        (None, Some(_)) => 8,
        (None, None) => 0,
    };
    let cost = page_cost(&book.media, number, bytes_per_pixel);
    let code = move |cancelled: &Cancelled| {
        let content = book_analyzer::get_page_content(&book, number)?;
        cancelled.check()?;
        let page = usize::try_from(number - 1).ok().and_then(|i| book.media.pages.get(i));
        let media_type = match (book.media.profile(), page) {
            // the type of the images made from the pages
            (Some(MediaProfile::Pdf), _) => ImageType::Jpeg.media_type(),
            (_, Some(page)) => page.media_type.as_str(),
            (_, None) => return Err(Error::IndexOutOfBounds(format!("Page {number} does not exist"))),
        };
        let typed = |bytes, media_type: &str| TypedBytes {
            bytes,
            media_type: media_type.to_owned(),
        };
        let url = &book.book.url;
        if let Some(size) = resize_to {
            let resized = resize_image(content, RESIZE_TARGET_FORMAT, size)
                .inspect_err(|e| tracing::error!("Resize page #{number} of book {url} to {size}: failed: {e}"))?;
            return Ok(typed(resized, RESIZE_TARGET_FORMAT.media_type()));
        }
        let Some(format) = convert_to else {
            return Ok(typed(content, media_type));
        };
        let message = format!(
            "Convert page #{number} of book {url} from {media_type} to {}",
            format.media_type()
        );
        if !can_convert_media_type(media_type) {
            return Err(Error::ImageConversion {
                message: format!("{message}: unsupported read format {media_type}"),
                code: String::new(),
            });
        }
        if media_type == format.media_type() {
            tracing::warn!("{message}: same format, no need for conversion");
            return Ok(typed(content, media_type));
        }
        tracing::info!("{message}");
        let converted =
            convert_image(&content, format).inspect_err(|e| tracing::error!("{message}: conversion failed: {e}"))?;
        Ok(typed(converted, format.media_type()))
    };
    s.memory_budget.run(cost, code).await
}

/// Estimates the bytes needed to read a page, and to change it unless `bytes_per_pixel` is 0. Numbers start at 1.
fn page_cost(media: &Media, number: i32, bytes_per_pixel: u64) -> u64 {
    const UNKNOWN: u64 = 64 << 20;
    let index = number.checked_sub(1).and_then(|i| usize::try_from(i).ok());
    let page = index.and_then(|i| media.pages.get(i));
    // this fails before anything is read
    let Some(page) = page else { return 0 };
    let (dimension, bytes_per_pixel) = match media.profile() {
        // always rendered first
        Some(MediaProfile::Pdf) => (page.dimension.map(scale_dimension), bytes_per_pixel.max(4)),
        _ => (page.dimension, bytes_per_pixel),
    };
    let file_size = page.file_size.and_then(|size| u64::try_from(size).ok());
    let pixels = dimension.map(|d| u64::from(d.width.unsigned_abs()) * u64::from(d.height.unsigned_abs()));
    match bytes_per_pixel {
        0 => file_size.unwrap_or(UNKNOWN),
        n => pixels
            .map_or(UNKNOWN, |p| p.saturating_mul(n))
            .saturating_add(file_size.unwrap_or(0)),
    }
}

/// The page as a document of its own. Only for PDF.
pub async fn get_book_page_raw(s: &Services, book: BookWithMedia, number: i32) -> Result<TypedBytes> {
    // PDFium reads one document at a time, so many requests can't add up
    let code = move |_: &Cancelled| book_analyzer::get_page_content_raw(&book, number);
    s.memory_budget.run(0, code).await
}

/// A file inside of the book.
pub async fn get_book_file(s: &Services, book: BookWithMedia, file_name: String) -> Result<Vec<u8>> {
    let file = book.media.files.iter().find(|f| f.file_name == file_name);
    let size = file.and_then(|f| f.file_size).and_then(|size| u64::try_from(size).ok());
    let code = move |_: &Cancelled| book_analyzer::get_file_content(&book, &file_name, MAX_FILE_SIZE);
    s.memory_budget.run(size.unwrap_or(0), code).await
}

/// Deletes the book with everything that depends on it, but not its file.
pub async fn delete_one(s: &Services, book: Book) -> Result<()> {
    delete_many(s, vec![book]).await
}

pub async fn delete_many(s: &Services, books: Vec<Book>) -> Result<()> {
    let mut books = books.into_iter().peekable();
    while books.peek().is_some() {
        let batch: Vec<Book> = books.by_ref().take(BATCH_SIZE).collect();
        let mut c = s.begin().await?;
        delete_in(&mut c, &batch).await?;
        c.commit().await?;
        for book in batch {
            s.events.publish(DomainEvent::BookDeleted(book));
        }
    }
    Ok(())
}

/// The caller has to publish the events after the commit.
pub(crate) async fn delete_in(c: &mut Conn, books: &[Book]) -> Result<()> {
    let ids: Vec<String> = books.iter().map(|b| b.id.clone()).collect();
    tracing::info!("Delete book ids: {ids:?}");
    dao::read_progress::delete_by_book_ids(c, &ids).await?;
    dao::read_list::remove_books_from_all(c, &ids).await?;
    dao::media::delete_by_book_ids(c, &ids).await?;
    dao::thumbnail::delete_by_owner_ids(c, ThumbnailOwner::Book, &ids).await?;
    dao::book_metadata::delete_by_book_ids(c, &ids).await?;
    dao::book_projection::delete_by_book_ids(c, &ids).await?;
    Ok(dao::book::delete_by_ids(c, &ids).await?)
}

/// Marks books as deleted. They can be restored until the trash is emptied.
pub async fn soft_delete_many(s: &Services, books: Vec<Book>) -> Result<()> {
    let mut c = s.begin().await?;
    let events = soft_delete_in(&mut c, books).await?;
    c.commit().await?;
    s.soft_deletions.fetch_add(1, Ordering::SeqCst);
    for event in events {
        s.events.publish(event);
    }
    Ok(())
}

/// The caller has to publish the events and increase the count of `soft_deletions` after the commit.
pub(crate) async fn soft_delete_in(c: &mut Conn, books: Vec<Book>) -> Result<Vec<DomainEvent>> {
    let ids: Vec<String> = books.iter().map(|b| b.id.clone()).collect();
    tracing::info!("Soft delete book ids: {ids:?}");
    let deleted_date = local_now();
    dao::book::soft_delete(c, &ids, deleted_date).await?;
    let to_event = |mut book: Book| {
        book.deleted_date = Some(deleted_date);
        DomainEvent::BookUpdated(book)
    };
    Ok(books.into_iter().map(to_event).collect())
}

pub async fn mark_read_progress(s: &Services, book: &Book, user: &KomgaUser, page: i32) -> Result<()> {
    let mut c = s.read().await?;
    let media = dao::media::find_by_id(&mut c, &book.id).await?;
    if !(1..=media.page_count).contains(&page) {
        return Err(Error::InvalidArgument(format!(
            "Page argument ({page}) must be within 1 and book page count ({})",
            media.page_count
        )));
    }
    let mut locator = None;
    if media.profile() == Some(MediaProfile::Epub) {
        if !media.epub_divina_compatible {
            return Err(Error::InvalidArgument("epub book is not Divina compatible".to_owned()));
        }
        let extension = find_extension(&mut c, &book.id).await?;
        let position = extension.positions.into_iter().nth(page as usize - 1);
        locator = Some(position.ok_or_else(|| Error::IndexOutOfBounds(format!("Position {page} does not exist")))?);
    }
    drop(c);
    save_read_progress(
        s,
        ReadProgress {
            locator,
            ..ReadProgress::new(&book.id, &user.id, page, page == media.page_count)
        },
    )
    .await
}

async fn find_extension(c: &mut Conn, book_id: &str) -> Result<MediaExtensionEpub> {
    let extension = dao::media::find_extension_by_id_or_null(c, book_id).await?;
    extension.ok_or_else(|| {
        tracing::error!("Epub extension not found for book {book_id}. Book should be re-analyzed.");
        Error::InvalidArgument("Epub extension not found".to_owned())
    })
}

async fn save_read_progress(s: &Services, progress: ReadProgress) -> Result<()> {
    let mut c = s.begin().await?;
    dao::read_progress::save(&mut c, &progress).await?;
    c.commit().await?;
    s.events.publish(DomainEvent::ReadProgressChanged(progress));
    Ok(())
}

pub async fn mark_read_progress_completed(s: &Services, book_id: &str, user: &KomgaUser) -> Result<()> {
    let media = dao::media::find_by_id(&mut s.read().await?, book_id).await?;
    save_read_progress(s, ReadProgress::new(book_id, &user.id, media.page_count, true)).await
}

pub async fn delete_read_progress(s: &Services, book: &Book, user: &KomgaUser) -> Result<()> {
    let mut c = s.begin().await?;
    let progress = dao::read_progress::find_by_book_id_and_user_id_or_null(&mut c, &book.id, &user.id).await?;
    let Some(progress) = progress else { return Ok(()) };
    dao::read_progress::delete(&mut c, &book.id, &user.id).await?;
    c.commit().await?;
    s.events.publish(DomainEvent::ReadProgressDeleted(progress));
    Ok(())
}

/// Fails with [`Error::IllegalState`] if there is a more recent progression, and [`Error::InvalidArgument`] if this one
/// is not valid.
pub async fn mark_progression(
    s: &Services,
    book: &Book,
    user: &KomgaUser,
    new_progression: R2Progression,
) -> Result<()> {
    let modified = new_progression.modified.naive_utc();
    let mut c = s.read().await?;
    let saved = dao::read_progress::find_by_book_id_and_user_id_or_null(&mut c, &book.id, &user.id).await?;
    let check_date = |saved: Option<ReadProgress>| match saved.is_some_and(|p| modified <= p.read_date) {
        true => Err(Error::IllegalState("Progression is older than existing".to_owned())),
        false => Ok(()),
    };
    check_date(saved)?;
    let media = dao::media::find_by_id(&mut c, &book.id).await?;
    let extension = match media.profile() {
        None => return Err(Error::InvalidArgument("Media has no profile".to_owned())),
        Some(MediaProfile::Divina | MediaProfile::Pdf) => None,
        Some(MediaProfile::Epub) => {
            check_epub_locator(&media, &new_progression.locator)?;
            Some(find_extension(&mut c, &book.id).await?)
        }
    };
    drop(c);
    let (page, completed, locator) = match extension {
        None => match_page(&media, new_progression.locator)?,
        Some(extension) => match_epub_position(&media, &extension, new_progression.locator)?,
    };
    let progress = ReadProgress {
        read_date: modified,
        device_id: new_progression.device.id,
        device_name: new_progression.device.name,
        locator: Some(locator),
        ..ReadProgress::new(&book.id, &user.id, page, completed)
    };
    let mut c = s.begin().await?;
    // another device can have saved a more recent one meanwhile
    check_date(dao::read_progress::find_by_book_id_and_user_id_or_null(&mut c, &book.id, &user.id).await?)?;
    dao::read_progress::save(&mut c, &progress).await?;
    c.commit().await?;
    s.events.publish(DomainEvent::ReadProgressChanged(progress));
    Ok(())
}

fn match_page(media: &Media, locator: R2Locator) -> Result<(i32, bool, R2Locator)> {
    let position = locator.locations.as_ref().and_then(|l| l.position);
    let count = media.page_count;
    match position.filter(|p| (1..=count).contains(p)) {
        Some(page) => Ok((page, page == count, locator)),
        None => Err(Error::InvalidArgument(format!(
            "Page argument ({}) must be within 1 and book page count ({count})",
            position.map_or("null".to_owned(), |p| p.to_string())
        ))),
    }
}

fn resource_name(locator: &R2Locator) -> Result<String> {
    let href = locator.href.split('#').next().unwrap_or_default();
    komga_media::mediacontainer::epub::url_decode(href).map_err(|e| Error::InvalidArgument(e.to_string()))
}

fn check_epub_locator(media: &Media, locator: &R2Locator) -> Result<()> {
    let href = resource_name(locator)?;
    if !media.files.iter().any(|f| f.file_name == href) {
        let message = format!("Resource does not exist in book: {href}");
        return Err(Error::InvalidArgument(message));
    }
    if locator.locations.as_ref().is_none_or(|l| l.progression.is_none()) {
        return Err(Error::InvalidArgument("location.progression is required".to_owned()));
    }
    Ok(())
}

/// Finds the position of the book which is the closest before the one of the client.
fn match_epub_position(
    media: &Media,
    extension: &MediaExtensionEpub,
    locator: R2Locator,
) -> Result<(i32, bool, R2Locator)> {
    let href = resource_name(&locator)?;
    let locations = locator.locations.unwrap_or_default();
    let progression = locations.progression.unwrap_or_default();
    let progression_of = |p: &R2Locator| p.locations.as_ref().and_then(|l| l.progression);
    let position_of = |p: &R2Locator| p.locations.as_ref().and_then(|l| l.position);

    let matching: Vec<&R2Locator> = extension.positions.iter().filter(|p| p.href == href).collect();
    let exact = || {
        matching
            .iter()
            .find(|p| progression_of(p) == Some(progression))
            .copied()
    };
    let before = || {
        let before = matching
            .iter()
            .filter(|p| progression_of(p).is_some_and(|p| p < progression));
        let before = before.max_by_key(|p| position_of(p))?;
        let after = matching
            .iter()
            .filter(|p| progression_of(p).is_some_and(|p| p > progression));
        let after = after.min_by_key(|p| position_of(p))?;
        (position_of(before) <= position_of(after)).then_some(*before)
    };
    let matched = match matching.as_slice() {
        [single] if extension.is_fixed_layout => Some(*single),
        _ => exact().or_else(before),
    };
    let matched = matched.ok_or_else(|| Error::InvalidArgument("Invalid progression".to_owned()))?;

    let total_progression = matched.locations.as_ref().and_then(|l| l.total_progression);
    let page = total_progression.map_or(0, |t| (media.page_count as f32 * t).round() as i32);
    let locator = R2Locator {
        // the type we have, instead of the one from the client
        media_type: matched.media_type.clone(),
        kobo_span: locator.kobo_span.or_else(|| matched.kobo_span.clone()),
        locations: Some(komga_core::model::R2Location {
            // the one from Kobo can be wrong
            total_progression,
            ..locations
        }),
        ..locator
    };
    Ok((page, total_progression.is_some_and(|t| t >= 0.99), locator))
}

/// Deletes the file of a book, its images, and its directory if nothing is left in it.
pub async fn delete_book_files(s: &Services, book: &Book) -> Result<()> {
    delete_files_of(s, book, std::slice::from_ref(book)).await
}

/// `books` are all those which are being deleted. Images which also belong to another book are kept.
pub(crate) async fn delete_files_of(s: &Services, book: &Book, books: &[Book]) -> Result<()> {
    if book.deleted_date.is_some() {
        // the file at its address belongs to another book, if there is one
        tracing::info!("Cannot delete book file, book is in the trash: {}", book.url);
        return Ok(());
    }
    let mut sidecars = sidecar_paths(s, ThumbnailOwner::Book, &book.id).await?;
    let deleted = book.clone();
    let paths: Vec<PathBuf> = books.iter().map(Book::path).collect();
    let events = blocking(move || {
        sidecars.retain(|s| !belongs_to_another_book(s, &paths));
        delete_files(&deleted, sidecars)
    })
    .await?;
    let Some(events) = events else { return Ok(()) };
    let mut c = s.begin().await?;
    for event in events {
        dao::historical_event::insert(&mut c, &event).await?;
    }
    c.commit().await?;
    soft_delete_many(s, vec![book.clone()]).await
}

pub(crate) async fn sidecar_paths(s: &Services, owner: ThumbnailOwner, owner_id: &str) -> Result<Vec<PathBuf>> {
    let mut c = s.read().await?;
    let types = [ThumbnailType::Sidecar];
    let sidecars = dao::thumbnail::find_all_by_owner_id_and_type(&mut c, owner, owner_id, &types).await?;
    Ok(sidecars.iter().filter_map(|t| url_to_path(t.url.as_deref()?)).collect())
}

/// None if there is nothing to do.
fn delete_files(book: &Book, sidecars: Vec<PathBuf>) -> Result<Option<Vec<HistoricalEvent>>> {
    let path = book.path();
    if !path.exists() {
        tracing::info!("Cannot delete book file, path does not exist: {}", path.display());
        return Ok(None);
    }
    if !is_writable(&path) {
        tracing::info!("Cannot delete book file, path is not writable: {}", path.display());
        return Ok(None);
    }
    let mut events = vec![];
    if delete_if_exists(&path)? {
        let reason = "File was deleted by user request";
        events.push(HistoricalEvent::book_file_deleted(book, reason));
    }
    // the book is gone, so a failure here must not prevent marking it as deleted
    if let Err(e) = delete_sidecars(sidecars) {
        tracing::error!("Could not delete the images of {}: {e}", path.display());
    }
    if let Some(parent) = path.parent() {
        match delete_if_empty(parent) {
            Ok(true) => events.push(HistoricalEvent::series_folder_deleted(
                &book.series_id,
                parent,
                EMPTY_FOLDER,
            )),
            Ok(false) => {}
            Err(e) => tracing::error!("Could not delete the directory {}: {e}", parent.display()),
        }
    }
    Ok(Some(events))
}

pub(crate) const EMPTY_FOLDER: &str = "Folder was deleted because it was empty";

pub(crate) fn is_writable(path: &Path) -> bool {
    rustix::fs::access(path, Access::WRITE_OK).is_ok()
}

pub(crate) fn delete_sidecars(paths: Vec<PathBuf>) -> Result<()> {
    for path in paths {
        if path.exists() && is_writable(&path) {
            delete_if_exists(&path)?;
        }
    }
    Ok(())
}

fn delete_if_exists(path: &Path) -> Result<bool> {
    match std::fs::remove_file(path) {
        Ok(()) => {
            tracing::info!("Deleted file: {}", path.display());
            Ok(true)
        }
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

pub(crate) fn delete_if_empty(directory: &Path) -> Result<bool> {
    if std::fs::read_dir(directory)?.next().is_some() {
        return Ok(false);
    }
    std::fs::remove_dir(directory)?;
    tracing::info!("Deleted directory: {}", directory.display());
    Ok(true)
}

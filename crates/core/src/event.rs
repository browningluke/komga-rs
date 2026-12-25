//! Ports `DomainEvent.kt`.
use crate::model::*;

#[derive(Clone, Debug)]
pub enum DomainEvent {
    LibraryAdded(Library),
    LibraryUpdated(Library),
    LibraryDeleted(Library),
    LibraryScanned(Library),
    SeriesAdded(Series),
    SeriesUpdated(Series),
    SeriesDeleted(Series),
    BookAdded(Book),
    BookUpdated(Book),
    BookDeleted(Book),
    BookImported {
        book: Option<Book>,
        source_file: String,
        success: bool,
        message: Option<String>,
    },
    CollectionAdded(SeriesCollection),
    CollectionUpdated(SeriesCollection),
    CollectionDeleted(SeriesCollection),
    ReadListAdded(ReadList),
    ReadListUpdated(ReadList),
    ReadListDeleted(ReadList),
    ReadProgressChanged(ReadProgress),
    ReadProgressDeleted(ReadProgress),
    ReadProgressSeriesChanged {
        series_id: String,
        user_id: String,
    },
    ReadProgressSeriesDeleted {
        series_id: String,
        user_id: String,
    },
    /// Thumbnails must not carry their bytes.
    ThumbnailBookAdded(Thumbnail),
    ThumbnailBookDeleted(Thumbnail),
    ThumbnailSeriesAdded(Thumbnail),
    ThumbnailSeriesDeleted(Thumbnail),
    ThumbnailCollectionAdded(Thumbnail),
    ThumbnailCollectionDeleted(Thumbnail),
    ThumbnailReadListAdded(Thumbnail),
    ThumbnailReadListDeleted(Thumbnail),
    UserUpdated {
        user: KomgaUser,
        expire_session: bool,
    },
    UserDeleted(KomgaUser),
}

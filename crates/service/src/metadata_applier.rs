//! Ports `MetadataApplier.kt`.
use komga_core::model::{BookMetadata, BookMetadataPatch, SeriesMetadata, SeriesMetadataPatch};

/// Takes the new value, unless there is none or the field is locked.
fn set<T>(value: &mut T, patched: Option<T>, lock: bool) {
    if let Some(patched) = patched.filter(|_| !lock) {
        *value = patched;
    }
}

pub fn apply_to_book(patch: BookMetadataPatch, mut metadata: BookMetadata) -> BookMetadata {
    let m = &mut metadata;
    set(&mut m.title, patch.title, m.title_lock);
    set(&mut m.summary, patch.summary, m.summary_lock);
    set(&mut m.number, patch.number, m.number_lock);
    set(&mut m.number_sort, patch.number_sort, m.number_sort_lock);
    set(&mut m.release_date, patch.release_date.map(Some), m.release_date_lock);
    set(&mut m.authors, patch.authors, m.authors_lock);
    set(&mut m.notable_entities, patch.notable_entities, m.notable_entities_lock);
    set(&mut m.isbn, patch.isbn, m.isbn_lock);
    set(&mut m.links, patch.links, m.links_lock);
    set(&mut m.tags, patch.tags, m.tags_lock);
    metadata.normalize()
}

pub fn apply_to_series(patch: SeriesMetadataPatch, mut metadata: SeriesMetadata) -> SeriesMetadata {
    let m = &mut metadata;
    set(&mut m.status, patch.status, m.status_lock);
    set(&mut m.title, patch.title, m.title_lock);
    set(&mut m.title_sort, patch.title_sort, m.title_sort_lock);
    set(&mut m.summary, patch.summary, m.summary_lock);
    set(
        &mut m.reading_direction,
        patch.reading_direction.map(Some),
        m.reading_direction_lock,
    );
    set(&mut m.age_rating, patch.age_rating.map(Some), m.age_rating_lock);
    set(&mut m.publisher, patch.publisher, m.publisher_lock);
    set(&mut m.language, patch.language, m.language_lock);
    set(&mut m.genres, patch.genres, m.genres_lock);
    set(
        &mut m.total_book_count,
        patch.total_book_count.map(Some),
        m.total_book_count_lock,
    );
    metadata.normalize()
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;
    use komga_core::model::{Author, NotableEntity, ReadingDirection, SeriesStatus, WebLink};

    fn book_patch() -> BookMetadataPatch {
        BookMetadataPatch {
            title: Some(" new title ".to_owned()),
            summary: Some("new summary".to_owned()),
            number: Some("2".to_owned()),
            number_sort: Some(2.0),
            release_date: NaiveDate::from_ymd_opt(2020, 12, 2),
            authors: Some(vec![Author::new("Marcel", "writer")]),
            notable_entities: Some(vec![NotableEntity::new("location", "Tokyo")]),
            isbn: Some("9782811632397".to_owned()),
            links: Some(vec![WebLink {
                label: "Example".to_owned(),
                url: "https://example.org/1".to_owned(),
            }]),
            tags: Some(["tag1".to_owned(), "Tag2".to_owned()].into()),
            read_lists: vec![],
        }
    }

    fn series_patch() -> SeriesMetadataPatch {
        SeriesMetadataPatch {
            title: Some("new title".to_owned()),
            title_sort: Some("new title sort".to_owned()),
            status: Some(SeriesStatus::Ended),
            summary: Some("new summary".to_owned()),
            reading_direction: Some(ReadingDirection::Vertical),
            publisher: Some("new publisher".to_owned()),
            age_rating: Some(12),
            language: Some("en".to_owned()),
            genres: Some(["Shonen".to_owned()].into()),
            total_book_count: Some(12),
            collections: Default::default(),
        }
    }

    #[test]
    fn given_locked_book_metadata_when_applying_patch_then_metadata_is_not_changed() {
        let mut metadata = BookMetadata::new("title", "1", 1.0);
        for lock in [
            &mut metadata.title_lock,
            &mut metadata.summary_lock,
            &mut metadata.number_lock,
            &mut metadata.number_sort_lock,
            &mut metadata.release_date_lock,
            &mut metadata.authors_lock,
            &mut metadata.notable_entities_lock,
            &mut metadata.tags_lock,
            &mut metadata.isbn_lock,
            &mut metadata.links_lock,
        ] {
            *lock = true;
        }
        assert_eq!(apply_to_book(book_patch(), metadata.clone()), metadata);
    }

    #[test]
    fn given_unlocked_book_metadata_when_applying_patch_then_metadata_is_changed() {
        let metadata = BookMetadata::new("title", "1", 1.0);
        let patched = apply_to_book(book_patch(), metadata.clone());
        let patch = book_patch();
        assert_eq!(patched.title, "new title");
        assert_eq!(patched.summary, "new summary");
        assert_eq!((patched.number.as_str(), patched.number_sort), ("2", 2.0));
        assert_eq!(patched.release_date, patch.release_date);
        assert_eq!(Some(patched.authors), patch.authors);
        assert_eq!(Some(patched.notable_entities), patch.notable_entities);
        assert_eq!(Some(patched.isbn), patch.isbn);
        assert_eq!(Some(patched.links), patch.links);
        assert_eq!(patched.tags, ["tag1".to_owned(), "tag2".to_owned()].into());

        let unchanged = apply_to_book(BookMetadataPatch::default(), metadata.clone());
        assert_eq!(unchanged, metadata);
    }

    #[test]
    fn given_locked_series_metadata_when_applying_patch_then_metadata_is_not_changed() {
        let mut metadata = SeriesMetadata::new("title");
        for lock in [
            &mut metadata.status_lock,
            &mut metadata.title_lock,
            &mut metadata.title_sort_lock,
            &mut metadata.summary_lock,
            &mut metadata.reading_direction_lock,
            &mut metadata.publisher_lock,
            &mut metadata.age_rating_lock,
            &mut metadata.language_lock,
            &mut metadata.genres_lock,
            &mut metadata.total_book_count_lock,
        ] {
            *lock = true;
        }
        assert_eq!(apply_to_series(series_patch(), metadata.clone()), metadata);
    }

    #[test]
    fn given_unlocked_series_metadata_when_applying_patch_then_metadata_is_changed() {
        let patched = apply_to_series(series_patch(), SeriesMetadata::new("title"));
        assert_eq!(patched.title, "new title");
        assert_eq!(patched.title_sort, "new title sort");
        assert_eq!(patched.status, SeriesStatus::Ended);
        assert_eq!(patched.summary, "new summary");
        assert_eq!(patched.reading_direction, Some(ReadingDirection::Vertical));
        assert_eq!(patched.publisher, "new publisher");
        assert_eq!(patched.age_rating, Some(12));
        assert_eq!(patched.language, "en");
        assert_eq!(patched.total_book_count, Some(12));
        assert_eq!(patched.genres, ["shonen".to_owned()].into());
        assert!(patched.tags.is_empty());
    }
}

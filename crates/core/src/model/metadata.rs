use super::now;
use crate::language::lower_not_blank;
use crate::named_enum;
use chrono::{NaiveDate, NaiveDateTime};
use indexmap::IndexSet;
use serde::{Deserialize, Serialize};

/// Built with [`Author::new`], which normalizes values.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize)]
pub struct Author {
    pub name: String,
    pub role: String,
}

impl Author {
    pub fn new(name: &str, role: &str) -> Self {
        Author {
            name: name.trim().to_string(),
            role: role.trim().to_lowercase(),
        }
    }
}

/// Built with [`NotableEntity::new`], which normalizes values.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize)]
pub struct NotableEntity {
    pub kind: String,
    pub name: String,
}

impl NotableEntity {
    pub fn new(kind: &str, name: &str) -> Self {
        NotableEntity {
            kind: kind.trim().to_lowercase(),
            name: name.trim().to_string(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct WebLink {
    pub label: String,
    pub url: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct AlternateTitle {
    pub label: String,
    pub title: String,
}

/// Call [`BookMetadata::normalize`] after changing text values.
#[derive(Clone, Debug, PartialEq)]
pub struct BookMetadata {
    pub book_id: String,
    pub title: String,
    pub summary: String,
    pub number: String,
    pub number_sort: f32,
    pub release_date: Option<NaiveDate>,
    pub authors: Vec<Author>,
    pub notable_entities: Vec<NotableEntity>,
    pub tags: IndexSet<String>,
    pub isbn: String,
    pub links: Vec<WebLink>,
    pub title_lock: bool,
    pub summary_lock: bool,
    pub number_lock: bool,
    pub number_sort_lock: bool,
    pub release_date_lock: bool,
    pub authors_lock: bool,
    pub notable_entities_lock: bool,
    pub tags_lock: bool,
    pub isbn_lock: bool,
    pub links_lock: bool,
    pub created_date: NaiveDateTime,
    pub last_modified_date: NaiveDateTime,
}

impl BookMetadata {
    pub fn new(title: &str, number: &str, number_sort: f32) -> Self {
        let now = now();
        BookMetadata {
            book_id: String::new(),
            title: title.trim().to_string(),
            summary: String::new(),
            number: number.trim().to_string(),
            number_sort,
            release_date: None,
            authors: vec![],
            notable_entities: vec![],
            tags: IndexSet::new(),
            isbn: String::new(),
            links: vec![],
            title_lock: false,
            summary_lock: false,
            number_lock: false,
            number_sort_lock: false,
            release_date_lock: false,
            authors_lock: false,
            notable_entities_lock: false,
            tags_lock: false,
            isbn_lock: false,
            links_lock: false,
            created_date: now,
            last_modified_date: now,
        }
    }

    pub fn normalize(mut self) -> Self {
        trim(&mut self.title);
        trim(&mut self.summary);
        trim(&mut self.number);
        self.tags = lower_not_blank(&self.tags).collect();
        self
    }
}

named_enum!(SeriesStatus { Ended = "ENDED", Ongoing = "ONGOING", Abandoned = "ABANDONED", Hiatus = "HIATUS" });

named_enum!(ReadingDirection {
    LeftToRight = "LEFT_TO_RIGHT",
    RightToLeft = "RIGHT_TO_LEFT",
    Vertical = "VERTICAL",
    Webtoon = "WEBTOON",
});

/// Call [`SeriesMetadata::normalize`] after changing text values.
#[derive(Clone, Debug, PartialEq)]
pub struct SeriesMetadata {
    pub series_id: String,
    pub status: SeriesStatus,
    pub title: String,
    pub title_sort: String,
    pub summary: String,
    pub reading_direction: Option<ReadingDirection>,
    pub publisher: String,
    pub age_rating: Option<i32>,
    pub language: String,
    pub genres: IndexSet<String>,
    pub tags: IndexSet<String>,
    pub total_book_count: Option<i32>,
    pub sharing_labels: IndexSet<String>,
    pub links: Vec<WebLink>,
    pub alternate_titles: Vec<AlternateTitle>,
    pub status_lock: bool,
    pub title_lock: bool,
    pub title_sort_lock: bool,
    pub summary_lock: bool,
    pub reading_direction_lock: bool,
    pub publisher_lock: bool,
    pub age_rating_lock: bool,
    pub language_lock: bool,
    pub genres_lock: bool,
    pub tags_lock: bool,
    pub total_book_count_lock: bool,
    pub sharing_labels_lock: bool,
    pub links_lock: bool,
    pub alternate_titles_lock: bool,
    pub created_date: NaiveDateTime,
    pub last_modified_date: NaiveDateTime,
}

impl SeriesMetadata {
    pub fn new(title: &str) -> Self {
        let now = now();
        SeriesMetadata {
            series_id: String::new(),
            status: SeriesStatus::Ongoing,
            title: title.trim().to_string(),
            title_sort: title.trim().to_string(),
            summary: String::new(),
            reading_direction: None,
            publisher: String::new(),
            age_rating: None,
            language: String::new(),
            genres: IndexSet::new(),
            tags: IndexSet::new(),
            total_book_count: None,
            sharing_labels: IndexSet::new(),
            links: vec![],
            alternate_titles: vec![],
            status_lock: false,
            title_lock: false,
            title_sort_lock: false,
            summary_lock: false,
            reading_direction_lock: false,
            publisher_lock: false,
            age_rating_lock: false,
            language_lock: false,
            genres_lock: false,
            tags_lock: false,
            total_book_count_lock: false,
            sharing_labels_lock: false,
            links_lock: false,
            alternate_titles_lock: false,
            created_date: now,
            last_modified_date: now,
        }
    }

    pub fn normalize(mut self) -> Self {
        for s in [
            &mut self.title,
            &mut self.title_sort,
            &mut self.summary,
            &mut self.publisher,
        ] {
            trim(s);
        }
        self.language = normalize_language(&self.language);
        for set in [&mut self.genres, &mut self.tags, &mut self.sharing_labels] {
            *set = lower_not_blank(&*set).collect();
        }
        self
    }
}

fn trim(s: &mut String) {
    let trimmed = s.trim();
    if trimmed.len() != s.len() {
        *s = trimmed.to_string();
    }
}

/// Canonical form of a BCP 47 tag, or an empty string if it's not valid.
pub fn normalize_language(tag: &str) -> String {
    icu_locale::Locale::try_from_str(tag.trim())
        .map(|l| l.to_string())
        .unwrap_or_default()
}

#[derive(Clone, Debug, PartialEq)]
pub struct BookMetadataAggregation {
    pub series_id: String,
    pub authors: Vec<Author>,
    pub notable_entities: Vec<NotableEntity>,
    pub tags: IndexSet<String>,
    pub release_date: Option<NaiveDate>,
    pub summary: String,
    pub summary_number: String,
    pub created_date: NaiveDateTime,
    pub last_modified_date: NaiveDateTime,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct BookMetadataPatch {
    pub title: Option<String>,
    pub summary: Option<String>,
    pub number: Option<String>,
    pub number_sort: Option<f32>,
    pub release_date: Option<NaiveDate>,
    pub authors: Option<Vec<Author>>,
    pub notable_entities: Option<Vec<NotableEntity>>,
    pub isbn: Option<String>,
    pub links: Option<Vec<WebLink>>,
    pub tags: Option<IndexSet<String>>,
    pub read_lists: Vec<ReadListEntry>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ReadListEntry {
    pub name: String,
    pub number: Option<i32>,
}

named_enum!(BookMetadataPatchCapability {
    Title = "TITLE",
    Summary = "SUMMARY",
    Number = "NUMBER",
    NumberSort = "NUMBER_SORT",
    ReleaseDate = "RELEASE_DATE",
    Authors = "AUTHORS",
    NotableEntities = "NOTABLE_ENTITIES",
    Tags = "TAGS",
    Isbn = "ISBN",
    ReadLists = "READ_LISTS",
    Thumbnails = "THUMBNAILS",
    Links = "LINKS",
});

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SeriesMetadataPatch {
    pub title: Option<String>,
    pub title_sort: Option<String>,
    pub status: Option<SeriesStatus>,
    pub summary: Option<String>,
    pub reading_direction: Option<ReadingDirection>,
    pub publisher: Option<String>,
    pub age_rating: Option<i32>,
    pub language: Option<String>,
    pub genres: Option<IndexSet<String>>,
    pub total_book_count: Option<i32>,
    pub collections: IndexSet<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MetadataPatchTarget {
    Book,
    Series,
    ReadList,
    Collection,
}

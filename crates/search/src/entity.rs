//! What is indexed for each entity. Ports `LuceneEntity.kt`.
use chrono::{Datelike, NaiveDate};
use komga_core::dto::{AuthorDto, BookDto, SeriesDto};
use komga_core::model::{ReadList, SeriesCollection};

pub use komga_core::task::LuceneEntity;

pub(crate) fn type_name(entity: LuceneEntity) -> &'static str {
    match entity {
        LuceneEntity::Book => "book",
        LuceneEntity::Series => "series",
        LuceneEntity::Collection => "collection",
        LuceneEntity::ReadList => "readlist",
    }
}

pub(crate) fn id_field(entity: LuceneEntity) -> &'static str {
    match entity {
        LuceneEntity::Book => "book_id",
        LuceneEntity::Series => "series_id",
        LuceneEntity::Collection => "collection_id",
        LuceneEntity::ReadList => "readlist_id",
    }
}

pub(crate) fn default_fields(entity: LuceneEntity) -> &'static [&'static str] {
    match entity {
        LuceneEntity::Book => &["title", "isbn"],
        LuceneEntity::Series => &["title"],
        LuceneEntity::Collection | LuceneEntity::ReadList => &["name"],
    }
}

/// An entity converted for the index.
#[derive(Clone, Debug)]
pub struct Document {
    pub(crate) entity: LuceneEntity,
    pub(crate) id: String,
    /// Names and values. Names can be repeated.
    pub(crate) fields: Vec<(String, String)>,
}

impl Document {
    fn new(entity: LuceneEntity, id: &str) -> Self {
        Document {
            entity,
            id: id.to_string(),
            fields: vec![],
        }
    }

    /// `oneshot_series` is the series of the book, and is required when the book is a oneshot.
    pub fn from_book(book: &BookDto, oneshot_series: Option<&SeriesDto>) -> Self {
        let mut doc = Document::new(LuceneEntity::Book, &book.id);
        doc.add("title", &book.metadata.title);
        doc.add("isbn", &book.metadata.isbn);
        doc.add_all("tag", &book.metadata.tags);
        doc.add_authors(&book.metadata.authors);
        doc.add_release_year(book.metadata.release_date);
        doc.add("status", &book.media.status);
        doc.add("deleted", book.deleted);
        doc.add("oneshot", book.oneshot);
        if let (true, Some(series)) = (book.oneshot, oneshot_series) {
            doc.add_shared_fields(series);
            doc.add("complete", true);
        }
        doc
    }

    pub fn from_series(series: &SeriesDto) -> Self {
        let (metadata, books_metadata) = (&series.metadata, &series.books_metadata);
        let mut doc = Document::new(LuceneEntity::Series, &series.id);
        doc.add("title", &metadata.title);
        if metadata.title_sort != metadata.title {
            doc.add("title", &metadata.title_sort);
        }
        doc.add_all("title", metadata.alternate_titles.iter().map(|t| &t.title));
        doc.add_shared_fields(series);
        doc.add_all("series_tag", &metadata.tags);
        doc.add_all("tag", &metadata.tags);
        doc.add_all("book_tag", &books_metadata.tags);
        doc.add_all("tag", &books_metadata.tags);
        if let Some(count) = metadata.total_book_count {
            doc.add("total_book_count", count);
            doc.add("complete", count == series.books_count);
        }
        doc.add("book_count", series.books_count);
        doc.add_authors(&books_metadata.authors);
        doc.add_release_year(books_metadata.release_date);
        doc.add("deleted", series.deleted);
        doc.add("oneshot", series.oneshot);
        doc
    }

    pub fn from_collection(collection: &SeriesCollection) -> Self {
        let mut doc = Document::new(LuceneEntity::Collection, &collection.id);
        doc.add("name", &collection.name);
        doc
    }

    pub fn from_read_list(read_list: &ReadList) -> Self {
        let mut doc = Document::new(LuceneEntity::ReadList, &read_list.id);
        doc.add("name", &read_list.name);
        doc
    }

    fn add(&mut self, field: &str, value: impl ToString) {
        self.fields.push((field.to_string(), value.to_string()));
    }

    fn add_all<'a>(&mut self, field: &str, values: impl IntoIterator<Item = &'a String>) {
        for value in values {
            self.add(field, value);
        }
    }

    fn add_authors(&mut self, authors: &[AuthorDto]) {
        for author in authors {
            self.add("author", &author.name);
            // the role is the name of the field
            self.add(&author.role, &author.name);
        }
    }

    fn add_release_year(&mut self, date: Option<NaiveDate>) {
        if let Some(date) = date {
            self.add("release_date", format!("{:04}", date.year()));
        }
    }

    /// Fields of a series which are also in the documents of oneshot books. Ports `oneshotDocument`.
    fn add_shared_fields(&mut self, series: &SeriesDto) {
        let metadata = &series.metadata;
        self.add("publisher", &metadata.publisher);
        self.add("status", &metadata.status);
        self.add("reading_direction", &metadata.reading_direction);
        if let Some(age_rating) = metadata.age_rating {
            self.add("age_rating", age_rating);
        }
        if !metadata.language.trim().is_empty() {
            self.add("language", &metadata.language);
        }
        self.add_all("genre", &metadata.genres);
        self.add_all("sharing_label", &metadata.sharing_labels);
    }
}

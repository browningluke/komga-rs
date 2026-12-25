//! What is indexed for each entity. Ports `LuceneEntity.kt`.

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LuceneEntity {
    Book,
    Series,
    Collection,
    ReadList,
}

impl LuceneEntity {
    pub const ALL: [LuceneEntity; 4] = [Self::Book, Self::Series, Self::Collection, Self::ReadList];

    pub fn type_name(self) -> &'static str {
        match self {
            Self::Book => "book",
            Self::Series => "series",
            Self::Collection => "collection",
            Self::ReadList => "readlist",
        }
    }

    pub(crate) fn id_field(self) -> &'static str {
        match self {
            Self::Book => "book_id",
            Self::Series => "series_id",
            Self::Collection => "collection_id",
            Self::ReadList => "readlist_id",
        }
    }

    pub(crate) fn default_fields(self) -> &'static [&'static str] {
        match self {
            Self::Book => &["title", "isbn"],
            Self::Series => &["title"],
            Self::Collection | Self::ReadList => &["name"],
        }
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

    fn add(&mut self, field: &str, value: impl ToString) {
        self.fields.push((field.to_string(), value.to_string()));
    }

    fn add_all(&mut self, field: &str, values: &[String]) {
        for value in values {
            self.add(field, value);
        }
    }

    fn add_authors(&mut self, authors: &[Author]) {
        for author in authors {
            self.add("author", &author.name);
            // the role is the name of the field
            self.add(&author.role, &author.name);
        }
    }

    fn add_release_year(&mut self, year: Option<i32>) {
        if let Some(year) = year {
            self.add("release_date", format!("{year:04}"));
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Author {
    pub name: String,
    pub role: String,
}

/// The parts of `BookDto` which are indexed.
#[derive(Clone, Debug, Default)]
pub struct BookDocument {
    pub id: String,
    pub title: String,
    pub isbn: String,
    pub tags: Vec<String>,
    pub authors: Vec<Author>,
    pub release_year: Option<i32>,
    /// `READY`, `ERROR`, etc.
    pub media_status: String,
    pub deleted: bool,
    pub oneshot: bool,
}

impl BookDocument {
    /// `oneshot_series` is the series of the book, and is required when the book is a oneshot.
    pub fn into_document(self, oneshot_series: Option<&SeriesDocument>) -> Document {
        let mut doc = Document::new(LuceneEntity::Book, &self.id);
        doc.add("title", &self.title);
        doc.add("isbn", &self.isbn);
        doc.add_all("tag", &self.tags);
        doc.add_authors(&self.authors);
        doc.add_release_year(self.release_year);
        doc.add("status", &self.media_status);
        doc.add("deleted", self.deleted);
        doc.add("oneshot", self.oneshot);
        if let (true, Some(series)) = (self.oneshot, oneshot_series) {
            series.add_shared_fields(&mut doc);
            doc.add("complete", true);
        }
        doc
    }
}

/// The parts of `SeriesDto` which are indexed.
#[derive(Clone, Debug, Default)]
pub struct SeriesDocument {
    pub id: String,
    pub title: String,
    pub title_sort: String,
    pub alternate_titles: Vec<String>,
    pub publisher: String,
    /// `ONGOING`, `ENDED`, etc.
    pub status: String,
    /// Empty when there is none.
    pub reading_direction: String,
    pub age_rating: Option<i32>,
    pub language: String,
    /// Tags of the series.
    pub tags: Vec<String>,
    /// Tags of its books.
    pub books_tags: Vec<String>,
    pub genres: Vec<String>,
    pub sharing_labels: Vec<String>,
    pub total_book_count: Option<i32>,
    pub books_count: i32,
    /// Authors of its books.
    pub authors: Vec<Author>,
    /// From the metadata of its books.
    pub release_year: Option<i32>,
    pub deleted: bool,
    pub oneshot: bool,
}

impl SeriesDocument {
    pub fn into_document(self) -> Document {
        let mut doc = Document::new(LuceneEntity::Series, &self.id);
        doc.add("title", &self.title);
        if self.title_sort != self.title {
            doc.add("title", &self.title_sort);
        }
        doc.add_all("title", &self.alternate_titles);
        self.add_shared_fields(&mut doc);
        doc.add_all("series_tag", &self.tags);
        doc.add_all("tag", &self.tags);
        doc.add_all("book_tag", &self.books_tags);
        doc.add_all("tag", &self.books_tags);
        if let Some(count) = self.total_book_count {
            doc.add("total_book_count", count);
            doc.add("complete", count == self.books_count);
        }
        doc.add("book_count", self.books_count);
        doc.add_authors(&self.authors);
        doc.add_release_year(self.release_year);
        doc.add("deleted", self.deleted);
        doc.add("oneshot", self.oneshot);
        doc
    }

    /// Fields which are also in the documents of oneshot books. Ports `oneshotDocument`.
    fn add_shared_fields(&self, doc: &mut Document) {
        doc.add("publisher", &self.publisher);
        doc.add("status", &self.status);
        doc.add("reading_direction", &self.reading_direction);
        if let Some(age_rating) = self.age_rating {
            doc.add("age_rating", age_rating);
        }
        if !self.language.trim().is_empty() {
            doc.add("language", &self.language);
        }
        doc.add_all("genre", &self.genres);
        doc.add_all("sharing_label", &self.sharing_labels);
    }
}

/// A collection or a read list.
#[derive(Clone, Debug, Default)]
pub struct NamedDocument {
    pub id: String,
    pub name: String,
}

impl NamedDocument {
    pub fn into_collection(self) -> Document {
        self.into_document(LuceneEntity::Collection)
    }

    pub fn into_read_list(self) -> Document {
        self.into_document(LuceneEntity::ReadList)
    }

    fn into_document(self, entity: LuceneEntity) -> Document {
        let mut doc = Document::new(entity, &self.id);
        doc.add("name", &self.name);
        doc
    }
}

//! The index on disk. Ports `LuceneHelper`, `LuceneConfiguration`, `LuceneAsyncCommitter`, and the parts of
//! `SearchIndexLifecycle` which don't need the database.
use crate::analysis::{Analyzer, NGram};
use crate::entity::{Document, LuceneEntity, default_fields, id_field, type_name};
use crate::query_parser::{MAX_CLAUSES, Query, parse};
use crate::scorer::{FieldLength, Scorer};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use tantivy::directory::MmapDirectory;
use tantivy::indexer::UserOperation;
use tantivy::schema::{
    Field, IndexRecordOption, JsonObjectOptions, OwnedValue, Schema, TextFieldIndexing, TextOptions,
};
use tantivy::tokenizer::PreTokenizedString;
use tantivy::{Index, IndexReader, IndexWriter, ReloadPolicy, TantivyDocument, Term};

/// The version of the content of the index, same as upstream.
pub const INDEX_VERSION: u32 = 8;

const MAX_RESULTS: usize = 1000;
/// The minimum allowed by Tantivy.
const WRITER_MEMORY: usize = 15_000_000;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("search index: {0}")]
    Tantivy(#[from] tantivy::TantivyError),
    #[error("search index: {0}")]
    Io(#[from] std::io::Error),
}

type Result<T, E = Error> = std::result::Result<T, E>;

/// Same names as in `komga.lucene`.
#[derive(Clone, Debug)]
pub struct Options {
    /// See [`index_directory`].
    pub directory: PathBuf,
    /// Changes can be searched after this time.
    pub commit_delay: Duration,
    pub min_gram: usize,
    pub max_gram: usize,
    pub preserve_original: bool,
}

/// The directory to use for a `komga.lucene.data-directory`. The one of Lucene is never changed.
pub fn index_directory(lucene_data_directory: &str) -> PathBuf {
    let path = lucene_data_directory.trim_end_matches('/');
    PathBuf::from(format!("{path}-rs"))
}

#[derive(Clone, Copy)]
pub struct Fields {
    /// All terms of all fields, see [`field_key`].
    pub terms: Field,
    /// The [`FieldLength`] of each field.
    lengths: Field,
    id: Field,
}

/// Fields are not known in advance, because the roles of authors are fields. So there is a single Tantivy field,
/// and its terms start with the name of the field.
pub fn field_key(field: &str, term: &str) -> String {
    format!("{field}\0{term}")
}

/// Dots are separators in paths.
fn lengths_key(field: &str) -> String {
    field.replace(['.', '\\'], "\u{2}")
}

pub fn lengths_path(field: &str) -> String {
    format!("lengths.{}", lengths_key(field))
}

fn schema() -> (Schema, Fields) {
    let mut builder = Schema::builder();
    let indexing = TextFieldIndexing::default()
        .set_tokenizer("raw")
        .set_index_option(IndexRecordOption::WithFreqsAndPositions)
        .set_fieldnorms(false);
    let fields = Fields {
        terms: builder.add_text_field("terms", TextOptions::default().set_indexing_options(indexing)),
        lengths: builder.add_json_field("lengths", JsonObjectOptions::default().set_fast("raw")),
        id: builder.add_text_field("id", TextOptions::default().set_fast("raw")),
    };
    (builder.build(), fields)
}

/// All methods block, and should be called with `spawn_blocking`.
///
/// Changes are written after a delay. Call [`SearchIndex::close`] before stopping.
#[derive(Clone)]
pub struct SearchIndex(Arc<Inner>);

struct Inner {
    index: Index,
    reader: IndexReader,
    fields: Fields,
    ngram: NGram,
    commit_delay: Duration,
    state: Mutex<State>,
}

struct State {
    /// Only exists while there are changes, because it uses memory and threads.
    writer: Option<IndexWriter>,
    /// There are changes which are not committed.
    dirty: bool,
    /// A thread is going to commit.
    scheduled: bool,
    version: Option<u32>,
}

impl SearchIndex {
    /// Opens the index, or creates it if it doesn't exist or can't be used.
    pub fn open(options: Options) -> Result<SearchIndex> {
        match Self::try_open(&options) {
            Ok(index) => Ok(index),
            Err(e) => {
                tracing::warn!("Search index can't be opened, it will be created again: {e}");
                std::fs::remove_dir_all(&options.directory)?;
                Self::try_open(&options)
            }
        }
    }

    fn try_open(options: &Options) -> Result<SearchIndex> {
        std::fs::create_dir_all(&options.directory)?;
        let (schema, fields) = schema();
        // fails if the schema is different
        let index = Index::open_or_create(open_directory(&options.directory)?, schema)?;
        let version = index.load_metas()?.payload.and_then(|p| p.parse().ok());
        let reader = index
            .reader_builder()
            .reload_policy(ReloadPolicy::Manual)
            .doc_store_cache_num_blocks(0)
            .try_into()?;
        Ok(SearchIndex(Arc::new(Inner {
            index,
            reader,
            fields,
            ngram: NGram {
                min: options.min_gram,
                max: options.max_gram,
                preserve_original: options.preserve_original,
            },
            commit_delay: options.commit_delay,
            state: Mutex::new(State {
                writer: None,
                dirty: false,
                scheduled: false,
                version,
            }),
        })))
    }

    /// The version set by the last rebuild, or `None` if the index was never entirely built.
    pub fn version(&self) -> Option<u32> {
        self.0.lock().version
    }

    /// To call when a rebuild is finished, with [`INDEX_VERSION`].
    pub fn set_version(&self, version: u32) -> Result<()> {
        self.0.write(|state, _| {
            state.version = Some(version);
            Ok(())
        })
    }

    /// The entities to rebuild at startup. Ports `SearchIndexController`.
    pub fn entities_to_rebuild(&self) -> Vec<LuceneEntity> {
        match self.version() {
            None => LuceneEntity::ALL.to_vec(),
            Some(version) if version < INDEX_VERSION => vec![LuceneEntity::Series],
            Some(_) => vec![],
        }
    }

    /// The ids of the best matches first, or `None` if there is nothing to search for.
    /// Queries which are not valid have no results.
    pub fn search_entities_ids(&self, search_term: Option<&str>, entity: LuceneEntity) -> Option<Vec<String>> {
        let text = search_term.filter(|t| !t.trim().is_empty())?;
        let Ok(query) = parse(&format!("{text} *:*"), default_fields(entity), &mut Analyzer::new(None)) else {
            return Some(vec![]);
        };
        if count_clauses(&query) > MAX_CLAUSES {
            tracing::error!("Error fetching entities from index: too many clauses");
            return Some(vec![]);
        }
        match self.search(&query, entity) {
            Ok(hits) => Some(hits.into_iter().map(|(id, _)| id).collect()),
            Err(e) => {
                tracing::error!("Error fetching entities from index: {e}");
                Some(vec![])
            }
        }
    }

    fn search(&self, query: &Query, entity: LuceneEntity) -> Result<Vec<(String, f32)>> {
        let searcher = self.0.reader.searcher();
        let hits = Scorer::new(&searcher, self.0.fields).search(query, type_name(entity), MAX_RESULTS)?;
        let mut ids = BTreeMap::new();
        for (segment, _, _) in &hits {
            if !ids.contains_key(segment) {
                ids.insert(
                    *segment,
                    searcher.segment_reader(*segment as u32).fast_fields().str("id")?,
                );
            }
        }
        let mut results = vec![];
        for (segment, doc, score) in hits {
            let mut id = String::new();
            if let Some(Some(column)) = ids.get(&segment)
                && let Some(ord) = column.term_ords(doc).next()
                && column.ord_to_str(ord, &mut id)?
            {
                results.push((id, score));
            }
        }
        // The order of segments is arbitrary. Ids are sorted by creation time, which is close to what Lucene does.
        results.sort_by(|(a, x), (b, y)| y.total_cmp(x).then_with(|| a.cmp(b)));
        Ok(results)
    }

    pub fn add_documents(&self, documents: impl IntoIterator<Item = Document>) -> Result<()> {
        let mut analyzer = Analyzer::new(Some(self.0.ngram));
        self.0.write(|_, writer| {
            for document in documents {
                writer.add_document(self.0.convert(document, &mut analyzer))?;
            }
            Ok(())
        })
    }

    pub fn add_document(&self, document: Document) -> Result<()> {
        self.add_documents([document])
    }

    /// Replaces the document with the same id.
    pub fn update_document(&self, document: Document) -> Result<()> {
        let id = self.0.id_term(document.entity, &document.id);
        let document = self.0.convert(document, &mut Analyzer::new(Some(self.0.ngram)));
        self.0.write(|_, writer| {
            writer.run([UserOperation::Delete(id), UserOperation::Add(document)])?;
            Ok(())
        })
    }

    pub fn delete_document(&self, entity: LuceneEntity, id: &str) -> Result<()> {
        let id = self.0.id_term(entity, id);
        self.0.write(|_, writer| {
            writer.delete_term(id);
            Ok(())
        })
    }

    /// Deletes all documents of a type, for a rebuild.
    pub fn delete_all(&self, entity: LuceneEntity) -> Result<()> {
        let term = Term::from_field_text(self.0.fields.terms, &field_key("type", type_name(entity)));
        self.0.write(|_, writer| {
            writer.delete_term(term);
            Ok(())
        })
    }

    /// Makes changes visible now, without waiting for the delay.
    pub fn commit(&self) -> Result<()> {
        self.0.commit(&mut self.0.lock())
    }

    /// Commits changes, and releases the memory used for writing. The index can still be used.
    pub fn close(&self) -> Result<()> {
        let mut state = self.0.lock();
        self.0.commit(&mut state)?;
        release(&mut state)
    }
}

impl Inner {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn id_term(&self, entity: LuceneEntity, id: &str) -> Term {
        Term::from_field_text(self.fields.terms, &field_key(id_field(entity), id))
    }

    fn write(self: &Arc<Self>, operation: impl FnOnce(&mut State, &IndexWriter) -> Result<()>) -> Result<()> {
        let mut state = self.lock();
        let writer = match state.writer.take() {
            Some(writer) => writer,
            None => self.index.writer_with_num_threads(1, WRITER_MEMORY)?,
        };
        // the writer can't be used after an error, so it's only kept without one
        operation(&mut state, &writer)?;
        state.writer = Some(writer);
        state.dirty = true;
        if !state.scheduled {
            state.scheduled = true;
            let inner = self.clone();
            let thread = std::thread::Builder::new().name("search-commit".into());
            if let Err(e) = thread.spawn(move || inner.commit_later()) {
                state.scheduled = false;
                return Err(e.into());
            }
        }
        Ok(())
    }

    /// Commits after each delay, until there are no more changes.
    fn commit_later(&self) {
        loop {
            std::thread::sleep(self.commit_delay);
            let mut state = self.lock();
            let result = if state.dirty {
                self.commit(&mut state)
            } else {
                state.scheduled = false;
                release(&mut state)
            };
            if let Err(e) = result {
                tracing::error!("Error writing the search index: {e}");
            }
            if !state.scheduled {
                return;
            }
        }
    }

    fn commit(&self, state: &mut State) -> Result<()> {
        if !state.dirty {
            return Ok(());
        }
        state.dirty = false;
        let version = state.version;
        // dropped if there is an error
        if let Some(mut writer) = state.writer.take() {
            let mut commit = writer.prepare_commit()?;
            if let Some(version) = version {
                commit.set_payload(&version.to_string());
            }
            commit.commit()?;
            state.writer = Some(writer);
            self.reader.reload()?;
        }
        Ok(())
    }

    fn convert(&self, document: Document, analyzer: &mut Analyzer) -> TantivyDocument {
        let mut tokens = vec![];
        // words and tokens of each field
        let mut lengths: BTreeMap<String, FieldLength> = BTreeMap::new();
        for (field, value) in &document.fields {
            let length = lengths
                .entry(field.clone())
                .or_insert(FieldLength { words: 0, tokens: 0 });
            let offset = length.words as usize;
            for token in analyzer.tokens(value) {
                length.words = length.words.max((offset + token.position) as u32 + 1);
                length.tokens += 1;
                tokens.push(raw_token(field_key(field, &token.text), offset + token.position));
            }
        }
        // these are not analyzed
        let entity = document.entity;
        for (field, value) in [("type", type_name(entity)), (id_field(entity), &document.id)] {
            tokens.push(raw_token(field_key(field, value), 0));
            lengths.insert(field.to_string(), FieldLength { words: 1, tokens: 1 });
        }

        let lengths: BTreeMap<String, OwnedValue> = lengths
            .into_iter()
            .filter(|(_, length)| length.tokens > 0)
            .map(|(field, length)| (lengths_key(&field), OwnedValue::I64(length.encode())))
            .collect();
        let mut out = TantivyDocument::new();
        out.add_pre_tokenized_text(
            self.fields.terms,
            PreTokenizedString {
                text: String::new(),
                tokens,
            },
        );
        out.add_object(self.fields.lengths, lengths);
        out.add_text(self.fields.id, &document.id);
        out
    }
}

fn raw_token(text: String, position: usize) -> tantivy::tokenizer::Token {
    tantivy::tokenizer::Token {
        text,
        position,
        ..Default::default()
    }
}

fn open_directory(path: &Path) -> Result<MmapDirectory> {
    Ok(MmapDirectory::open(path).map_err(tantivy::TantivyError::from)?)
}

fn release(state: &mut State) -> Result<()> {
    if let Some(writer) = state.writer.take() {
        writer.wait_merging_threads()?;
    }
    Ok(())
}

fn count_clauses(query: &Query) -> usize {
    match query {
        Query::Boolean(clauses) => clauses.iter().map(|(_, q)| count_clauses(q)).sum(),
        Query::Boost(query, _) => count_clauses(query),
        Query::Phrase { terms, .. } => terms.len(),
        _ => 1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;
    use komga_core::dto::{
        AlternateTitleDto, AuthorDto, BookDto, BookMetadataAggregationDto, BookMetadataDto, MediaDto, SeriesDto,
        SeriesMetadataDto,
    };
    use komga_core::model::{ReadList, SeriesCollection};
    use tempfile::TempDir;

    fn options(directory: &Path) -> Options {
        Options {
            directory: directory.to_path_buf(),
            // tests commit explicitly
            commit_delay: Duration::from_secs(3600),
            min_gram: 3,
            max_gram: 10,
            preserve_original: true,
        }
    }

    fn open() -> (TempDir, SearchIndex) {
        let dir = tempfile::tempdir().unwrap();
        let index = SearchIndex::open(options(dir.path())).unwrap();
        (dir, index)
    }

    fn collection(id: &str, name: &str) -> Document {
        document(LuceneEntity::Collection, id, name)
    }

    fn document(entity: LuceneEntity, id: &str, name: &str) -> Document {
        let mut book = BookDto::default();
        let mut series = SeriesDto::default();
        match entity {
            LuceneEntity::Book => {
                (book.id, book.metadata.title) = (id.into(), name.into());
                Document::from_book(&book, None)
            }
            LuceneEntity::Series => {
                (series.id, series.metadata.title) = (id.into(), name.into());
                Document::from_series(&series)
            }
            LuceneEntity::Collection => Document::from_collection(&SeriesCollection {
                id: id.into(),
                ..SeriesCollection::new(name)
            }),
            LuceneEntity::ReadList => Document::from_read_list(&ReadList {
                id: id.into(),
                ..ReadList::new(name)
            }),
        }
    }

    /// Ports `SearchIndexLifecycleTest`.
    #[test]
    fn lifecycle() {
        for entity in LuceneEntity::ALL.iter().copied() {
            let (_dir, index) = open();
            let search = |text: &str| {
                index.commit().unwrap();
                index.search_entities_ids(Some(text), entity).unwrap()
            };
            // same name and id with another type
            let other = LuceneEntity::ALL.iter().copied().find(|e| *e != entity).unwrap();
            index.add_document(document(other, "1", "name")).unwrap();
            assert!(search("name").is_empty());

            index.add_document(document(entity, "1", "name")).unwrap();
            assert_eq!(search("name"), ["1"]);

            index.update_document(document(entity, "1", "updated")).unwrap();
            assert!(search("name").is_empty());
            assert_eq!(search("updated"), ["1"]);

            index.delete_document(entity, "1").unwrap();
            assert!(search("updated").is_empty());

            index
                .add_documents([document(entity, "2", "name"), document(entity, "3", "name")])
                .unwrap();
            assert_eq!(search("name"), ["2", "3"]);
            index.delete_all(entity).unwrap();
            assert!(search("name").is_empty());
            assert_eq!(index.search_entities_ids(Some("name"), other).unwrap(), ["1"]);
        }
    }

    /// Ids and scores come from Lucene.
    #[test]
    fn same_results_as_lucene() {
        let (_dir, index) = open();
        let documents = include_str!("../tests/data/documents.jsonl")
            .lines()
            .enumerate()
            .map(|(id, line)| {
                let value: serde_json::Value = serde_json::from_str(line).unwrap();
                let entity = LuceneEntity::ALL
                    .iter()
                    .copied()
                    .find(|e| type_name(*e) == value["type"])
                    .unwrap();
                Document {
                    entity,
                    id: format!("{id:03}"),
                    fields: serde_json::from_value(value["fields"].clone()).unwrap(),
                }
            });
        index.add_documents(documents).unwrap();
        index.commit().unwrap();
        let mut failures = vec![];
        for line in include_str!("../tests/data/results.jsonl").lines() {
            let (text, type_name, expected): (String, String, Option<Vec<(String, f32)>>) =
                serde_json::from_str(line).unwrap();
            let entity = LuceneEntity::ALL
                .iter()
                .copied()
                .find(|e| super::type_name(*e) == type_name)
                .unwrap();
            let expected = expected.unwrap_or_default();
            let query = parse(&format!("{text} *:*"), default_fields(entity), &mut Analyzer::new(None));
            let actual = query.map_or(vec![], |q| index.search(&q, entity).unwrap());
            let same = expected.len() == actual.len()
                && expected.iter().zip(&actual).all(|((id, score), (other_id, other))| {
                    format!("{id:0>3}") == *other_id && (score - other).abs() < 1e-5 * score
                });
            if !same {
                failures.push(format!(
                    "{text:?} {type_name}\n  expected {expected:?}\n  actual   {actual:?}"
                ));
            }
        }
        assert!(failures.is_empty(), "{}:\n{}", failures.len(), failures.join("\n"));
    }

    #[test]
    fn blank_and_invalid_queries() {
        let (_dir, index) = open();
        let search = |text| index.search_entities_ids(text, LuceneEntity::Book);
        assert_eq!(search(None), None);
        assert_eq!(search(Some(" \t")), None);
        assert_eq!(search(Some("(")), Some(vec![]));
        assert_eq!(search(Some("book")), Some(vec![]));
    }

    #[test]
    fn book_and_series_fields() {
        let (_dir, index) = open();
        let series = SeriesDto {
            id: "s".into(),
            books_count: 2,
            metadata: SeriesMetadataDto {
                title: "Title".into(),
                title_sort: "Sorted".into(),
                alternate_titles: vec![AlternateTitleDto {
                    label: "label".into(),
                    title: "Other".into(),
                }],
                publisher: "Press".into(),
                status: "ENDED".into(),
                reading_direction: "LEFT_TO_RIGHT".into(),
                age_rating: Some(16),
                language: "en-us".into(),
                tags: ["first".into()].into(),
                genres: ["drama".into()].into(),
                sharing_labels: ["kids".into()].into(),
                total_book_count: Some(2),
                ..Default::default()
            },
            books_metadata: BookMetadataAggregationDto {
                tags: ["second".into()].into(),
                release_date: NaiveDate::from_ymd_opt(1999, 1, 1),
                ..Default::default()
            },
            oneshot: true,
            ..Default::default()
        };
        let book = BookDto {
            id: "b".into(),
            media: MediaDto {
                status: "READY".into(),
                ..Default::default()
            },
            metadata: BookMetadataDto {
                title: "Volume".into(),
                isbn: "9781234567890".into(),
                tags: ["third".into()].into(),
                authors: vec![AuthorDto::new("Some One", "story.editor")],
                release_date: NaiveDate::from_ymd_opt(2001, 12, 31),
                ..Default::default()
            },
            deleted: true,
            oneshot: true,
            ..Default::default()
        };
        index
            .add_documents([
                Document::from_book(&book, Some(&series)),
                Document::from_series(&series),
            ])
            .unwrap();
        index.commit().unwrap();
        let common = [
            "publisher:press",
            "status:ended",
            "reading_direction:left_to_right",
            "age_rating:16",
            "language:en",
            "genre:drama",
            "sharing_label:kids",
            "oneshot:true",
            "complete:true",
        ];
        let only_series = [
            "title",
            "sorted",
            "other",
            "series_tag:first",
            "tag:first",
            "book_tag:second",
            "tag:second",
            "total_book_count:2",
            "book_count:2",
            "release_date:1999",
            "deleted:false",
        ];
        let only_book = [
            "volume",
            "9781234567890",
            "tag:third",
            "author:one",
            "story.editor:some",
            "release_date:2001",
            "status:ready",
            "deleted:true",
        ];
        for text in common.iter().chain(&only_series) {
            assert_eq!(
                index.search_entities_ids(Some(text), LuceneEntity::Series).unwrap(),
                ["s"],
                "{text}"
            );
        }
        for text in common.iter().chain(&only_book) {
            assert_eq!(
                index.search_entities_ids(Some(text), LuceneEntity::Book).unwrap(),
                ["b"],
                "{text}"
            );
        }
        for text in only_series {
            assert!(
                index
                    .search_entities_ids(Some(text), LuceneEntity::Book)
                    .unwrap()
                    .is_empty(),
                "{text}"
            );
        }
    }

    #[test]
    fn version_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let index = SearchIndex::open(options(dir.path())).unwrap();
        assert_eq!(index.entities_to_rebuild(), LuceneEntity::ALL);
        index.add_document(collection("1", "name")).unwrap();
        index.set_version(INDEX_VERSION - 1).unwrap();
        index.close().unwrap();
        drop(index);

        let index = SearchIndex::open(options(dir.path())).unwrap();
        assert_eq!(index.version(), Some(INDEX_VERSION - 1));
        assert_eq!(index.entities_to_rebuild(), [LuceneEntity::Series]);
        assert_eq!(
            index
                .search_entities_ids(Some("name"), LuceneEntity::Collection)
                .unwrap(),
            ["1"]
        );
        index.set_version(INDEX_VERSION).unwrap();
        // other changes don't reset it
        index.close().unwrap();
        index.delete_document(LuceneEntity::Collection, "1").unwrap();
        index.close().unwrap();
        drop(index);
        let index = SearchIndex::open(options(dir.path())).unwrap();
        assert_eq!(index.version(), Some(INDEX_VERSION));
        assert!(index.entities_to_rebuild().is_empty());
    }

    #[test]
    fn commits_after_delay_then_releases_the_writer() {
        let dir = tempfile::tempdir().unwrap();
        let index = SearchIndex::open(Options {
            commit_delay: Duration::from_millis(100),
            ..options(dir.path())
        })
        .unwrap();
        index.add_document(collection("1", "name")).unwrap();
        let search = || {
            index
                .search_entities_ids(Some("name"), LuceneEntity::Collection)
                .unwrap()
        };
        assert!(search().is_empty());
        let wait = |done: &dyn Fn() -> bool| {
            (0..100).any(|_| {
                std::thread::sleep(Duration::from_millis(50));
                done()
            })
        };
        assert!(wait(&|| search() == ["1"]));
        assert!(wait(&|| index.0.lock().writer.is_none()));
        assert!(!index.0.lock().scheduled);
        // and starts again
        index.add_document(collection("2", "name")).unwrap();
        assert!(wait(&|| search() == ["1", "2"]));
    }

    #[test]
    fn unusable_index_is_created_again() {
        let corrupt_meta = |dir: &Path| std::fs::write(dir.join("meta.json"), "{").unwrap();
        let remove_segments = |dir: &Path| {
            for file in std::fs::read_dir(dir).unwrap().flatten() {
                if file.path().extension().is_some_and(|e| e != "json" && e != "lock") {
                    std::fs::remove_file(file.path()).unwrap();
                }
            }
        };
        let other_schema = |dir: &Path| {
            std::fs::remove_dir_all(dir).unwrap();
            std::fs::create_dir(dir).unwrap();
            let mut schema = Schema::builder();
            schema.add_u64_field("other", tantivy::schema::INDEXED);
            Index::create_in_dir(dir, schema.build()).unwrap();
        };
        for damage in [&corrupt_meta as &dyn Fn(&Path), &remove_segments, &other_schema] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("lucene-rs");
            let index = SearchIndex::open(options(&path)).unwrap();
            index.add_document(collection("1", "name")).unwrap();
            index.set_version(INDEX_VERSION).unwrap();
            index.close().unwrap();
            drop(index);
            damage(&path);

            let index = SearchIndex::open(options(&path)).unwrap();
            assert_eq!(index.version(), None);
            index.add_document(collection("2", "name")).unwrap();
            index.commit().unwrap();
            assert_eq!(
                index
                    .search_entities_ids(Some("name"), LuceneEntity::Collection)
                    .unwrap(),
                ["2"]
            );
        }
    }

    #[test]
    fn directory_is_next_to_the_one_of_lucene() {
        assert_eq!(index_directory("/config/lucene"), Path::new("/config/lucene-rs"));
        assert_eq!(index_directory("/config/lucene/"), Path::new("/config/lucene-rs"));
    }
}

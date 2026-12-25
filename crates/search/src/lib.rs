//! Full text search. Ports `org.gotson.komga.infrastructure.search`, with Tantivy for the storage instead of Lucene.
//!
//! Lucene is matched closely, because search results and their order are visible in the API: the text analysis,
//! the query syntax, and the scores are the same. See `tests/data/README.md` for how this is checked.
mod analysis;
mod entity;
mod index;
mod query_parser;
mod regexp;
mod scorer;

pub use entity::{Author, BookDocument, Document, LuceneEntity, NamedDocument, SeriesDocument};
pub use index::{Error, INDEX_VERSION, Options, SearchIndex, index_directory};

# Decisions

Each entry says what was chosen, why, and how to reverse it.

## 1. Sessions are stored separately

Komga stores sessions as serialized Java objects, which can't be read or written here. Sessions use their own SQLite file next to the others, or their own PostgreSQL schema.

- Alternative: write sessions in the same tables with another format. Komga would fail to read them after switching back.
- To reverse: drop the separate storage once switching back is no longer needed.

## 2. A separate crate for services

`crates/service` holds the lifecycle and task code, because it needs the database, media, and search crates, which all depend on `crates/core`.

- To reverse: merge it into `crates/server`.

## 3. One type for all posters

Komga has a class and a table for each of book, series, collection, and read list posters. The tables are kept, but there is a single `Thumbnail` type.

- To reverse: split the type if they diverge upstream.

## 4. Search scores are computed here instead of by Tantivy

Tantivy stores the search index, but the query syntax and the scores are implemented in `crates/search`. The results, their order, and the scores are then the same as with Lucene, which is visible to users and clients.

- Alternative: the query parser and scores of Tantivy. That is less code, but the order of results changes, and several kinds of queries don't work, like ranges on text or roles of authors as fields.
- To reverse: replace `scorer.rs` and `query_parser.rs` by queries of Tantivy.

## 5. Key stores are refused

With a Java key store in `server.ssl`, the server stops with a message instead of starting without encryption. PEM files work.

- Alternative: read PKCS12 files, with one more dependency.
- To reverse: add it in `ssl()` in `crates/core/src/config.rs`.

## Databases of a newer version are refused

If the database was migrated by a newer version of Komga, the server doesn't start, and says so. The original only logs a warning and continues.

- Reason: writing in an unknown schema can corrupt data, and nobody would notice.
- Alternative: log a warning, like the original.
- To reverse: skip unknown versions which are higher than the latest one, in `pending` of `crates/db/src/migrate.rs`.

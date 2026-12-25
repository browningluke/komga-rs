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

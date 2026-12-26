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

- The commands to convert a key store are in `README.md`.
- Alternative: read PKCS12 files, with one more dependency.
- To reverse: add it in `ssl()` in `crates/core/src/config.rs`.

## 6. Databases of a newer version are refused

If the database was migrated by a newer version of Komga, the server doesn't start, and says so. The original only logs a warning and continues.

- Reason: writing in an unknown schema can corrupt data, and nobody would notice.
- Alternative: log a warning, like the original.
- To reverse: skip unknown versions which are higher than the latest one, in `pending` of `crates/db/src/migrate.rs`.

## 7. Own bindings for JPEG XL

The `jpegxl-rs` crate is licensed under the GPL, but only permissive licenses are used here. The few functions needed from libjxl are declared in `crates/media/src/image/jxl.rs`.

- Alternative: a decoder written in Rust with a permissive license.
- To reverse: replace that module.

## 8. The media type database of Tika is embedded

Komga stores the media types detected by Apache Tika, and shows them in the API. The database of Tika (330 KB, Apache License 2.0) is included unmodified, and a small interpreter gives the same results.

- Alternative: a short list of known types, which would give other names for unusual files.
- To reverse: replace `crates/media/src/mediacontainer/mime_types.rs`.

## 9. JPEG with libjpeg-turbo

Komga hashes pages after decoding and encoding JPEG images again. libjpeg-turbo gives the same bytes as Java, so hashes of duplicate pages stay valid in both directions. The `turbojpeg` crate builds it from source.

- Alternative: a codec written in Rust. All JPEG hashes would change.
- To reverse: replace `crates/media/src/image/jpeg.rs`, and delete the known page hashes.

## 10. RAR with the UnRAR library

The `unrar` crate contains the source code of UnRAR. Its license allows any use, except making a RAR compressor, so it is not an open source license in the usual sense.

- To reverse: replace `crates/media/src/mediacontainer/rar_extractor.rs`.

## 11. Some dates are stored in the timezone of the server

Komga stores the deletion dates of books and series, the unavailability date of libraries, and the dates of the history in the timezone of the server, and all others in UTC. This is kept, because both servers must be able to use the same database.

- To reverse: store them in UTC, with a migration for existing values.

## 12. Requests without a user are refused by default

The access rules are applied before the routes, like in Komga. A path which is not in the list of public ones needs a user, even if its handler forgets to ask for one.

- Alternative: only check in each handler. A mistake would then make an endpoint public.
- To reverse: remove the `authorize` layer in `crates/server/src/lib.rs`.

## 13. Unexpected errors don't show their cause

Komga sends the message of any exception to clients, which can have paths or SQL. Here it is only in the log.

- To reverse: use the cause as the message in `ApiError::internal`, in `crates/server/src/web/error.rs`.

## 14. Long lists of ids are bound as JSON for SQLite

The original writes long lists of values to a temporary table. Here they are bound as a single JSON value, read with `json_each`. PostgreSQL still uses an array.

- Reason: a request which is cancelled would leave its temporary table on the connection. It is also faster, with fewer statements.
- Alternative: temporary tables, and removing the ones which are left behind.
- To reverse: change `crates/db/src/temp_table.rs`.

## 15. On Deck uses other join conditions

The On Deck query returns the same books, but two of its conditions are different. With 100,000 books, the ones of the original need several seconds with SQLite, and minutes with PostgreSQL.

- To reverse: use the conditions of the original in `crates/db/src/dao/book_common.rs`.

## 16. The web interfaces are built without type checking

`docker/webui.Dockerfile` removes the type checker from the build of the legacy interface. It needs more than 4 GB of memory, and does not change the result: these are unmodified copies, already checked upstream. `./dev parity webui` compares the built files with the ones of Komga.

- Alternative: copy the built files out of the Komga image. Smaller and exact, but it depends on an image of the version being published.
- To reverse: run `npm run build` directly in the Dockerfile.

## 17. Refused requests don't store sessions

Komga stores a session for most requests without a user, so anyone who can reach the server can fill the database. Here these clients get a cookie of the same form, but nothing is stored. Only a login with OAuth2 needs a session before the user is known: it is stored for at most an hour.

- Alternative: store them like Komga, or don't send the cookie.
- To reverse: create the session in `send_unknown_session`, in `crates/server/src/web/authentication.rs`.

## 18. Remember-me settings are used at once

In Komga, a new key or duration for remember-me cookies is only used after a restart. Someone who renews the key wants to end all logins, so it is used immediately.

- Alternative: read them once at startup, like Komga.
- To reverse: keep a copy of both settings in `AppState`, and use it in `crates/server/src/web/remember_me.rs`.

## 19. OAuth2 without a library

The login with OAuth2 and OpenID Connect is about 700 lines of our own code, on top of the HTTP client and the cryptography which are already used for TLS. ID tokens must be signed with RS256, like in Komga.

- Reason: error codes, defaults, and checks have to be the same as with Spring Security. A library has its own, and brings another implementation of RSA.
- Alternative: the `openidconnect` crate.
- To reverse: replace `login` and `authorization_request` in `crates/server/src/web/oauth2.rs`. The tests in `crates/server/tests/api/oauth2.rs` don't depend on the implementation.

## 20. Sessions are only copied to PostgreSQL when their tables exist

`copy-to-postgresql` copies the sessions of both servers, each to its own schema. Each server only creates the tables of its own sessions, so the others are left out with a message, and users of that server log in again.

- Reason: the sessions of Komga can't be used here, but it can use them after switching back. Creating its tables here would mean writing its migration history for sessions which expire after 7 days.
- Alternative: never copy the sessions of Komga.
- To reverse: remove `sessions.sqlite` from `SOURCES` in `crates/db/src/copy_to_postgresql.rs`.

## 21. The language of the image is not set

The image of Komga sets `en_US.UTF-8`, which needs another package. Nothing here depends on the language.

- To reverse: copy a locale to the image in `docker/Dockerfile`, and set `LANG`.

## 22. Kepubify has a fixed version

The image of Komga has the latest version of kepubify at the time it was built. Here the version and the checksums are in `docker/Dockerfile`, so that builds are the same.

- To reverse: download `releases/latest` without a checksum.

## 23. The trash is not emptied when a scan finds nothing

With "empty trash after scan", a library without a single book left keeps its trash until the next scan which finds something, or until it's emptied by hand.

- Reason: an empty directory is often a drive which is not mounted. Komga deletes the read progress and the metadata of the whole library for good.
- Alternative: empty it, like the original.
- To reverse: remove the condition on `is_empty` in `scan_root_folder` of `crates/service/src/library_content_lifecycle.rs`.

## 24. Books are added and restored in one step

When a file was moved, the new book is added in the same transaction which moves the read progress, metadata, and lists of the old one. Files are read before that.

- Reason: Komga adds the book first. If the server stops before the rest, the next scan doesn't try again, and the read progress stays with the deleted book.
- To reverse: no reason to. The result is the same.

## 25. Clients of the event stream which are too slow are disconnected

Each client of `/sse/v1/events` can be 4 MB of events late, which is about 40,000 of them. After that its connection is closed, what it didn't read is forgotten, and it can connect again.

- Reason: Komga waits for each client in turn, so one which doesn't read delays all the others, and the task which published the event.
- Alternative: leave out events without telling the client, which would then show old data.
- To reverse: change `MAX_QUEUE_SIZE` and `push` in `crates/server/src/api/sse.rs`.

## 26. Files of users are only deleted at the end

Imports, conversions, and the removal of pages first write a hidden temporary file next to the destination, read it again, and compare it. Then the file is renamed and the database is changed together. The old file, or the source of a move, is only deleted after that.

- Reason: Komga deletes the old book before it copies the new one. With a full disk, both the file and its replacement are gone. An interrupted conversion leaves half of a book, which the next scan adds to the library.
- Consequence: an upgrade needs space for both files until it's finished.
- To reverse: no reason to. The result is the same when nothing fails.

## 27. One-shots are kept after a conversion

When a one-shot is converted or gets another extension, the address of its series changes too.

- Reason: Komga only changes the book. The next scan moves the series to the trash and adds a new one, without the read progress, the metadata, and the lists.
- To reverse: remove `update_oneshot_series` in `crates/service/src/book_converter.rs`, and don't copy `oneshot`.

## 28. Requests for pages share 256 MB of memory

- Choice: pages, page thumbnails, conversions, and files inside of EPUB wait until their estimated memory fits in a budget of 256 MB. An image which needs more runs alone. The work of clients which disconnect is stopped, or never started.
- Reason: many requests for large pages at once could use all the memory. Measured with 20 at the same time, for pages of 4000 x 6000 pixels and 12 MB, in a debug build: at most 427 MB for the whole server. Usual pages are much smaller, so many of them still run together.
- Alternative: no limit, like Komga. Large conversions finish sooner on a machine with many cores and a lot of memory.
- To reverse: change `BUDGET` in `crates/service/src/memory_budget.rs`. Responses which wait for a slow client are not counted, and tasks have their own limit.

## 29. The commit in the server information is the one of Komga

- Choice: `/actuator/info` has the commit of Komga which this version is based on, and the branch `komga-rs`. The version is also the one of Komga.
- Reason: the new web interface links to this commit in the repository of Komga, and the version is compared with the releases of Komga. The old interface shows the branch next to the version, so users see which server is running.
- Alternative: the commit of this repository. The link would not work.
- To reverse: change `info` in `crates/server/src/actuator/mod.rs`. `UPSTREAM_COMMIT` is there too, and a test compares it with `upstream.env`.

## 30. Kobo devices get all changes when a response is exactly full

A response to a sync has at most `komga.kobo.sync-item-limit` items (100), in a fixed order: new books, changed ones, removed ones, reading states, then read lists. When a response is full, the server now checks if later kinds have items left, and tells the device to continue.

- Reason: Komga only checks the kind which filled the response. If the last new book is the 100th item, the sync ends there, and the changes after it are never sent: removed books stay on the device, and reading positions are not updated.
- Consequence: only in this case, the device makes one more request than with Komga.
- To reverse: in `Quota::next` of `crates/service/src/sync_point_lifecycle.rs`, return `None` when nothing remains.

## 31. Items of a Kobo sync are marked as sent at the end

Items are marked once the response is ready, after the answer of the Kobo store. Komga marks them when it reads them.

- Reason: the store can take up to a minute. If the device gives up in the meantime, or if something fails, the same items are sent again with the next request. In Komga they are lost.
- Consequence: when a device sends the same request again before the first one is done, both have the same items. A device which gave up on the first one only gets them once. Komga also sends the same items again in other cases: when the response of a sync with a single one is lost, the next sync starts from zero and has all books. This was not tested with a real device.
- To reverse: call `mark_synced` right after `find_items_to_sync` in `crates/server/src/api/kobo.rs`.

## 32. Lists of values leave out what is hidden

The lists of values of API v1, and the publishers of OPDS v2 apply the libraries and restrictions of the user, like all the other endpoints.

- Reason: Komga forgets them there. Users can see the names of hidden publishers, authors, and tags.
- Consequence: only users with restrictions get other answers than with Komga.
- KOReader doesn't check them, like Komga: a book is found by the hash of its file, so whoever asks already has it. Refusing it would stop the sync of people who read their own copy.
- To reverse: remove the restrictions from `select_values` in `crates/db/src/dao/referential.rs`.

## 33. Event streams end when the rights of a user change

The stream is closed after the event `SessionExpired`. Clients can connect again, with the new rights.

- Reason: in Komga, a deleted user still gets events for up to an hour, and a former administrator the ones for administrators.
- Alternative: also filter events by library. All users get the ids of all libraries, series, and books, like in Komga: the interfaces and other clients were made with that.
- To reverse: remove `end_streams_of` in `crates/server/src/api/sse.rs`.

## 34. Remember-me cookies are not sent from other sites

`komga-remember-me` always has `SameSite=Lax`, whatever `server.servlet.session.cookie.same-site` is.

- Reason: this cookie is enough to log in. Some browsers send it with requests made by other sites, which could then start scans, empty the trash, or stop the server.
- Consequence: when Komga is shown in a frame of another site, users have to log in there after each session. The session cookie already has the same limit by default.
- To reverse: remove the attribute in `remember_me` of `crates/server/src/web/cookies.rs`.

## 35. Limits for the headers of requests

A connection has 60 seconds to send the headers of a request, which is also the time it can stay idle. All headers together can have 16 KB. There is no time limit for bodies and responses.

- Reason: without limits, anyone could keep thousands of connections open, or write large values to the login history. 60 seconds is the default of Tomcat, and its limit for headers is 8 KB.
- Consequence: the server accepts connections with `hyper` directly, because `axum::serve` has no such settings. It was already a dependency.
- To reverse: change `HEADER_TIMEOUT` and `MAX_HEADER_SIZE` in `crates/server/src/server.rs`.

## 36. Weaknesses of Komga which were kept

These were found in a review, and are the same as in Komga: passwords can be changed without the old one, API keys can do everything their user can, forwarded headers are accepted from any client, the web interface can be shown in a frame, the image runs as root by default, and files in `/config` can be read by all users of the machine.

- Reason: changing them would break existing clients, dashboards, or installations. "On the internet" in `README.md` says what to do about each of them.
- Two others were fixed, because no client depends on them: see 43 and 44.
- Alternative: new settings, which Komga doesn't have.

## 37. Limits for what is read from books

- Choice: contents which are loaded in memory have a limit for their purpose. Above it, reading fails like for a damaged file, and the rest of the book still works.

  | Content | Limit |
  |---|---|
  | Pages, covers, and images next to books | 256 MB |
  | XML and HTML files of EPUB books | 64 MB, and 2 million elements, attributes, and texts: what follows is ignored |
  | Other files of a book, like the videos of EPUB, and files copied by a conversion | 512 MB |
  | `ComicInfo.xml` and read lists | 10 MB, 500 000 elements, and 1000 attributes for one element |
  | `series.json` | 10 MB |
  | Contents bigger than what the archive says | 8 MB |
  | Files in an archive | 100 000, and at most 10 times the size of the archive when they share the same content |
  | Dictionary of a solid RAR archive, when its files are as big | 512 MB |
  | Compressed colour profiles and texts in PNG images | 64 MB |

- Reason: a file of a few megabytes could use 2 GB, because compressed content can be a thousand times bigger. Real books are far below.
- Alternative: the limit of Java, which is 2 GB for each file.
- To reverse: change the constants in `crates/media/src/zip_file.rs`, `crates/media/src/markup.rs`, and `crates/service/src/xml.rs`.

## 38. The queue of tasks doesn't wait for the disk

- Choice: the SQLite database of tasks uses `synchronous=NORMAL` with the journal mode WAL. The main database still waits for the disk after each change.
- Reason: a book needs about ten changes of the queue, and each one waited for the disk. In one measure a first scan was 7 % faster.
- Consequence: after a power cut, the last tasks can be missing or run again. The next scan finds the books which were not analyzed.
- To reverse: set `komga.tasks-db.pragmas.synchronous` to `FULL`.

## 39. Health checks don't wait for writes

- Choice: when all connections to a database are busy for half a second, `/actuator/health` opens another one. The database is down if this fails, or takes more than 2 seconds.
- Reason: a long write would make a healthy server look down after 30 seconds, and it could be restarted in the middle of a scan.
- Consequence: a write which never ends is not reported.
- To reverse: use `write` and `read` in `connection` in `crates/server/src/actuator/health.rs`.

## 40. Files which can't be read are not missing

A scan remembers which files and directories it could not read. The books which are there are not moved to the trash, and with "empty trash after scan", the trash is not emptied by this scan. The log has the name of such a book. Paths without known books don't matter.

- Reason: a drive which fails or refuses access in the middle of a scan looks like deleted books. Komga deletes their read progress, metadata, and lists for good in the same scan.
- Consequence: when a directory with known books can never be read again, the trash of this library is not emptied automatically. Emptying it by hand solves it, or adding the directory to the exclusions of the library. Directories which never had books, like `lost+found` at the root of a disk, change nothing.
- Consequence: a book which was moved to such a directory is lost, like in Komga.
- Limit: a volume which is not mounted inside of a library is an empty directory, without an error. With this option, the books of such a volume are lost, like in Komga. Use one library for each volume, or empty the trash by hand.
- To reverse: remove `unreadable` from `ScanResult` in `crates/core/src/model/series.rs`.

## 41. Tasks which are added while they run

A scan, an analysis, or a refresh which is added while the same task is running runs again after it. Until then, the owner of the task in the database is `addedAgain`. Tasks which can't be read have the owner `unreadable`.

- Reason: in Komga the second request is lost. A file which was replaced during its analysis then keeps the pages of the former one.
- Consequence: some tasks run twice. Imports, conversions, and other tasks which change files don't, because the second one would fail.
- Alternative: a new column. Komga could not open the database anymore. Owners are only used while a server runs, and both servers remove them when they start.
- To reverse: remove `REPEATABLE` in `crates/db/src/dao/tasks.rs`.

## 42. Four connections to read from SQLite

- Choice: when neither `pool-size` nor `max-pool-size` is set, each SQLite database has four connections for reads. Komga has one. There is still a single one for writes.
- Reason: with one, requests wait for each other. Lists and book details then answered fewer requests per second than Komga, and with four they answer about three times as many as with one.
- Consequence: a bit more memory while there are many requests.
- To reverse: set `komga.database.max-pool-size` and `komga.sessions-db.max-pool-size` to 1.

## 43. Wrong passwords are limited

After 10 different wrong passwords for one user from one address, other passwords are refused with status 429 and `Retry-After`, until 5 minutes after the last one which was counted. IPv6 addresses count by /64 network.

- Reason: Komga accepts any number of guesses, and passwords have no minimum length.
- The same wrong password counts once, so devices with an old one don't lock anybody out. Sessions and API keys are not limited.
- The address is the last one of `X-Forwarded-For`, which is written by the nearest proxy. The first one, which is shown in the activity, can be chosen by the client.
- Limits: someone with many addresses, or who can reach the server without the proxy and send this header, has more attempts. When a proxy doesn't send the address, all users share it, and someone can keep a user from logging in with a password.
- Alternative: a limit for each user from all addresses. Anyone could then lock out any user.
- To reverse: remove `attempt` in `crates/server/src/web/authentication.rs`, and `crates/server/src/web/login_limit.rs`.

## 44. Changing a password ends the other sessions

When users change their own password, all their sessions are deleted, except the one of the request.

- Reason: someone who knew the old password stays logged in with Komga, as long as the session is used.
- The sessions are deleted and not marked as expired: Komga answers the next request of an expired one with status 200 and a text, which clients don't expect. They get status 401, like after a timeout.
- Consequence: an event stream which is already open goes on for at most an hour. It only has ids of books, series, and libraries.
- To reverse: only call `update_password` in `update_own_password` of `crates/server/src/api/rest/user.rs`.

## 45. Ways to configure the server which don't work are refused

`spring.config.location`, `spring.config.import`, `spring.config.name`, profiles which are activated in a file, `${random...}` placeholders, and settings of Komga in `-D` options of Java stop the server with a message.

- Reason: they work in Komga. When they are ignored, the server can start with another database, which is empty.
- Alternative: support them. Imports have several formats, and nothing in the documentation of Komga needs them.
- Other unknown settings are still ignored, like in Komga.
- To reverse: remove `refuse_unsupported` in `crates/core/src/config/sources.rs`.

## 46. The image is based on nothing

The image starts from `scratch`: it has the server, the libraries it uses from Debian, their licenses, `kepubify`, the certificates, and the time zones.

- Reason: it is the smallest base, and programs which don't exist can't be used in an attack.
- Consequence: there is no shell in the container, and no `curl` or `wget`, which the image of Komga has. Health checks which run them have to be removed.
- Alternative: Alpine. It has another C library, for which PDFium and the libraries for images would have to be changed.
- To reverse: use `FROM libraries` for the last stage in `docker/Dockerfile`.

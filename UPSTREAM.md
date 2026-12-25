# Upstream tracking

komga-rs is a Rust port of the [Komga](https://github.com/gotson/komga) server. It follows upstream and adds no features of its own. This file says what the port is based on, and how to update it.

## Baseline

[upstream.env](upstream.env) has the version, the commits, the image of the original server, and the versions of dependencies which matter here. There are two sources:

- `gotson/komga`: the original
- `browningluke/komga`, branch `feat/postgresql`: the same with support for PostgreSQL, as a few commits on top. PostgreSQL support here is a port of these.

Version 1.30.3 here has 5 commits which came after the tag `1.30.3`. They only touch documentation, dependencies of the web interface, and one fix of next-ui (`4c6f8666`).

The git tag `upstream-<version>` in this repository marks the first commit which completed a version.

## How to update

"Pull in the latest changes of Komga" means: port everything from `KOMGA_COMMIT` in `upstream.env` to the latest release of `gotson/komga`. Commits on `master` which are not released are only included when asked for.

The Kotlin code is the specification, with its quirks. Files, functions, and DAOs have the names of the Kotlin ones, so that a change is easy to find here. Differences on purpose are in [PARITY.md](PARITY.md) and [DECISIONS.md](DECISIONS.md): read both first, so that an update doesn't undo them.

### 1. Preparation

Only git and Docker (26 or later) are needed. Cargo, Node, Python, and databases run in containers, with `./dev`. Docker needs about 20 GB of free disk. In a new clone:

```
cp scripts/commit-msg .git/hooks/      # refuses commits with another author, or with trailers
git config user.name browningluke
git config user.email browningluke01@gmail.com
./dev upstream-fetch                   # gets both sources in .work/reference, and shows the latest release
./dev check                            # must pass before anything is changed
./dev upstream-check --strict
```

If `upstream-fetch` says that there is no newer release, there is nothing to update. Otherwise work on a new branch, and use what it shows below:

```
. ./upstream.env
new=<the latest release, like 1.31.0>
```

### 2. Find the changes

```
git -C .work/reference checkout --detach $new        # to read the new code
git -C .work/reference log --reverse --oneline $KOMGA_COMMIT..$new
git -C .work/reference diff --stat $KOMGA_COMMIT $new
```

Go through every commit of the list. Each one is ported, or doesn't apply:

| Changed upstream | Here |
|---|---|
| `komga/src/main/kotlin`, `komga/src/flyway/kotlin` | Port it. The [source map](#source-map) says where. New files need a row, and rows of deleted files are removed |
| `komga/src/main/resources/application*.yml` | `DEFAULTS` and `DOCKER_DEFAULTS` in `crates/core/src/config/sources.rs`. Settings are read in `crates/core/src/config.rs` |
| `komga/src/test/kotlin` | Port new and changed tests of logic. Those of services and DAOs are in `crates/*/tests`, others are next to the code |
| `komga-webui`, `next-ui`, `komga/docs/openapi.json`, `komga/src/test/resources`, `komga/src/flyway/resources`, `embeddedFonts` | Copied in step 3 |
| `komga/build.gradle.kts`, `gradle/libs.versions.toml` | Versions in step 3. A new version of Spring can change defaults, headers, and errors: the comparison in step 6 shows it. The tasks which copy the web interfaces are ported in `docker/webui.Dockerfile` |
| `komga/docker/Dockerfile.tpl` | `docker/Dockerfile` |
| `komga-tray`, `conveyor*`, `.github`, `res`, translations of the tray | Nothing |

Then look at the fork:

```
git -C .work/reference range-diff $KOMGA_COMMIT..$FORK_COMMIT $new..origin/feat/postgresql
```

This only works if the fork has the release. Port what is different. If it doesn't have it, see [Without the fork](#without-the-fork).

### 3. Update versions and copies

Change `upstream.env`. All other places depend on it:

| In `upstream.env` | Also change |
|---|---|
| `KOMGA_VERSION` | `version` in `Cargo.toml`. Then `./dev cargo check` updates `Cargo.lock` |
| `KOMGA_COMMIT`: the commit of the release tag. `KOMGA_COMMIT_TIME`: `./dev upstream-check` shows the right one | `UPSTREAM_COMMIT` in `crates/server/src/actuator/mod.rs` |
| `FORK_COMMIT`, and `KOMGA_IMAGE` for the comparisons | Nothing. `upstream-fetch` shows both |
| `TIKA_VERSION` | `crates/media/assets/tika-mimetypes.xml`, see [below](#unmodified-copies) |
| `LUCENE_VERSION` | The expected values of the search tests, see `crates/search/tests/data/README.md`. Also when the analyzers in `infrastructure/search` change |
| `SPRINGDOC_VERSION`, `SWAGGER_UI_VERSION` | Nothing. The second one is `swagger-ui.version` in `https://repo1.maven.org/maven2/org/springdoc/springdoc-openapi/<version>/springdoc-openapi-<version>.pom` |

Then replace the copies:

```
./dev upstream-check --update
```

It also lists what is still different: versions, `INDEX_VERSION` of the search index, the versions of Node for the web interfaces, and files which are missing from the source map or were deleted. Run it again until it says nothing.

New operations or changed schemas in `openapi.json` show what to port in the API: `git diff crates/server/assets/openapi.json`. If the web interfaces use a new way to insert the base path, `crates/server/src/mvc/index.rs` has to follow.

### 4. Migrations

- SQL files are found by themselves. Migrations in Kotlin are written in Rust in `crates/db/src/migrate/kotlin.rs`.
- Each new migration for SQLite needs one for PostgreSQL with the same version, in the sibling directory `postgresql`, even if there is nothing to do. Take it from the fork. Never change or replace a migration which was released, also not the ones named `baseline`: servers check their content, and would not start.
- Queries of the DAOs which use changed tables have to work with both databases. Their tests run on both.
- The types of columns which are copied by `copy-to-postgresql` are in `convert` of `crates/db/src/copy_to_postgresql.rs`. Only new types need a change.
- Create the expected schema for SQLite again. The only changes must be the ones of the new migrations:

  ```
  scripts/db-interop --update-reference
  git diff crates/db/tests/reference
  ```

### 5. Test

```
./dev check
./dev upstream-check --strict
scripts/db-interop                     # both servers open the databases of each other
scripts/copy-interop                   # copying to PostgreSQL gives the same as the script of the fork
```

The last two make their data with the image in `KOMGA_IMAGE`.

### 6. Compare with the original server

```
./dev release-image
scripts/smoke-test
./dev parity coverage                  # new operations need a case in parity/corpus or parity/sequences
./dev parity selftest
./dev parity all
./dev parity webui
./dev e2e
```

`KOMGA_IMAGE` has to be the new version of the original. `parity all` takes about half an hour. While porting, use `./dev parity read --filter getBooks`. Many differences are known, compare their number with the table in PARITY.md. Each new one is a bug, or needs a line in "Known differences" with the reason. New features need data in `parity/tool/setup.py`, and scenarios in `e2e/scenarios`.

### 7. Finish

- Update the table in "Verification" of PARITY.md, known differences which are gone or new, and the README if settings or steps changed.
- Decisions which users would want to know about go in DECISIONS.md.
- Add a row to the [sync log](#sync-log), with the commits which were left out on purpose and why.
- Commit in small steps, with messages like `feat(api): ...`. When everything is on `main`: `git tag upstream-$KOMGA_VERSION`.

### Without the fork

The image `gotson/komga:<version>` has no support for PostgreSQL: it ignores the settings, and uses SQLite. Until the fork has the release:

- Keep `FORK_COMMIT`, and set `KOMGA_IMAGE` in `upstream.env` to `gotson/komga:<version>`.
- Write the PostgreSQL migrations here, with the rules in step 4 and in `DEVELOPING.md` of the fork. The tests in `crates/db/src/migrate/tests.rs` compare the tables of both databases.
- SQLite can be compared completely: `scripts/db-interop --sqlite`, and `read`, `write`, `scan`, `rollback`, `coverage`, and `webui` of `./dev parity`. `parity all` also runs on PostgreSQL, so don't use it.
- PostgreSQL can only be compared with the last version of the fork. Set the variable for one command: `KOMGA_IMAGE=<its image> ./dev parity read --db postgres`. Differences which SQLite also has between these two versions come from the update, others are bugs.
- `scripts/copy-interop` needs an image with PostgreSQL support and the same migrations. If there are new migrations it can't run.
- Say in the sync log that PostgreSQL was not compared. Once the fork has the release and its image is published, set `FORK_COMMIT` and `KOMGA_IMAGE`, look at its changes with `range-diff`, and do steps 5 and 6 for PostgreSQL. If a migration of the fork is not the same as the one written here, and this version was already used, keep the one from here and talk to the owner: both servers can't use the same database then.

## Unmodified copies

Never edit these here. Adaptations belong in the build or the server. `./dev upstream-check --update` replaces all but the last one.

| Here | Upstream |
|---|---|
| `webui/komga-webui`, `webui/next-ui` | `komga-webui`, `next-ui` |
| `crates/db/migrations` | `komga/src/flyway/resources`. The ones for PostgreSQL are from the fork |
| `crates/server/assets/openapi.json` | `komga/docs/openapi.json` |
| `crates/server/assets/embeddedFonts` | `komga/src/main/resources/embeddedFonts`. New files must be added to the list in `crates/server/src/api/rest/fonts.rs`, a test checks it |
| `tests/fixtures` | `komga/src/test/resources` |
| `crates/media/assets/tika-mimetypes.xml` | From the sources of `tika-core`, Apache License 2.0, see below |

```
. ./upstream.env
curl -fsSLo target-tika.jar https://repo1.maven.org/maven2/org/apache/tika/tika-core/$TIKA_VERSION/tika-core-$TIKA_VERSION-sources.jar
unzip -p target-tika.jar org/apache/tika/mime/tika-mimetypes.xml > crates/media/assets/tika-mimetypes.xml && rm target-tika.jar
```

## Sync log

| Date | From | To | Notes |
|---|---|---|---|
| 2026-12-25 | | `83356fe9` (1.30.3) | Initial port |

## Source map

Paths are relative to `komga/src`. The Rust column is a path in this repository, `n/a: reason` when there is nothing to port, or `TODO`.

| Kotlin | Rust |
|---|---|
| `flyway/kotlin/db/migration/sqlite/V20200810154730__thumbnails_part_2.kt` | `crates/db/src/migrate/kotlin.rs` |
| `flyway/kotlin/db/migration/sqlite/V20200820150923__metadata_fields_part_2.kt` | `crates/db/src/migrate/kotlin.rs` |
| `flyway/kotlin/db/migration/sqlite/V20210624165023__missing_series_metadata.kt` | `crates/db/src/migrate/kotlin.rs` |
| `flyway/kotlin/db/migration/sqlite/V20230801104436__fix_incorrect_language_codes.kt` | `crates/db/src/migrate/kotlin.rs` |
| `flyway/kotlin/db/migration/sqlite/V20240422132621__fix_read_progress_locators.kt` | `crates/db/src/migrate/kotlin.rs` |
| `main/kotlin/org/gotson/komga/Application.kt` | `crates/server/src/main.rs` |
| `main/kotlin/org/gotson/komga/application/events/AsynchronousSpringEventsConfig.kt` | n/a: subscribers have their own queue, see `crates/service/src/events.rs` |
| `main/kotlin/org/gotson/komga/application/query/BuildPage.kt` | `crates/core/src/page.rs` |
| `main/kotlin/org/gotson/komga/application/query/PageableExtension.kt` | `crates/db/src/connection.rs` |
| `main/kotlin/org/gotson/komga/application/query/PageResponse.kt` | `crates/server/src/web/json.rs` |
| `main/kotlin/org/gotson/komga/application/query/PageResult.kt` | `crates/core/src/page.rs` |
| `main/kotlin/org/gotson/komga/application/query/UnpagedSorted.kt` | `crates/core/src/page.rs` |
| `main/kotlin/org/gotson/komga/application/scheduler/LibraryScanScheduler.kt` | `crates/service/src/library_scan_scheduler.rs` |
| `main/kotlin/org/gotson/komga/application/tasks/Task.kt` | `crates/core/src/task.rs` |
| `main/kotlin/org/gotson/komga/application/tasks/TaskAddedEvent.kt` | `crates/service/src/task_emitter.rs` |
| `main/kotlin/org/gotson/komga/application/tasks/TaskEmitter.kt` | `crates/service/src/task_emitter.rs` |
| `main/kotlin/org/gotson/komga/application/tasks/TaskHandler.kt` | `crates/service/src/task_handler.rs` |
| `main/kotlin/org/gotson/komga/application/tasks/TaskProcessor.kt` | `crates/service/src/task_processor.rs` |
| `main/kotlin/org/gotson/komga/application/tasks/TasksRepository.kt` | n/a: interface with a single implementation |
| `main/kotlin/org/gotson/komga/domain/model/AgeRestriction.kt` | `crates/core/src/model/user.rs` |
| `main/kotlin/org/gotson/komga/domain/model/AlternateTitle.kt` | `crates/core/src/model/metadata.rs` |
| `main/kotlin/org/gotson/komga/domain/model/ApiKey.kt` | `crates/core/src/model/user.rs` |
| `main/kotlin/org/gotson/komga/domain/model/Auditable.kt` | n/a: dates are fields of each entity |
| `main/kotlin/org/gotson/komga/domain/model/AuthenticationActivity.kt` | `crates/core/src/model/user.rs` |
| `main/kotlin/org/gotson/komga/domain/model/Author.kt` | `crates/core/src/model/metadata.rs` |
| `main/kotlin/org/gotson/komga/domain/model/BCP47TagValidator.kt` | `crates/core/src/bcp47.rs` |
| `main/kotlin/org/gotson/komga/domain/model/Book.kt` | `crates/core/src/model/book.rs` |
| `main/kotlin/org/gotson/komga/domain/model/BookAction.kt` | `crates/core/src/model/book.rs` |
| `main/kotlin/org/gotson/komga/domain/model/BookMetadata.kt` | `crates/core/src/model/metadata.rs` |
| `main/kotlin/org/gotson/komga/domain/model/BookMetadataAggregation.kt` | `crates/core/src/model/metadata.rs` |
| `main/kotlin/org/gotson/komga/domain/model/BookMetadataPatch.kt` | `crates/core/src/model/metadata.rs` |
| `main/kotlin/org/gotson/komga/domain/model/BookPage.kt` | `crates/core/src/model/media.rs` |
| `main/kotlin/org/gotson/komga/domain/model/BookPageNumbered.kt` | `crates/core/src/model/media.rs` |
| `main/kotlin/org/gotson/komga/domain/model/BookProjection.kt` | `crates/core/src/model/book.rs` |
| `main/kotlin/org/gotson/komga/domain/model/BookProjectionProfiles.kt` | `crates/core/src/model/book.rs` |
| `main/kotlin/org/gotson/komga/domain/model/BookSearch.kt` | `crates/core/src/search.rs` |
| `main/kotlin/org/gotson/komga/domain/model/BookWithMedia.kt` | `crates/core/src/model/book.rs` |
| `main/kotlin/org/gotson/komga/domain/model/ContentRestrictions.kt` | `crates/core/src/model/user.rs` |
| `main/kotlin/org/gotson/komga/domain/model/CopyMode.kt` | `crates/core/src/model/book.rs` |
| `main/kotlin/org/gotson/komga/domain/model/Dimension.kt` | `crates/core/src/model/media.rs` |
| `main/kotlin/org/gotson/komga/domain/model/DomainEvent.kt` | `crates/core/src/event.rs` |
| `main/kotlin/org/gotson/komga/domain/model/EpubTocEntry.kt` | `crates/core/src/model/media.rs` |
| `main/kotlin/org/gotson/komga/domain/model/Exceptions.kt` | `crates/core/src/error.rs` |
| `main/kotlin/org/gotson/komga/domain/model/FilterBy.kt` | `crates/core/src/model/filter_by.rs` |
| `main/kotlin/org/gotson/komga/domain/model/HistoricalEvent.kt` | `crates/core/src/model/history.rs` |
| `main/kotlin/org/gotson/komga/domain/model/KomgaSyncToken.kt` | `crates/core/src/model/sync.rs` |
| `main/kotlin/org/gotson/komga/domain/model/KomgaUser.kt` | `crates/core/src/model/user.rs` |
| `main/kotlin/org/gotson/komga/domain/model/Library.kt` | `crates/core/src/model/library.rs` |
| `main/kotlin/org/gotson/komga/domain/model/MarkSelectedPreference.kt` | `crates/core/src/model/thumbnail.rs` |
| `main/kotlin/org/gotson/komga/domain/model/Media.kt` | `crates/core/src/model/media.rs` |
| `main/kotlin/org/gotson/komga/domain/model/MediaContainerEntry.kt` | `crates/core/src/model/media.rs` |
| `main/kotlin/org/gotson/komga/domain/model/MediaExtension.kt` | `crates/core/src/model/media.rs` |
| `main/kotlin/org/gotson/komga/domain/model/MediaFile.kt` | `crates/core/src/model/media.rs` |
| `main/kotlin/org/gotson/komga/domain/model/MediaProfile.kt` | `crates/core/src/model/media.rs` |
| `main/kotlin/org/gotson/komga/domain/model/MediaType.kt` | `crates/core/src/model/media.rs` |
| `main/kotlin/org/gotson/komga/domain/model/MetadataPatchTarget.kt` | `crates/core/src/model/metadata.rs` |
| `main/kotlin/org/gotson/komga/domain/model/NotableEntity.kt` | `crates/core/src/model/metadata.rs` |
| `main/kotlin/org/gotson/komga/domain/model/PageHash.kt` | `crates/core/src/model/media.rs` |
| `main/kotlin/org/gotson/komga/domain/model/PageHashKnown.kt` | `crates/core/src/model/media.rs` |
| `main/kotlin/org/gotson/komga/domain/model/PageHashMatch.kt` | `crates/core/src/model/media.rs` |
| `main/kotlin/org/gotson/komga/domain/model/PageHashUnknown.kt` | `crates/core/src/model/media.rs` |
| `main/kotlin/org/gotson/komga/domain/model/R2Device.kt` | `crates/core/src/model/progress.rs` |
| `main/kotlin/org/gotson/komga/domain/model/R2Locator.kt` | `crates/core/src/model/progress.rs` |
| `main/kotlin/org/gotson/komga/domain/model/R2Progression.kt` | `crates/core/src/model/progress.rs` |
| `main/kotlin/org/gotson/komga/domain/model/ReadList.kt` | `crates/core/src/model/collection.rs` |
| `main/kotlin/org/gotson/komga/domain/model/ReadListRequest.kt` | `crates/core/src/model/collection.rs` |
| `main/kotlin/org/gotson/komga/domain/model/ReadProgress.kt` | `crates/core/src/model/progress.rs` |
| `main/kotlin/org/gotson/komga/domain/model/ReadStatus.kt` | `crates/core/src/model/progress.rs` |
| `main/kotlin/org/gotson/komga/domain/model/ScanResult.kt` | `crates/core/src/model/series.rs` |
| `main/kotlin/org/gotson/komga/domain/model/SearchCondition.kt` | `crates/core/src/search.rs` |
| `main/kotlin/org/gotson/komga/domain/model/SearchContext.kt` | `crates/core/src/search.rs` |
| `main/kotlin/org/gotson/komga/domain/model/SearchField.kt` | `crates/core/src/search.rs` |
| `main/kotlin/org/gotson/komga/domain/model/SearchOperator.kt` | `crates/core/src/search.rs` |
| `main/kotlin/org/gotson/komga/domain/model/Series.kt` | `crates/core/src/model/series.rs` |
| `main/kotlin/org/gotson/komga/domain/model/SeriesCollection.kt` | `crates/core/src/model/collection.rs` |
| `main/kotlin/org/gotson/komga/domain/model/SeriesMetadata.kt` | `crates/core/src/model/metadata.rs` |
| `main/kotlin/org/gotson/komga/domain/model/SeriesMetadataPatch.kt` | `crates/core/src/model/metadata.rs` |
| `main/kotlin/org/gotson/komga/domain/model/SeriesSearch.kt` | `crates/core/src/search.rs` |
| `main/kotlin/org/gotson/komga/domain/model/Sidecar.kt` | `crates/core/src/model/series.rs` |
| `main/kotlin/org/gotson/komga/domain/model/SyncPoint.kt` | `crates/core/src/model/sync.rs` |
| `main/kotlin/org/gotson/komga/domain/model/ThumbnailBook.kt` | `crates/core/src/model/thumbnail.rs` |
| `main/kotlin/org/gotson/komga/domain/model/ThumbnailReadList.kt` | `crates/core/src/model/thumbnail.rs` |
| `main/kotlin/org/gotson/komga/domain/model/ThumbnailSeries.kt` | `crates/core/src/model/thumbnail.rs` |
| `main/kotlin/org/gotson/komga/domain/model/ThumbnailSeriesCollection.kt` | `crates/core/src/model/thumbnail.rs` |
| `main/kotlin/org/gotson/komga/domain/model/ThumbnailSize.kt` | `crates/core/src/model/thumbnail.rs` |
| `main/kotlin/org/gotson/komga/domain/model/TransientBook.kt` | `crates/core/src/model/book.rs` |
| `main/kotlin/org/gotson/komga/domain/model/TypedBytes.kt` | `crates/core/src/model/media.rs` |
| `main/kotlin/org/gotson/komga/domain/model/UserRoles.kt` | `crates/core/src/model/user.rs` |
| `main/kotlin/org/gotson/komga/domain/model/WebLink.kt` | `crates/core/src/model/metadata.rs` |
| `main/kotlin/org/gotson/komga/domain/persistence/AuthenticationActivityRepository.kt` | n/a: interface with a single implementation |
| `main/kotlin/org/gotson/komga/domain/persistence/BookMetadataAggregationRepository.kt` | n/a: interface with a single implementation |
| `main/kotlin/org/gotson/komga/domain/persistence/BookMetadataRepository.kt` | n/a: interface with a single implementation |
| `main/kotlin/org/gotson/komga/domain/persistence/BookProjectionRepository.kt` | n/a: interface with a single implementation |
| `main/kotlin/org/gotson/komga/domain/persistence/BookRepository.kt` | n/a: interface with a single implementation |
| `main/kotlin/org/gotson/komga/domain/persistence/HistoricalEventRepository.kt` | n/a: interface with a single implementation |
| `main/kotlin/org/gotson/komga/domain/persistence/KomgaUserRepository.kt` | n/a: interface with a single implementation |
| `main/kotlin/org/gotson/komga/domain/persistence/LibraryRepository.kt` | n/a: interface with a single implementation |
| `main/kotlin/org/gotson/komga/domain/persistence/MediaRepository.kt` | n/a: interface with a single implementation |
| `main/kotlin/org/gotson/komga/domain/persistence/PageHashRepository.kt` | n/a: interface with a single implementation |
| `main/kotlin/org/gotson/komga/domain/persistence/ReadListRepository.kt` | n/a: interface with a single implementation |
| `main/kotlin/org/gotson/komga/domain/persistence/ReadListRequestRepository.kt` | n/a: interface with a single implementation |
| `main/kotlin/org/gotson/komga/domain/persistence/ReadProgressRepository.kt` | n/a: interface with a single implementation |
| `main/kotlin/org/gotson/komga/domain/persistence/ReferentialRepository.kt` | n/a: interface with a single implementation |
| `main/kotlin/org/gotson/komga/domain/persistence/SeriesCollectionRepository.kt` | n/a: interface with a single implementation |
| `main/kotlin/org/gotson/komga/domain/persistence/SeriesMetadataRepository.kt` | n/a: interface with a single implementation |
| `main/kotlin/org/gotson/komga/domain/persistence/SeriesRepository.kt` | n/a: interface with a single implementation |
| `main/kotlin/org/gotson/komga/domain/persistence/SidecarRepository.kt` | n/a: interface with a single implementation |
| `main/kotlin/org/gotson/komga/domain/persistence/SyncPointRepository.kt` | n/a: interface with a single implementation |
| `main/kotlin/org/gotson/komga/domain/persistence/ThumbnailBookRepository.kt` | n/a: interface with a single implementation |
| `main/kotlin/org/gotson/komga/domain/persistence/ThumbnailReadListRepository.kt` | n/a: interface with a single implementation |
| `main/kotlin/org/gotson/komga/domain/persistence/ThumbnailSeriesCollectionRepository.kt` | n/a: interface with a single implementation |
| `main/kotlin/org/gotson/komga/domain/persistence/ThumbnailSeriesRepository.kt` | n/a: interface with a single implementation |
| `main/kotlin/org/gotson/komga/domain/persistence/TransientBookRepository.kt` | n/a: interface with a single implementation |
| `main/kotlin/org/gotson/komga/domain/service/BookAnalyzer.kt` | `crates/service/src/book_analyzer.rs` |
| `main/kotlin/org/gotson/komga/domain/service/BookConverter.kt` | `crates/service/src/book_converter.rs`, `crates/service/src/book_archive.rs` |
| `main/kotlin/org/gotson/komga/domain/service/BookImporter.kt` | `crates/service/src/book_importer.rs` |
| `main/kotlin/org/gotson/komga/domain/service/BookLifecycle.kt` | `crates/service/src/book_lifecycle.rs` |
| `main/kotlin/org/gotson/komga/domain/service/BookMetadataLifecycle.kt` | `crates/service/src/book_metadata_lifecycle.rs` |
| `main/kotlin/org/gotson/komga/domain/service/BookPageEditor.kt` | `crates/service/src/book_page_editor.rs`, `crates/service/src/book_archive.rs` |
| `main/kotlin/org/gotson/komga/domain/service/FileSystemScanner.kt` | `crates/service/src/file_system_scanner.rs` |
| `main/kotlin/org/gotson/komga/domain/service/KomgaUserLifecycle.kt` | `crates/service/src/komga_user_lifecycle.rs` |
| `main/kotlin/org/gotson/komga/domain/service/LibraryContentLifecycle.kt` | `crates/service/src/library_content_lifecycle.rs` |
| `main/kotlin/org/gotson/komga/domain/service/LibraryLifecycle.kt` | `crates/service/src/library_lifecycle.rs` |
| `main/kotlin/org/gotson/komga/domain/service/LocalArtworkLifecycle.kt` | `crates/service/src/local_artwork_lifecycle.rs` |
| `main/kotlin/org/gotson/komga/domain/service/MetadataAggregator.kt` | `crates/service/src/metadata_aggregator.rs` |
| `main/kotlin/org/gotson/komga/domain/service/MetadataApplier.kt` | `crates/service/src/metadata_applier.rs` |
| `main/kotlin/org/gotson/komga/domain/service/PageHashLifecycle.kt` | `crates/service/src/page_hash_lifecycle.rs` |
| `main/kotlin/org/gotson/komga/domain/service/ReadListLifecycle.kt` | `crates/service/src/read_list_lifecycle.rs` |
| `main/kotlin/org/gotson/komga/domain/service/ReadListMatcher.kt` | `crates/service/src/read_list_matcher.rs` |
| `main/kotlin/org/gotson/komga/domain/service/SeriesCollectionLifecycle.kt` | `crates/service/src/series_collection_lifecycle.rs` |
| `main/kotlin/org/gotson/komga/domain/service/SeriesLifecycle.kt` | `crates/service/src/series_lifecycle.rs` |
| `main/kotlin/org/gotson/komga/domain/service/SeriesMetadataLifecycle.kt` | `crates/service/src/series_metadata_lifecycle.rs` |
| `main/kotlin/org/gotson/komga/domain/service/SyncPointLifecycle.kt` | `crates/service/src/sync_point_lifecycle.rs` |
| `main/kotlin/org/gotson/komga/domain/service/TransientBookLifecycle.kt` | `crates/service/src/transient_book_lifecycle.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/cache/TransientBookCache.kt` | `crates/service/src/transient_book_cache.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/configuration/ConfigurationChecker.kt` | `crates/core/src/config.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/configuration/KomgaProperties.kt` | `crates/core/src/config.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/configuration/KomgaSettingsProvider.kt` | `crates/service/src/settings.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/configuration/SettingChangedEvent.kt` | `crates/service/src/settings.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/configuration/StaticConfiguration.kt` | `crates/service/src/book_analyzer.rs`, `crates/media/src/mediacontainer/pdf_extractor.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/datasource/DataSourcesConfiguration.kt` | `crates/db/src/databases.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/datasource/FlywaySessionsMigrationInitializer.kt` | `crates/db/src/migrate.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/datasource/FlywayTasksMigrationInitializer.kt` | `crates/db/src/migrate.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/datasource/SqliteUdfDataSource.kt` | `crates/db/src/udf.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/hash/Hasher.kt` | `crates/media/src/hash.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/httpexchange/HttpExchangeConfiguration.kt` | n/a: the endpoint `httpexchanges` is left out |
| `main/kotlin/org/gotson/komga/infrastructure/image/ImageAnalyzer.kt` | `crates/media/src/image/analyzer.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/image/ImageConverter.kt` | `crates/media/src/image/converter.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/image/ImageType.kt` | `crates/media/src/image/mod.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/image/MosaicGenerator.kt` | `crates/media/src/image/mosaic.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/jooq/BookSearchHelper.kt` | `crates/db/src/book_search_helper.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/jooq/ContentRestrictionsSearchHelper.kt` | `crates/db/src/sql.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/jooq/KomgaJooqConfiguration.kt` | n/a: `Db` has the connection pools |
| `main/kotlin/org/gotson/komga/infrastructure/jooq/main/AuthenticationActivityDao.kt` | `crates/db/src/dao/authentication_activity.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/jooq/main/BookCommonDao.kt` | `crates/db/src/dao/book_common.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/jooq/main/BookDao.kt` | `crates/db/src/dao/book.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/jooq/main/BookDtoDao.kt` | `crates/db/src/dao/book_dto.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/jooq/main/BookMetadataAggregationDao.kt` | `crates/db/src/dao/book_metadata_aggregation.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/jooq/main/BookMetadataDao.kt` | `crates/db/src/dao/book_metadata.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/jooq/main/BookProjectionDao.kt` | `crates/db/src/dao/book_projection.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/jooq/main/ClientSettingsDtoDao.kt` | `crates/db/src/dao/client_settings.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/jooq/main/HistoricalEventDao.kt` | `crates/db/src/dao/historical_event.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/jooq/main/HistoricalEventDtoDao.kt` | `crates/db/src/dao/historical_event.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/jooq/main/KoboDtoDao.kt` | `crates/db/src/dao/kobo_dto.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/jooq/main/KomgaUserDao.kt` | `crates/db/src/dao/komga_user.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/jooq/main/LibraryDao.kt` | `crates/db/src/dao/library.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/jooq/main/MediaDao.kt` | `crates/db/src/dao/media.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/jooq/main/PageHashDao.kt` | `crates/db/src/dao/page_hash.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/jooq/main/ReadListDao.kt` | `crates/db/src/dao/read_list.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/jooq/main/ReadListRequestDao.kt` | `crates/db/src/dao/read_list_request.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/jooq/main/ReadProgressDao.kt` | `crates/db/src/dao/read_progress.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/jooq/main/ReadProgressDtoDao.kt` | `crates/db/src/dao/read_progress_dto.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/jooq/main/ReferentialDao.kt` | `crates/db/src/dao/referential.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/jooq/main/SeriesCollectionDao.kt` | `crates/db/src/dao/series_collection.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/jooq/main/SeriesDao.kt` | `crates/db/src/dao/series.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/jooq/main/SeriesDtoDao.kt` | `crates/db/src/dao/series_dto.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/jooq/main/SeriesMetadataDao.kt` | `crates/db/src/dao/series_metadata.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/jooq/main/ServerSettingsDao.kt` | `crates/db/src/dao/server_settings.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/jooq/main/SidecarDao.kt` | `crates/db/src/dao/sidecar.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/jooq/main/SyncPointDao.kt` | `crates/db/src/dao/sync_point.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/jooq/main/ThumbnailBookDao.kt` | `crates/db/src/dao/thumbnail.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/jooq/main/ThumbnailReadListDao.kt` | `crates/db/src/dao/thumbnail.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/jooq/main/ThumbnailSeriesCollectionDao.kt` | `crates/db/src/dao/thumbnail.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/jooq/main/ThumbnailSeriesDao.kt` | `crates/db/src/dao/thumbnail.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/jooq/RequiredJoin.kt` | `crates/db/src/required_join.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/jooq/SearchOperatorUtils.kt` | `crates/db/src/search_operator_utils.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/jooq/SeriesSearchHelper.kt` | `crates/db/src/series_search_helper.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/jooq/SplitDslDaoBase.kt` | n/a: the caller chooses the connection |
| `main/kotlin/org/gotson/komga/infrastructure/jooq/tasks/TasksDao.kt` | `crates/db/src/dao/tasks.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/jooq/TempTable.kt` | `crates/db/src/temp_table.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/jooq/Utils.kt` | `crates/db/src/sql.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/kobo/KepubConverter.kt` | `crates/service/src/kepub_converter.rs`, `crates/media/src/kepub_converter.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/kobo/KoboHeaders.kt` | `crates/server/src/web/kobo_proxy.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/kobo/KoboProxy.kt` | `crates/server/src/web/kobo_proxy.rs`, `crates/server/assets/kobo_resources.json` |
| `main/kotlin/org/gotson/komga/infrastructure/kobo/KomgaSyncTokenGenerator.kt` | `crates/service/src/kobo.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/koreader/KoreaderHasher.kt` | `crates/media/src/koreader.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/koreader/KoreaderProgressConverter.kt` | `crates/service/src/koreader.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/koreader/KoreaderUtils.kt` | `crates/service/src/koreader.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/mediacontainer/ContentDetector.kt` | `crates/media/src/mediacontainer/content_detector.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/mediacontainer/divina/DivinaExtractor.kt` | `crates/media/src/mediacontainer/divina.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/mediacontainer/divina/RarExtractor.kt` | `crates/media/src/mediacontainer/rar_extractor.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/mediacontainer/divina/ZipExtractor.kt` | `crates/media/src/mediacontainer/zip_extractor.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/mediacontainer/epub/Epub.kt` | `crates/media/src/mediacontainer/epub/mod.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/mediacontainer/epub/Epub2Nav.kt` | `crates/media/src/mediacontainer/epub/nav.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/mediacontainer/epub/Epub3Nav.kt` | `crates/media/src/mediacontainer/epub/nav.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/mediacontainer/epub/EpubExtractor.kt` | `crates/media/src/mediacontainer/epub/extractor.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/mediacontainer/epub/ManifestItem.kt` | `crates/media/src/mediacontainer/epub/mod.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/mediacontainer/epub/Nav.kt` | `crates/media/src/mediacontainer/epub/nav.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/mediacontainer/epub/Ncx.kt` | `crates/media/src/mediacontainer/epub/nav.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/mediacontainer/epub/Opf.kt` | `crates/media/src/mediacontainer/epub/mod.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/mediacontainer/epub/ResourceContent.kt` | `crates/media/src/mediacontainer/epub/nav.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/mediacontainer/pdf/PdfExtractor.kt` | `crates/media/src/mediacontainer/pdf_extractor.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/mediacontainer/TikaConfiguration.kt` | `crates/media/src/mediacontainer/mime_types.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/metadata/barcode/IsbnBarcodeProvider.kt` | `crates/service/src/metadata/barcode.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/metadata/barcode/IsbnConfiguration.kt` | `crates/core/src/isbn.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/metadata/BookMetadataProvider.kt` | `crates/service/src/metadata/mod.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/metadata/comicrack/ComicInfoProvider.kt` | `crates/service/src/metadata/comicrack/mod.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/metadata/comicrack/dto/AgeRating.kt` | `crates/service/src/metadata/comicrack/dto.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/metadata/comicrack/dto/Book.kt` | `crates/service/src/metadata/comicrack/dto.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/metadata/comicrack/dto/ComicInfo.kt` | `crates/service/src/metadata/comicrack/dto.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/metadata/comicrack/dto/Manga.kt` | `crates/service/src/metadata/comicrack/dto.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/metadata/comicrack/dto/ReadingList.kt` | `crates/service/src/metadata/comicrack/dto.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/metadata/comicrack/dto/YesNo.kt` | `crates/service/src/metadata/comicrack/dto.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/metadata/comicrack/ReadListProvider.kt` | `crates/service/src/metadata/comicrack/read_list.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/metadata/epub/EpubMetadataProvider.kt` | `crates/service/src/metadata/epub.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/metadata/localartwork/LocalArtworkProvider.kt` | `crates/service/src/metadata/local_artwork.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/metadata/MetadataProvider.kt` | `crates/service/src/metadata/mod.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/metadata/mylar/dto/AgeRating.kt` | `crates/service/src/metadata/mylar.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/metadata/mylar/dto/MylarMetadata.kt` | `crates/service/src/metadata/mylar.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/metadata/mylar/dto/Series.kt` | `crates/service/src/metadata/mylar.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/metadata/mylar/dto/Status.kt` | `crates/service/src/metadata/mylar.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/metadata/mylar/MylarSeriesProvider.kt` | `crates/service/src/metadata/mylar.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/metadata/oneshot/OneShotSeriesProvider.kt` | `crates/service/src/metadata/oneshot.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/metadata/SeriesMetadataFromBookProvider.kt` | `crates/service/src/metadata/mod.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/metadata/SeriesMetadataProvider.kt` | `crates/service/src/metadata/mod.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/openapi/AuthorsAsQueryParam.kt` | n/a: only for the generated API description, which is copied |
| `main/kotlin/org/gotson/komga/infrastructure/openapi/InheritanceFlattenerConfiguration.kt` | n/a: only for the generated API description, which is copied |
| `main/kotlin/org/gotson/komga/infrastructure/openapi/OpenApiConfiguration.kt` | `crates/server/src/mvc/openapi.rs`, `crates/server/assets/openapi.json` |
| `main/kotlin/org/gotson/komga/infrastructure/openapi/PageableAnnotations.kt` | n/a: only for the generated API description, which is copied |
| `main/kotlin/org/gotson/komga/infrastructure/search/LuceneAsyncCommitter.kt` | `crates/search/src/index.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/search/LuceneCommitter.kt` | n/a: there is a single implementation |
| `main/kotlin/org/gotson/komga/infrastructure/search/LuceneConfiguration.kt` | `crates/search/src/index.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/search/LuceneEntity.kt` | `crates/search/src/entity.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/search/LuceneHelper.kt` | `crates/search/src/index.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/search/LuceneSyncCommitter.kt` | n/a: tests call `SearchIndex::commit` |
| `main/kotlin/org/gotson/komga/infrastructure/search/MultiLingualAnalyzer.kt` | `crates/search/src/analysis.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/search/MultiLingualNGramAnalyzer.kt` | `crates/search/src/analysis.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/search/SearchIndexLifecycle.kt` | `crates/service/src/search_index_lifecycle.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/search/Utils.kt` | n/a: searchers are released automatically |
| `main/kotlin/org/gotson/komga/infrastructure/security/apikey/ApiKeyAuthenticationFilter.kt` | `crates/server/src/web/authentication.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/security/apikey/ApiKeyAuthenticationProvider.kt` | `crates/server/src/web/authentication.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/security/apikey/ApiKeyAuthenticationToken.kt` | n/a: only for Spring Security |
| `main/kotlin/org/gotson/komga/infrastructure/security/apikey/ApiKeyGenerator.kt` | `crates/service/src/komga_user_lifecycle.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/security/apikey/HeaderApiKeyAuthenticationConverter.kt` | `crates/server/src/web/authentication.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/security/apikey/UriRegexApiKeyAuthenticationConverter.kt` | `crates/server/src/web/authentication.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/security/CorsConfiguration.kt` | `crates/server/src/web/filters.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/security/KomgaPrincipal.kt` | `crates/server/src/web/security.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/security/KomgaUserDetailsService.kt` | `crates/server/src/web/authentication.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/security/LoginListener.kt` | `crates/server/src/web/authentication.rs`, `crates/service/src/authentication_activity.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/security/oauth2/GithubOAuth2UserService.kt` | `crates/server/src/web/oauth2.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/security/oauth2/KomgaOAuth2UserServiceConfiguration.kt` | `crates/server/src/web/oauth2.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/security/OpdsAuthenticationEntryPoint.kt` | `crates/server/src/api/opds/opds_generator.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/security/PasswordEncoderConfiguration.kt` | `crates/service/src/password_encoder.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/security/SecurityConfiguration.kt` | `crates/server/src/web/security.rs`, `authentication.rs`, `remember_me.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/security/TokenEncoder.kt` | `crates/service/src/password_encoder.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/security/UserAgentWebAuthenticationDetails.kt` | `crates/server/src/web/authentication.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/security/UserAgentWebAuthenticationDetailsSource.kt` | `crates/server/src/web/authentication.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/session/CaffeineSessionConfiguration.kt` | `crates/db/src/databases.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/session/JdbcSessionConfiguration.kt` | `crates/service/src/session_repository.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/session/SessionConfiguration.kt` | `crates/server/src/web/cookies.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/session/SessionListener.kt` | n/a: only logs the ids of sessions, which are secrets |
| `main/kotlin/org/gotson/komga/infrastructure/session/SmartHttpSessionIdResolver.kt` | `crates/server/src/web/authentication.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/sidecar/SidecarBookConsumer.kt` | `crates/service/src/file_system_scanner.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/sidecar/SidecarSeriesConsumer.kt` | `crates/service/src/file_system_scanner.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/transaction/TransactionConfiguration.kt` | n/a: `Db::begin` starts transactions |
| `main/kotlin/org/gotson/komga/infrastructure/unicode/Collators.kt` | `crates/db/src/udf.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/util/TempDirectoryChecker.kt` | `crates/service/src/temp_directory_checker.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/util/ZipFileUtils.kt` | `crates/media/src/zip_file.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/validation/BCP47.kt` | `crates/server/src/web/validation.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/validation/Blank.kt` | `crates/server/src/web/validation.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/validation/NullOrBlankOrBCP47.kt` | `crates/server/src/web/validation.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/validation/NullOrBlankOrISBN.kt` | `crates/server/src/web/validation.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/validation/NullOrNotBlank.kt` | `crates/server/src/web/validation.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/validation/NullOrNotEmpty.kt` | `crates/server/src/web/validation.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/web/Authors.kt` | `crates/server/src/web/params.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/web/AuthorsHandlerMethodArgumentResolver.kt` | `crates/server/src/web/params.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/web/BracketParamsFilterConfiguration.kt` | `crates/server/src/web/params.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/web/BracketParamsRequestWrapper.kt` | `crates/server/src/web/params.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/web/DelimitedPair.kt` | `crates/server/src/web/params.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/web/DelimitedPairHandlerMethodArgumentResolver.kt` | `crates/server/src/web/params.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/web/EtagFilterConfiguration.kt` | `crates/server/src/web/filters.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/web/KoboMissingPortFilter.kt` | `crates/server/src/web/request.rs`, `crates/server/src/web/filters.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/web/KoboMissingPortFilterConfiguration.kt` | `crates/server/src/web/filters.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/web/RequestLoggingFilterConfig.kt` | `crates/server/src/web/filters.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/web/Utils.kt` | `crates/server/src/web/response.rs`, `crates/core/src/url.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/web/WebMvcConfiguration.kt` | `crates/server/src/mvc/resources.rs`, `crates/server/src/web/filters.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/web/WebServerConfiguration.kt` | `crates/server/src/state.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/web/WebServerEffectiveSettings.kt` | `crates/server/src/state.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/xml/MappingJackson2XmlHttpMessageConverterConfiguration.kt` | `crates/server/src/api/opds/v1/dto.rs` |
| `main/kotlin/org/gotson/komga/infrastructure/xml/NamespaceXmlFactory.kt` | `crates/server/src/api/opds/v1/dto.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/CommonBookController.kt` | `crates/server/src/api/common_book.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/ContentRestrictionChecker.kt` | `crates/server/src/api/content_restriction_checker.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/dto/Constants.kt` | `crates/server/src/api/dto.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/dto/OpdsLinkRel.kt` | `crates/server/src/api/dto.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/dto/WepPub.kt` | `crates/server/src/api/dto.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/kobo/dto/AmountDto.kt` | `crates/core/src/dto/kobo.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/kobo/dto/AuthDto.kt` | `crates/core/src/dto/kobo.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/kobo/dto/BookEntitlementContainerDto.kt` | `crates/core/src/dto/kobo.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/kobo/dto/BookEntitlementDto.kt` | `crates/core/src/dto/kobo.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/kobo/dto/BookmarkDto.kt` | `crates/core/src/dto/kobo.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/kobo/dto/ContributorDto.kt` | `crates/core/src/dto/kobo.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/kobo/dto/DownloadUrlDto.kt` | `crates/core/src/dto/kobo.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/kobo/dto/FormatDto.kt` | `crates/core/src/dto/kobo.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/kobo/dto/KoboBookMetadataDto.kt` | `crates/core/src/dto/kobo.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/kobo/dto/KoboSeriesDto.kt` | `crates/core/src/dto/kobo.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/kobo/dto/LocationDto.kt` | `crates/core/src/dto/kobo.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/kobo/dto/PeriodDto.kt` | `crates/core/src/dto/kobo.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/kobo/dto/PublisherDto.kt` | `crates/core/src/dto/kobo.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/kobo/dto/ReadingStateDto.kt` | `crates/core/src/dto/kobo.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/kobo/dto/ReadingStateStateUpdateDto.kt` | `crates/core/src/dto/kobo.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/kobo/dto/ReadingStateUpdateResultDto.kt` | `crates/core/src/dto/kobo.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/kobo/dto/ResourcesDto.kt` | `crates/core/src/dto/kobo.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/kobo/dto/ResultDto.kt` | `crates/core/src/dto/kobo.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/kobo/dto/StatisticsDto.kt` | `crates/core/src/dto/kobo.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/kobo/dto/StatusDto.kt` | `crates/core/src/dto/kobo.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/kobo/dto/StatusInfoDto.kt` | `crates/core/src/dto/kobo.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/kobo/dto/SyncResultDto.kt` | `crates/core/src/dto/kobo.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/kobo/dto/TagDto.kt` | `crates/core/src/dto/kobo.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/kobo/dto/TagItemDto.kt` | `crates/core/src/dto/kobo.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/kobo/dto/TagTypeDto.kt` | `crates/core/src/dto/kobo.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/kobo/dto/TestsDto.kt` | `crates/core/src/dto/kobo.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/kobo/KoboController.kt` | `crates/server/src/api/kobo.rs`, `crates/service/src/sync_point_lifecycle.rs`, `crates/service/src/kepub_cache.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/kobo/persistence/KoboDtoRepository.kt` | n/a: interface with a single implementation |
| `main/kotlin/org/gotson/komga/interfaces/api/kosync/dto/DocumentProgressDto.kt` | `crates/server/src/api/kosync.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/kosync/dto/UserAuthenticationDto.kt` | `crates/server/src/api/kosync.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/kosync/KoreaderSyncController.kt` | `crates/server/src/api/kosync.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/opds/OpdsCommonController.kt` | `crates/server/src/api/opds/opds_common.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/opds/v1/dto/OpdsAuthor.kt` | `crates/server/src/api/opds/v1/dto.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/opds/v1/dto/OpdsEntry.kt` | `crates/server/src/api/opds/v1/dto.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/opds/v1/dto/OpdsFeed.kt` | `crates/server/src/api/opds/v1/dto.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/opds/v1/dto/OpdsLink.kt` | `crates/server/src/api/opds/v1/dto.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/opds/v1/dto/OpenSearchDescription.kt` | `crates/server/src/api/opds/v1/dto.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/opds/v1/dto/XmlNamespaces.kt` | `crates/server/src/api/opds/v1/dto.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/opds/v1/OpdsController.kt` | `crates/server/src/api/opds/v1/opds.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/opds/v2/dto/Opds2Dto.kt` | `crates/server/src/api/opds/v2/dto.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/opds/v2/dto/OpdsAuthDto.kt` | `crates/server/src/api/opds/opds_generator.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/opds/v2/Opds2Controller.kt` | `crates/server/src/api/opds/v2/opds2.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/OpdsGenerator.kt` | `crates/server/src/api/web_pub_generator.rs`, `crates/server/src/api/opds/opds_generator.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/persistence/BookDtoRepository.kt` | n/a: interface with a single implementation |
| `main/kotlin/org/gotson/komga/interfaces/api/persistence/HistoricalEventDtoRepository.kt` | n/a: interface with a single implementation |
| `main/kotlin/org/gotson/komga/interfaces/api/persistence/ReadProgressDtoRepository.kt` | n/a: interface with a single implementation |
| `main/kotlin/org/gotson/komga/interfaces/api/persistence/SeriesDtoRepository.kt` | n/a: interface with a single implementation |
| `main/kotlin/org/gotson/komga/interfaces/api/rest/AnnouncementController.kt` | `crates/server/src/api/rest/announcement.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/rest/BookController.kt` | `crates/server/src/api/rest/book.rs`, `crates/server/src/api/rest/book_import.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/rest/ClaimController.kt` | `crates/server/src/api/rest/claim.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/rest/ClientSettingsController.kt` | `crates/server/src/api/rest/client_settings.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/rest/dto/AlternateTitleDto.kt` | `crates/core/src/dto/mod.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/rest/dto/AlternateTitleUpdateDto.kt` | `crates/server/src/api/rest/dto/series.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/rest/dto/ApiKeyDto.kt` | `crates/server/src/api/rest/user.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/rest/dto/ApiKeyRequestDto.kt` | `crates/server/src/api/rest/user.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/rest/dto/AuthenticationActivityDto.kt` | `crates/server/src/api/rest/user.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/rest/dto/AuthorDto.kt` | `crates/core/src/dto/mod.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/rest/dto/BookDto.kt` | `crates/core/src/dto/book.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/rest/dto/BookImportBatchDto.kt` | `crates/server/src/api/rest/dto/book.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/rest/dto/BookMetadataUpdateDto.kt` | `crates/server/src/api/rest/dto/book.rs`, `crates/server/src/api/rest/dto/metadata.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/rest/dto/ClientSettingDto.kt` | `crates/server/src/api/rest/client_settings.rs`, `crates/db/src/dao/client_settings.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/rest/dto/CollectionCreationDto.kt` | `crates/server/src/api/rest/dto/collection.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/rest/dto/CollectionDto.kt` | `crates/core/src/dto/collection.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/rest/dto/CollectionUpdateDto.kt` | `crates/server/src/api/rest/dto/collection.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/rest/dto/GithubReleaseDto.kt` | `crates/server/src/api/rest/release.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/rest/dto/GroupCountDto.kt` | `crates/core/src/dto/mod.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/rest/dto/HistoricalEventDto.kt` | `crates/server/src/api/rest/historical_event.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/rest/dto/JsonFeedDto.kt` | `crates/server/src/api/rest/announcement.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/rest/dto/LibraryCreationDto.kt` | `crates/server/src/api/rest/dto/library.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/rest/dto/LibraryDto.kt` | `crates/server/src/api/rest/dto/library.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/rest/dto/LibraryUpdateDto.kt` | `crates/server/src/api/rest/dto/library.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/rest/dto/NotableEntityDto.kt` | `crates/core/src/dto/mod.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/rest/dto/PageDto.kt` | `crates/server/src/api/rest/dto/book.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/rest/dto/PageHashCreationDto.kt` | `crates/server/src/api/rest/dto/page_hash.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/rest/dto/PageHashKnownDto.kt` | `crates/server/src/api/rest/dto/page_hash.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/rest/dto/PageHashMatchDto.kt` | `crates/server/src/api/rest/dto/page_hash.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/rest/dto/PageHashUnknownDto.kt` | `crates/server/src/api/rest/dto/page_hash.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/rest/dto/PasswordUpdateDto.kt` | `crates/server/src/api/rest/user.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/rest/dto/R2Positions.kt` | `crates/server/src/api/rest/dto/book.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/rest/dto/ReadListCreationDto.kt` | `crates/server/src/api/rest/dto/read_list.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/rest/dto/ReadListDto.kt` | `crates/core/src/dto/collection.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/rest/dto/ReadListRequestMatchDto.kt` | `crates/server/src/api/rest/dto/read_list.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/rest/dto/ReadListUpdateDto.kt` | `crates/server/src/api/rest/dto/read_list.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/rest/dto/ReadProgressUpdateDto.kt` | `crates/server/src/api/rest/dto/book.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/rest/dto/ReleaseDto.kt` | `crates/server/src/api/rest/release.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/rest/dto/ScanIntervalDto.kt` | `crates/core/src/model/library.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/rest/dto/SeriesCoverDto.kt` | `crates/core/src/model/library.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/rest/dto/SeriesDto.kt` | `crates/core/src/dto/series.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/rest/dto/SeriesMetadataUpdateDto.kt` | `crates/server/src/api/rest/dto/series.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/rest/dto/SettingsDto.kt` | `crates/server/src/api/rest/settings.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/rest/dto/SettingsUpdateDto.kt` | `crates/server/src/api/rest/settings.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/rest/dto/TachiyomiReadProgressDto.kt` | `crates/core/src/dto/read_progress.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/rest/dto/TachiyomiReadProgressUpdateDto.kt` | `crates/server/src/api/rest/dto/series.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/rest/dto/TachiyomiReadProgressV2Dto.kt` | `crates/core/src/dto/read_progress.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/rest/dto/ThumbnailBookDto.kt` | `crates/server/src/api/rest/dto/thumbnail.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/rest/dto/ThumbnailReadListDto.kt` | `crates/server/src/api/rest/dto/thumbnail.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/rest/dto/ThumbnailSeriesCollectionDto.kt` | `crates/server/src/api/rest/dto/thumbnail.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/rest/dto/ThumbnailSeriesDto.kt` | `crates/server/src/api/rest/dto/thumbnail.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/rest/dto/ThumbnailSizeDto.kt` | `crates/core/src/model/thumbnail.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/rest/dto/UserCreationDto.kt` | `crates/server/src/api/rest/user.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/rest/dto/UserDto.kt` | `crates/server/src/api/rest/dto/user.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/rest/dto/UserUpdateDto.kt` | `crates/server/src/api/rest/user.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/rest/dto/WebLinkDto.kt` | `crates/core/src/dto/mod.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/rest/ErrorHandlingControllerAdvice.kt` | `crates/server/src/web/error.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/rest/FileSystemController.kt` | `crates/server/src/api/rest/file_system.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/rest/FontsController.kt` | `crates/server/src/api/rest/fonts.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/rest/HistoricalEventController.kt` | `crates/server/src/api/rest/historical_event.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/rest/LibraryController.kt` | `crates/server/src/api/rest/library.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/rest/LoginController.kt` | `crates/server/src/api/rest/login.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/rest/OAuth2Controller.kt` | `crates/server/src/api/rest/oauth2.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/rest/ReadListController.kt` | `crates/server/src/api/rest/read_list.rs` |

| `main/kotlin/org/gotson/komga/interfaces/api/rest/PageHashController.kt` | `crates/server/src/api/rest/page_hash.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/rest/ReferentialV1Controller.kt` | `crates/server/src/api/rest/referential_v1.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/rest/ReferentialV2Controller.kt` | `crates/server/src/api/rest/referential_v2.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/rest/ReleaseController.kt` | `crates/server/src/api/rest/release.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/rest/SeriesCollectionController.kt` | `crates/server/src/api/rest/series_collection.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/rest/SeriesController.kt` | `crates/server/src/api/rest/series.rs`, `crates/server/src/api/search.rs`, `crates/server/src/web/download.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/rest/SettingsController.kt` | `crates/server/src/api/rest/settings.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/rest/SyncPointController.kt` | `crates/server/src/api/rest/sync_point.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/rest/TaskController.kt` | `crates/server/src/api/rest/task.rs` |

| `main/kotlin/org/gotson/komga/interfaces/api/rest/TransientBooksController.kt` | `crates/server/src/api/rest/transient_books.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/rest/UserController.kt` | `crates/server/src/api/rest/user.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/rest/v3/ApiV3ErrorHandlingControllerAdvice.kt` | `crates/server/src/web/error.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/rest/v3/ReferentialV3Controller.kt` | `crates/server/src/api/rest/v3/referential_v3.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/Utils.kt` | `crates/server/src/web/params.rs`, `crates/server/src/web/response.rs` |
| `main/kotlin/org/gotson/komga/interfaces/api/WebPubGenerator.kt` | `crates/server/src/api/web_pub_generator.rs` |
| `main/kotlin/org/gotson/komga/interfaces/apprunner/ListUsersRunner.kt` | `crates/server/src/background.rs` |
| `main/kotlin/org/gotson/komga/interfaces/apprunner/PasswordResetRunner.kt` | `crates/server/src/background.rs` |
| `main/kotlin/org/gotson/komga/interfaces/mvc/IndexController.kt` | `crates/server/src/mvc/index.rs` |
| `main/kotlin/org/gotson/komga/interfaces/mvc/ResourceNotFoundController.kt` | `crates/server/src/mvc/mod.rs` |
| `main/kotlin/org/gotson/komga/interfaces/scheduler/AuthenticationActivityCleanupController.kt` | `crates/service/src/authentication_activity.rs` |
| `main/kotlin/org/gotson/komga/interfaces/scheduler/InitialUserController.kt` | `crates/service/src/initial_users.rs` |
| `main/kotlin/org/gotson/komga/interfaces/scheduler/MetricsPublisherController.kt` | `crates/service/src/metrics_publisher_controller.rs`, `crates/server/src/actuator/metrics.rs` |
| `main/kotlin/org/gotson/komga/interfaces/scheduler/PeriodicScannerController.kt` | `crates/service/src/periodic_scanner_controller.rs` |
| `main/kotlin/org/gotson/komga/interfaces/scheduler/SearchIndexController.kt` | `crates/service/src/search_index_controller.rs` |
| `main/kotlin/org/gotson/komga/interfaces/sse/dto/BookImportSseDto.kt` | `crates/server/src/api/sse.rs` |
| `main/kotlin/org/gotson/komga/interfaces/sse/dto/BookSseDto.kt` | `crates/server/src/api/sse.rs` |
| `main/kotlin/org/gotson/komga/interfaces/sse/dto/CollectionSseDto.kt` | `crates/server/src/api/sse.rs` |
| `main/kotlin/org/gotson/komga/interfaces/sse/dto/LibrarySseDto.kt` | `crates/server/src/api/sse.rs` |
| `main/kotlin/org/gotson/komga/interfaces/sse/dto/ReadListSseDto.kt` | `crates/server/src/api/sse.rs` |
| `main/kotlin/org/gotson/komga/interfaces/sse/dto/ReadProgressSeriesSseDto.kt` | `crates/server/src/api/sse.rs` |
| `main/kotlin/org/gotson/komga/interfaces/sse/dto/ReadProgressSseDto.kt` | `crates/server/src/api/sse.rs` |
| `main/kotlin/org/gotson/komga/interfaces/sse/dto/SeriesSseDto.kt` | `crates/server/src/api/sse.rs` |
| `main/kotlin/org/gotson/komga/interfaces/sse/dto/SessionExpiredDto.kt` | `crates/server/src/api/sse.rs` |
| `main/kotlin/org/gotson/komga/interfaces/sse/dto/TaskQueueSseDto.kt` | `crates/server/src/api/sse.rs` |
| `main/kotlin/org/gotson/komga/interfaces/sse/dto/ThumbnailBookSseDto.kt` | `crates/server/src/api/sse.rs` |
| `main/kotlin/org/gotson/komga/interfaces/sse/dto/ThumbnailReadListSseDto.kt` | `crates/server/src/api/sse.rs` |
| `main/kotlin/org/gotson/komga/interfaces/sse/dto/ThumbnailSeriesCollectionSseDto.kt` | `crates/server/src/api/sse.rs` |
| `main/kotlin/org/gotson/komga/interfaces/sse/dto/ThumbnailSeriesSseDto.kt` | `crates/server/src/api/sse.rs` |
| `main/kotlin/org/gotson/komga/interfaces/sse/SseController.kt` | `crates/server/src/api/sse.rs` |
| `main/kotlin/org/gotson/komga/language/LanguageUtils.kt` | `crates/core/src/language.rs` |

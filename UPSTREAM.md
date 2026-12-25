# Upstream tracking

komga-rs is a Rust port of the [Komga](https://github.com/gotson/komga) server. It follows upstream and adds no features of its own. This file records what the port is based on, and how to update it.

## Baseline

| Source | Commit | Notes |
|---|---|---|
| `gotson/komga` `master` | `83356fe962fa6f238ffd1291a963471cfb823ee9` | 2026-12-15, version 1.30.3 |
| `browningluke/komga` `feat/postgresql` | `1a164be73f53f08ec04f211929417242b162e246` | PostgreSQL support, 5 commits on top of the above |

The upstream commit is 5 commits after the `1.30.3` tag. They only touch documentation, web UI dependencies, and one next-ui fix (`4c6f8666`).

The git tag `upstream-1.30.3` in this repository marks the first version of the port that completed this baseline.

## How to update

"Pull in the latest changes of Komga" means: from the `gotson/komga` commit above, to the latest upstream release tag. Unreleased commits on `master` are only included when asked for.

1. Clone the PostgreSQL fork to `.work/reference` if it is missing, add `gotson/komga` as the `upstream` remote, and fetch its tags.
2. List the range: `git log --reverse <baseline>..<new tag>`. Also check if `feat/postgresql` moved.
3. Go through every commit. Port it using the source map below, or note in the sync log why it does not apply.
4. Replace the unmodified copies listed below. A new SQLite migration needs a PostgreSQL migration with the same version: take it from the fork, or write it.
5. Port new and changed Kotlin tests.
6. Create the files of `crates/db/tests/reference` again from a new database of the new version: the queries are in `crates/db/src/migrate/tests.rs`. Run `scripts/db-interop` and `scripts/copy-interop` with `KOMGA_IMAGE` set to the new version.
7. Run `./dev check`, `./dev upstream-check`, and `./dev parity` against the image of the new Komga version.
8. Update the baseline, `UPSTREAM_COMMIT` in `crates/server/src/actuator/mod.rs`, and the source map, add a sync log entry, and tag `upstream-<version>`.

## Unmodified copies

Never edit these here. Adaptations belong in the build or the server.

| Here | Upstream |
|---|---|
| `webui/komga-webui`, `webui/next-ui` | `komga-webui`, `next-ui` |
| `crates/db/migrations` | `komga/src/flyway/resources` |
| `crates/server/assets/openapi.json` | `komga/docs/openapi.json` |
| `crates/server/assets/embeddedFonts` | `komga/src/main/resources/embeddedFonts`. New files must be added to the list in `crates/server/src/api/rest/fonts.rs`, a test checks it |
| `tests/fixtures` | `komga/src/test/resources` |
| `crates/media/assets/tika-mimetypes.xml` | `org/apache/tika/mime/tika-mimetypes.xml` from the sources of `tika-core` 3.3.2, Apache License 2.0. Use the version in `komga/build.gradle.kts`. Not checked by `./dev upstream-check` |

## Sync log

| Date | From | To | Notes |
|---|---|---|---|
| 2026-12-25 | | `83356fe9` (1.30.3) | Initial port, in progress |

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

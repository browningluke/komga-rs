//! Tasks, serialized with the same JSON as Komga: both servers can read the tasks of the other. Ports `Task.kt`.
use crate::model::{BookMetadataPatchCapability, BookPageNumbered, CopyMode};
use crate::named_enum;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Map, Value};

pub const HIGHEST_PRIORITY: i32 = 8;
pub const HIGH_PRIORITY: i32 = 6;
pub const DEFAULT_PRIORITY: i32 = 4;
pub const LOW_PRIORITY: i32 = 2;
pub const LOWEST_PRIORITY: i32 = 0;

named_enum!(
    /// Entities of the search index.
    LuceneEntity { Book = "Book", Series = "Series", Collection = "Collection", ReadList = "ReadList" }
);

const CLASS_PREFIX: &str = "org.gotson.komga.application.tasks.Task$";

#[derive(Clone, Debug, PartialEq)]
pub struct Task {
    pub kind: TaskKind,
    pub priority: i32,
    /// Only one task per group can run at the same time.
    pub group_id: Option<String>,
}

macro_rules! task_kinds {
    ($($name:ident { $($field:ident: $type:ty),* }),+ $(,)?) => {
        #[derive(Clone, Debug, PartialEq)]
        pub enum TaskKind { $($name { $($field: $type),* }),+ }

        impl TaskKind {
            /// Simple name of the Kotlin class.
            pub fn simple_type(&self) -> &'static str {
                match self { $(TaskKind::$name { .. } => stringify!($name)),+ }
            }

            fn fields(&self) -> serde_json::Result<Map<String, Value>> {
                let mut fields = Map::new();
                match self {
                    $(TaskKind::$name { $($field),* } => {
                        $(fields.insert(camel_case(stringify!($field)), serde_json::to_value($field)?);)*
                    })+
                }
                Ok(fields)
            }

            fn from_fields(simple_type: &str, fields: &mut Map<String, Value>) -> Result<Self, String> {
                match simple_type {
                    $(stringify!($name) => Ok(TaskKind::$name {
                        $($field: take(fields, &camel_case(stringify!($field)))?),*
                    }),)+
                    _ => Err(format!("unknown task: {simple_type}")),
                }
            }
        }
    };
}

// the order of the fields is the order in the JSON
task_kinds! {
    ScanLibrary { library_id: String, scan_deep: bool },
    FindBooksToConvert { library_id: String },
    FindBooksWithMissingPageHash { library_id: String },
    FindDuplicatePagesToDelete { library_id: String },
    EmptyTrash { library_id: String },
    AnalyzeBook { book_id: String },
    GenerateBookThumbnail { book_id: String },
    RefreshBookMetadata { book_id: String, capabilities: Vec<BookMetadataPatchCapability> },
    HashBook { book_id: String },
    HashBookPages { book_id: String },
    HashBookKoreader { book_id: String },
    RefreshSeriesMetadata { series_id: String },
    AggregateSeriesMetadata { series_id: String },
    RefreshBookLocalArtwork { book_id: String },
    RefreshSeriesLocalArtwork { series_id: String },
    ImportBook {
        source_file: String,
        series_id: String,
        copy_mode: CopyMode,
        destination_name: Option<String>,
        upgrade_book_id: Option<String>
    },
    ConvertBook { book_id: String },
    RepairExtension { book_id: String },
    RemoveHashedPages { book_id: String, pages: Vec<BookPageNumbered> },
    RebuildIndex { entities: Option<Vec<LuceneEntity>> },
    UpgradeIndex {},
    DeleteBook { book_id: String },
    DeleteSeries { series_id: String },
    FindBookThumbnailsToRegenerate { for_bigger_result_only: bool },
}

fn camel_case(s: &str) -> String {
    let mut parts = s.split('_');
    let mut result = parts.next().unwrap_or_default().to_string();
    for part in parts {
        result.push_str(&part[..1].to_uppercase());
        result.push_str(&part[1..]);
    }
    result
}

fn take<T: DeserializeOwned>(fields: &mut Map<String, Value>, name: &str) -> Result<T, String> {
    serde_json::from_value(fields.remove(name).unwrap_or_default()).map_err(|e| format!("{name}: {e}"))
}

impl TaskKind {
    pub fn with_priority(self, priority: i32) -> Task {
        // always the series for these, the others need an explicit group
        let group_id = match &self {
            TaskKind::RefreshSeriesMetadata { series_id }
            | TaskKind::AggregateSeriesMetadata { series_id }
            | TaskKind::ImportBook { series_id, .. } => Some(series_id.clone()),
            _ => None,
        };
        Task {
            kind: self,
            priority,
            group_id,
        }
    }

    /// `AnalyzeBook`, `RefreshBookMetadata`, `ConvertBook`, and `RepairExtension` are grouped by series.
    pub fn with_group(self, priority: i32, group_id: impl Into<String>) -> Task {
        Task {
            kind: self,
            priority,
            group_id: Some(group_id.into()),
        }
    }

    pub fn unique_id(&self) -> String {
        use TaskKind::*;
        match self {
            ScanLibrary { library_id, scan_deep } => format!("SCAN_LIBRARY_{library_id}_DEEP_{scan_deep}"),
            FindBooksToConvert { library_id } => format!("FIND_BOOKS_TO_CONVERT_{library_id}"),
            FindBooksWithMissingPageHash { library_id } => format!("FIND_BOOKS_WITH_MISSING_PAGE_HASH_{library_id}"),
            FindDuplicatePagesToDelete { library_id } => format!("FIND_DUPLICATE_PAGES_TO_DELETE_{library_id}"),
            EmptyTrash { library_id } => format!("EMPTY_TRASH_{library_id}"),
            AnalyzeBook { book_id } => format!("ANALYZE_BOOK_{book_id}"),
            GenerateBookThumbnail { book_id } => format!("GENERATE_BOOK_THUMBNAIL_{book_id}"),
            RefreshBookMetadata { book_id, .. } => format!("REFRESH_BOOK_METADATA_{book_id}"),
            HashBook { book_id } => format!("HASH_BOOK_{book_id}"),
            HashBookPages { book_id } => format!("HASH_BOOK_PAGES_{book_id}"),
            HashBookKoreader { book_id } => format!("HASH_BOOK_KOREADER_{book_id}"),
            RefreshSeriesMetadata { series_id } => format!("REFRESH_SERIES_METADATA_{series_id}"),
            AggregateSeriesMetadata { series_id } => format!("AGGREGATE_SERIES_METADATA_{series_id}"),
            RefreshBookLocalArtwork { book_id } => format!("REFRESH_BOOK_LOCAL_ARTWORK_{book_id}"),
            RefreshSeriesLocalArtwork { series_id } => format!("REFRESH_SERIES_LOCAL_ARTWORK_{series_id}"),
            ImportBook {
                series_id, source_file, ..
            } => format!("IMPORT_BOOK_{series_id}_{source_file}"),
            ConvertBook { book_id } => format!("CONVERT_BOOK_{book_id}"),
            RepairExtension { book_id } => format!("REPAIR_EXTENSION_{book_id}"),
            RemoveHashedPages { book_id, .. } => format!("REMOVE_HASHED_PAGES_{book_id}"),
            RebuildIndex { .. } => "REBUILD_INDEX".to_string(),
            UpgradeIndex {} => "UPGRADE_INDEX".to_string(),
            DeleteBook { book_id } => format!("DELETE_BOOK_{book_id}"),
            DeleteSeries { series_id } => format!("DELETE_SERIES_{series_id}"),
            FindBookThumbnailsToRegenerate { .. } => "FIND_BOOK_THUMBNAILS_TO_REGENERATE".to_string(),
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Common {
    priority: i32,
    group_id: Option<String>,
    #[serde(default, skip_deserializing)]
    unique_id: String,
}

impl Task {
    pub fn unique_id(&self) -> String {
        self.kind.unique_id()
    }

    /// Name of the Kotlin class.
    pub fn class_name(&self) -> String {
        format!("{CLASS_PREFIX}{}", self.kind.simple_type())
    }

    pub fn to_json(&self) -> serde_json::Result<String> {
        let common = serde_json::to_value(Common {
            priority: self.priority,
            group_id: self.group_id.clone(),
            unique_id: self.unique_id(),
        })?;
        let mut fields = self.kind.fields()?;
        if let Value::Object(common) = common {
            fields.extend(common);
        }
        serde_json::to_string(&fields)
    }

    pub fn from_json(class_name: &str, json: &str) -> Result<Task, String> {
        let simple_type = class_name
            .strip_prefix(CLASS_PREFIX)
            .ok_or_else(|| format!("unknown task: {class_name}"))?;
        let mut fields: Map<String, Value> = serde_json::from_str(json).map_err(|e| e.to_string())?;
        let kind = TaskKind::from_fields(simple_type, &mut fields)?;
        let common: Common = serde_json::from_value(Value::Object(fields)).map_err(|e| e.to_string())?;
        Ok(Task {
            kind,
            priority: common.priority,
            group_id: common.group_id,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{BookPage, Dimension};

    /// JSON written by the original server.
    #[test]
    fn json_is_the_same_as_upstream() {
        use TaskKind::*;
        let (l, b, s) = (|| "L".to_string(), || "B".to_string(), || "S".to_string());
        let page = |file_name: &str, dimension, file_hash: &str, file_size, page_number| BookPageNumbered {
            page: BookPage {
                file_name: file_name.to_string(),
                media_type: "image/jpeg".to_string(),
                dimension,
                file_hash: file_hash.to_string(),
                file_size,
            },
            page_number,
        };
        let pages = vec![
            page("1.jpg", Some(Dimension { width: 10, height: 20 }), "h", Some(5), 3),
            page("é/2.jpg", None, "", None, 4),
        ];
        let capabilities = vec![
            BookMetadataPatchCapability::Title,
            BookMetadataPatchCapability::ReadLists,
        ];
        let import = ImportBook {
            source_file: "/a/b \"c\".cbz".to_string(),
            series_id: s(),
            copy_mode: CopyMode::Hardlink,
            destination_name: Some("dest".to_string()),
            upgrade_book_id: None,
        };
        let tasks = [
            (
                ScanLibrary {
                    library_id: l(),
                    scan_deep: true,
                }
                .with_priority(4),
                r#"ScanLibrary|{"libraryId":"L","scanDeep":true,"priority":4,"groupId":null,"uniqueId":"SCAN_LIBRARY_L_DEEP_true"}"#,
            ),
            (
                FindBooksToConvert { library_id: l() }.with_priority(4),
                r#"FindBooksToConvert|{"libraryId":"L","priority":4,"groupId":null,"uniqueId":"FIND_BOOKS_TO_CONVERT_L"}"#,
            ),
            (
                FindBooksWithMissingPageHash { library_id: l() }.with_priority(4),
                r#"FindBooksWithMissingPageHash|{"libraryId":"L","priority":4,"groupId":null,"uniqueId":"FIND_BOOKS_WITH_MISSING_PAGE_HASH_L"}"#,
            ),
            (
                FindDuplicatePagesToDelete { library_id: l() }.with_priority(4),
                r#"FindDuplicatePagesToDelete|{"libraryId":"L","priority":4,"groupId":null,"uniqueId":"FIND_DUPLICATE_PAGES_TO_DELETE_L"}"#,
            ),
            (
                EmptyTrash { library_id: l() }.with_priority(4),
                r#"EmptyTrash|{"libraryId":"L","priority":4,"groupId":null,"uniqueId":"EMPTY_TRASH_L"}"#,
            ),
            (
                AnalyzeBook { book_id: b() }.with_group(6, "G"),
                r#"AnalyzeBook|{"bookId":"B","priority":6,"groupId":"G","uniqueId":"ANALYZE_BOOK_B"}"#,
            ),
            (
                GenerateBookThumbnail { book_id: b() }.with_priority(4),
                r#"GenerateBookThumbnail|{"bookId":"B","priority":4,"groupId":null,"uniqueId":"GENERATE_BOOK_THUMBNAIL_B"}"#,
            ),
            (
                RefreshBookMetadata {
                    book_id: b(),
                    capabilities,
                }
                .with_group(4, "G"),
                r#"RefreshBookMetadata|{"bookId":"B","capabilities":["TITLE","READ_LISTS"],"priority":4,"groupId":"G","uniqueId":"REFRESH_BOOK_METADATA_B"}"#,
            ),
            (
                HashBook { book_id: b() }.with_priority(0),
                r#"HashBook|{"bookId":"B","priority":0,"groupId":null,"uniqueId":"HASH_BOOK_B"}"#,
            ),
            (
                HashBookPages { book_id: b() }.with_priority(0),
                r#"HashBookPages|{"bookId":"B","priority":0,"groupId":null,"uniqueId":"HASH_BOOK_PAGES_B"}"#,
            ),
            (
                HashBookKoreader { book_id: b() }.with_priority(0),
                r#"HashBookKoreader|{"bookId":"B","priority":0,"groupId":null,"uniqueId":"HASH_BOOK_KOREADER_B"}"#,
            ),
            (
                RefreshSeriesMetadata { series_id: s() }.with_priority(4),
                r#"RefreshSeriesMetadata|{"seriesId":"S","priority":4,"groupId":"S","uniqueId":"REFRESH_SERIES_METADATA_S"}"#,
            ),
            (
                AggregateSeriesMetadata { series_id: s() }.with_priority(4),
                r#"AggregateSeriesMetadata|{"seriesId":"S","priority":4,"groupId":"S","uniqueId":"AGGREGATE_SERIES_METADATA_S"}"#,
            ),
            (
                RefreshBookLocalArtwork { book_id: b() }.with_priority(4),
                r#"RefreshBookLocalArtwork|{"bookId":"B","priority":4,"groupId":null,"uniqueId":"REFRESH_BOOK_LOCAL_ARTWORK_B"}"#,
            ),
            (
                RefreshSeriesLocalArtwork { series_id: s() }.with_priority(4),
                r#"RefreshSeriesLocalArtwork|{"seriesId":"S","priority":4,"groupId":null,"uniqueId":"REFRESH_SERIES_LOCAL_ARTWORK_S"}"#,
            ),
            (
                import.with_priority(8),
                r#"ImportBook|{"sourceFile":"/a/b \"c\".cbz","seriesId":"S","copyMode":"HARDLINK","destinationName":"dest","upgradeBookId":null,"priority":8,"groupId":"S","uniqueId":"IMPORT_BOOK_S_/a/b \"c\".cbz"}"#,
            ),
            (
                ConvertBook { book_id: b() }.with_group(2, "G"),
                r#"ConvertBook|{"bookId":"B","priority":2,"groupId":"G","uniqueId":"CONVERT_BOOK_B"}"#,
            ),
            (
                RepairExtension { book_id: b() }.with_group(2, "G"),
                r#"RepairExtension|{"bookId":"B","priority":2,"groupId":"G","uniqueId":"REPAIR_EXTENSION_B"}"#,
            ),
            (
                RemoveHashedPages { book_id: b(), pages }.with_priority(4),
                r#"RemoveHashedPages|{"bookId":"B","pages":[{"fileName":"1.jpg","mediaType":"image/jpeg","dimension":{"width":10,"height":20},"fileHash":"h","fileSize":5,"pageNumber":3},{"fileName":"é/2.jpg","mediaType":"image/jpeg","dimension":null,"fileHash":"","fileSize":null,"pageNumber":4}],"priority":4,"groupId":null,"uniqueId":"REMOVE_HASHED_PAGES_B"}"#,
            ),
            (
                RebuildIndex { entities: None }.with_priority(8),
                r#"RebuildIndex|{"entities":null,"priority":8,"groupId":null,"uniqueId":"REBUILD_INDEX"}"#,
            ),
            (
                RebuildIndex {
                    entities: Some(vec![LuceneEntity::Book, LuceneEntity::ReadList]),
                }
                .with_priority(8),
                r#"RebuildIndex|{"entities":["Book","ReadList"],"priority":8,"groupId":null,"uniqueId":"REBUILD_INDEX"}"#,
            ),
            (
                UpgradeIndex {}.with_priority(8),
                r#"UpgradeIndex|{"priority":8,"groupId":null,"uniqueId":"UPGRADE_INDEX"}"#,
            ),
            (
                DeleteBook { book_id: b() }.with_priority(8),
                r#"DeleteBook|{"bookId":"B","priority":8,"groupId":null,"uniqueId":"DELETE_BOOK_B"}"#,
            ),
            (
                DeleteSeries { series_id: s() }.with_priority(8),
                r#"DeleteSeries|{"seriesId":"S","priority":8,"groupId":null,"uniqueId":"DELETE_SERIES_S"}"#,
            ),
            (
                FindBookThumbnailsToRegenerate {
                    for_bigger_result_only: true,
                }
                .with_priority(0),
                r#"FindBookThumbnailsToRegenerate|{"forBiggerResultOnly":true,"priority":0,"groupId":null,"uniqueId":"FIND_BOOK_THUMBNAILS_TO_REGENERATE"}"#,
            ),
        ];
        for (task, expected) in tasks {
            let (simple_type, json) = expected.split_once('|').unwrap();
            assert_eq!(task.kind.simple_type(), simple_type);
            assert_eq!(task.to_json().unwrap(), json);
            let class = format!("org.gotson.komga.application.tasks.Task${simple_type}");
            assert_eq!(task.class_name(), class);
            assert_eq!(Task::from_json(&class, json).unwrap(), task);
        }
    }

    #[test]
    fn invalid_tasks_are_errors() {
        let class = |name: &str| format!("{CLASS_PREFIX}{name}");
        assert!(Task::from_json("java.lang.String", "{}").is_err());
        assert!(Task::from_json(&class("Unknown"), r#"{"priority":4}"#).is_err());
        assert!(Task::from_json(&class("HashBook"), r#"{"priority":4}"#).is_err());
        assert!(Task::from_json(&class("HashBook"), "not json").is_err());
    }
}

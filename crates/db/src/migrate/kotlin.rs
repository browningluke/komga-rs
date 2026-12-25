//! Ports the SQLite migrations written in Kotlin.
use crate::connection::{Conn, Result};
use crate::sql::{self, col};
use flate2::read::GzDecoder;
use komga_core::language::{most_frequent, strip_accents};
use komga_core::{bcp47, tsid};
use sea_query::{Expr, ExprTrait, Query};
use serde_json::Value;
use std::collections::BTreeMap;

macro_rules! migrations {
    ($($name:ident),+ $(,)?) => {
        #[allow(non_camel_case_types)]
        #[derive(Clone, Copy)]
        pub enum Migration { $($name),+ }

        impl Migration {
            pub const ALL: [Migration; [$(stringify!($name)),+].len()] = [$(Migration::$name),+];

            pub fn name(self) -> &'static str {
                match self { $(Migration::$name => stringify!($name)),+ }
            }
        }
    };
}

migrations!(
    V20200810154730__thumbnails_part_2,
    V20200820150923__metadata_fields_part_2,
    V20210624165023__missing_series_metadata,
    V20230801104436__fix_incorrect_language_codes,
    V20240422132621__fix_read_progress_locators,
);

impl Migration {
    pub async fn run(self, c: &mut Conn) -> Result<()> {
        match self {
            Migration::V20200810154730__thumbnails_part_2 => thumbnails_part_2(c).await,
            Migration::V20200820150923__metadata_fields_part_2 => metadata_fields_part_2(c).await,
            Migration::V20210624165023__missing_series_metadata => missing_series_metadata(c).await,
            Migration::V20230801104436__fix_incorrect_language_codes => fix_incorrect_language_codes(c).await,
            Migration::V20240422132621__fix_read_progress_locators => fix_read_progress_locators(c).await,
        }
    }
}

/// Copies the thumbnails from `media` to `thumbnail_book`, with a generated id.
async fn thumbnails_part_2(c: &mut Conn) -> Result<()> {
    let books = c
        .fetch_column::<String>(Query::select().column("book_id").from("media"))
        .await?;
    for book_id in books {
        // copied by the database, to not load the images in memory
        let mut thumbnail = Query::select();
        thumbnail
            .expr(Expr::val(tsid::new_id()))
            .column("thumbnail")
            .expr(Expr::val(1))
            .expr(Expr::val("GENERATED"))
            .column("book_id")
            .from("media")
            .and_where(col("media", "book_id").eq(book_id));
        let insert = Query::insert()
            .into_table("thumbnail_book")
            .columns(["id", "thumbnail", "selected", "type", "book_id"])
            .select_from(thumbnail)
            .map_err(|e| super::error(e.to_string()))?
            .take();
        c.execute(&insert).await?;
    }
    Ok(())
}

/// Moves some fields from the books to the series.
async fn metadata_fields_part_2(c: &mut Conn) -> Result<()> {
    #[derive(Default)]
    struct Series {
        age_rating: Option<i32>,
        age_rating_lock: bool,
        /// With the number of the book.
        publisher: Option<(f64, String)>,
        publisher_lock: bool,
        reading_directions: Vec<String>,
        reading_direction_lock: bool,
    }
    let rows = c
        .fetch_all(&sql::raw(
            "select m.age_rating, m.age_rating_lock, m.publisher, m.publisher_lock, m.reading_direction,
                    m.reading_direction_lock, b.series_id, m.number_sort
             from book_metadata m inner join book b on b.id = m.book_id",
        ))
        .await?;
    let mut series: BTreeMap<String, Series> = BTreeMap::new();
    for row in rows {
        let s = series.entry(row.get("series_id")?).or_default();
        s.age_rating = std::cmp::max(s.age_rating, row.get("age_rating")?);
        s.age_rating_lock |= row.get::<bool>("age_rating_lock")?;
        s.publisher_lock |= row.get::<bool>("publisher_lock")?;
        s.reading_direction_lock |= row.get::<bool>("reading_direction_lock")?;
        s.reading_directions
            .extend(row.get::<Option<String>>("reading_direction")?);
        // the publisher of the last book, or the first one found for the same number
        let (publisher, number) = (row.get::<String>("publisher")?, row.get::<f64>("number_sort")?);
        if !publisher.is_empty() && s.publisher.as_ref().is_none_or(|(n, _)| number > *n) {
            s.publisher = Some((number, publisher));
        }
    }
    for (series_id, s) in series {
        let mut update = sql::update(
            "series_metadata",
            vec![
                ("age_rating", s.age_rating.into()),
                ("age_rating_lock", s.age_rating_lock.into()),
                ("publisher", s.publisher.map(|(_, p)| p).unwrap_or_default().into()),
                ("publisher_lock", s.publisher_lock.into()),
                ("reading_direction", most_frequent(s.reading_directions).into()),
                ("reading_direction_lock", s.reading_direction_lock.into()),
            ],
        );
        c.execute(update.and_where(Expr::col("series_id").eq(series_id)))
            .await?;
    }
    Ok(())
}

async fn missing_series_metadata(c: &mut Conn) -> Result<()> {
    let rows = c
        .fetch_all(&sql::raw(
            "select id, name from series where id not in (select series_id from series_metadata)",
        ))
        .await?;
    for row in rows {
        let (id, name): (String, String) = (row.get("id")?, row.get("name")?);
        c.execute(&sql::insert(
            "series_metadata",
            vec![
                ("series_id", id.as_str().into()),
                ("status", "ONGOING".into()),
                ("title_sort", strip_accents(&name).into()),
                ("title", name.into()),
            ],
        ))
        .await?;
        c.execute(&sql::insert(
            "book_metadata_aggregation",
            vec![("series_id", id.into())],
        ))
        .await?;
    }
    Ok(())
}

async fn fix_incorrect_language_codes(c: &mut Conn) -> Result<()> {
    let rows = c
        .fetch_all(&sql::raw(
            "select series_id, language from series_metadata where language <> '' and language <> 'en'",
        ))
        .await?;
    for row in rows {
        let language: String = row.get("language")?;
        let normalized = bcp47::normalize(&language);
        if language.trim().is_empty() || language == normalized {
            continue;
        }
        let mut update = sql::update("series_metadata", vec![("language", normalized.into())]);
        c.execute(update.and_where(Expr::col("series_id").eq(row.get::<String>("series_id")?)))
            .await?;
    }
    Ok(())
}

/// The `href` was the full URL of the resource, it must be relative to the book.
fn fix_locator(gz: &[u8]) -> Option<Vec<u8>> {
    let mut locator: Value = serde_json::from_reader(GzDecoder::new(gz)).ok()?;
    let href = locator.get_mut("href")?;
    let correct = match href.as_str()?.split_once("/resource/") {
        Some((_, path)) => path.to_string(),
        None => return Some(gz.to_vec()),
    };
    *href = Value::String(correct);
    sql::serialize_json_gz(&locator)
}

async fn fix_read_progress_locators(c: &mut Conn) -> Result<()> {
    let rows = c
        .fetch_all(&sql::raw(
            "select book_id, user_id, locator from read_progress where locator is not null",
        ))
        .await?;
    for row in rows {
        // locators which can't be read are left alone
        if let Some(locator) = fix_locator(&row.get::<Vec<u8>>("locator")?) {
            let mut update = sql::update("read_progress", vec![("locator", locator.into())]);
            update
                .and_where(Expr::col("book_id").eq(row.get::<String>("book_id")?))
                .and_where(Expr::col("user_id").eq(row.get::<String>("user_id")?));
            c.execute(&update).await?;
        }
    }
    Ok(())
}

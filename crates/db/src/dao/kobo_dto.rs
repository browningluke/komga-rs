//! Ports `KoboDtoDao.kt`.
use super::{children, take_children};
use crate::connection::{Conn, Result, Row};
use crate::sql::{self, col};
use chrono::{NaiveDate, NaiveDateTime, NaiveTime};
use indexmap::IndexMap;
use komga_core::dto::kobo::{AmountDto, ContributorDto, DUMMY_ID, KoboBookMetadataDto, KoboSeriesDto, PublisherDto};
use komga_core::model::{MEDIA_EXTENSION_EPUB_CLASS, MediaExtensionEpub};
use sea_query::{Condition, ExprTrait, Query};

/// The URLs to download the books are added by the caller. Books are returned in any order.
pub async fn find_book_metadata_by_ids(c: &mut Conn, book_ids: &[String]) -> Result<Vec<KoboBookMetadataDto>> {
    let mut found = Vec::with_capacity(book_ids.len());
    for book_ids in book_ids.chunks(super::CHILDREN_CHUNK) {
        let query = Query::select()
            .columns([
                ("book", "id"),
                ("book", "file_size"),
                ("book", "oneshot"),
                ("book_metadata", "number"),
                ("book_metadata", "number_sort"),
                ("book_metadata", "isbn"),
                ("book_metadata", "summary"),
                ("book_metadata", "release_date"),
                ("book_metadata", "created_date"),
                ("series_metadata", "series_id"),
                ("series_metadata", "publisher"),
                ("series_metadata", "language"),
                ("media", "epub_is_kepub"),
                ("media", "extension_class"),
                ("media", "extension_value_blob"),
            ])
            .expr_as(col("book_metadata", "title"), "title")
            .expr_as(col("series_metadata", "title"), "series_title")
            .expr_as(col("thumbnail_book", "id"), "thumbnail_id")
            .from("book")
            .inner_join("book_metadata", col("book", "id").eq(col("book_metadata", "book_id")))
            .left_join(
                "series_metadata",
                col("book", "series_id").eq(col("series_metadata", "series_id")),
            )
            .left_join("media", col("book", "id").eq(col("media", "book_id")))
            .left_join(
                "thumbnail_book",
                Condition::all()
                    .add(col("book", "id").eq(col("thumbnail_book", "book_id")))
                    .add(col("thumbnail_book", "selected").eq(true)),
            )
            .and_where(col("book", "id").is_in(book_ids))
            .take();
        let rows = c.fetch_all(&query).await?;
        let mut authors = children(c, "book_metadata_author", "book_id", book_ids).await?;
        let mut projections = children(c, "book_projection", "book_id", book_ids).await?;
        for r in &rows {
            let id: String = r.get("id")?;
            let contributors = take_children(&mut authors, &id, |r| r.get("name"))?;
            let sizes = take_children(&mut projections, &id, |r| Ok((r.get("profile")?, r.get("file_size")?)))?;
            found.push(to_dto(r, id, contributors, sizes)?);
        }
    }
    Ok(found)
}

fn to_dto(
    r: &Row,
    id: String,
    contributors: Vec<String>,
    mut extra_file_sizes: IndexMap<String, i64>,
) -> Result<KoboBookMetadataDto> {
    let file_size = r.get("file_size")?;
    extra_file_sizes.insert("default".to_string(), file_size);
    let summary: String = r.get("summary")?;
    let isbn: String = r.get("isbn")?;
    let language: String = r.get::<&str>("language")?.chars().take(2).collect();
    let release_date: Option<NaiveDate> = r.get("release_date")?;
    let created_date: NaiveDateTime = r.get("created_date")?;
    let extension: Option<MediaExtensionEpub> = match (
        r.get("extension_class")?,
        r.get::<Option<&[u8]>>("extension_value_blob")?,
    ) {
        (Some(MEDIA_EXTENSION_EPUB_CLASS), Some(blob)) => sql::deserialize_json_gz(blob),
        _ => None,
    };
    let series = if r.get("oneshot")? {
        None
    } else {
        Some(KoboSeriesDto {
            id: r.get("series_id")?,
            name: r.get("series_title")?,
            number: r.get("number")?,
            number_float: r.get("number_sort")?,
        })
    };
    let free = |currency_code| AmountDto {
        currency_code,
        total_amount: 0,
    };
    Ok(KoboBookMetadataDto {
        categories: vec![DUMMY_ID],
        contributor_roles: contributors
            .iter()
            .map(|name| ContributorDto { name: name.clone() })
            .collect(),
        contributors,
        cover_image_id: r.get("thumbnail_id")?,
        cross_revision_id: id.clone(),
        current_display_price: free(Some("USD".to_string())),
        current_love_display_price: free(None),
        // devices don't update it if it's empty
        description: Some(if summary.is_empty() { " ".to_string() } else { summary }),
        download_urls: vec![],
        entitlement_id: id.clone(),
        external_ids: vec![],
        genre: DUMMY_ID,
        is_eligible_for_kobo_love: false,
        is_internet_archive: false,
        is_pre_order: false,
        is_social_enabled: true,
        isbn: Some(isbn).filter(|i| !i.trim().is_empty()),
        language: if language.trim().is_empty() {
            "en".to_string()
        } else {
            language
        },
        phonetic_pronunciations: IndexMap::new(),
        publication_date: Some(
            release_date
                .map_or(created_date, |d| d.and_time(NaiveTime::MIN))
                .and_utc(),
        ),
        publisher: Some(PublisherDto {
            imprint: String::new(),
            name: r.get("publisher")?,
        }),
        revision_id: id.clone(),
        series,
        slug: None,
        sub_title: None,
        title: r.get("title")?,
        work_id: id,
        is_kepub: r.get("epub_is_kepub")?,
        is_pre_paginated: extension.is_some_and(|e| e.is_fixed_layout),
        file_size,
        extra_file_sizes,
    })
}

//! Ports `MediaDao.kt`.
use super::{delete_eq, delete_in};
use crate::connection::{Conn, Result, Row};
use crate::sql::{self, col};
use komga_core::model::{
    BookPage, Dimension, MEDIA_EXTENSION_EPUB_CLASS, Media, MediaExtension, MediaExtensionEpub, MediaFile, MediaStatus,
    now,
};
use sea_query::{CaseStatement, Expr, ExprTrait, Func, Order, Query};
use std::collections::HashMap;

const TABLES: [&str; 3] = ["media_page", "media_file", "media"];

pub async fn find_by_id(c: &mut Conn, book_id: &str) -> Result<Media> {
    let media = find_by_id_or_null(c, book_id).await?;
    media.ok_or(sqlx::Error::RowNotFound.into())
}

/// The extension is not loaded, see [`find_extension_by_id_or_null`].
pub async fn find_by_id_or_null(c: &mut Conn, book_id: &str) -> Result<Option<Media>> {
    let columns = [
        "book_id",
        "media_type",
        "status",
        "created_date",
        "last_modified_date",
        "comment",
        "page_count",
        "extension_class",
        "epub_divina_compatible",
        "epub_is_kepub",
    ];
    let of_book = || Expr::col("book_id").eq(book_id);
    let query = Query::select()
        .columns(columns)
        .from("media")
        .and_where(of_book())
        .take();
    let Some(row) = c.fetch_optional(&query).await? else {
        return Ok(None);
    };
    let pages = sql::select_all("media_page")
        .and_where(of_book())
        .order_by("number", Order::Asc)
        .take();
    let pages = c.fetch_all(&pages).await?;
    let files = sql::select_all("media_file").and_where(of_book()).take();
    let files = c.fetch_all(&files).await?;
    Ok(Some(Media {
        book_id: row.get("book_id")?,
        status: row.parse("status")?,
        media_type: row.get("media_type")?,
        pages: pages.iter().map(page_to_domain).collect::<Result<_>>()?,
        page_count: row.get("page_count")?,
        files: files.iter().map(file_to_domain).collect::<Result<_>>()?,
        comment: row.get("comment")?,
        extension: row
            .get::<Option<String>>("extension_class")?
            .filter(|e| e == MEDIA_EXTENSION_EPUB_CLASS)
            .map(MediaExtension::Proxy),
        epub_divina_compatible: row.get("epub_divina_compatible")?,
        epub_is_kepub: row.get("epub_is_kepub")?,
        created_date: row.get("created_date")?,
        last_modified_date: row.get("last_modified_date")?,
    }))
}

/// Extensions which can't be read are ignored.
pub async fn find_extension_by_id_or_null(c: &mut Conn, book_id: &str) -> Result<Option<MediaExtensionEpub>> {
    let query = Query::select()
        .column("extension_value_blob")
        .from("media")
        .and_where(Expr::col("book_id").eq(book_id))
        .and_where(Expr::col("extension_class").eq(MEDIA_EXTENSION_EPUB_CLASS))
        .and_where(Expr::col("extension_value_blob").is_not_null())
        .take();
    let row = c.fetch_optional(&query).await?;
    Ok(match &row {
        Some(r) => sql::deserialize_json_gz(r.at::<&[u8]>(0)?),
        None => None,
    })
}

/// Books which need the first and last `page_hashing` pages to be hashed.
pub async fn find_all_book_ids_by_library_id_and_media_type_and_with_missing_page_hash(
    c: &mut Conn,
    library_id: &str,
    media_types: &[&str],
    page_hashing: i32,
) -> Result<Vec<String>> {
    let pages_count = || Expr::from(Func::count(col("media_page", "book_id")));
    let is_hashed = CaseStatement::new()
        .case(col("media_page", "file_hash").eq(""), Expr::cust("0"))
        .finally(Expr::cust("1"));
    let needed_hash = Expr::val(page_hashing as i64 * 2);
    let needed_hash_for_book = CaseStatement::new()
        .case(pages_count().lt(needed_hash.clone()), pages_count())
        .finally(needed_hash);
    let query = Query::select()
        .column(("book", "id"))
        .from("book")
        .left_join("media_page", col("book", "id").eq(col("media_page", "book_id")))
        .left_join("media", col("book", "id").eq(col("media", "book_id")))
        .and_where(col("book", "library_id").eq(library_id))
        .and_where(col("media", "status").eq(MediaStatus::Ready.as_str()))
        .and_where(col("media", "media_type").is_in(media_types.iter().copied()))
        .group_by_col(("book", "id"))
        .and_having(Expr::from(Func::sum(is_hashed)).lt(needed_hash_for_book))
        .take();
    c.fetch_column(&query).await
}

/// The different media types of the pages of each book. Books without pages are left out.
pub async fn find_pages_media_types(c: &mut Conn, book_ids: &[String]) -> Result<HashMap<String, Vec<String>>> {
    let query = Query::select()
        .distinct()
        .columns(["book_id", "media_type"])
        .from("media_page")
        .and_where(Expr::col("book_id").is_in(book_ids))
        .take();
    let mut media_types: HashMap<String, Vec<String>> = HashMap::new();
    for row in &c.fetch_all(&query).await? {
        media_types.entry(row.at(0)?).or_default().push(row.at(1)?);
    }
    Ok(media_types)
}

/// Page count of each book.
pub async fn get_pages_sizes(c: &mut Conn, book_ids: &[String]) -> Result<Vec<(String, i32)>> {
    let query = Query::select()
        .columns(["book_id", "page_count"])
        .from("media")
        .and_where(Expr::col("book_id").is_in(book_ids))
        .take();
    let rows = c.fetch_all(&query).await?;
    rows.iter().map(|r| Ok((r.at(0)?, r.at(1)?))).collect()
}

pub async fn insert(c: &mut Conn, media: &Media) -> Result<()> {
    insert_all(c, std::slice::from_ref(media)).await
}

pub async fn insert_all(c: &mut Conn, medias: &[Media]) -> Result<()> {
    let columns = [
        "book_id",
        "status",
        "media_type",
        "comment",
        "page_count",
        "epub_divina_compatible",
        "epub_is_kepub",
        "extension_class",
        "extension_value_blob",
    ];
    let rows = medias.iter().map(|m| {
        let (class, value) = serialize_extension(m).unzip();
        [
            m.book_id.as_str().into(),
            m.status.as_str().into(),
            m.media_type.clone().into(),
            m.comment.clone().into(),
            m.page_count.into(),
            m.epub_divina_compatible.into(),
            m.epub_is_kepub.into(),
            class.into(),
            value.flatten().into(),
        ]
    });
    c.insert_all("media", columns, rows).await?;
    insert_pages(c, medias).await?;
    insert_files(c, medias).await
}

/// Class and value of an extension which was loaded.
fn serialize_extension(m: &Media) -> Option<(&'static str, Option<Vec<u8>>)> {
    match &m.extension {
        Some(MediaExtension::Epub(e)) => Some((MEDIA_EXTENSION_EPUB_CLASS, sql::serialize_json_gz(e))),
        Some(MediaExtension::Proxy(_)) | None => None,
    }
}

async fn insert_pages(c: &mut Conn, medias: &[Media]) -> Result<()> {
    let columns = [
        "book_id",
        "file_name",
        "media_type",
        "number",
        "width",
        "height",
        "file_hash",
        "file_size",
    ];
    let rows = medias.iter().flat_map(|m| {
        m.pages.iter().enumerate().map(|(i, p)| {
            [
                m.book_id.as_str().into(),
                p.file_name.as_str().into(),
                p.media_type.as_str().into(),
                (i as i32).into(),
                p.dimension.map(|d| d.width).into(),
                p.dimension.map(|d| d.height).into(),
                p.file_hash.as_str().into(),
                p.file_size.into(),
            ]
        })
    });
    c.insert_all("media_page", columns, rows).await
}

async fn insert_files(c: &mut Conn, medias: &[Media]) -> Result<()> {
    let columns = ["book_id", "file_name", "media_type", "sub_type", "file_size"];
    let rows = medias.iter().flat_map(|m| {
        m.files.iter().map(|f| {
            [
                m.book_id.as_str().into(),
                f.file_name.as_str().into(),
                f.media_type.clone().into(),
                f.sub_type.map(|s| s.as_str()).into(),
                f.file_size.into(),
            ]
        })
    });
    c.insert_all("media_file", columns, rows).await
}

/// The extension is kept when it's missing, or not loaded.
pub async fn update(c: &mut Conn, media: &Media) -> Result<()> {
    let mut values = vec![
        ("status", media.status.as_str().into()),
        ("media_type", media.media_type.clone().into()),
        ("comment", media.comment.clone().into()),
        ("page_count", media.page_count.into()),
        ("epub_divina_compatible", media.epub_divina_compatible.into()),
        ("epub_is_kepub", media.epub_is_kepub.into()),
        ("last_modified_date", now().into()),
    ];
    if let Some((class, value)) = serialize_extension(media) {
        values.push(("extension_class", class.into()));
        values.push(("extension_value_blob", value.into()));
    }
    c.execute(sql::update("media", values).and_where(Expr::col("book_id").eq(media.book_id.as_str())))
        .await?;
    delete_eq(c, &["media_page", "media_file"], "book_id", &media.book_id).await?;
    insert_pages(c, std::slice::from_ref(media)).await?;
    insert_files(c, std::slice::from_ref(media)).await
}

pub async fn copy(c: &mut Conn, from_book_id: &str, to_book_id: &str) -> Result<()> {
    let mut media = find_by_id(c, from_book_id).await?;
    let extension = find_extension_by_id_or_null(c, from_book_id).await?;
    media.extension = extension.map(|e| MediaExtension::Epub(Box::new(e)));
    media.book_id = to_book_id.to_string();
    update(c, &media).await
}

pub async fn delete(c: &mut Conn, book_id: &str) -> Result<()> {
    delete_eq(c, &TABLES, "book_id", book_id).await
}

pub async fn delete_by_book_ids(c: &mut Conn, book_ids: &[String]) -> Result<()> {
    delete_in(c, &TABLES, "book_id", book_ids).await
}

pub async fn count(c: &mut Conn) -> Result<i64> {
    c.count(Query::select().column("book_id").from("media").take()).await
}

pub(crate) fn page_to_domain(r: &Row) -> Result<BookPage> {
    let dimension = r.get::<Option<i32>>("width")?.zip(r.get::<Option<i32>>("height")?);
    Ok(BookPage {
        file_name: r.get("file_name")?,
        media_type: r.get("media_type")?,
        dimension: dimension.map(|(width, height)| Dimension { width, height }),
        file_hash: r.get("file_hash")?,
        file_size: r.get("file_size")?,
    })
}

fn file_to_domain(r: &Row) -> Result<MediaFile> {
    Ok(MediaFile {
        file_name: r.get("file_name")?,
        media_type: r.get("media_type")?,
        sub_type: r.parse_opt("sub_type")?,
        file_size: r.get("file_size")?,
    })
}

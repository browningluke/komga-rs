//! Ports `ThumbnailBookDao.kt`, `ThumbnailSeriesDao.kt`, `ThumbnailSeriesCollectionDao.kt`, and `ThumbnailReadListDao.kt`,
//! which only differ by their table.
use super::delete_eq;
use crate::connection::{Conn, Result, Row};
use crate::sql::{self, Fields, col};
use komga_core::model::{Dimension, Thumbnail, ThumbnailType};
use sea_query::{Expr, ExprTrait, Query, SelectStatement};

/// What the thumbnails belong to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThumbnailOwner {
    Book,
    Series,
    Collection,
    ReadList,
}

use ThumbnailOwner::*;

impl ThumbnailOwner {
    fn table(self) -> &'static str {
        match self {
            Book => "thumbnail_book",
            Series => "thumbnail_series",
            Collection => "thumbnail_collection",
            ReadList => "thumbnail_readlist",
        }
    }

    /// Column with the id of the owner.
    fn id(self) -> &'static str {
        match self {
            Book => "book_id",
            Series => "series_id",
            Collection => "collection_id",
            ReadList => "readlist_id",
        }
    }

    /// Only books and series have sidecars.
    fn has_url(self) -> bool {
        matches!(self, Book | Series)
    }
}

async fn fetch(c: &mut Conn, owner: ThumbnailOwner, query: &SelectStatement) -> Result<Vec<Thumbnail>> {
    let rows = c.fetch_all(query).await?;
    rows.iter().map(|r| to_domain(owner, r)).collect()
}

pub async fn find_all_by_owner_id(c: &mut Conn, owner: ThumbnailOwner, owner_id: &str) -> Result<Vec<Thumbnail>> {
    let query = sql::select_all(owner.table())
        .and_where(Expr::col(owner.id()).eq(owner_id))
        .take();
    fetch(c, owner, &query).await
}

pub async fn find_all_by_owner_id_and_type(
    c: &mut Conn,
    owner: ThumbnailOwner,
    owner_id: &str,
    types: &[ThumbnailType],
) -> Result<Vec<Thumbnail>> {
    let query = sql::select_all(owner.table())
        .and_where(Expr::col(owner.id()).eq(owner_id))
        .and_where(Expr::col("type").is_in(types.iter().map(|t| t.as_str())))
        .take();
    fetch(c, owner, &query).await
}

pub async fn find_by_id_or_null(c: &mut Conn, owner: ThumbnailOwner, thumbnail_id: &str) -> Result<Option<Thumbnail>> {
    let query = sql::select_all(owner.table())
        .and_where(Expr::col("id").eq(thumbnail_id))
        .take();
    Ok(fetch(c, owner, &query).await?.pop())
}

pub async fn find_selected_by_owner_id_or_null(
    c: &mut Conn,
    owner: ThumbnailOwner,
    owner_id: &str,
) -> Result<Option<Thumbnail>> {
    let query = sql::select_all(owner.table())
        .and_where(Expr::col(owner.id()).eq(owner_id))
        .and_where(Expr::col("selected").eq(true))
        .limit(1)
        .take();
    Ok(fetch(c, owner, &query).await?.pop())
}

pub async fn find_all_book_ids_by_thumbnail_type_and_dimension_smaller_than(
    c: &mut Conn,
    kind: ThumbnailType,
    size: i32,
) -> Result<Vec<String>> {
    let query = Query::select()
        .column("book_id")
        .from(Book.table())
        .and_where(Expr::col("type").eq(kind.as_str()))
        .and_where(Expr::col("width").lt(size))
        .and_where(Expr::col("height").lt(size))
        .take();
    c.fetch_column(&query).await
}

pub async fn exists_by_id(c: &mut Conn, owner: ThumbnailOwner, thumbnail_id: &str) -> Result<bool> {
    let query = Query::select()
        .column("id")
        .from(owner.table())
        .and_where(Expr::col("id").eq(thumbnail_id))
        .take();
    c.exists(query).await
}

/// A column of the book or series which has the thumbnail.
async fn get_from_owner(
    c: &mut Conn,
    owner: ThumbnailOwner,
    owner_table: &'static str,
    column: &'static str,
    thumbnail_id: &str,
) -> Result<Option<String>> {
    let query = Query::select()
        .column((owner_table, column))
        .from(owner.table())
        .inner_join(owner_table, col(owner.table(), owner.id()).eq(col(owner_table, "id")))
        .and_where(col(owner.table(), "id").eq(thumbnail_id))
        .take();
    Ok(c.fetch_column(&query).await?.pop())
}

pub async fn get_library_id_by_book_thumbnail_or_null(c: &mut Conn, thumbnail_id: &str) -> Result<Option<String>> {
    get_from_owner(c, Book, "book", "library_id", thumbnail_id).await
}

pub async fn get_series_id_by_book_thumbnail_or_null(c: &mut Conn, thumbnail_id: &str) -> Result<Option<String>> {
    get_from_owner(c, Book, "book", "series_id", thumbnail_id).await
}

pub async fn get_library_id_by_series_thumbnail_or_null(c: &mut Conn, thumbnail_id: &str) -> Result<Option<String>> {
    get_from_owner(c, Series, "series", "library_id", thumbnail_id).await
}

pub async fn get_series_id_by_series_thumbnail_or_null(c: &mut Conn, thumbnail_id: &str) -> Result<Option<String>> {
    get_from_owner(c, Series, "series", "id", thumbnail_id).await
}

fn fields(owner: ThumbnailOwner, t: &Thumbnail) -> Fields {
    let mut fields: Fields = vec![
        (owner.id(), t.owner_id.as_str().into()),
        ("thumbnail", t.thumbnail.clone().into()),
        ("selected", t.selected.into()),
        ("type", t.kind.as_str().into()),
        ("media_type", t.media_type.as_str().into()),
        ("width", t.dimension.width.into()),
        ("height", t.dimension.height.into()),
        ("file_size", t.file_size.into()),
    ];
    if owner.has_url() {
        fields.push(("url", t.url.clone().into()));
    }
    fields
}

pub async fn insert(c: &mut Conn, owner: ThumbnailOwner, thumbnail: &Thumbnail) -> Result<()> {
    let mut values = fields(owner, thumbnail);
    values.push(("id", thumbnail.id.as_str().into()));
    c.execute(&sql::insert(owner.table(), values)).await?;
    Ok(())
}

pub async fn update(c: &mut Conn, owner: ThumbnailOwner, thumbnail: &Thumbnail) -> Result<()> {
    let mut update = sql::update(owner.table(), fields(owner, thumbnail));
    c.execute(update.and_where(Expr::col("id").eq(thumbnail.id.as_str())))
        .await?;
    Ok(())
}

/// Other thumbnails of the same owner are not selected anymore.
pub async fn mark_selected(c: &mut Conn, owner: ThumbnailOwner, thumbnail: &Thumbnail) -> Result<()> {
    for selected in [false, true] {
        let id = thumbnail.id.as_str();
        let matches = if selected {
            Expr::col("id").eq(id)
        } else {
            Expr::col("id").ne(id)
        };
        let mut update = sql::update(owner.table(), vec![("selected", selected.into())]);
        update
            .and_where(Expr::col(owner.id()).eq(thumbnail.owner_id.as_str()))
            .and_where(matches);
        c.execute(&update).await?;
    }
    Ok(())
}

pub async fn delete(c: &mut Conn, owner: ThumbnailOwner, thumbnail_id: &str) -> Result<()> {
    delete_eq(c, &[owner.table()], "id", thumbnail_id).await
}

pub async fn delete_by_owner_id(c: &mut Conn, owner: ThumbnailOwner, owner_id: &str) -> Result<()> {
    delete_eq(c, &[owner.table()], owner.id(), owner_id).await
}

pub async fn delete_by_owner_ids(c: &mut Conn, owner: ThumbnailOwner, owner_ids: &[String]) -> Result<()> {
    super::delete_in(c, &[owner.table()], owner.id(), owner_ids).await
}

pub async fn delete_by_book_id_and_type(c: &mut Conn, book_id: &str, kind: ThumbnailType) -> Result<()> {
    let mut delete = sql::delete(Book.table());
    delete
        .and_where(Expr::col("book_id").eq(book_id))
        .and_where(Expr::col("type").eq(kind.as_str()));
    c.execute(&delete).await?;
    Ok(())
}

fn to_domain(owner: ThumbnailOwner, r: &Row) -> Result<Thumbnail> {
    Ok(Thumbnail {
        id: r.get("id")?,
        owner_id: r.get(owner.id())?,
        thumbnail: r.get("thumbnail")?,
        url: if owner.has_url() { r.get("url")? } else { None },
        selected: r.get("selected")?,
        kind: r.parse("type")?,
        media_type: r.get("media_type")?,
        file_size: r.get("file_size")?,
        dimension: Dimension {
            width: r.get("width")?,
            height: r.get("height")?,
        },
        created_date: r.get("created_date")?,
        last_modified_date: r.get("last_modified_date")?,
    })
}

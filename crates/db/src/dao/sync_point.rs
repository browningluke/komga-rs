//! Ports `SyncPointDao.kt`.
use super::book_common::get_books_on_deck_query;
use super::{delete_all as delete_all_from, delete_eq};
use crate::connection::{Conn, DbError, Result, Row};
use crate::sql::{self, col};
use chrono::NaiveDateTime;
use komga_core::model::{
    SYNC_POINT_ON_DECK_ID, SyncPoint, SyncPointBook, SyncPointReadList, SyncPointReadListBook, now,
};
use komga_core::page::{Page, Pageable};
use komga_core::search::SearchContext;
use komga_core::tsid;
use sea_query::{Asterisk, Condition, Expr, ExprTrait, JoinType, OnConflict, Query, SelectStatement};

const BOOK: &str = "sync_point_book";
const READ_LIST: &str = "sync_point_readlist";
const CHILDREN: [&str; 5] = [
    "sync_point_readlist_removed_synced",
    "sync_point_readlist_book",
    READ_LIST,
    "sync_point_book_removed_synced",
    BOOK,
];

/// `condition` selects the books, it can use `book`, `media`, `book_metadata`, `series_metadata`, and `read_progress`.
pub async fn create(
    c: &mut Conn,
    api_key_id: Option<&str>,
    user_id: &str,
    condition: Condition,
) -> Result<SyncPoint> {
    let sync_point = SyncPoint {
        id: tsid::new_id(),
        user_id: user_id.to_string(),
        api_key_id: api_key_id.map(str::to_string),
        created_date: now(),
    };
    c.execute(&sql::insert(
        "sync_point",
        vec![
            ("id", sync_point.id.as_str().into()),
            ("user_id", user_id.into()),
            ("api_key_id", sync_point.api_key_id.clone().into()),
            ("created_date", sync_point.created_date.into()),
        ],
    ))
    .await?;
    let books = Query::select()
        .expr(Expr::val(sync_point.id.as_str()))
        .columns([
            ("book", "id"),
            ("book", "created_date"),
            ("book", "last_modified_date"),
            ("book", "file_last_modified"),
            ("book", "file_size"),
            ("book", "file_hash"),
            ("book_metadata", "last_modified_date"),
            ("read_progress", "last_modified_date"),
            ("thumbnail_book", "id"),
        ])
        .from("book")
        .inner_join("media", col("book", "id").eq(col("media", "book_id")))
        .inner_join("book_metadata", col("book", "id").eq(col("book_metadata", "book_id")))
        .inner_join(
            "series_metadata",
            col("book", "series_id").eq(col("series_metadata", "series_id")),
        )
        .left_join(
            "read_progress",
            Condition::all()
                .add(col("book", "id").eq(col("read_progress", "book_id")))
                .add(col("read_progress", "user_id").eq(user_id)),
        )
        .left_join(
            "thumbnail_book",
            Condition::all()
                .add(col("book", "id").eq(col("thumbnail_book", "book_id")))
                .add(col("thumbnail_book", "selected").eq(true)),
        )
        .cond_where(condition)
        .take();
    let columns = [
        "sync_point_id",
        "book_id",
        "book_created_date",
        "book_last_modified_date",
        "book_file_last_modified",
        "book_file_size",
        "book_file_hash",
        "book_metadata_last_modified_date",
        "book_read_progress_last_modified_date",
        "book_thumbnail_id",
    ];
    c.execute(&sql::insert_select(BOOK, columns, books)).await?;
    Ok(sync_point)
}

/// Adds the On Deck books as a read list, if there are any.
pub async fn add_on_deck(
    c: &mut Conn,
    sync_point_id: &str,
    context: &SearchContext,
    filter_on_library_ids: Option<&[String]>,
) -> Result<()> {
    let user_id = context.user_id.as_deref();
    let user_id = user_id.ok_or_else(|| DbError::InvalidData("Missing userId in search context".to_string()))?;
    let created_at = now();
    let mut on_deck = get_books_on_deck_query(user_id, &context.restrictions, filter_on_library_ids);
    on_deck
        .query
        .expr(Expr::val(sync_point_id))
        .expr(Expr::val(SYNC_POINT_ON_DECK_ID))
        .column(("book", "id"));
    let columns = ["sync_point_id", "readlist_id", "book_id"];
    let count = c
        .execute(&sql::insert_select("sync_point_readlist_book", columns, on_deck.query))
        .await?;
    if count > 0 {
        let row = c.fetch_one(&on_deck.most_recent_read_date_query).await?;
        let most_recent_date = row.at::<Option<NaiveDateTime>>(0)?.unwrap_or(created_at);
        c.execute(&sql::insert(
            READ_LIST,
            vec![
                ("sync_point_id", sync_point_id.into()),
                ("readlist_id", SYNC_POINT_ON_DECK_ID.into()),
                ("readlist_name", "On Deck".into()),
                ("readlist_created_date", created_at.into()),
                ("readlist_last_modified_date", most_recent_date.into()),
            ],
        ))
        .await?;
    }
    Ok(())
}

pub async fn find_by_id_or_null(c: &mut Conn, sync_point_id: &str) -> Result<Option<SyncPoint>> {
    let query = sql::select_all("sync_point")
        .and_where(Expr::col("id").eq(sync_point_id))
        .take();
    let row = c.fetch_optional(&query).await?;
    row.map(|r| {
        Ok(SyncPoint {
            id: r.get("id")?,
            user_id: r.get("user_id")?,
            api_key_id: r.get("api_key_id")?,
            created_date: r.get("created_date")?,
        })
    })
    .transpose()
}

/// Rows of a sync point.
fn select(table: &'static str, sync_point_id: &str) -> SelectStatement {
    sql::select_all(table)
        .and_where(col(table, "sync_point_id").eq(sync_point_id))
        .take()
}

/// Ids present in a sync point.
fn ids(table: &'static str, id: &'static str, sync_point_id: &str) -> SelectStatement {
    Query::select()
        .column(id)
        .from(table)
        .and_where(Expr::col("sync_point_id").eq(sync_point_id))
        .take()
}

fn not_synced(table: &'static str, only_not_synced: bool) -> Option<Expr> {
    only_not_synced.then(|| col(table, "synced").eq(false))
}

/// Rows of the `to` sync point which are also in the `from` sync point, which has the alias `prev`.
fn select_common(
    table: &'static str,
    id: &'static str,
    from_sync_point_id: &str,
    to_sync_point_id: &str,
    only_not_synced: bool,
) -> SelectStatement {
    Query::select()
        .column((table, Asterisk))
        .from(table)
        .join_as(JoinType::InnerJoin, table, "prev", col(table, id).eq(col("prev", id)))
        .and_where(col(table, "sync_point_id").eq(to_sync_point_id))
        .and_where(col("prev", "sync_point_id").eq(from_sync_point_id))
        .and_where_option(not_synced(table, only_not_synced))
        .take()
}

pub async fn find_books_by_id(
    c: &mut Conn,
    sync_point_id: &str,
    only_not_synced: bool,
    pageable: &Pageable,
) -> Result<Page<SyncPointBook>> {
    let mut query = select(BOOK, sync_point_id);
    query.and_where_option(not_synced(BOOK, only_not_synced));
    c.fetch_page(query, pageable, false, book_to_domain).await
}

pub async fn find_books_added(
    c: &mut Conn,
    from_sync_point_id: &str,
    to_sync_point_id: &str,
    only_not_synced: bool,
    pageable: &Pageable,
) -> Result<Page<SyncPointBook>> {
    let mut query = select(BOOK, to_sync_point_id);
    query
        .and_where_option(not_synced(BOOK, only_not_synced))
        .and_where(col(BOOK, "book_id").not_in_subquery(ids(BOOK, "book_id", from_sync_point_id)));
    c.fetch_page(query, pageable, false, book_to_domain).await
}

pub async fn find_books_removed(
    c: &mut Conn,
    from_sync_point_id: &str,
    to_sync_point_id: &str,
    only_not_synced: bool,
    pageable: &Pageable,
) -> Result<Page<SyncPointBook>> {
    let mut query = select(BOOK, from_sync_point_id);
    query.and_where(col(BOOK, "book_id").not_in_subquery(ids(BOOK, "book_id", to_sync_point_id)));
    if only_not_synced {
        let synced = ids("sync_point_book_removed_synced", "book_id", to_sync_point_id);
        query.and_where(col(BOOK, "book_id").not_in_subquery(synced));
    }
    c.fetch_page(query, pageable, false, book_to_domain).await
}

pub async fn find_books_changed(
    c: &mut Conn,
    from_sync_point_id: &str,
    to_sync_point_id: &str,
    only_not_synced: bool,
    pageable: &Pageable,
) -> Result<Page<SyncPointBook>> {
    let changed = |column| col(BOOK, column).ne(col("prev", column));
    let mut query = select_common(BOOK, "book_id", from_sync_point_id, to_sync_point_id, only_not_synced);
    query.cond_where(
        Condition::any()
            .add(changed("book_file_last_modified"))
            .add(changed("book_file_size"))
            .add(changed("book_file_hash"))
            .add(changed("book_metadata_last_modified_date"))
            .add(changed("book_thumbnail_id")),
    );
    c.fetch_page(query, pageable, false, book_to_domain).await
}

/// Books which did not change, but with another read progress.
pub async fn find_books_read_progress_changed(
    c: &mut Conn,
    from_sync_point_id: &str,
    to_sync_point_id: &str,
    only_not_synced: bool,
    pageable: &Pageable,
) -> Result<Page<SyncPointBook>> {
    let same = |column| col(BOOK, column).eq(col("prev", column));
    let date = |table| col(table, "book_read_progress_last_modified_date");
    let mut query = select_common(BOOK, "book_id", from_sync_point_id, to_sync_point_id, only_not_synced);
    query
        .and_where(same("book_file_last_modified"))
        .and_where(same("book_file_size"))
        .and_where(same("book_file_hash"))
        .and_where(same("book_metadata_last_modified_date"))
        // like the original, books without thumbnail are not returned
        .and_where(same("book_thumbnail_id"))
        .cond_where(
            Condition::any()
                .add(date(BOOK).ne(date("prev")))
                .add(date(BOOK).is_null().and(date("prev").is_not_null()))
                .add(date(BOOK).is_not_null().and(date("prev").is_null())),
        );
    c.fetch_page(query, pageable, false, book_to_domain).await
}

pub async fn find_read_lists_by_id(
    c: &mut Conn,
    sync_point_id: &str,
    only_not_synced: bool,
    pageable: &Pageable,
) -> Result<Page<SyncPointReadList>> {
    let mut query = select(READ_LIST, sync_point_id);
    query.and_where_option(not_synced(READ_LIST, only_not_synced));
    c.fetch_page(query, pageable, false, read_list_to_domain).await
}

pub async fn find_read_lists_added(
    c: &mut Conn,
    from_sync_point_id: &str,
    to_sync_point_id: &str,
    only_not_synced: bool,
    pageable: &Pageable,
) -> Result<Page<SyncPointReadList>> {
    let mut query = select(READ_LIST, to_sync_point_id);
    let from = ids(READ_LIST, "readlist_id", from_sync_point_id);
    query
        .and_where_option(not_synced(READ_LIST, only_not_synced))
        .and_where(col(READ_LIST, "readlist_id").not_in_subquery(from));
    c.fetch_page(query, pageable, false, read_list_to_domain).await
}

pub async fn find_read_lists_changed(
    c: &mut Conn,
    from_sync_point_id: &str,
    to_sync_point_id: &str,
    only_not_synced: bool,
    pageable: &Pageable,
) -> Result<Page<SyncPointReadList>> {
    let changed = |column| col(READ_LIST, column).ne(col("prev", column));
    let mut query = select_common(
        READ_LIST,
        "readlist_id",
        from_sync_point_id,
        to_sync_point_id,
        only_not_synced,
    );
    query.and_where(changed("readlist_last_modified_date").or(changed("readlist_name")));
    c.fetch_page(query, pageable, false, read_list_to_domain).await
}

pub async fn find_read_lists_removed(
    c: &mut Conn,
    from_sync_point_id: &str,
    to_sync_point_id: &str,
    only_not_synced: bool,
    pageable: &Pageable,
) -> Result<Page<SyncPointReadList>> {
    let mut query = select(READ_LIST, from_sync_point_id);
    let to = ids(READ_LIST, "readlist_id", to_sync_point_id);
    query.and_where(col(READ_LIST, "readlist_id").not_in_subquery(to));
    if only_not_synced {
        let synced = ids("sync_point_readlist_removed_synced", "readlist_id", to_sync_point_id);
        query.and_where(col(READ_LIST, "readlist_id").not_in_subquery(synced));
    }
    c.fetch_page(query, pageable, false, read_list_to_domain).await
}

pub async fn find_book_ids_by_read_list_ids(
    c: &mut Conn,
    sync_point_id: &str,
    read_list_ids: &[String],
) -> Result<Vec<SyncPointReadListBook>> {
    let mut query = select("sync_point_readlist_book", sync_point_id);
    query.and_where(Expr::col("readlist_id").is_in(read_list_ids));
    let rows = c.fetch_all(&query).await?;
    rows.iter()
        .map(|r| {
            Ok(SyncPointReadListBook {
                sync_point_id: r.get("sync_point_id")?,
                read_list_id: r.get("readlist_id")?,
                book_id: r.get("book_id")?,
            })
        })
        .collect()
}

pub async fn mark_books_synced(
    c: &mut Conn,
    sync_point_id: &str,
    for_removed_books: bool,
    book_ids: &[String],
) -> Result<()> {
    let removed = for_removed_books.then_some("sync_point_book_removed_synced");
    mark_synced(c, BOOK, removed, "book_id", sync_point_id, book_ids).await
}

pub async fn mark_read_lists_synced(
    c: &mut Conn,
    sync_point_id: &str,
    for_removed_read_lists: bool,
    read_list_ids: &[String],
) -> Result<()> {
    let removed = for_removed_read_lists.then_some("sync_point_readlist_removed_synced");
    mark_synced(c, READ_LIST, removed, "readlist_id", sync_point_id, read_list_ids).await
}

/// Removed elements are not in the `to` sync point, so their status is stored in a separate table.
async fn mark_synced(
    c: &mut Conn,
    table: &'static str,
    removed_table: Option<&'static str>,
    id: &'static str,
    sync_point_id: &str,
    ids: &[String],
) -> Result<()> {
    if ids.is_empty() {
        return Ok(());
    }
    if let Some(removed_table) = removed_table {
        let rows = ids.iter().map(|i| [sync_point_id.into(), i.as_str().into()]);
        let ignore = OnConflict::new().do_nothing().to_owned();
        return c
            .insert_all_or(removed_table, ["sync_point_id", id], rows, Some(ignore))
            .await;
    }
    let mut update = sql::update(table, vec![("synced", true.into())]);
    update
        .and_where(Expr::col("sync_point_id").eq(sync_point_id))
        .and_where(Expr::col(id).is_in(ids));
    c.execute(&update).await?;
    Ok(())
}

async fn delete_where(c: &mut Conn, condition: Expr) -> Result<()> {
    let sync_points = Query::select()
        .column("id")
        .from("sync_point")
        .and_where(condition.clone())
        .take();
    for table in CHILDREN {
        let in_sync_points = Expr::col("sync_point_id").in_subquery(sync_points.clone());
        c.execute(sql::delete(table).and_where(in_sync_points)).await?;
    }
    c.execute(sql::delete("sync_point").and_where(condition)).await?;
    Ok(())
}

pub async fn delete_by_user_id(c: &mut Conn, user_id: &str) -> Result<()> {
    delete_where(c, Expr::col("user_id").eq(user_id)).await
}

pub async fn delete_by_user_id_and_api_key_ids(c: &mut Conn, user_id: &str, api_key_ids: &[String]) -> Result<()> {
    let has_key = Expr::col("api_key_id").is_in(api_key_ids);
    delete_where(c, Expr::col("user_id").eq(user_id).and(has_key)).await
}

pub async fn delete_one(c: &mut Conn, sync_point_id: &str) -> Result<()> {
    delete_eq(c, &CHILDREN, "sync_point_id", sync_point_id).await?;
    delete_eq(c, &["sync_point"], "id", sync_point_id).await
}

pub async fn delete_all(c: &mut Conn) -> Result<()> {
    delete_all_from(c, &CHILDREN).await?;
    delete_all_from(c, &["sync_point"]).await
}

fn book_to_domain(r: &Row) -> Result<SyncPointBook> {
    Ok(SyncPointBook {
        sync_point_id: r.get("sync_point_id")?,
        book_id: r.get("book_id")?,
        created_date: r.get("book_created_date")?,
        last_modified_date: r.get("book_last_modified_date")?,
        file_last_modified: r.get("book_file_last_modified")?,
        file_size: r.get("book_file_size")?,
        file_hash: r.get("book_file_hash")?,
        metadata_last_modified_date: r.get("book_metadata_last_modified_date")?,
        thumbnail_id: r.get("book_thumbnail_id")?,
        synced: r.get("synced")?,
    })
}

fn read_list_to_domain(r: &Row) -> Result<SyncPointReadList> {
    Ok(SyncPointReadList {
        sync_point_id: r.get("sync_point_id")?,
        read_list_id: r.get("readlist_id")?,
        read_list_name: r.get("readlist_name")?,
        created_date: r.get("readlist_created_date")?,
        last_modified_date: r.get("readlist_last_modified_date")?,
        synced: r.get("synced")?,
    })
}

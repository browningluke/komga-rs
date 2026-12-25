//! Ports `ReadListDao.kt`.
use super::{delete_all as delete_all_from, delete_eq, delete_in};
use crate::connection::{Conn, Result, Row};
use crate::sql::{self, col, unicode_3};
use crate::temp_table::TempTable;
use komga_core::model::{ReadList, now};
use komga_core::page::{Page, Pageable};
use komga_core::search::SearchContext;
use sea_query::{Expr, ExprTrait, Order, Query, SelectStatement};
use std::collections::{BTreeMap, HashMap};

/// Joins the books of read lists, and their series.
fn join_content(q: &mut SelectStatement, context: &SearchContext) {
    q.left_join("book", col("readlist_book", "book_id").eq(col("book", "id")));
    if context.restrictions.is_restricted() {
        let on = col("series_metadata", "series_id").eq(col("book", "series_id"));
        q.left_join("series_metadata", on);
        q.cond_where(sql::restrictions(&context.restrictions));
    }
    let library_ids = context.library_ids.as_ref();
    q.and_where_option(library_ids.map(|ids| col("book", "library_id").is_in(ids)));
}

/// Ids of the read lists with at least one book that the user can see. `None` when there is nothing to filter.
///
/// Like in the original, empty read lists are returned when the only restriction is an age to exclude.
fn select_visible(context: &SearchContext, belongs_to_library_ids: Option<&[String]>) -> Option<SelectStatement> {
    if belongs_to_library_ids.is_none() && context.library_ids.is_none() && !context.restrictions.is_restricted() {
        return None;
    }
    let mut q = Query::select().column(("readlist", "id")).from("readlist").take();
    q.left_join(
        "readlist_book",
        col("readlist", "id").eq(col("readlist_book", "readlist_id")),
    );
    join_content(&mut q, context);
    q.and_where_option(belongs_to_library_ids.map(|ids| col("book", "library_id").is_in(ids)));
    Some(q)
}

/// The original groups by all columns, which sorts by id.
fn select_base(context: &SearchContext, belongs_to_library_ids: Option<&[String]>) -> SelectStatement {
    let visible = select_visible(context, belongs_to_library_ids);
    sql::select_all("readlist")
        .and_where_option(visible.map(|v| col("readlist", "id").in_subquery(v)))
        .take()
}

fn by_id(q: &mut SelectStatement) -> &mut SelectStatement {
    q.order_by(("readlist", "id"), Order::Asc)
}

/// Books that the user can't see are removed.
pub async fn find_by_id_or_null(c: &mut Conn, read_list_id: &str, context: &SearchContext) -> Result<Option<ReadList>> {
    let query = select_base(context, None)
        .and_where(col("readlist", "id").eq(read_list_id))
        .take();
    let rows = c.fetch_all(&query).await?;
    Ok(to_domain(c, &rows, context).await?.pop())
}

/// Read lists with at least one book in the libraries of `belongs_to_library_ids`. Books that the user can't see are
/// removed.
///
/// `read_list_ids` are the results of the full text search: `None` without a search, and sorted by relevance otherwise.
pub async fn find_all(
    c: &mut Conn,
    context: &SearchContext,
    pageable: &Pageable,
    belongs_to_library_ids: Option<&[String]>,
    read_list_ids: Option<Vec<String>>,
) -> Result<Page<ReadList>> {
    let dialect = c.dialect();
    let id = || col("readlist", "id");
    let found = read_list_ids.map(|ids| (!ids.is_empty(), TempTable::new(dialect, ids)));
    let mut query = select_base(context, belongs_to_library_ids);
    query.and_where_option(found.as_ref().map(|(_, ids)| id().in_subquery(ids.select())));
    let count = query.clone().clear_selects().expr(sql::count_all()).take();
    let mut sorted = false;
    for s in &pageable.sort {
        let order = if s.ascending { Order::Asc } else { Order::Desc };
        match (s.property.as_str(), &found) {
            ("relevance", Some((true, ids))) => sql::order_by_relevance(&mut query, ids, id(), order),
            ("name", _) => sql::order_by(&mut query, unicode_3(col("readlist", "name"), dialect), order),
            ("createdDate", _) => sql::order_by(&mut query, col("readlist", "created_date"), order),
            ("lastModifiedDate", _) => sql::order_by(&mut query, col("readlist", "last_modified_date"), order),
            _ => continue,
        }
        sorted = true;
    }
    by_id(&mut query);
    let (rows, total) = c.fetch_page_rows(query, &count, pageable).await?;
    let read_lists = to_domain(c, &rows, context).await?;
    let total = total.unwrap_or(read_lists.len() as u64);
    Ok(Page::new(read_lists, pageable, total, sorted))
}

/// Read lists which contain a book, if the user can see it. Books that the user can't see are removed.
pub async fn find_all_containing_book_id(
    c: &mut Conn,
    contains_book_id: &str,
    context: &SearchContext,
) -> Result<Vec<ReadList>> {
    // like in the original, the library of the book itself is not checked
    let of_book = SearchContext {
        library_ids: None,
        ..context.clone()
    };
    let mut containing = Query::select()
        .column(("readlist_book", "readlist_id"))
        .from("readlist_book")
        .take();
    join_content(&mut containing, &of_book);
    containing.and_where(col("readlist_book", "book_id").eq(contains_book_id));
    let mut query = select_base(context, None);
    query.and_where(col("readlist", "id").in_subquery(containing));
    let rows = c.fetch_all(by_id(&mut query)).await?;
    to_domain(c, &rows, context).await
}

pub async fn find_all_empty(c: &mut Conn) -> Result<Vec<ReadList>> {
    let with_books = Query::select().column("readlist_id").from("readlist_book").take();
    let query = sql::select_all("readlist")
        .and_where(Expr::col("id").not_in_subquery(with_books))
        .take();
    let rows = c.fetch_all(&query).await?;
    to_domain(c, &rows, &SearchContext::empty()).await
}

fn has_name(name: &str) -> SelectStatement {
    sql::select_all("readlist")
        .and_where(sql::equal_ignore_case(col("readlist", "name"), name))
        .take()
}

pub async fn find_by_name_or_null(c: &mut Conn, name: &str) -> Result<Option<ReadList>> {
    let rows = c.fetch_all(by_id(&mut has_name(name)).limit(1)).await?;
    Ok(to_domain(c, &rows, &SearchContext::empty()).await?.pop())
}

pub async fn insert(c: &mut Conn, read_list: &ReadList) -> Result<()> {
    let mut values = fields(read_list);
    values.push(("id", read_list.id.as_str().into()));
    c.execute(&sql::insert("readlist", values)).await?;
    insert_books(c, read_list).await
}

pub async fn update(c: &mut Conn, read_list: &ReadList) -> Result<()> {
    let mut values = fields(read_list);
    values.push(("last_modified_date", now().into()));
    c.execute(sql::update("readlist", values).and_where(Expr::col("id").eq(read_list.id.as_str())))
        .await?;
    delete_eq(c, &["readlist_book"], "readlist_id", &read_list.id).await?;
    insert_books(c, read_list).await
}

fn fields(r: &ReadList) -> sql::Fields {
    vec![
        ("name", r.name.as_str().into()),
        ("summary", r.summary.as_str().into()),
        ("ordered", r.ordered.into()),
        ("book_count", (r.book_ids.len() as i32).into()),
    ]
}

async fn insert_books(c: &mut Conn, read_list: &ReadList) -> Result<()> {
    let books = read_list.book_ids.iter();
    let rows = books.map(|(number, id)| [read_list.id.as_str().into(), id.as_str().into(), (*number).into()]);
    c.insert_all("readlist_book", ["readlist_id", "book_id", "number"], rows)
        .await
}

pub async fn remove_book_from_all(c: &mut Conn, book_id: &str) -> Result<()> {
    delete_eq(c, &["readlist_book"], "book_id", book_id).await
}

pub async fn remove_books_from_all(c: &mut Conn, book_ids: &[String]) -> Result<()> {
    delete_in(c, &["readlist_book"], "book_id", book_ids).await
}

pub async fn delete(c: &mut Conn, read_list_id: &str) -> Result<()> {
    delete_eq(c, &["readlist_book"], "readlist_id", read_list_id).await?;
    delete_eq(c, &["readlist"], "id", read_list_id).await
}

pub async fn delete_by_ids(c: &mut Conn, read_list_ids: &[String]) -> Result<()> {
    delete_in(c, &["readlist_book"], "readlist_id", read_list_ids).await?;
    delete_in(c, &["readlist"], "id", read_list_ids).await
}

pub async fn delete_all(c: &mut Conn) -> Result<()> {
    delete_all_from(c, &["readlist_book", "readlist"]).await
}

pub async fn exists_by_name(c: &mut Conn, name: &str) -> Result<bool> {
    c.exists(has_name(name)).await
}

pub async fn count(c: &mut Conn) -> Result<i64> {
    c.count(sql::select_all("readlist")).await
}

/// Loads the books that the user can see.
async fn to_domain(c: &mut Conn, rows: &[Row], context: &SearchContext) -> Result<Vec<ReadList>> {
    let mut read_lists = Vec::with_capacity(rows.len());
    for rows in rows.chunks(super::CHILDREN_CHUNK) {
        let ids = rows.iter().map(|r| r.get("id")).collect::<Result<Vec<String>>>()?;
        let mut query = sql::select_all("readlist_book")
            .and_where(col("readlist_book", "readlist_id").is_in(ids))
            .take();
        if context.library_ids.is_some() || context.restrictions.is_restricted() {
            join_content(&mut query, context);
        }
        let mut books: HashMap<String, BTreeMap<i32, String>> = HashMap::new();
        for r in c.fetch_all(&query).await? {
            let book_ids = books.entry(r.get("readlist_id")?).or_default();
            book_ids.insert(r.get("number")?, r.get("book_id")?);
        }
        for r in rows {
            let id: String = r.get("id")?;
            let book_ids = books.remove(&id).unwrap_or_default();
            read_lists.push(ReadList {
                name: r.get("name")?,
                summary: r.get("summary")?,
                ordered: r.get("ordered")?,
                created_date: r.get("created_date")?,
                last_modified_date: r.as_read(r.get("last_modified_date")?),
                filtered: r.get::<i32>("book_count")? != book_ids.len() as i32,
                book_ids,
                id,
            });
        }
    }
    Ok(read_lists)
}

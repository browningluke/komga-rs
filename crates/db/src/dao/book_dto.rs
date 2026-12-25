//! Ports `BookDtoDao.kt`.
use super::book_common::get_books_on_deck_query;
use super::{children, take_children};
use crate::book_search_helper;
use crate::connection::{Columns, Conn, DbError, Result, Row};
use crate::required_join::{RequiredJoin, RequiredJoins, join_books, rlb_alias};
use crate::sql::{self, col, no_case, unicode_3};
use crate::temp_table::TempTable;
use komga_core::dto::{BookDto, BookMetadataDto, MediaDto, ReadProgressDto, format_size};
use komga_core::language::to_utc;
use komga_core::model::{Author, ContentRestrictions, NotableEntity, ReadList, WebLink};
use komga_core::page::{Page, Pageable, SortOrder};
use komga_core::search::{BookCondition, SearchContext};
use komga_core::url::url_to_file_path;
use sea_query::{Condition, Expr, ExprTrait, Func, JoinType, Order, Query, SelectStatement};
use std::collections::HashMap;

/// In the order used by [`to_dto`].
#[rustfmt::skip]
const COLUMNS: [(&str, &[&str]); 5] = [
    ("book", &[
        "id", "series_id", "library_id", "name", "url", "number", "created_date", "last_modified_date",
        "file_last_modified", "file_size", "deleted_date", "file_hash", "oneshot",
    ]),
    ("media", &["status", "media_type", "page_count", "comment", "epub_divina_compatible", "epub_is_kepub"]),
    ("book_metadata", &[
        "title", "title_lock", "summary", "summary_lock", "number", "number_lock", "number_sort", "number_sort_lock",
        "release_date", "release_date_lock", "authors_lock", "notable_entities_lock", "tags_lock", "isbn", "isbn_lock",
        "links_lock", "created_date", "last_modified_date",
    ]),
    ("series_metadata", &["title"]),
    ("read_progress", &[
        "user_id", "page", "completed", "read_date", "created_date", "last_modified_date", "device_id", "device_name",
    ]),
];

fn select_columns(q: &mut SelectStatement) {
    q.columns(
        COLUMNS
            .iter()
            .flat_map(|(table, columns)| columns.iter().map(|c| (*table, *c))),
    );
}

/// Joins every table which has columns to select, in the same order as the original.
fn select_base(user_id: &str, joins: &RequiredJoins) -> SelectStatement {
    let mut all: RequiredJoins = [
        RequiredJoin::Media,
        RequiredJoin::BookMetadata,
        RequiredJoin::ReadProgress(user_id.to_string()),
        RequiredJoin::SeriesMetadata,
    ]
    .into();
    all.extend(joins.iter().cloned());
    let mut q = Query::select().from("book").take();
    select_columns(&mut q);
    join_books(&mut q, &all, JoinType::LeftJoin);
    q
}

pub(crate) fn user_id(context: &SearchContext) -> Result<&str> {
    let user_id = context.user_id.as_deref();
    user_id.ok_or_else(|| DbError::InvalidData("Missing userId in search context".to_string()))
}

fn sort_field(property: &str, dialect: crate::Dialect) -> Option<Expr> {
    Some(match property {
        "name" => unicode_3(col("book", "name"), dialect),
        "series" => unicode_3(col("series_metadata", "title_sort"), dialect),
        "created" | "createdDate" => col("book", "created_date"),
        "lastModified" | "lastModifiedDate" => col("book", "last_modified_date"),
        "fileSize" | "size" => col("book", "file_size"),
        "fileHash" => col("book", "file_hash"),
        "url" => no_case(col("book", "url"), dialect),
        "media.status" => no_case(col("media", "status"), dialect),
        "media.comment" => no_case(col("media", "comment"), dialect),
        "media.mediaType" => no_case(col("media", "media_type"), dialect),
        "media.pagesCount" => col("media", "page_count"),
        "metadata.title" => unicode_3(col("book_metadata", "title"), dialect),
        "metadata.numberSort" => col("book_metadata", "number_sort"),
        "metadata.releaseDate" => col("book_metadata", "release_date"),
        "readProgress.lastModified" => col("read_progress", "last_modified_date"),
        "readProgress.readDate" => col("read_progress", "read_date"),
        _ => return None,
    })
}

fn order(s: &SortOrder) -> Order {
    if s.ascending { Order::Asc } else { Order::Desc }
}

/// `book_ids` are the results of the full text search: `None` without a search, and sorted by relevance otherwise.
///
/// Books can be sorted by `relevance` if there is a search, and by `readList.number` if the condition selects a read
/// list.
pub async fn find_all(
    c: &mut Conn,
    condition: Option<&BookCondition>,
    context: &SearchContext,
    pageable: &Pageable,
    book_ids: Option<Vec<String>>,
) -> Result<Page<BookDto>> {
    let user_id = user_id(context)?;
    let dialect = c.dialect();
    let (condition, joins) = book_search_helper::to_condition(condition, context, dialect);
    let found = book_ids.map(|ids| (!ids.is_empty(), TempTable::new(dialect, ids)));

    let mut query = select_base(user_id, &joins);
    let mut count = Query::select().expr(sql::count_all()).from("book").take();
    join_books(&mut count, &joins, JoinType::LeftJoin);
    for q in [&mut query, &mut count] {
        q.cond_where(condition.clone());
        q.and_where_option(
            found
                .as_ref()
                .map(|(_, ids)| col("book", "id").in_subquery(ids.select())),
        );
    }

    let read_list_number = joins.iter().find_map(|j| match j {
        RequiredJoin::ReadList(id) => Some(Expr::col((rlb_alias(id), "number"))),
        _ => None,
    });
    let mut sorted = false;
    for s in &pageable.sort {
        match (s.property.as_str(), &found) {
            ("relevance", Some((true, ids))) => {
                sql::order_by_relevance(&mut query, ids, col("book", "id"), order(s));
            }
            ("readList.number", _) => match &read_list_number {
                Some(number) => _ = query.order_by_expr(number.clone(), order(s)),
                None => continue,
            },
            (property, _) => match sort_field(property, dialect) {
                Some(field) => sql::order_by(&mut query, field, order(s)),
                None => continue,
            },
        }
        sorted = true;
    }
    sql::tie_breaker(&mut query, dialect, col("book", "id"));

    let (rows, total) = c.fetch_page_rows(query, &count, pageable).await?;
    let books = to_dtos(c, rows).await?;
    let total = total.unwrap_or(books.len() as u64);
    Ok(Page::new(books, pageable, total, sorted))
}

async fn fetch_first(c: &mut Conn, query: &mut SelectStatement) -> Result<Option<BookDto>> {
    let rows = c.fetch_all(query.limit(1)).await?;
    Ok(to_dtos(c, rows).await?.pop())
}

pub async fn find_by_id_or_null(c: &mut Conn, book_id: &str, user_id: &str) -> Result<Option<BookDto>> {
    let mut query = select_base(user_id, &RequiredJoins::new());
    fetch_first(c, query.and_where(col("book", "id").eq(book_id))).await
}

pub async fn find_previous_in_series_or_null(c: &mut Conn, book_id: &str, user_id: &str) -> Result<Option<BookDto>> {
    find_sibling_series(c, book_id, user_id, false).await
}

pub async fn find_next_in_series_or_null(c: &mut Conn, book_id: &str, user_id: &str) -> Result<Option<BookDto>> {
    find_sibling_series(c, book_id, user_id, true).await
}

pub async fn find_previous_in_read_list_or_null(
    c: &mut Conn,
    read_list: &ReadList,
    book_id: &str,
    context: &SearchContext,
) -> Result<Option<BookDto>> {
    find_sibling_read_list(c, read_list, book_id, context, false).await
}

pub async fn find_next_in_read_list_or_null(
    c: &mut Conn,
    read_list: &ReadList,
    book_id: &str,
    context: &SearchContext,
) -> Result<Option<BookDto>> {
    find_sibling_read_list(c, read_list, book_id, context, true).await
}

/// The first row before or after a value.
fn seek(q: &mut SelectStatement, field: Expr, value: impl Into<Expr>, next: bool) -> &mut SelectStatement {
    if next {
        q.and_where(field.clone().gt(value)).order_by_expr(field, Order::Asc)
    } else {
        q.and_where(field.clone().lt(value)).order_by_expr(field, Order::Desc)
    }
}

async fn find_sibling_series(c: &mut Conn, book_id: &str, user_id: &str, next: bool) -> Result<Option<BookDto>> {
    let number_sort = || col("book_metadata", "number_sort");
    let query = Query::select()
        .column(("book", "series_id"))
        .expr(number_sort())
        .from("book")
        .inner_join("book_metadata", col("book", "id").eq(col("book_metadata", "book_id")))
        .and_where(col("book", "id").eq(book_id))
        .take();
    let Some(row) = c.fetch_optional(&query).await? else {
        return Ok(None);
    };
    let mut query = select_base(user_id, &RequiredJoins::new());
    query.and_where(col("book", "series_id").eq(row.at::<&str>(0)?));
    fetch_first(c, seek(&mut query, number_sort(), row.at::<f32>(1)?, next)).await
}

async fn find_sibling_read_list(
    c: &mut Conn,
    read_list: &ReadList,
    book_id: &str,
    context: &SearchContext,
    next: bool,
) -> Result<Option<BookDto>> {
    let user_id = user_id(context)?;
    let in_read_list = RequiredJoin::ReadList(read_list.id.clone());
    let number = || Expr::col((rlb_alias(&read_list.id), "number"));
    let mut visible = Condition::all();
    if context.restrictions.is_restricted() {
        visible = visible.add(sql::restrictions(&context.restrictions));
    }
    let library_ids = context.library_ids.as_ref();
    visible = visible.add_option(library_ids.map(|ids| col("book", "library_id").is_in(ids)));

    if read_list.ordered {
        let mut query = Query::select().expr(number()).from("book").take();
        join_books(&mut query, &[in_read_list.clone()].into(), JoinType::LeftJoin);
        query
            .and_where(col("book", "id").eq(book_id))
            .and_where(number().is_not_null())
            .and_where_option(library_ids.map(|ids| col("book", "library_id").is_in(ids)));
        let Some(current) = c.fetch_column::<i32>(&query).await?.pop() else {
            return Ok(None);
        };
        let mut query = select_base(user_id, &[in_read_list].into());
        query.cond_where(visible);
        return fetch_first(c, seek(&mut query, number(), current, next)).await;
    }

    // release dates can be missing, and many books can have the same one, so the position in the list is used instead
    let joins = [in_read_list, RequiredJoin::BookMetadata, RequiredJoin::SeriesMetadata].into();
    let mut query = Query::select().column(("book", "id")).from("book").take();
    join_books(&mut query, &joins, JoinType::LeftJoin);
    query.and_where(number().is_not_null()).cond_where(visible);
    sql::order_by(&mut query, col("book_metadata", "release_date"), Order::Asc);
    sql::tie_breaker(&mut query, c.dialect(), col("book", "id"));
    let ids: Vec<String> = c.fetch_column(&query).await?;
    let index = ids.iter().position(|id| id == book_id);
    let sibling = index.and_then(|i| if next { i.checked_add(1) } else { i.checked_sub(1) });
    match sibling.and_then(|i| ids.get(i)) {
        Some(id) => find_by_id_or_null(c, id, user_id).await,
        None => Ok(None),
    }
}

pub async fn find_all_on_deck(
    c: &mut Conn,
    user_id: &str,
    filter_on_library_ids: Option<&[String]>,
    pageable: &Pageable,
    restrictions: &ContentRestrictions,
) -> Result<Page<BookDto>> {
    let on_deck = get_books_on_deck_query(user_id, restrictions, filter_on_library_ids);
    let mut query = on_deck.query;
    let count = query.clone().expr(sql::count_all()).take();
    select_columns(&mut query);
    sql::order_by(&mut query, on_deck.most_recent_read_date, Order::Desc);
    sql::tie_breaker(&mut query, c.dialect(), col("book", "id"));
    let (rows, total) = c.fetch_page_rows(query, &count, pageable).await?;
    let books = to_dtos(c, rows).await?;
    let total = total.unwrap_or(books.len() as u64);
    Ok(Page::new(books, pageable, total, false))
}

/// Books with the same hash and size.
pub async fn find_all_duplicates(c: &mut Conn, user_id: &str, pageable: &Pageable) -> Result<Page<BookDto>> {
    let count = || Expr::from(Func::count(Expr::col("id")));
    let hashes = Query::select()
        .column("file_hash")
        .from("book")
        .and_where(Expr::col("file_hash").ne(""))
        .group_by_columns(["file_hash", "file_size"])
        .and_having(count().gt(1))
        .take();
    // like in the original, only one size is counted for each hash, and books with another size are returned
    let mut counts: HashMap<String, i64> = HashMap::new();
    for row in c.fetch_all(hashes.clone().expr(count())).await? {
        counts.insert(row.at(0)?, row.at(1)?);
    }
    let total = counts.into_values().sum::<i64>() as u64;

    let dialect = c.dialect();
    let mut query = select_base(user_id, &RequiredJoins::new());
    query.and_where(col("book", "file_hash").in_subquery(hashes));
    let sorted = sql::sort_by(&mut query, &pageable.sort, |p| sort_field(p, dialect));
    sql::tie_breaker(&mut query, dialect, col("book", "id"));
    if let Some((limit, offset)) = pageable.limit_offset() {
        query.limit(limit).offset(offset);
    }
    let rows = c.fetch_all(&query).await?;
    let books = to_dtos(c, rows).await?;
    Ok(Page::new(books, pageable, total, sorted))
}

/// Loads the values of child tables with a few queries for many books.
async fn to_dtos(c: &mut Conn, rows: Vec<Row>) -> Result<Vec<BookDto>> {
    let mut books = rows.iter().map(to_dto).collect::<Result<Vec<_>>>()?;
    drop(rows);
    for books in books.chunks_mut(super::CHILDREN_CHUNK) {
        let ids: Vec<String> = books.iter().map(|b| b.id.clone()).collect();
        let mut authors = children(c, "book_metadata_author", "book_id", &ids).await?;
        let mut tags = children(c, "book_metadata_tag", "book_id", &ids).await?;
        let mut links = children(c, "book_metadata_link", "book_id", &ids).await?;
        let mut entities = children(c, "book_metadata_notable_entities", "book_id", &ids).await?;
        for BookDto { id, metadata, .. } in books {
            metadata.authors = take_children(&mut authors, id, author)?;
            metadata.tags = take_children(&mut tags, id, |r| r.get("tag"))?;
            metadata.links = take_children(&mut links, id, web_link)?;
            metadata.notable_entities = take_children(&mut entities, id, notable_entity)?;
        }
    }
    Ok(books)
}

pub(crate) fn author(r: &Row) -> Result<Author> {
    Ok(Author {
        name: r.get("name")?,
        role: r.get("role")?,
    })
}

pub(crate) fn notable_entity(r: &Row) -> Result<NotableEntity> {
    Ok(NotableEntity {
        kind: r.get("kind")?,
        name: r.get("name")?,
    })
}

pub(crate) fn web_link(r: &Row) -> Result<WebLink> {
    Ok(WebLink {
        label: r.get("label")?,
        url: r.get("url")?,
    })
}

/// Fields are read in the order of [`COLUMNS`].
fn to_dto(row: &Row) -> Result<BookDto> {
    let mut r = Columns::new(row);
    let id = r.next()?;
    let series_id = r.next()?;
    let library_id = r.next()?;
    let name = r.next()?;
    let url = url_to_file_path(r.next()?);
    let number = r.next()?;
    let created = r.next()?;
    let last_modified = row.as_read(r.next()?);
    let file_last_modified = to_utc(r.next()?);
    let size_bytes = r.next()?;
    let deleted = r.next::<Option<chrono::NaiveDateTime>>()?.is_some();
    let file_hash = r.next()?;
    let oneshot = r.next()?;
    let media = MediaDto {
        status: r.next()?,
        media_type: r.next::<Option<String>>()?.unwrap_or_default(),
        pages_count: r.next()?,
        comment: r.next::<Option<String>>()?.unwrap_or_default(),
        epub_divina_compatible: r.next()?,
        epub_is_kepub: r.next()?,
    };
    let metadata = BookMetadataDto {
        title: r.next()?,
        title_lock: r.next()?,
        summary: r.next()?,
        summary_lock: r.next()?,
        number: r.next()?,
        number_lock: r.next()?,
        number_sort: r.next()?,
        number_sort_lock: r.next()?,
        release_date: r.next()?,
        release_date_lock: r.next()?,
        authors: vec![],
        authors_lock: r.next()?,
        notable_entities: vec![],
        notable_entities_lock: r.next()?,
        tags: Default::default(),
        tags_lock: r.next()?,
        isbn: r.next()?,
        isbn_lock: r.next()?,
        links: vec![],
        links_lock: r.next()?,
        created: r.next()?,
        last_modified: r.next()?,
    };
    let series_title = r.next()?;
    let has_progress = r.next::<Option<&str>>()?.is_some();
    let read_progress = if has_progress {
        Some(ReadProgressDto {
            page: r.next()?,
            completed: r.next()?,
            read_date: r.next()?,
            created: r.next()?,
            last_modified: r.next()?,
            device_id: r.next()?,
            device_name: r.next()?,
        })
    } else {
        None
    };
    Ok(BookDto {
        id,
        series_id,
        series_title,
        library_id,
        name,
        url,
        number,
        created,
        last_modified,
        file_last_modified,
        size_bytes,
        size: format_size(size_bytes),
        media,
        metadata,
        read_progress,
        deleted,
        file_hash,
        oneshot,
    })
}

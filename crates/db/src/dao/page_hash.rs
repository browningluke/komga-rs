//! Ports `PageHashDao.kt`.
use crate::connection::{Conn, Result, Row};
use crate::sql::{self, col};
use indexmap::IndexMap;
use komga_core::model::{
    BookPage, BookPageNumbered, PageHashAction, PageHashKnown, PageHashMatch, PageHashUnknown, now,
};
use komga_core::page::{Page, Pageable};
use sea_query::{Asterisk, Condition, Expr, ExprTrait, Func, Query};

fn sorts_known(property: &str) -> Option<Expr> {
    let column = |name| Some(col("page_hash", name));
    match property {
        "hash" => column("hash"),
        "matchCount" => Some(Expr::col("count")),
        "deleteCount" => column("delete_count"),
        "deleteSize" => Some(col("page_hash", "size").mul(col("page_hash", "delete_count"))),
        "fileSize" | "size" => column("size"),
        "createdDate" | "created" => column("created_date"),
        "lastModifiedDate" | "lastModified" => column("last_modified_date"),
        _ => None,
    }
}

fn sorts_unknown(property: &str) -> Option<Expr> {
    match property {
        "hash" => Some(col("media_page", "file_hash")),
        "fileSize" | "size" => Some(col("media_page", "file_size")),
        "matchCount" => Some(Expr::col("count")),
        "totalSize" => Some(Expr::col("total_size")),
        "url" => Some(col("book", "url")),
        "bookId" => Some(col("book", "id")),
        "pageNumber" => Some(col("media_page", "number")),
        _ => None,
    }
}

pub async fn find_known(c: &mut Conn, page_hash: &str) -> Result<Option<PageHashKnown>> {
    let query = sql::select_all("page_hash")
        .and_where(Expr::col("hash").eq(page_hash))
        .take();
    let row = c.fetch_optional(&query).await?;
    row.map(|r| to_domain(&r, 0)).transpose()
}

pub async fn find_all_known(
    c: &mut Conn,
    actions: Option<&[PageHashAction]>,
    pageable: &Pageable,
) -> Result<Page<PageHashKnown>> {
    let mut query = Query::select()
        .column(("page_hash", Asterisk))
        .expr_as(Func::count(col("media_page", "file_hash")), "count")
        .from("page_hash")
        .left_join(
            "media_page",
            col("page_hash", "hash").eq(col("media_page", "file_hash")),
        )
        .and_where_option(actions.map(|a| col("page_hash", "action").is_in(a.iter().map(|a| a.as_str()))))
        .group_by_col(("page_hash", "hash"))
        .take();
    let sorted = sql::sort_by(&mut query, &pageable.sort, sorts_known);
    sql::tie_breaker(&mut query, c.dialect(), col("page_hash", "hash"));
    c.fetch_page(query, pageable, sorted, |r| to_domain(r, r.get::<i64>("count")? as i32))
        .await
}

pub async fn find_all_unknown(c: &mut Conn, pageable: &Pageable) -> Result<Page<PageHashUnknown>> {
    let book_count = || Expr::from(Func::count(col("media_page", "book_id")));
    // the file size is not part of the grouping, and must be aggregated
    let file_size = || Expr::from(Func::max(col("media_page", "file_size")));
    let known = Query::select()
        .expr(Expr::cust("1"))
        .from("page_hash")
        .and_where(col("page_hash", "hash").eq(col("media_page", "file_hash")))
        .take();
    let mut query = Query::select()
        .column(("media_page", "file_hash"))
        .expr_as(file_size(), "file_size")
        .expr_as(book_count(), "count")
        .expr_as(book_count().mul(file_size()), "total_size")
        .from("media_page")
        .and_where(col("media_page", "file_hash").ne(""))
        .and_where(Expr::not_exists(known))
        .group_by_col(("media_page", "file_hash"))
        .and_having(book_count().gt(Expr::cust("1")))
        .take();
    let sorted = sql::sort_by(&mut query, &pageable.sort, |p| match p {
        "fileSize" | "size" => Some(file_size()),
        p => sorts_unknown(p),
    });
    sql::tie_breaker(&mut query, c.dialect(), col("media_page", "file_hash"));
    c.fetch_page(query, pageable, sorted, |r| {
        Ok(PageHashUnknown {
            hash: r.get("file_hash")?,
            size: positive(r.get("file_size")?),
            match_count: r.get::<i64>("count")? as i32,
        })
    })
    .await
}

pub async fn find_matches_by_hash(c: &mut Conn, page_hash: &str, pageable: &Pageable) -> Result<Page<PageHashMatch>> {
    let mut query = Query::select()
        .columns([
            ("media_page", "book_id"),
            ("book", "url"),
            ("media_page", "number"),
            ("media_page", "file_name"),
            ("media_page", "file_size"),
            ("media_page", "media_type"),
        ])
        .from("media_page")
        .left_join("book", col("media_page", "book_id").eq(col("book", "id")))
        .and_where(col("media_page", "file_hash").eq(page_hash))
        .take();
    let sorted = sql::sort_by(&mut query, &pageable.sort, sorts_unknown);
    sql::tie_breaker(&mut query, c.dialect(), col("media_page", "book_id"));
    sql::tie_breaker(&mut query, c.dialect(), col("media_page", "number"));
    c.fetch_page(query, pageable, sorted, |r| {
        Ok(PageHashMatch {
            book_id: r.get("book_id")?,
            url: r.get("url")?,
            page_number: r.get::<i32>("number")? + 1,
            file_name: r.get("file_name")?,
            file_size: r.get::<Option<i64>>("file_size")?.unwrap_or_default(),
            media_type: r.get("media_type")?,
        })
    })
    .await
}

/// Pages grouped by book.
pub async fn find_matches_by_known_hash_action(
    c: &mut Conn,
    actions: &[PageHashAction],
    library_id: Option<&str>,
) -> Result<IndexMap<String, Vec<BookPageNumbered>>> {
    let mut query = Query::select()
        .columns(["book_id", "file_name", "number", "file_hash", "media_type", "file_size"].map(|n| ("media_page", n)))
        .from("media_page")
        .inner_join("page_hash", col("media_page", "file_hash").eq(col("page_hash", "hash")))
        .and_where(col("page_hash", "action").is_in(actions.iter().map(|a| a.as_str())))
        .take();
    if let Some(library_id) = library_id {
        query
            .inner_join(
                "book",
                Condition::all().add(col("book", "id").eq(col("media_page", "book_id"))),
            )
            .and_where(col("book", "library_id").eq(library_id));
    }
    let mut matches: IndexMap<String, Vec<BookPageNumbered>> = IndexMap::new();
    for r in c.fetch_all(&query).await? {
        matches.entry(r.get("book_id")?).or_default().push(BookPageNumbered {
            page: BookPage {
                file_name: r.get("file_name")?,
                media_type: r.get("media_type")?,
                dimension: None,
                file_hash: r.get("file_hash")?,
                file_size: r.get("file_size")?,
            },
            page_number: r.get::<i32>("number")? + 1,
        });
    }
    Ok(matches)
}

pub async fn get_known_thumbnail(c: &mut Conn, page_hash: &str) -> Result<Option<Vec<u8>>> {
    let query = Query::select()
        .column("thumbnail")
        .from("page_hash_thumbnail")
        .and_where(Expr::col("hash").eq(page_hash))
        .take();
    Ok(c.fetch_column(&query).await?.pop())
}

pub async fn insert(c: &mut Conn, page_hash: &PageHashKnown, thumbnail: Option<Vec<u8>>) -> Result<()> {
    c.execute(&sql::insert(
        "page_hash",
        vec![
            ("hash", page_hash.hash.as_str().into()),
            ("size", positive(page_hash.size).into()),
            ("action", page_hash.action.as_str().into()),
        ],
    ))
    .await?;
    if let Some(thumbnail) = thumbnail {
        let values = vec![
            ("hash", page_hash.hash.as_str().into()),
            ("thumbnail", thumbnail.into()),
        ];
        c.execute(&sql::insert("page_hash_thumbnail", values)).await?;
    }
    Ok(())
}

pub async fn update(c: &mut Conn, page_hash: &PageHashKnown) -> Result<()> {
    let values = vec![
        ("action", page_hash.action.as_str().into()),
        ("size", positive(page_hash.size).into()),
        ("delete_count", page_hash.delete_count.into()),
        ("last_modified_date", now().into()),
    ];
    c.execute(sql::update("page_hash", values).and_where(Expr::col("hash").eq(page_hash.hash.as_str())))
        .await?;
    Ok(())
}

fn positive(size: Option<i64>) -> Option<i64> {
    size.filter(|s| *s >= 0)
}

fn to_domain(r: &Row, match_count: i32) -> Result<PageHashKnown> {
    Ok(PageHashKnown {
        hash: r.get("hash")?,
        size: positive(r.get("size")?),
        action: r.parse("action")?,
        delete_count: r.get("delete_count")?,
        match_count,
        created_date: r.get("created_date")?,
        last_modified_date: r.get("last_modified_date")?,
    })
}

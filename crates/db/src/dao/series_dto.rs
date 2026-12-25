//! Ports `SeriesDtoDao.kt`.
use super::book_dto::{author, notable_entity, user_id, web_link};
use super::{children, take_children};
use crate::connection::{Columns, Conn, Result, Row};
use crate::required_join::{RequiredJoin, RequiredJoins, cs_alias, join_series};
use crate::sql::{self, col, unicode_3};
use crate::temp_table::TempTable;
use crate::{Dialect, series_search_helper};
use komga_core::dto::{BookMetadataAggregationDto, GroupCountDto, SeriesDto, SeriesMetadataDto};
use komga_core::model::AlternateTitle;
use komga_core::page::{Page, Pageable};
use komga_core::search::{SearchContext, SearchField, SeriesCondition, SeriesSearch};
use komga_core::url::url_to_file_path;
use sea_query::{Condition, Expr, ExprTrait, Func, JoinType, Order, Query, SelectStatement};

/// In the order used by [`to_dto`].
#[rustfmt::skip]
const COLUMNS: [(&str, &[&str]); 4] = [
    ("series", &[
        "id", "library_id", "name", "url", "created_date", "last_modified_date", "file_last_modified", "book_count",
        "deleted_date", "oneshot",
    ]),
    ("series_metadata", &[
        "status", "status_lock", "title", "title_lock", "title_sort", "title_sort_lock", "summary", "summary_lock",
        "reading_direction", "reading_direction_lock", "publisher", "publisher_lock", "age_rating", "age_rating_lock",
        "language", "language_lock", "genres_lock", "tags_lock", "total_book_count", "total_book_count_lock",
        "sharing_labels_lock", "links_lock", "alternate_titles_lock", "created_date", "last_modified_date",
    ]),
    ("book_metadata_aggregation", &[
        "release_date", "summary", "summary_number", "created_date", "last_modified_date",
    ]),
    ("read_progress_series", &["read_count", "in_progress_count"]),
];

/// Joins every table which has columns to select, in the same order as the original.
fn select_base(user_id: &str, joins: &RequiredJoins) -> SelectStatement {
    let mut all: RequiredJoins = [
        RequiredJoin::SeriesMetadata,
        RequiredJoin::BookMetadataAggregation,
        RequiredJoin::ReadProgress(user_id.to_string()),
    ]
    .into();
    all.extend(joins.iter().cloned());
    let mut q = Query::select().from("series").take();
    q.columns(
        COLUMNS
            .iter()
            .flat_map(|(table, columns)| columns.iter().map(|c| (*table, *c))),
    );
    join_series(&mut q, &all, JoinType::LeftJoin);
    q
}

fn sort_field(property: &str, dialect: Dialect) -> Option<Expr> {
    Some(match property {
        "metadata.titleSort" => unicode_3(col("series_metadata", "title_sort"), dialect),
        "createdDate" | "created" => col("series", "created_date"),
        "lastModifiedDate" | "lastModified" => col("series", "last_modified_date"),
        "booksMetadata.releaseDate" => col("book_metadata_aggregation", "release_date"),
        "readDate" => col("read_progress_series", "most_recent_read_date"),
        "name" => unicode_3(col("series", "name"), dialect),
        "booksCount" => col("series", "book_count"),
        "random" => Expr::cust("random()"),
        _ => return None,
    })
}

/// `series_ids` are the results of the full text search: `None` without a search, and sorted by relevance otherwise.
/// The full text of `search` is not used.
///
/// Series can be sorted by `relevance` if there is a search, and by `collection.number` if the condition selects a
/// collection.
pub async fn find_all(
    c: &mut Conn,
    search: &SeriesSearch,
    context: &SearchContext,
    pageable: &Pageable,
    series_ids: Option<Vec<String>>,
) -> Result<Page<SeriesDto>> {
    let (condition, joins) = to_condition(search, context, c.dialect());
    find_all_where(c, condition, joins, context, pageable, series_ids).await
}

/// Series which changed after they were added. The search by regular expression is ignored, like in the original.
pub async fn find_all_recently_updated(
    c: &mut Conn,
    condition: Option<&SeriesCondition>,
    context: &SearchContext,
    pageable: &Pageable,
    series_ids: Option<Vec<String>>,
) -> Result<Page<SeriesDto>> {
    let (condition, joins) = series_search_helper::to_condition(condition, context, c.dialect());
    let updated = col("series", "created_date").ne(col("series", "last_modified_date"));
    find_all_where(c, condition.add(updated), joins, context, pageable, series_ids).await
}

/// Also has the condition of the search by regular expression.
fn to_condition(search: &SeriesSearch, context: &SearchContext, dialect: Dialect) -> (Condition, RequiredJoins) {
    let (condition, mut joins) = series_search_helper::to_condition(search.condition.as_ref(), context, dialect);
    let matches = search.regex_search.as_ref().map(|(regex, field)| {
        joins.insert(RequiredJoin::SeriesMetadata);
        let column = match field {
            SearchField::Title => "title",
            SearchField::TitleSort => "title_sort",
        };
        sql::like_regex(col("series_metadata", column), regex, dialect)
    });
    (condition.add_option(matches), joins)
}

/// Number of series for each first character of their title, for the title used to sort.
pub async fn count_by_first_character(
    c: &mut Conn,
    search: &SeriesSearch,
    context: &SearchContext,
    series_ids: Option<Vec<String>>,
) -> Result<Vec<GroupCountDto>> {
    user_id(context)?;
    let (condition, mut joins) = to_condition(search, context, c.dialect());
    joins.insert(RequiredJoin::SeriesMetadata);
    // PostgreSQL would not consider the expressions to be the same with bound values
    let first_char = || {
        let args = [col("series_metadata", "title_sort"), Expr::cust("1"), Expr::cust("1")];
        Expr::from(Func::lower(Func::cust("substr").args(args)))
    };
    let found = series_ids.map(|ids| TempTable::new(c.dialect(), ids));
    let mut query = Query::select()
        .expr(first_char())
        .expr(sql::count_all())
        .from("series")
        .take();
    join_series(&mut query, &joins, JoinType::LeftJoin);
    query
        .cond_where(condition)
        .and_where_option(found.map(|ids| col("series", "id").in_subquery(ids.select())))
        .add_group_by([first_char()])
        .order_by_expr(first_char(), Order::Asc);
    let rows = c.fetch_all(&query).await?;
    rows.iter()
        .map(|r| {
            Ok(GroupCountDto {
                group: r.at(0)?,
                count: r.at(1)?,
            })
        })
        .collect()
}

pub async fn find_by_id_or_null(c: &mut Conn, series_id: &str, user_id: &str) -> Result<Option<SeriesDto>> {
    let mut query = select_base(user_id, &RequiredJoins::new());
    let rows = c.fetch_all(query.and_where(col("series", "id").eq(series_id))).await?;
    Ok(to_dtos(c, rows).await?.pop())
}

async fn find_all_where(
    c: &mut Conn,
    condition: Condition,
    joins: RequiredJoins,
    context: &SearchContext,
    pageable: &Pageable,
    series_ids: Option<Vec<String>>,
) -> Result<Page<SeriesDto>> {
    let user_id = user_id(context)?;
    let dialect = c.dialect();
    let found = series_ids.map(|ids| (!ids.is_empty(), TempTable::new(dialect, ids)));

    let mut query = select_base(user_id, &joins);
    let mut count = Query::select().expr(sql::count_all()).from("series").take();
    join_series(&mut count, &joins, JoinType::LeftJoin);
    for q in [&mut query, &mut count] {
        q.cond_where(condition.clone());
        q.and_where_option(
            found
                .as_ref()
                .map(|(_, ids)| col("series", "id").in_subquery(ids.select())),
        );
    }

    let collection_number = joins.iter().find_map(|j| match j {
        RequiredJoin::Collection(id) => Some(Expr::col((cs_alias(id), "number"))),
        _ => None,
    });
    let mut sorted = false;
    for s in &pageable.sort {
        let order = if s.ascending { Order::Asc } else { Order::Desc };
        match (s.property.as_str(), &found) {
            ("relevance", Some((true, ids))) => {
                sql::order_by_relevance(&mut query, ids, col("series", "id"), order);
            }
            ("collection.number", _) => match &collection_number {
                Some(number) => _ = query.order_by_expr(number.clone(), order),
                None => continue,
            },
            (property, _) => match sort_field(property, dialect) {
                Some(field) => sql::order_by(&mut query, field, order),
                None => continue,
            },
        }
        sorted = true;
    }
    sql::tie_breaker(&mut query, dialect, col("series", "id"));

    let (rows, total) = c.fetch_page_rows(query, &count, pageable).await?;
    let series = to_dtos(c, rows).await?;
    let total = total.unwrap_or(series.len() as u64);
    Ok(Page::new(series, pageable, total, sorted))
}

/// Loads the values of child tables with a few queries for many series.
async fn to_dtos(c: &mut Conn, rows: Vec<Row>) -> Result<Vec<SeriesDto>> {
    let mut series = rows.iter().map(to_dto).collect::<Result<Vec<_>>>()?;
    drop(rows);
    for series in series.chunks_mut(super::CHILDREN_CHUNK) {
        let ids: Vec<String> = series.iter().map(|s| s.id.clone()).collect();
        let mut genres = children(c, "series_metadata_genre", "series_id", &ids).await?;
        let mut tags = children(c, "series_metadata_tag", "series_id", &ids).await?;
        let mut labels = children(c, "series_metadata_sharing", "series_id", &ids).await?;
        let mut links = children(c, "series_metadata_link", "series_id", &ids).await?;
        let mut titles = children(c, "series_metadata_alternate_title", "series_id", &ids).await?;
        let mut authors = children(c, "book_metadata_aggregation_author", "series_id", &ids).await?;
        let mut entities = children(c, "book_metadata_aggregation_notable_entities", "series_id", &ids).await?;
        let mut book_tags = children(c, "book_metadata_aggregation_tag", "series_id", &ids).await?;
        for s in series {
            let (id, metadata, books_metadata) = (&s.id, &mut s.metadata, &mut s.books_metadata);
            metadata.genres = take_children(&mut genres, id, |r| r.get("genre"))?;
            metadata.tags = take_children(&mut tags, id, |r| r.get("tag"))?;
            metadata.sharing_labels = take_children(&mut labels, id, |r| r.get("label"))?;
            metadata.links = take_children(&mut links, id, web_link)?;
            metadata.alternate_titles = take_children(&mut titles, id, |r| {
                Ok(AlternateTitle {
                    label: r.get("label")?,
                    title: r.get("title")?,
                })
            })?;
            books_metadata.authors = take_children(&mut authors, id, author)?;
            books_metadata.notable_entities = take_children(&mut entities, id, notable_entity)?;
            books_metadata.tags = take_children(&mut book_tags, id, |r| r.get("tag"))?;
        }
    }
    Ok(series)
}

/// Fields are read in the order of [`COLUMNS`].
fn to_dto(row: &Row) -> Result<SeriesDto> {
    let mut r = Columns::new(row);
    let id = r.next()?;
    let library_id = r.next()?;
    let name = r.next()?;
    let url = url_to_file_path(r.next()?);
    let created = r.next()?;
    let last_modified = row.as_read(r.next()?);
    let file_last_modified = r.next()?;
    let books_count: i32 = r.next()?;
    let deleted = r.next::<Option<chrono::NaiveDateTime>>()?.is_some();
    let oneshot = r.next()?;
    let metadata = SeriesMetadataDto {
        status: r.next()?,
        status_lock: r.next()?,
        title: r.next()?,
        title_lock: r.next()?,
        title_sort: r.next()?,
        title_sort_lock: r.next()?,
        summary: r.next()?,
        summary_lock: r.next()?,
        reading_direction: r.next::<Option<String>>()?.unwrap_or_default(),
        reading_direction_lock: r.next()?,
        publisher: r.next()?,
        publisher_lock: r.next()?,
        age_rating: r.next()?,
        age_rating_lock: r.next()?,
        language: r.next()?,
        language_lock: r.next()?,
        genres: Default::default(),
        genres_lock: r.next()?,
        tags: Default::default(),
        tags_lock: r.next()?,
        total_book_count: r.next()?,
        total_book_count_lock: r.next()?,
        sharing_labels: Default::default(),
        sharing_labels_lock: r.next()?,
        links: vec![],
        links_lock: r.next()?,
        alternate_titles: vec![],
        alternate_titles_lock: r.next()?,
        created: r.next()?,
        last_modified: r.next()?,
    };
    let books_metadata = BookMetadataAggregationDto {
        authors: vec![],
        notable_entities: vec![],
        tags: Default::default(),
        release_date: r.next()?,
        summary: r.next()?,
        summary_number: r.next()?,
        created: r.next()?,
        last_modified: r.next()?,
    };
    let books_read_count = r.next::<Option<i32>>()?.unwrap_or(0);
    let books_in_progress_count = r.next::<Option<i32>>()?.unwrap_or(0);
    Ok(SeriesDto {
        id,
        library_id,
        name,
        url,
        created,
        last_modified,
        file_last_modified,
        books_count,
        books_read_count,
        books_unread_count: books_count - books_read_count - books_in_progress_count,
        books_in_progress_count,
        metadata,
        books_metadata,
        deleted,
        oneshot,
    })
}

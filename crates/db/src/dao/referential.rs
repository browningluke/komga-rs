//! Values used by books and series, to filter them. Ports `ReferentialDao.kt`.
//!
//! The functions which don't return a page are for older versions of the API. Their `filter_on_library_ids` are the
//! libraries that the user can see, `None` for all.
use crate::Dialect;
use crate::connection::{Conn, DbError, Result, Row};
use crate::sql::{self, col, unicode_3};
use chrono::NaiveDate;
use komga_core::language::strip_accents;
use komga_core::model::{Author, FilterBy, FilterByEntity, FilterTags, NotableEntity};
use komga_core::page::{Page, Pageable, SortOrder};
use komga_core::search::SearchContext;
use sea_query::{Condition, Expr, ExprTrait, Order, Query, SelectStatement};

type Libraries<'a> = Option<&'a [String]>;

/// What the values of a table belong to.
#[derive(Clone, Copy, PartialEq)]
enum Owner {
    Book,
    Series,
}

#[derive(Clone, Copy, PartialEq)]
enum Scope<'a> {
    All,
    Libraries(&'a [String]),
    Collection(&'a str),
    Series(&'a str),
    ReadList(&'a str),
}

const BOOK_AUTHOR: &str = "book_metadata_author";
const BOOK_TAG: &str = "book_metadata_tag";
const NOTABLE_ENTITY: &str = "book_metadata_notable_entities";
const AGGREGATION: &str = "book_metadata_aggregation";
const SERIES: &str = "series_metadata";
const GENRE: &str = "series_metadata_genre";
const SERIES_TAG: &str = "series_metadata_tag";
const SHARING: &str = "series_metadata_sharing";

/// Different values of the columns, not sorted.
fn select_values(
    table: &'static str,
    owner: Owner,
    columns: &[&'static str],
    scope: Scope,
    filter_on_library_ids: Libraries,
) -> SelectStatement {
    let (owner_table, owner_id) = match owner {
        Owner::Book => ("book", col(table, "book_id")),
        Owner::Series => ("series", col(table, "series_id")),
    };
    let mut q = Query::select()
        .distinct()
        .columns(columns.iter().map(|c| (table, *c)))
        .from(table)
        .take();
    let needs_owner = matches!(scope, Scope::Libraries(_))
        || filter_on_library_ids.is_some()
        || (owner == Owner::Book && matches!(scope, Scope::Series(_)));
    if needs_owner {
        q.inner_join(owner_table, owner_id.clone().eq(col(owner_table, "id")));
    }
    match scope {
        Scope::All => {}
        Scope::Libraries(ids) => _ = q.and_where(col(owner_table, "library_id").is_in(ids)),
        Scope::Series(id) if owner == Owner::Book => _ = q.and_where(col("book", "series_id").eq(id)),
        Scope::Series(id) => _ = q.and_where(owner_id.eq(id)),
        Scope::Collection(id) => {
            q.inner_join("collection_series", owner_id.eq(col("collection_series", "series_id")))
                .and_where(col("collection_series", "collection_id").eq(id));
        }
        Scope::ReadList(id) => {
            q.inner_join("readlist_book", owner_id.eq(col("readlist_book", "book_id")))
                .and_where(col("readlist_book", "readlist_id").eq(id));
        }
    }
    q.and_where_option(filter_on_library_ids.map(|ids| col(owner_table, "library_id").is_in(ids)))
        .take()
}

fn contains(field: Expr, search: &str, dialect: Dialect) -> Expr {
    sql::contains_ignore_case(sql::strip_accents(field), &strip_accents(search), dialect)
}

/// Text values which are not empty, sorted for users.
async fn find_texts(
    c: &mut Conn,
    (table, owner, column): (&'static str, Owner, &'static str),
    scope: Scope<'_>,
    filter: Libraries<'_>,
) -> Result<Vec<String>> {
    let mut q = select_values(table, owner, &[column], scope, filter);
    if table == SERIES {
        q.and_where(col(table, column).ne(""));
    }
    q.order_by_expr(unicode_3(col(table, column), c.dialect()), Order::Asc);
    c.fetch_column(&q).await
}

// authors

async fn find_authors_where(
    c: &mut Conn,
    (table, owner): (&'static str, Owner),
    search: &str,
    scope: Scope<'_>,
    filter: Libraries<'_>,
) -> Result<Vec<Author>> {
    let mut q = select_values(table, owner, &["name", "role"], scope, filter);
    q.and_where(contains(col(table, "name"), search, c.dialect()));
    q.order_by_expr(unicode_3(col(table, "name"), c.dialect()), Order::Asc);
    c.fetch_all(&q).await?.iter().map(author).collect()
}

fn author(r: &Row) -> Result<Author> {
    Ok(Author::new(r.get("name")?, r.get("role")?))
}

const AGGREGATED_AUTHOR: (&str, Owner) = ("book_metadata_aggregation_author", Owner::Series);

pub async fn find_all_authors_by_name(c: &mut Conn, search: &str, filter: Libraries<'_>) -> Result<Vec<Author>> {
    find_authors_where(c, (BOOK_AUTHOR, Owner::Book), search, Scope::All, filter).await
}

pub async fn find_all_authors_by_name_and_library(
    c: &mut Conn,
    search: &str,
    library_id: &str,
    filter_on_library_ids: Libraries<'_>,
) -> Result<Vec<Author>> {
    let library_ids = [library_id.to_string()];
    let scope = Scope::Libraries(&library_ids);
    find_authors_where(c, AGGREGATED_AUTHOR, search, scope, filter_on_library_ids).await
}

pub async fn find_all_authors_by_name_and_collection(
    c: &mut Conn,
    search: &str,
    collection_id: &str,
    filter_on_library_ids: Libraries<'_>,
) -> Result<Vec<Author>> {
    let scope = Scope::Collection(collection_id);
    find_authors_where(c, AGGREGATED_AUTHOR, search, scope, filter_on_library_ids).await
}

pub async fn find_all_authors_by_name_and_series(
    c: &mut Conn,
    search: &str,
    series_id: &str,
    filter_on_library_ids: Libraries<'_>,
) -> Result<Vec<Author>> {
    let scope = Scope::Series(series_id);
    find_authors_where(c, AGGREGATED_AUTHOR, search, scope, filter_on_library_ids).await
}

pub async fn find_all_authors_names_by_name(
    c: &mut Conn,
    search: &str,
    filter_on_library_ids: Libraries<'_>,
) -> Result<Vec<String>> {
    let mut q = select_values(BOOK_AUTHOR, Owner::Book, &["name"], Scope::All, filter_on_library_ids);
    q.and_where(contains(col(BOOK_AUTHOR, "name"), search, c.dialect()));
    q.order_by_expr(unicode_3(col(BOOK_AUTHOR, "name"), c.dialect()), Order::Asc);
    c.fetch_column(&q).await
}

pub async fn find_all_authors_roles(c: &mut Conn, filter_on_library_ids: Libraries<'_>) -> Result<Vec<String>> {
    let mut q = select_values(BOOK_AUTHOR, Owner::Book, &["role"], Scope::All, filter_on_library_ids);
    c.fetch_column(q.order_by((BOOK_AUTHOR, "role"), Order::Asc)).await
}

pub async fn find_authors(
    c: &mut Conn,
    context: &SearchContext,
    search: Option<&str>,
    role: Option<&str>,
    filter_by: Option<&FilterBy>,
    pageable: &Pageable,
) -> Result<Page<Author>> {
    let values = Values {
        search,
        condition: role.map(|r| col(BOOK_AUTHOR, "role").eq(r)),
        ..Values::new(BOOK_AUTHOR, Owner::Book, &["name", "role"])
    };
    find_generic(c, context, values, filter_by, pageable, "name", |r| author(r).map(Some)).await
}

pub async fn find_authors_roles(
    c: &mut Conn,
    context: &SearchContext,
    filter_by: Option<&FilterBy>,
    pageable: &Pageable,
) -> Result<Page<String>> {
    let values = Values {
        natural_order: true,
        ..Values::new(BOOK_AUTHOR, Owner::Book, &["role"])
    };
    find_generic(c, context, values, filter_by, pageable, "role", |r| r.at(0)).await
}

pub async fn find_authors_names(
    c: &mut Conn,
    context: &SearchContext,
    search: Option<&str>,
    role: Option<&str>,
    filter_by: Option<&FilterBy>,
    pageable: &Pageable,
) -> Result<Page<String>> {
    let values = Values {
        search,
        condition: role.map(|r| col(BOOK_AUTHOR, "role").eq(r)),
        ..Values::new(BOOK_AUTHOR, Owner::Book, &["name"])
    };
    find_generic(c, context, values, filter_by, pageable, "name", |r| r.at(0)).await
}

// genres

const GENRES: (&str, Owner, &str) = (GENRE, Owner::Series, "genre");

pub async fn find_all_genres(c: &mut Conn, filter_on_library_ids: Libraries<'_>) -> Result<Vec<String>> {
    find_texts(c, GENRES, Scope::All, filter_on_library_ids).await
}

pub async fn find_all_genres_by_libraries(
    c: &mut Conn,
    library_ids: &[String],
    filter_on_library_ids: Libraries<'_>,
) -> Result<Vec<String>> {
    find_texts(c, GENRES, Scope::Libraries(library_ids), filter_on_library_ids).await
}

pub async fn find_all_genres_by_collection(
    c: &mut Conn,
    collection_id: &str,
    filter_on_library_ids: Libraries<'_>,
) -> Result<Vec<String>> {
    find_texts(c, GENRES, Scope::Collection(collection_id), filter_on_library_ids).await
}

/// Can only be filtered by library or collection.
pub async fn find_genres(
    c: &mut Conn,
    context: &SearchContext,
    search: Option<&str>,
    filter_by: Option<&FilterBy>,
    pageable: &Pageable,
) -> Result<Page<String>> {
    require_library_or_collection(filter_by)?;
    let values = Values {
        search,
        ..Values::new(GENRE, Owner::Series, &["genre"])
    };
    find_generic(c, context, values, filter_by, pageable, "genre", |r| r.at(0)).await
}

// tags

/// Tags of two tables, sorted without case and accents.
async fn find_tags_of_both(
    c: &mut Conn,
    tables: [(&'static str, Owner); 2],
    scope: Scope<'_>,
    filter: Libraries<'_>,
) -> Result<Vec<String>> {
    let [a, b] = tables.map(|(table, owner)| select_values(table, owner, &["tag"], scope, filter));
    let mut q = a;
    q.union(sea_query::UnionType::Distinct, b);
    let mut tags: Vec<String> = c.fetch_column(&q).await?;
    tags.sort_by_cached_key(|t| (strip_accents(t).to_lowercase(), t.clone()));
    Ok(tags)
}

const BOTH_TAGS: [(&str, Owner); 2] = [(BOOK_TAG, Owner::Book), (SERIES_TAG, Owner::Series)];
const SERIES_TAGS: (&str, Owner, &str) = (SERIES_TAG, Owner::Series, "tag");
const BOOK_TAGS: (&str, Owner, &str) = (BOOK_TAG, Owner::Book, "tag");

pub async fn find_all_series_and_book_tags(c: &mut Conn, filter_on_library_ids: Libraries<'_>) -> Result<Vec<String>> {
    find_tags_of_both(c, BOTH_TAGS, Scope::All, filter_on_library_ids).await
}

pub async fn find_all_series_and_book_tags_by_libraries(
    c: &mut Conn,
    library_ids: &[String],
    filter_on_library_ids: Libraries<'_>,
) -> Result<Vec<String>> {
    find_tags_of_both(c, BOTH_TAGS, Scope::Libraries(library_ids), filter_on_library_ids).await
}

pub async fn find_all_series_and_book_tags_by_collection(
    c: &mut Conn,
    collection_id: &str,
    filter_on_library_ids: Libraries<'_>,
) -> Result<Vec<String>> {
    let tables = [
        ("book_metadata_aggregation_tag", Owner::Series),
        (SERIES_TAG, Owner::Series),
    ];
    find_tags_of_both(c, tables, Scope::Collection(collection_id), filter_on_library_ids).await
}

pub async fn find_all_series_tags(c: &mut Conn, filter_on_library_ids: Libraries<'_>) -> Result<Vec<String>> {
    find_texts(c, SERIES_TAGS, Scope::All, filter_on_library_ids).await
}

pub async fn find_all_series_tags_by_library(
    c: &mut Conn,
    library_id: &str,
    filter_on_library_ids: Libraries<'_>,
) -> Result<Vec<String>> {
    let library_ids = [library_id.to_string()];
    find_texts(c, SERIES_TAGS, Scope::Libraries(&library_ids), filter_on_library_ids).await
}

pub async fn find_all_series_tags_by_collection(
    c: &mut Conn,
    collection_id: &str,
    filter_on_library_ids: Libraries<'_>,
) -> Result<Vec<String>> {
    find_texts(c, SERIES_TAGS, Scope::Collection(collection_id), filter_on_library_ids).await
}

pub async fn find_all_book_tags(c: &mut Conn, filter_on_library_ids: Libraries<'_>) -> Result<Vec<String>> {
    find_texts(c, BOOK_TAGS, Scope::All, filter_on_library_ids).await
}

pub async fn find_all_book_tags_by_series(
    c: &mut Conn,
    series_id: &str,
    filter_on_library_ids: Libraries<'_>,
) -> Result<Vec<String>> {
    find_texts(c, BOOK_TAGS, Scope::Series(series_id), filter_on_library_ids).await
}

pub async fn find_all_book_tags_by_read_list(
    c: &mut Conn,
    read_list_id: &str,
    filter_on_library_ids: Libraries<'_>,
) -> Result<Vec<String>> {
    find_texts(c, BOOK_TAGS, Scope::ReadList(read_list_id), filter_on_library_ids).await
}

pub async fn find_tags(
    c: &mut Conn,
    context: &SearchContext,
    search: Option<&str>,
    filter_by: Option<&FilterBy>,
    filter_tags: FilterTags,
    pageable: &Pageable,
) -> Result<Page<String>> {
    let (table, owner) = match filter_tags {
        FilterTags::Series => (SERIES_TAG, Owner::Series),
        FilterTags::Book => (BOOK_TAG, Owner::Book),
        FilterTags::Both => ("series_and_book_tag", Owner::Series),
    };
    let values = Values {
        search,
        ..Values::new(table, owner, &["tag"])
    };
    find_generic(c, context, values, filter_by, pageable, "tag", |r| r.at(0)).await
}

// languages

async fn find_languages_where(c: &mut Conn, scope: Scope<'_>, filter: Libraries<'_>) -> Result<Vec<String>> {
    let mut q = select_values(SERIES, Owner::Series, &["language"], scope, filter);
    q.and_where(col(SERIES, "language").ne(""));
    c.fetch_column(q.order_by((SERIES, "language"), Order::Asc)).await
}

pub async fn find_all_languages(c: &mut Conn, filter_on_library_ids: Libraries<'_>) -> Result<Vec<String>> {
    find_languages_where(c, Scope::All, filter_on_library_ids).await
}

pub async fn find_all_languages_by_libraries(
    c: &mut Conn,
    library_ids: &[String],
    filter_on_library_ids: Libraries<'_>,
) -> Result<Vec<String>> {
    find_languages_where(c, Scope::Libraries(library_ids), filter_on_library_ids).await
}

pub async fn find_all_languages_by_collection(
    c: &mut Conn,
    collection_id: &str,
    filter_on_library_ids: Libraries<'_>,
) -> Result<Vec<String>> {
    find_languages_where(c, Scope::Collection(collection_id), filter_on_library_ids).await
}

/// Can only be filtered by library or collection.
pub async fn find_languages(
    c: &mut Conn,
    context: &SearchContext,
    search: Option<&str>,
    filter_by: Option<&FilterBy>,
    pageable: &Pageable,
) -> Result<Page<String>> {
    require_library_or_collection(filter_by)?;
    let values = Values {
        search,
        condition: Some(col(SERIES, "language").ne("")),
        ..Values::new(SERIES, Owner::Series, &["language"])
    };
    find_generic(c, context, values, filter_by, pageable, "language", |r| r.at(0)).await
}

// publishers

const PUBLISHERS: (&str, Owner, &str) = (SERIES, Owner::Series, "publisher");

pub async fn find_all_publishers(c: &mut Conn, filter_on_library_ids: Libraries<'_>) -> Result<Vec<String>> {
    find_texts(c, PUBLISHERS, Scope::All, filter_on_library_ids).await
}

/// Like in the original, the page is always sorted by `name`.
pub async fn find_all_publishers_paged(
    c: &mut Conn,
    filter_on_library_ids: Libraries<'_>,
    pageable: &Pageable,
) -> Result<Page<String>> {
    let publisher = || col(SERIES, "publisher");
    let mut q = select_values(SERIES, Owner::Series, &["publisher"], Scope::All, filter_on_library_ids);
    q.and_where(publisher().ne(""));
    q.order_by_expr(unicode_3(publisher(), c.dialect()), Order::Asc);
    c.fetch_page(q, &sorted_by(pageable, "name", true), true, |r| r.at(0))
        .await
}

pub async fn find_all_publishers_by_libraries(
    c: &mut Conn,
    library_ids: &[String],
    filter_on_library_ids: Libraries<'_>,
) -> Result<Vec<String>> {
    find_texts(c, PUBLISHERS, Scope::Libraries(library_ids), filter_on_library_ids).await
}

pub async fn find_all_publishers_by_collection(
    c: &mut Conn,
    collection_id: &str,
    filter_on_library_ids: Libraries<'_>,
) -> Result<Vec<String>> {
    find_texts(c, PUBLISHERS, Scope::Collection(collection_id), filter_on_library_ids).await
}

/// Can only be filtered by library or collection.
pub async fn find_publishers(
    c: &mut Conn,
    context: &SearchContext,
    search: Option<&str>,
    filter_by: Option<&FilterBy>,
    pageable: &Pageable,
) -> Result<Page<String>> {
    require_library_or_collection(filter_by)?;
    let values = Values {
        search,
        condition: Some(col(SERIES, "publisher").ne("")),
        ..Values::new(SERIES, Owner::Series, &["publisher"])
    };
    find_generic(c, context, values, filter_by, pageable, "publisher", |r| r.at(0)).await
}

// age ratings

async fn find_age_ratings_where(c: &mut Conn, scope: Scope<'_>, filter: Libraries<'_>) -> Result<Vec<Option<i32>>> {
    let mut q = select_values(SERIES, Owner::Series, &["age_rating"], scope, filter);
    sql::order_by(&mut q, col(SERIES, "age_rating"), Order::Asc);
    c.fetch_column(&q).await
}

/// `None` is first, if there are series without age rating.
pub async fn find_all_age_ratings(c: &mut Conn, filter_on_library_ids: Libraries<'_>) -> Result<Vec<Option<i32>>> {
    find_age_ratings_where(c, Scope::All, filter_on_library_ids).await
}

pub async fn find_all_age_ratings_by_libraries(
    c: &mut Conn,
    library_ids: &[String],
    filter_on_library_ids: Libraries<'_>,
) -> Result<Vec<Option<i32>>> {
    find_age_ratings_where(c, Scope::Libraries(library_ids), filter_on_library_ids).await
}

pub async fn find_all_age_ratings_by_collection(
    c: &mut Conn,
    collection_id: &str,
    filter_on_library_ids: Libraries<'_>,
) -> Result<Vec<Option<i32>>> {
    find_age_ratings_where(c, Scope::Collection(collection_id), filter_on_library_ids).await
}

/// Can only be filtered by library or collection.
///
/// Like in the original, series without age rating are counted as a value, except on the last page.
pub async fn find_age_ratings(
    c: &mut Conn,
    context: &SearchContext,
    filter_by: Option<&FilterBy>,
    pageable: &Pageable,
) -> Result<Page<i32>> {
    require_library_or_collection(filter_by)?;
    let values = Values {
        natural_order: true,
        ..Values::new(SERIES, Owner::Series, &["age_rating"])
    };
    find_generic(c, context, values, filter_by, pageable, "ageRating", |r| r.at(0)).await
}

// release dates

async fn find_release_dates_where(c: &mut Conn, scope: Scope<'_>, filter: Libraries<'_>) -> Result<Vec<NaiveDate>> {
    let mut q = select_values(AGGREGATION, Owner::Series, &["release_date"], scope, filter);
    q.and_where(col(AGGREGATION, "release_date").is_not_null());
    c.fetch_column(q.order_by((AGGREGATION, "release_date"), Order::Desc))
        .await
}

/// The most recent is first.
pub async fn find_all_series_release_dates(
    c: &mut Conn,
    filter_on_library_ids: Libraries<'_>,
) -> Result<Vec<NaiveDate>> {
    find_release_dates_where(c, Scope::All, filter_on_library_ids).await
}

pub async fn find_all_series_release_dates_by_libraries(
    c: &mut Conn,
    library_ids: &[String],
    filter_on_library_ids: Libraries<'_>,
) -> Result<Vec<NaiveDate>> {
    find_release_dates_where(c, Scope::Libraries(library_ids), filter_on_library_ids).await
}

pub async fn find_all_series_release_dates_by_collection(
    c: &mut Conn,
    collection_id: &str,
    filter_on_library_ids: Libraries<'_>,
) -> Result<Vec<NaiveDate>> {
    find_release_dates_where(c, Scope::Collection(collection_id), filter_on_library_ids).await
}

/// Can only be filtered by library or collection. The most recent year is first.
///
/// Like in the original, series without release date are counted as a value, except on the last page.
pub async fn find_series_release_years(
    c: &mut Conn,
    context: &SearchContext,
    filter_by: Option<&FilterBy>,
    pageable: &Pageable,
) -> Result<Page<String>> {
    require_library_or_collection(filter_by)?;
    let year = || {
        let sql = match c.dialect() {
            Dialect::Sqlite => "cast(strftime('%Y', ?) as integer)",
            Dialect::Postgres => "cast(extract(year from $1) as integer)",
        };
        Expr::cust_with_exprs(sql, [col(AGGREGATION, "release_date")])
    };
    let values = Values::new(AGGREGATION, Owner::Series, &[]);
    let mut q = select_generic(context, &values, filter_by, c.dialect());
    q.expr(year());
    sql::order_by(&mut q, year(), Order::Desc);
    let pageable = sorted_by(pageable, "year", false);
    fetch_generic(c, q, &pageable, |r| Ok(r.at::<Option<i32>>(0)?.map(|y| y.to_string()))).await
}

// sharing labels

const SHARING_LABELS: (&str, Owner, &str) = (SHARING, Owner::Series, "label");

pub async fn find_all_sharing_labels(c: &mut Conn, filter_on_library_ids: Libraries<'_>) -> Result<Vec<String>> {
    find_texts(c, SHARING_LABELS, Scope::All, filter_on_library_ids).await
}

pub async fn find_all_sharing_labels_by_libraries(
    c: &mut Conn,
    library_ids: &[String],
    filter_on_library_ids: Libraries<'_>,
) -> Result<Vec<String>> {
    find_texts(c, SHARING_LABELS, Scope::Libraries(library_ids), filter_on_library_ids).await
}

pub async fn find_all_sharing_labels_by_collection(
    c: &mut Conn,
    collection_id: &str,
    filter_on_library_ids: Libraries<'_>,
) -> Result<Vec<String>> {
    find_texts(
        c,
        SHARING_LABELS,
        Scope::Collection(collection_id),
        filter_on_library_ids,
    )
    .await
}

/// Can only be filtered by library or collection.
pub async fn find_sharing_labels(
    c: &mut Conn,
    context: &SearchContext,
    search: Option<&str>,
    filter_by: Option<&FilterBy>,
    pageable: &Pageable,
) -> Result<Page<String>> {
    require_library_or_collection(filter_by)?;
    let values = Values {
        search,
        ..Values::new(SHARING, Owner::Series, &["label"])
    };
    find_generic(c, context, values, filter_by, pageable, "label", |r| r.at(0)).await
}

// notable entities

pub async fn find_notable_entities(
    c: &mut Conn,
    context: &SearchContext,
    search: Option<&str>,
    kind: Option<&str>,
    filter_by: Option<&FilterBy>,
    pageable: &Pageable,
) -> Result<Page<NotableEntity>> {
    let values = Values {
        search,
        condition: kind.map(|k| col(NOTABLE_ENTITY, "kind").eq(k)),
        ..Values::new(NOTABLE_ENTITY, Owner::Book, &["name", "kind"])
    };
    find_generic(c, context, values, filter_by, pageable, "name", |r| {
        Ok(Some(NotableEntity::new(r.get("kind")?, r.get("name")?)))
    })
    .await
}

pub async fn find_notable_entities_kinds(
    c: &mut Conn,
    context: &SearchContext,
    filter_by: Option<&FilterBy>,
    pageable: &Pageable,
) -> Result<Page<String>> {
    let values = Values {
        natural_order: true,
        ..Values::new(NOTABLE_ENTITY, Owner::Book, &["kind"])
    };
    find_generic(c, context, values, filter_by, pageable, "kind", |r| r.at(0)).await
}

pub async fn find_notable_entities_names(
    c: &mut Conn,
    context: &SearchContext,
    search: Option<&str>,
    kind: Option<&str>,
    filter_by: Option<&FilterBy>,
    pageable: &Pageable,
) -> Result<Page<String>> {
    let values = Values {
        search,
        condition: kind.map(|k| col(NOTABLE_ENTITY, "kind").eq(k)),
        ..Values::new(NOTABLE_ENTITY, Owner::Book, &["name"])
    };
    find_generic(c, context, values, filter_by, pageable, "name", |r| r.at(0)).await
}

// generic queries

struct Values<'a> {
    table: &'static str,
    owner: Owner,
    /// The first one is used to search and to sort.
    columns: &'static [&'static str],
    search: Option<&'a str>,
    condition: Option<Expr>,
    /// Sorts by the value itself, instead of the order made for users.
    natural_order: bool,
}

impl Values<'_> {
    fn new(table: &'static str, owner: Owner, columns: &'static [&'static str]) -> Self {
        Values {
            table,
            owner,
            columns,
            search: None,
            condition: None,
            natural_order: false,
        }
    }
}

fn require_library_or_collection(filter_by: Option<&FilterBy>) -> Result<()> {
    match filter_by.map(|f| f.entity) {
        None | Some(FilterByEntity::Library | FilterByEntity::Collection) => Ok(()),
        Some(other) => Err(DbError::InvalidData(format!("can't filter by {other:?}"))),
    }
}

/// The sort of the result does not depend on the requested one.
fn sorted_by(pageable: &Pageable, property: &str, ascending: bool) -> Pageable {
    Pageable {
        page: pageable.page,
        sort: vec![SortOrder {
            property: property.to_string(),
            ascending,
        }],
    }
}

/// Different values that the user can see, not sorted.
fn select_generic(
    context: &SearchContext,
    values: &Values,
    filter_by: Option<&FilterBy>,
    dialect: Dialect,
) -> SelectStatement {
    let table = values.table;
    let entity = filter_by.map(|f| f.entity);
    let is_restricted = context.restrictions.is_restricted();
    let filter_by_series = matches!(
        entity,
        Some(FilterByEntity::Library | FilterByEntity::Collection | FilterByEntity::Series)
    );
    let needs_libraries =
        entity == Some(FilterByEntity::Library) || context.library_ids.as_ref().is_some_and(|ids| !ids.is_empty());

    let mut q = Query::select()
        .distinct()
        .columns(values.columns.iter().map(|c| (table, *c)))
        .from(table)
        .take();
    // the id which is not in the table is found with the books
    let (book_id, series_id) = match values.owner {
        Owner::Book => (col(table, "book_id"), col("book", "series_id")),
        Owner::Series => (col("book", "id"), col(table, "series_id")),
    };
    match values.owner {
        Owner::Book if filter_by_series || is_restricted || needs_libraries => {
            q.inner_join("book", book_id.clone().eq(col("book", "id")));
        }
        Owner::Series if entity == Some(FilterByEntity::ReadList) => {
            q.inner_join("book", series_id.clone().eq(col("book", "series_id")));
        }
        _ => {}
    }
    if is_restricted {
        if table != SERIES {
            q.inner_join(SERIES, series_id.clone().eq(col(SERIES, "series_id")));
        }
        q.cond_where(sql::restrictions(&context.restrictions));
    }
    if needs_libraries {
        q.inner_join("series", series_id.clone().eq(col("series", "id")));
    }
    let library_ids = context.library_ids.as_ref();
    q.and_where_option(library_ids.map(|ids| col("series", "library_id").is_in(ids)));
    if let Some(FilterBy { entity, ids }) = filter_by {
        match entity {
            FilterByEntity::Library => _ = q.and_where(col("series", "library_id").is_in(ids)),
            FilterByEntity::Series => _ = q.and_where(series_id.is_in(ids)),
            FilterByEntity::Collection => {
                q.inner_join("collection_series", series_id.eq(col("collection_series", "series_id")))
                    .and_where(col("collection_series", "collection_id").is_in(ids));
            }
            FilterByEntity::ReadList => {
                q.inner_join("readlist_book", book_id.eq(col("readlist_book", "book_id")))
                    .and_where(col("readlist_book", "readlist_id").is_in(ids));
            }
        }
    }
    let matches = values
        .search
        .map(|s| contains(col(table, values.columns[0]), s, dialect));
    q.cond_where(
        Condition::all()
            .add_option(values.condition.clone())
            .add_option(matches),
    );
    q
}

/// `sort` is the property which is returned as the sort of the page.
async fn find_generic<T>(
    c: &mut Conn,
    context: &SearchContext,
    values: Values<'_>,
    filter_by: Option<&FilterBy>,
    pageable: &Pageable,
    sort: &str,
    map: impl FnMut(&Row) -> Result<Option<T>>,
) -> Result<Page<T>> {
    let dialect = c.dialect();
    let mut q = select_generic(context, &values, filter_by, dialect);
    let value = col(values.table, values.columns[0]);
    if values.natural_order {
        sql::order_by(&mut q, value, Order::Asc);
    } else {
        q.order_by_expr(unicode_3(value, dialect), Order::Asc);
        for column in &values.columns[1..] {
            sql::tie_breaker(&mut q, dialect, col(values.table, column));
        }
    }
    fetch_generic(c, q, &sorted_by(pageable, sort, true), map).await
}

/// Missing values are removed.
async fn fetch_generic<T>(
    c: &mut Conn,
    query: SelectStatement,
    pageable: &Pageable,
    map: impl FnMut(&Row) -> Result<Option<T>>,
) -> Result<Page<T>> {
    let count = Query::select()
        .expr(sql::count_all())
        .from_subquery(query.clone().clear_order_by().take(), "q")
        .take();
    let (rows, total) = c.fetch_page_rows(query, &count, pageable).await?;
    let values: Vec<T> = rows
        .iter()
        .map(map)
        .filter_map(Result::transpose)
        .collect::<Result<_>>()?;
    let total = total.unwrap_or(values.len() as u64);
    Ok(Page::new(values, pageable, total, true))
}

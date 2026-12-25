//! Ports `BookMetadataDao.kt`.
use super::{children, delete_eq, delete_in, take_children};
use crate::connection::{Conn, Result, Row};
use crate::sql::{self, Fields};
use komga_core::model::{Author, BookMetadata, NotableEntity, WebLink, now};
use sea_query::{Expr, ExprTrait};

const CHILDREN: [&str; 4] = [
    "book_metadata_author",
    "book_metadata_notable_entities",
    "book_metadata_tag",
    "book_metadata_link",
];
const TABLE: &str = "book_metadata";

pub async fn find_by_id(c: &mut Conn, book_id: &str) -> Result<BookMetadata> {
    let metadata = find_by_id_or_null(c, book_id).await?;
    metadata.ok_or(sqlx::Error::RowNotFound.into())
}

pub async fn find_by_id_or_null(c: &mut Conn, book_id: &str) -> Result<Option<BookMetadata>> {
    Ok(find_all_by_ids(c, &[book_id.to_string()]).await?.pop())
}

pub async fn find_all_by_ids(c: &mut Conn, book_ids: &[String]) -> Result<Vec<BookMetadata>> {
    let mut found = Vec::with_capacity(book_ids.len());
    for ids in book_ids.chunks(1000) {
        let query = sql::select_all(TABLE).and_where(Expr::col("book_id").is_in(ids)).take();
        let rows = c.fetch_all(&query).await?;
        if rows.is_empty() {
            continue;
        }
        let [authors, entities, tags, links] = CHILDREN;
        let mut authors = children(c, authors, "book_id", ids).await?;
        let mut entities = children(c, entities, "book_id", ids).await?;
        let mut tags = children(c, tags, "book_id", ids).await?;
        let mut links = children(c, links, "book_id", ids).await?;
        for row in &rows {
            let mut m = to_domain(row)?;
            m.authors = take_children(&mut authors, &m.book_id, author)?;
            m.notable_entities = take_children(&mut entities, &m.book_id, notable_entity)?;
            m.tags = take_children(&mut tags, &m.book_id, |r| r.get("tag"))?;
            m.links = take_children(&mut links, &m.book_id, web_link)?;
            found.push(m.normalize());
        }
    }
    Ok(found)
}

pub(super) fn author(r: &Row) -> Result<Author> {
    Ok(Author::new(r.get("name")?, r.get("role")?))
}

pub(super) fn notable_entity(r: &Row) -> Result<NotableEntity> {
    Ok(NotableEntity::new(r.get("kind")?, r.get("name")?))
}

pub(super) fn web_link(r: &Row) -> Result<WebLink> {
    Ok(WebLink {
        label: r.get("label")?,
        url: r.get("url")?,
    })
}

fn fields(m: &BookMetadata) -> Fields {
    vec![
        ("title", m.title.as_str().into()),
        ("title_lock", m.title_lock.into()),
        ("summary", m.summary.as_str().into()),
        ("summary_lock", m.summary_lock.into()),
        ("number", m.number.as_str().into()),
        ("number_lock", m.number_lock.into()),
        ("number_sort", m.number_sort.into()),
        ("number_sort_lock", m.number_sort_lock.into()),
        ("release_date", m.release_date.into()),
        ("release_date_lock", m.release_date_lock.into()),
        ("authors_lock", m.authors_lock.into()),
        ("notable_entities_lock", m.notable_entities_lock.into()),
        ("tags_lock", m.tags_lock.into()),
        ("isbn", m.isbn.as_str().into()),
        ("isbn_lock", m.isbn_lock.into()),
        ("links_lock", m.links_lock.into()),
    ]
}

pub async fn insert(c: &mut Conn, metadata: &BookMetadata) -> Result<()> {
    insert_all(c, std::slice::from_ref(metadata)).await
}

pub async fn insert_all(c: &mut Conn, metadatas: &[BookMetadata]) -> Result<()> {
    for metadata in metadatas {
        let mut values = fields(metadata);
        values.push(("book_id", metadata.book_id.as_str().into()));
        c.execute(&sql::insert(TABLE, values)).await?;
    }
    insert_children(c, metadatas).await
}

pub async fn update(c: &mut Conn, metadata: &BookMetadata) -> Result<()> {
    let mut values = fields(metadata);
    values.push(("last_modified_date", now().into()));
    c.execute(sql::update(TABLE, values).and_where(Expr::col("book_id").eq(metadata.book_id.as_str())))
        .await?;
    delete_eq(c, &CHILDREN, "book_id", &metadata.book_id).await?;
    insert_children(c, std::slice::from_ref(metadata)).await
}

/// Ignores the locks.
pub async fn update_number(c: &mut Conn, book_id: &str, number: &str, number_sort: f32) -> Result<()> {
    let values = vec![
        ("number", number.into()),
        ("number_sort", number_sort.into()),
        ("last_modified_date", now().into()),
    ];
    c.execute(sql::update(TABLE, values).and_where(Expr::col("book_id").eq(book_id)))
        .await?;
    Ok(())
}

pub async fn update_all(c: &mut Conn, metadatas: &[BookMetadata]) -> Result<()> {
    for metadata in metadatas {
        update(c, metadata).await?;
    }
    Ok(())
}

async fn insert_children(c: &mut Conn, metadatas: &[BookMetadata]) -> Result<()> {
    let [authors, entities, tags, links] = CHILDREN;
    let rows = metadatas.iter().flat_map(|m| {
        let authors = m.authors.iter();
        authors.map(|a| {
            [
                m.book_id.as_str().into(),
                a.name.as_str().into(),
                a.role.as_str().into(),
            ]
        })
    });
    c.insert_all(authors, ["book_id", "name", "role"], rows).await?;
    let rows = metadatas.iter().flat_map(|m| {
        let entities = m.notable_entities.iter();
        entities.map(|e| {
            [
                m.book_id.as_str().into(),
                e.name.as_str().into(),
                e.kind.as_str().into(),
            ]
        })
    });
    c.insert_all(entities, ["book_id", "name", "kind"], rows).await?;
    let rows = metadatas
        .iter()
        .flat_map(|m| m.tags.iter().map(|t| [m.book_id.as_str().into(), t.as_str().into()]));
    c.insert_all(tags, ["book_id", "tag"], rows).await?;
    let rows = metadatas.iter().flat_map(|m| {
        let links = m.links.iter();
        links.map(|l| {
            [
                m.book_id.as_str().into(),
                l.label.as_str().into(),
                l.url.as_str().into(),
            ]
        })
    });
    c.insert_all(links, ["book_id", "label", "url"], rows).await
}

pub async fn delete(c: &mut Conn, book_id: &str) -> Result<()> {
    delete_eq(c, &CHILDREN, "book_id", book_id).await?;
    delete_eq(c, &[TABLE], "book_id", book_id).await
}

pub async fn delete_by_book_ids(c: &mut Conn, book_ids: &[String]) -> Result<()> {
    let [authors, entities, tags, links] = CHILDREN;
    delete_in(c, &[authors, entities, tags, links, TABLE], "book_id", book_ids).await
}

pub async fn count(c: &mut Conn) -> Result<i64> {
    c.count(sql::select_all(TABLE)).await
}

/// Without the values from other tables.
fn to_domain(r: &Row) -> Result<BookMetadata> {
    Ok(BookMetadata {
        book_id: r.get("book_id")?,
        title: r.get("title")?,
        summary: r.get("summary")?,
        number: r.get("number")?,
        number_sort: r.get("number_sort")?,
        release_date: r.get("release_date")?,
        authors: vec![],
        notable_entities: vec![],
        tags: Default::default(),
        isbn: r.get("isbn")?,
        links: vec![],
        title_lock: r.get("title_lock")?,
        summary_lock: r.get("summary_lock")?,
        number_lock: r.get("number_lock")?,
        number_sort_lock: r.get("number_sort_lock")?,
        release_date_lock: r.get("release_date_lock")?,
        authors_lock: r.get("authors_lock")?,
        notable_entities_lock: r.get("notable_entities_lock")?,
        tags_lock: r.get("tags_lock")?,
        isbn_lock: r.get("isbn_lock")?,
        links_lock: r.get("links_lock")?,
        created_date: r.get("created_date")?,
        last_modified_date: r.get("last_modified_date")?,
    })
}

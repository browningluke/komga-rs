//! Ports `LibraryDao.kt`.
use super::{delete_all as delete_all_from, delete_eq};
use crate::connection::{Conn, Result, Row};
use crate::sql::{self, Fields, col};
use indexmap::IndexMap;
use komga_core::model::{Library, now};
use sea_query::{Asterisk, Expr, ExprTrait, Order, Query, SelectStatement};

const TABLES: [&str; 3] = ["library_exclusions", "user_library_sharing", "library"];

fn select_base() -> SelectStatement {
    Query::select()
        .column(("library", Asterisk))
        .column(("library_exclusions", "exclusion"))
        .from("library")
        .left_join(
            "library_exclusions",
            col("library", "id").eq(col("library_exclusions", "library_id")),
        )
        .take()
}

async fn fetch(c: &mut Conn, query: &SelectStatement) -> Result<Vec<Library>> {
    let mut libraries: IndexMap<String, Library> = IndexMap::new();
    for row in c.fetch_all(query).await? {
        let id: String = row.get("id")?;
        if !libraries.contains_key(&id) {
            libraries.insert(id.clone(), to_domain(&row)?);
        }
        if let (Some(l), Some(exclusion)) = (libraries.get_mut(&id), row.get::<Option<String>>("exclusion")?) {
            l.scan_directory_exclusions.push(exclusion);
        }
    }
    Ok(libraries.into_values().collect())
}

pub async fn find_by_id_or_null(c: &mut Conn, library_id: &str) -> Result<Option<Library>> {
    let query = select_base().and_where(col("library", "id").eq(library_id)).take();
    Ok(fetch(c, &query).await?.pop())
}

pub async fn find_by_id(c: &mut Conn, library_id: &str) -> Result<Library> {
    let library = find_by_id_or_null(c, library_id).await?;
    library.ok_or(sqlx::Error::RowNotFound.into())
}

pub async fn find_all(c: &mut Conn) -> Result<Vec<Library>> {
    let mut query = select_base();
    // updated rows would change position with PostgreSQL
    query
        .order_by(("library", "created_date"), Order::Asc)
        .order_by(("library", "id"), Order::Asc);
    fetch(c, &query).await
}

pub async fn find_all_by_ids(c: &mut Conn, library_ids: &[String]) -> Result<Vec<Library>> {
    let query = select_base().and_where(col("library", "id").is_in(library_ids)).take();
    fetch(c, &query).await
}

pub async fn delete(c: &mut Conn, library_id: &str) -> Result<()> {
    delete_eq(c, &TABLES[..2], "library_id", library_id).await?;
    delete_eq(c, &TABLES[2..], "id", library_id).await
}

pub async fn delete_all(c: &mut Conn) -> Result<()> {
    delete_all_from(c, &TABLES).await
}

fn fields(l: &Library) -> Fields {
    vec![
        ("name", l.name.as_str().into()),
        ("root", l.root.as_str().into()),
        ("import_comicinfo_book", l.import_comicinfo_book.into()),
        ("import_comicinfo_series", l.import_comicinfo_series.into()),
        ("import_comicinfo_collection", l.import_comicinfo_collection.into()),
        ("import_comicinfo_readlist", l.import_comicinfo_readlist.into()),
        (
            "import_comicinfo_series_append_volume",
            l.import_comicinfo_series_append_volume.into(),
        ),
        ("import_epub_book", l.import_epub_book.into()),
        ("import_epub_series", l.import_epub_series.into()),
        ("import_mylar_series", l.import_mylar_series.into()),
        ("import_local_artwork", l.import_local_artwork.into()),
        ("import_barcode_isbn", l.import_barcode_isbn.into()),
        ("scan_force_modified_time", l.scan_force_modified_time.into()),
        ("scan_cbx", l.scan_cbx.into()),
        ("scan_pdf", l.scan_pdf.into()),
        ("scan_epub", l.scan_epub.into()),
        ("scan_startup", l.scan_on_startup.into()),
        ("scan_interval", l.scan_interval.as_str().into()),
        ("repair_extensions", l.repair_extensions.into()),
        ("convert_to_cbz", l.convert_to_cbz.into()),
        ("empty_trash_after_scan", l.empty_trash_after_scan.into()),
        ("series_cover", l.series_cover.as_str().into()),
        ("hash_files", l.hash_files.into()),
        ("hash_pages", l.hash_pages.into()),
        ("hash_koreader", l.hash_koreader.into()),
        ("analyze_dimensions", l.analyze_dimensions.into()),
        ("oneshots_directory", l.oneshots_directory.clone().into()),
        ("unavailable_date", l.unavailable_date.into()),
    ]
}

pub async fn insert(c: &mut Conn, library: &Library) -> Result<()> {
    let mut values = fields(library);
    values.push(("id", library.id.as_str().into()));
    c.execute(&sql::insert("library", values)).await?;
    insert_directory_exclusions(c, library).await
}

pub async fn update(c: &mut Conn, library: &Library) -> Result<()> {
    let mut values = fields(library);
    values.push(("last_modified_date", now().into()));
    c.execute(sql::update("library", values).and_where(Expr::col("id").eq(library.id.as_str())))
        .await?;
    delete_eq(c, &["library_exclusions"], "library_id", &library.id).await?;
    insert_directory_exclusions(c, library).await
}

pub async fn count(c: &mut Conn) -> Result<i64> {
    c.count(sql::select_all("library")).await
}

async fn insert_directory_exclusions(c: &mut Conn, l: &Library) -> Result<()> {
    let rows = l
        .scan_directory_exclusions
        .iter()
        .map(|e| [l.id.as_str().into(), e.as_str().into()]);
    c.insert_all("library_exclusions", ["library_id", "exclusion"], rows)
        .await
}

fn to_domain(r: &Row) -> Result<Library> {
    Ok(Library {
        id: r.get("id")?,
        name: r.get("name")?,
        root: r.get("root")?,
        import_comicinfo_book: r.get("import_comicinfo_book")?,
        import_comicinfo_series: r.get("import_comicinfo_series")?,
        import_comicinfo_collection: r.get("import_comicinfo_collection")?,
        import_comicinfo_readlist: r.get("import_comicinfo_readlist")?,
        import_comicinfo_series_append_volume: r.get("import_comicinfo_series_append_volume")?,
        import_epub_book: r.get("import_epub_book")?,
        import_epub_series: r.get("import_epub_series")?,
        import_mylar_series: r.get("import_mylar_series")?,
        import_local_artwork: r.get("import_local_artwork")?,
        import_barcode_isbn: r.get("import_barcode_isbn")?,
        scan_force_modified_time: r.get("scan_force_modified_time")?,
        scan_on_startup: r.get("scan_startup")?,
        scan_interval: r.parse("scan_interval")?,
        scan_cbx: r.get("scan_cbx")?,
        scan_pdf: r.get("scan_pdf")?,
        scan_epub: r.get("scan_epub")?,
        scan_directory_exclusions: vec![],
        repair_extensions: r.get("repair_extensions")?,
        convert_to_cbz: r.get("convert_to_cbz")?,
        empty_trash_after_scan: r.get("empty_trash_after_scan")?,
        series_cover: r.parse("series_cover")?,
        hash_files: r.get("hash_files")?,
        hash_pages: r.get("hash_pages")?,
        hash_koreader: r.get("hash_koreader")?,
        analyze_dimensions: r.get("analyze_dimensions")?,
        oneshots_directory: r.get("oneshots_directory")?,
        unavailable_date: r.get("unavailable_date")?,
        created_date: r.get("created_date")?,
        last_modified_date: r.as_read(r.get("last_modified_date")?),
    })
}

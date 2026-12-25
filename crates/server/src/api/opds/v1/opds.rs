//! Ports `OpdsController.kt`.
use super::dto::{OpdsEntry, OpdsFeed, OpdsLink, PageStreaming, open_search_description};
use crate::api::common_book::{PageRequest, get_book_page_internal};
use crate::api::content_restriction_checker::{check_content_restriction_book, check_content_restriction_series_dto};
use crate::api::dto::{MEDIATYPE_OPDS_JSON_VALUE, opds_link_rel};
use crate::api::opds::{
    Links, existing_series, find_libraries, is, local_date, page_uris, ready_books, with_query_param,
};
use crate::api::rest::book::jpeg_response;
use crate::api::search::{find_all_books, find_all_series, page_request_sorted};
use crate::api::web_pub_generator::encode_query_param;
use crate::state::AppState;
use crate::web::error::ApiError;
use crate::web::json::zoned_date_time;
use crate::web::negotiation::{JPEG, produces, produces_negotiated};
use crate::web::params::{Params, path_int};
use crate::web::request::RequestInfo;
use crate::web::security::KomgaPrincipal;
use axum::Router;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, Method, StatusCode};
use axum::response::Response;
use axum::routing::get;
use chrono::Utc;
use komga_core::dto::{BookDto, SeriesDto};
use komga_core::model::{MediaProfile, MediaType, ReadStatus, ThumbnailType, UserRole};
use komga_core::page::Page;
use komga_core::search::{BookCondition, SearchContext, SeriesCondition, StringOp};
use komga_db::Conn;
use komga_db::dao::{book_dto, library, media, read_list, referential, series_collection, series_dto};
use komga_media::image::ImageType;
use komga_service::book_lifecycle;

const XML: &[&str] = &["application/atom+xml", "application/xml", "text/xml"];
const PAGES: &[&str] = &["image/png", "image/gif", "image/jpeg"];
const OPDS_PSE_SUPPORTED_FORMATS: &[&str] = &["image/jpeg", "image/png", "image/gif"];

/// The entries of the catalog: path, id, title, and description.
const CATALOG: &[(&str, &str, &str, &str)] = &[
    (
        "keep-reading",
        "keepReading",
        "Keep Reading",
        "Continue reading your in progress books",
    ),
    ("ondeck", "ondeck", "On Deck", "Browse what to read next"),
    ("series", "allSeries", "All series", "Browse by series"),
    ("series/latest", "latestSeries", "Latest series", "Browse latest series"),
    ("books/latest", "latestBooks", "Latest books", "Browse latest books"),
    ("libraries", "allLibraries", "All libraries", "Browse by library"),
    (
        "collections",
        "allCollections",
        "All collections",
        "Browse by collection",
    ),
    ("readlists", "allReadLists", "All read lists", "Browse by read lists"),
    ("publishers", "allPublishers", "All publishers", "Browse by publishers"),
];

pub fn router() -> Router<AppState> {
    let feeds = Router::new()
        .route("/opds/v1.2/catalog", get(get_catalog))
        .route("/opds/v1.2/search", get(get_search))
        .route("/opds/v1.2/ondeck", get(get_on_deck))
        .route("/opds/v1.2/keep-reading", get(get_keep_reading))
        .route("/opds/v1.2/series", get(get_all_series))
        .route("/opds/v1.2/series/latest", get(get_latest_series))
        .route("/opds/v1.2/books/latest", get(get_latest_books))
        .route("/opds/v1.2/libraries", get(get_libraries))
        .route("/opds/v1.2/collections", get(get_collections))
        .route("/opds/v1.2/readlists", get(get_read_lists))
        .route("/opds/v1.2/publishers", get(get_publishers))
        .route("/opds/v1.2/series/{id}", get(get_one_series))
        .route("/opds/v1.2/libraries/{id}", get(get_one_library))
        .route("/opds/v1.2/collections/{id}", get(get_one_collection))
        .route("/opds/v1.2/readlists/{id}", get(get_one_read_list));
    let thumbnail = Router::new().route(
        "/opds/v1.2/books/{bookId}/thumbnail/small",
        get(get_book_thumbnail_small),
    );
    let pages = Router::new().route("/opds/v1.2/books/{bookId}/pages/{pageNumber}", get(get_book_page_opds));
    produces_negotiated(XML, feeds)
        .merge(produces(JPEG, thumbnail))
        .merge(produces(PAGES, pages))
}

type Xml = Result<String, ApiError>;

/// The parts of a feed which are the same everywhere.
struct Feeds(Links);

impl Feeds {
    fn new(info: &RequestInfo) -> Self {
        Feeds(Links::new(info, "v1.2"))
    }

    fn link(&self, rel: &'static str, path: &str) -> OpdsLink {
        OpdsLink::navigation(rel, self.0.uri(path))
    }

    /// A feed without other pages. `updated` is now by default.
    fn feed(&self, id: &str, title: &str, updated: Option<String>, uri: String, entries: Vec<OpdsEntry>) -> OpdsFeed {
        OpdsFeed {
            id: id.to_owned(),
            title: title.to_owned(),
            updated: updated.unwrap_or_else(|| local_date(Utc::now())),
            links: vec![
                OpdsLink::navigation(opds_link_rel::SELF, uri),
                self.link(opds_link_rel::START, "catalog"),
            ],
            entries,
        }
    }

    fn paged(&self, id: &str, title: &str, updated: Option<String>, uri: String, page: Page<OpdsEntry>) -> String {
        let [previous, next] = page_uris(&uri, &page);
        let mut feed = self.feed(id, title, updated, uri, page.content);
        let previous = previous.map(|uri| OpdsLink::navigation(opds_link_rel::PREVIOUS, uri));
        let next = next.map(|uri| OpdsLink::navigation(opds_link_rel::NEXT, uri));
        feed.links.extend([previous, next].into_iter().flatten());
        feed.to_xml()
    }

    fn series_entry(&self, series: &SeriesDto) -> OpdsEntry {
        let link = self.link(opds_link_rel::SUBSECTION, &format!("series/{}", series.id));
        // unlike the others, this date is in UTC
        let updated = zoned_date_time::format(&series.last_modified.and_utc());
        OpdsEntry::navigation(&series.metadata.title, updated, &series.id, "", link)
    }

    async fn book_entries(
        &self,
        c: &mut Conn,
        page: Page<BookDto>,
        with_series_title: bool,
    ) -> Result<Page<OpdsEntry>, ApiError> {
        let ids: Vec<String> = page.content.iter().map(|book| book.id.clone()).collect();
        let media_types = media::find_pages_media_types(c, &ids).await?;
        Ok(page.map(|book| {
            let media_types = media_types.get(&book.id).map(Vec::as_slice).unwrap_or_default();
            self.book_entry(book, media_types, with_series_title)
        }))
    }

    /// `media_types` are the different ones of the pages.
    fn book_entry(&self, book: BookDto, media_types: &[String], with_series_title: bool) -> OpdsEntry {
        let uri = |path: &str| self.0.uri(&format!("books/{}/{path}", book.id));
        let profile = MediaType::from_media_type(&book.media.media_type).map(MediaType::profile);
        let has_pages = match profile {
            Some(MediaProfile::Divina) => !media_types.is_empty(),
            Some(MediaProfile::Pdf) => true,
            Some(MediaProfile::Epub) => book.media.epub_divina_compatible && !media_types.is_empty(),
            None => false,
        };
        let page_streaming = has_pages.then(|| {
            let pages = PageStreaming {
                count: book.media.pages_count,
                last_read: book.read_progress.as_ref().map(|p| p.page),
                last_read_date: book.read_progress.as_ref().map(|p| p.read_date),
            };
            // a template, which must not be encoded
            let template = format!("{}{{pageNumber}}", uri("pages/"));
            match (profile, media_types) {
                (Some(MediaProfile::Pdf), _) => OpdsLink::page_streaming(ImageType::Jpeg.media_type(), template, pages),
                (_, [single]) if OPDS_PSE_SUPPORTED_FORMATS.contains(&single.as_str()) => {
                    OpdsLink::page_streaming(single, template, pages)
                }
                _ => OpdsLink::page_streaming("image/jpeg", format!("{template}?convert=jpeg"), pages),
            }
        });

        let file_name = book.url.rsplit(['/', '\\']).next().unwrap_or_default();
        let extension = file_name.rsplit_once('.').map_or("", |(_, extension)| extension);
        let mut content = format!("{} - {}", extension.to_lowercase(), book.size);
        if !book.metadata.summary.trim().is_empty() {
            content.push_str("\n\n");
            content.push_str(&book.metadata.summary);
        }
        let title = match with_series_title {
            true => format!(
                "{} {}: {}",
                book.series_title, book.metadata.number, book.metadata.title
            ),
            false => book.metadata.title.clone(),
        };
        let links = [
            Some(OpdsLink::image_thumbnail("image/jpeg", uri("thumbnail/small"))),
            Some(OpdsLink::image("image/jpeg", uri("thumbnail"))),
            Some(OpdsLink::file_acquisition(
                &book.media.media_type,
                uri(&format!("file/{}", file_name.replace(';', ""))),
            )),
            page_streaming,
        ];
        OpdsEntry {
            title,
            updated: local_date(book.last_modified.and_utc()),
            content,
            links: links.into_iter().flatten().collect(),
            authors: book.metadata.authors.into_iter().map(|author| author.name).collect(),
            id: book.id,
        }
    }
}

async fn get_catalog(info: RequestInfo) -> String {
    let feeds = Feeds::new(&info);
    let entries = CATALOG.iter().map(|(path, id, title, content)| {
        let link = feeds.link(opds_link_rel::SUBSECTION, path);
        OpdsEntry::navigation(title, local_date(Utc::now()), id, content, link)
    });
    let title = "Komga OPDS catalog";
    let mut feed = feeds.feed("root", title, None, feeds.0.uri("catalog"), entries.collect());
    let v2 = Links::new(&info, "v2").uri("catalog");
    feed.links.push(OpdsLink::search(feeds.0.uri("search")));
    feed.links.push(OpdsLink::alternate(MEDIATYPE_OPDS_JSON_VALUE, v2));
    feed.to_xml()
}

async fn get_search(info: RequestInfo) -> String {
    let series = Feeds::new(&info).0.uri("series");
    open_search_description(&format!("{series}?search={{searchTerms}}"))
}

async fn get_on_deck(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    info: RequestInfo,
    params: Params,
) -> Xml {
    let (feeds, user) = (Feeds::new(&info), &principal.user);
    let libraries = user.authorized_library_ids(None);
    let page = params.pageable();
    let mut c = state.db.read().await?;
    let books = book_dto::find_all_on_deck(&mut c, &user.id, libraries.as_deref(), &page, &user.restrictions).await?;
    let entries = feeds.book_entries(&mut c, books, true).await?;
    Ok(feeds.paged("ondeck", "On Deck", None, feeds.0.uri("ondeck"), entries))
}

async fn get_keep_reading(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    info: RequestInfo,
    params: Params,
) -> Xml {
    let feeds = Feeds::new(&info);
    let search = ready_books(Some(BookCondition::ReadStatus(is(ReadStatus::InProgress))));
    let page = page_request_sorted(&params, false, "readProgress.readDate", false);
    let books = find_all_books(&state, &search, &SearchContext::new(&principal.user), &page).await?;
    let entries = feeds.book_entries(&mut state.db.read().await?, books, true).await?;
    let uri = feeds.0.uri("keep-reading");
    Ok(feeds.paged("keepReading", "Keep Reading", None, uri, entries))
}

async fn get_all_series(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    info: RequestInfo,
    params: Params,
) -> Xml {
    let feeds = Feeds::new(&info);
    let search_term = params.text("search");
    let publishers = params.list("publisher");
    let mut uri = feeds.0.uri("series");
    let mut conditions = vec![];
    if let Some(value) = &search_term {
        uri = with_query_param(&uri, "search", value);
        conditions.push(SeriesCondition::Title(StringOp::Contains { value: value.clone() }));
    }
    if let Some(publishers) = publishers {
        if publishers.is_empty() {
            uri.push_str(if uri.contains('?') { "&publisher" } else { "?publisher" });
        }
        for publisher in &publishers {
            uri = with_query_param(&uri, "publisher", publisher);
        }
        let any = publishers.into_iter().map(|p| SeriesCondition::Publisher(is(p)));
        conditions.push(SeriesCondition::AnyOf(any.collect()));
    }
    let search_term = search_term.filter(|text| !text.trim().is_empty());
    let sort = if search_term.is_some() {
        "relevance"
    } else {
        "metadata.titleSort"
    };
    let page = page_request_sorted(&params, false, sort, true);
    let context = SearchContext::new(&principal.user);
    let series = find_all_series(&state, &existing_series(conditions), &context, &page).await?;
    let title = search_term.map_or("All series".to_owned(), |text| format!("Series search for: {text}"));
    let entries = series.map(|s| feeds.series_entry(&s));
    Ok(feeds.paged("allSeries", &title, None, uri, entries))
}

async fn get_latest_series(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    info: RequestInfo,
    params: Params,
) -> Xml {
    let feeds = Feeds::new(&info);
    let page = page_request_sorted(&params, false, "lastModified", false);
    let context = SearchContext::new(&principal.user);
    let series = find_all_series(&state, &existing_series(vec![]), &context, &page).await?;
    let entries = series.map(|s| feeds.series_entry(&s));
    let uri = feeds.0.uri("series/latest");
    Ok(feeds.paged("latestSeries", "Latest series", None, uri, entries))
}

async fn get_latest_books(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    info: RequestInfo,
    params: Params,
) -> Xml {
    let feeds = Feeds::new(&info);
    let page = page_request_sorted(&params, false, "createdDate", false);
    let books = find_all_books(&state, &ready_books(None), &SearchContext::new(&principal.user), &page).await?;
    let entries = feeds.book_entries(&mut state.db.read().await?, books, true).await?;
    let uri = feeds.0.uri("books/latest");
    Ok(feeds.paged("latestBooks", "Latest books", None, uri, entries))
}

async fn get_libraries(State(state): State<AppState>, principal: KomgaPrincipal, info: RequestInfo) -> Xml {
    let feeds = Feeds::new(&info);
    let libraries = find_libraries(&mut state.db.read().await?, &principal.user).await?;
    let entries = libraries.iter().map(|library| {
        let link = feeds.link(opds_link_rel::SUBSECTION, &format!("libraries/{}", library.id));
        let updated = local_date(library.last_modified_date.and_utc());
        OpdsEntry::navigation(&library.name, updated, &library.id, "", link)
    });
    let uri = feeds.0.uri("libraries");
    let feed = feeds.feed("allLibraries", "All libraries", None, uri, entries.collect());
    Ok(feed.to_xml())
}

async fn get_collections(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    info: RequestInfo,
    params: Params,
) -> Xml {
    let (feeds, user) = (Feeds::new(&info), &principal.user);
    let page = page_request_sorted(&params, false, "name", true);
    let libraries = user.authorized_library_ids(None);
    let mut c = state.db.read().await?;
    let context = SearchContext::new(user);
    let collections = series_collection::find_all(&mut c, &context, &page, libraries.as_deref(), None).await?;
    let entries = collections.map(|collection| {
        let link = feeds.link(opds_link_rel::SUBSECTION, &format!("collections/{}", collection.id));
        let updated = local_date(collection.last_modified_date.and_utc());
        OpdsEntry::navigation(&collection.name, updated, &collection.id, "", link)
    });
    let uri = feeds.0.uri("collections");
    Ok(feeds.paged("allCollections", "All collections", None, uri, entries))
}

async fn get_read_lists(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    info: RequestInfo,
    params: Params,
) -> Xml {
    let (feeds, user) = (Feeds::new(&info), &principal.user);
    let page = page_request_sorted(&params, false, "name", true);
    let libraries = user.authorized_library_ids(None);
    let mut c = state.db.read().await?;
    let context = SearchContext::new(user);
    let read_lists = read_list::find_all(&mut c, &context, &page, libraries.as_deref(), None).await?;
    let entries = read_lists.map(|read_list| {
        let link = feeds.link(opds_link_rel::SUBSECTION, &format!("readlists/{}", read_list.id));
        let updated = local_date(read_list.last_modified_date.and_utc());
        OpdsEntry::navigation(&read_list.name, updated, &read_list.id, "", link)
    });
    let uri = feeds.0.uri("readlists");
    Ok(feeds.paged("allReadLists", "All read lists", None, uri, entries))
}

async fn get_publishers(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    info: RequestInfo,
    params: Params,
) -> Xml {
    let feeds = Feeds::new(&info);
    let context = SearchContext::new(&principal.user);
    let mut c = state.db.read().await?;
    let publishers = referential::find_publishers(&mut c, &context, None, None, &params.pageable()).await?;
    let series = feeds.0.uri("series");
    let entries = publishers.map(|publisher| {
        let id = format!("publisher:{}", encode_query_param(&publisher));
        let uri = with_query_param(&series, "publisher", &publisher);
        let link = OpdsLink::navigation(opds_link_rel::SUBSECTION, uri);
        OpdsEntry::navigation(&publisher, local_date(Utc::now()), &id, "", link)
    });
    let uri = feeds.0.uri("publishers");
    Ok(feeds.paged("allPublishers", "All publishers", None, uri, entries))
}

async fn get_one_series(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    info: RequestInfo,
    Path(id): Path<String>,
    params: Params,
) -> Xml {
    let feeds = Feeds::new(&info);
    let series = series_dto::find_by_id_or_null(&mut state.db.read().await?, &id, &principal.user.id).await?;
    let series = series.ok_or(StatusCode::NOT_FOUND)?;
    check_content_restriction_series_dto(&principal.user, &series)?;
    let search = ready_books(Some(BookCondition::SeriesId(is(series.id.clone()))));
    let page = page_request_sorted(&params, false, "metadata.numberSort", true);
    let books = find_all_books(&state, &search, &SearchContext::new(&principal.user), &page).await?;
    let entries = feeds.book_entries(&mut state.db.read().await?, books, false).await?;
    let updated = local_date(series.last_modified.and_utc());
    let uri = feeds.0.uri(&format!("series/{id}"));
    Ok(feeds.paged(&series.id, &series.metadata.title, Some(updated), uri, entries))
}

async fn get_one_library(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    info: RequestInfo,
    Path(id): Path<String>,
    params: Params,
) -> Xml {
    let feeds = Feeds::new(&info);
    let library = library::find_by_id_or_null(&mut state.db.read().await?, &id).await?;
    let library = library.ok_or(StatusCode::NOT_FOUND)?;
    if !principal.user.can_access_library(&library) {
        return Err(StatusCode::FORBIDDEN.into());
    }
    let search = existing_series(vec![SeriesCondition::LibraryId(is(library.id.clone()))]);
    let page = page_request_sorted(&params, false, "metadata.titleSort", true);
    let series = find_all_series(&state, &search, &SearchContext::new(&principal.user), &page).await?;
    let entries = series.map(|s| feeds.series_entry(&s));
    let updated = local_date(library.last_modified_date.and_utc());
    let uri = feeds.0.uri(&format!("libraries/{id}"));
    Ok(feeds.paged(&library.id, &library.name, Some(updated), uri, entries))
}

async fn get_one_collection(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    info: RequestInfo,
    Path(id): Path<String>,
    params: Params,
) -> Xml {
    let feeds = Feeds::new(&info);
    let context = SearchContext::new(&principal.user);
    let collection = series_collection::find_by_id_or_null(&mut state.db.read().await?, &id, &context).await?;
    let collection = collection.ok_or(StatusCode::NOT_FOUND)?;
    let sort = match collection.ordered {
        true => "collection.number",
        false => "metadata.titleSort",
    };
    let search = existing_series(vec![SeriesCondition::CollectionId(is(collection.id.clone()))]);
    let page = page_request_sorted(&params, false, sort, true);
    let series = find_all_series(&state, &search, &context, &page).await?;
    let entries = series.map(|s| feeds.series_entry(&s));
    let updated = local_date(collection.last_modified_date.and_utc());
    let uri = feeds.0.uri(&format!("collections/{id}"));
    Ok(feeds.paged(&collection.id, &collection.name, Some(updated), uri, entries))
}

async fn get_one_read_list(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    info: RequestInfo,
    Path(id): Path<String>,
    params: Params,
) -> Xml {
    let feeds = Feeds::new(&info);
    let context = SearchContext::new(&principal.user);
    let read_list = read_list::find_by_id_or_null(&mut state.db.read().await?, &id, &context).await?;
    let read_list = read_list.ok_or(StatusCode::NOT_FOUND)?;
    let sort = match read_list.ordered {
        true => "readList.number",
        false => "metadata.releaseDate",
    };
    let search = ready_books(Some(BookCondition::ReadListId(is(read_list.id.clone()))));
    let page = page_request_sorted(&params, false, sort, true);
    let books = find_all_books(&state, &search, &context, &page).await?;
    let entries = feeds.book_entries(&mut state.db.read().await?, books, true).await?;
    let updated = local_date(read_list.last_modified_date.and_utc());
    let uri = feeds.0.uri(&format!("readlists/{id}"));
    Ok(feeds.paged(&read_list.id, &read_list.name, Some(updated), uri, entries))
}

async fn get_book_thumbnail_small(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path(book_id): Path<String>,
) -> Result<Response, ApiError> {
    check_content_restriction_book(&mut state.db.read().await?, &principal.user, &book_id).await?;
    let thumbnail = book_lifecycle::get_thumbnail(&state.services, &book_id).await?;
    let size = match thumbnail.ok_or(StatusCode::NOT_FOUND)?.kind {
        ThumbnailType::Generated => None,
        _ => Some(state.settings.get().thumbnail_size.max_edge()),
    };
    let bytes = book_lifecycle::get_thumbnail_bytes(&state.services, &book_id, size).await?;
    jpeg_response(bytes.map(|t| t.bytes))
}

/// Page numbers start at 0.
async fn get_book_page_opds(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path((book_id, page_number)): Path<(String, String)>,
    params: Params,
    method: Method,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let page_number = path_int("pageNumber", &page_number)?.wrapping_add(1);
    principal.require(UserRole::PageStreaming)?;
    let convert_to = params.text("convert");
    let request = PageRequest {
        method: &method,
        headers: &headers,
        convert_to: convert_to.as_deref(),
        content_negotiation: false,
    };
    get_book_page_internal(&state, &principal, &book_id, page_number, request).await
}

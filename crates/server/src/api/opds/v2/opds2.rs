//! Ports `Opds2Controller.kt`.
use super::dto::{FeedDto, FeedGroupDto, FeedMetadataDto};
use crate::api::common_book::{self, ALL, PageRequest};
use crate::api::content_restriction_checker::check_content_restriction_series_dto;
use crate::api::dto::{
    MEDIATYPE_OPDS_AUTHENTICATION_JSON_VALUE, MEDIATYPE_OPDS_JSON_VALUE, MEDIATYPE_OPDS_PUBLICATION_JSON_VALUE,
    WPLinkDto, WPPublicationDto, opds_link_rel,
};
use crate::api::opds::opds_generator::generate_opds_auth_document;
use crate::api::opds::{Links, existing_series, find_libraries, is, page_uris, ready_books, with_query_param};
use crate::api::search::{find_all_books, find_all_series, page_request_sorted, search_entities_ids, sort_by};
use crate::api::web_pub_generator::WebPubGenerator;
use crate::state::AppState;
use crate::web::error::ApiError;
use crate::web::negotiation::{produces, produces_negotiated};
use crate::web::params::{Params, path_int};
use crate::web::request::RequestInfo;
use crate::web::security::KomgaPrincipal;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, Method, StatusCode};
use axum::response::Response;
use axum::routing::get;
use axum::{Json, Router};
use chrono::{DateTime, Utc};
use komga_core::dto::{BookDto, SeriesDto};
use komga_core::model::{KomgaUser, Library, ReadList, ReadStatus, SeriesCollection, UserRole};
use komga_core::page::{Page, Pageable};
use komga_core::search::{
    BookCondition, BooleanOp, EqualityNullable, SearchContext, SeriesCondition, SeriesSearch, StringOp,
};
use komga_core::task::LuceneEntity;
use komga_db::Conn;
use komga_db::dao::{book_dto, library, read_list, referential, series_collection, series_dto};
use regex::Regex;
use serde_json::Value;
use std::sync::LazyLock;

const RECOMMENDED_ITEMS_NUMBER: u32 = 5;

pub fn router() -> Router<AppState> {
    let mut feeds = Router::new()
        .route("/opds/v2/catalog", get(get_libraries_recommended))
        .route("/opds/v2/collections/{id}", get(get_one_collection))
        .route("/opds/v2/readlists/{id}", get(get_one_read_list))
        .route("/opds/v2/series/{id}", get(get_one_series))
        .route("/opds/v2/search", get(get_search_results));
    // for all libraries, or for one of them
    for libraries in ["/opds/v2/libraries", "/opds/v2/libraries/{id}"] {
        feeds = feeds
            .route(libraries, get(get_libraries_recommended))
            .route(&format!("{libraries}/keep-reading"), get(get_keep_reading))
            .route(&format!("{libraries}/on-deck"), get(get_on_deck))
            .route(&format!("{libraries}/books/latest"), get(get_latest_books))
            .route(&format!("{libraries}/series/latest"), get(get_latest_series))
            .route(&format!("{libraries}/browse"), get(get_libraries_browse))
            .route(&format!("{libraries}/collections"), get(get_libraries_collections))
            .route(&format!("{libraries}/readlists"), get(get_libraries_read_lists));
    }
    let authentication = Router::new().route("/opds/v2/auth", get(get_auth_document));
    let pages = Router::new().route("/opds/v2/books/{bookId}/pages/{pageNumber}", get(get_book_page));
    let manifests = Router::new()
        .route("/opds/v2/books/{bookId}/manifest", get(get_web_pub_manifest))
        .route("/opds/v2/books/{bookId}/manifest/epub", get(get_web_pub_manifest_epub))
        .route("/opds/v2/books/{bookId}/manifest/pdf", get(get_web_pub_manifest_pdf))
        .route(
            "/opds/v2/books/{bookId}/manifest/divina",
            get(get_web_pub_manifest_divina),
        );
    produces_negotiated(&[MEDIATYPE_OPDS_JSON_VALUE], feeds)
        .merge(produces_negotiated(
            &[MEDIATYPE_OPDS_AUTHENTICATION_JSON_VALUE],
            authentication,
        ))
        .merge(produces_negotiated(&[MEDIATYPE_OPDS_PUBLICATION_JSON_VALUE], manifests))
        .merge(produces(ALL, pages))
}

type Feed = Result<Json<FeedDto>, ApiError>;
/// Only for the paths of a single library.
type LibraryId = Option<Path<String>>;

/// What the feeds of all libraries, or of one of them, have in common.
struct Scope {
    library: Option<Library>,
    /// Those the user can access among them. `None` means no filtering.
    library_ids: Option<Vec<String>>,
}

impl Scope {
    /// Ports `checkLibraryAccess`.
    async fn new(c: &mut Conn, id: LibraryId, user: &KomgaUser) -> Result<Self, ApiError> {
        let Some(Path(id)) = id else {
            return Ok(Scope {
                library: None,
                library_ids: user.authorized_library_ids(None),
            });
        };
        let library = library::find_by_id_or_null(c, &id).await?;
        let library = library.ok_or(StatusCode::NOT_FOUND)?;
        if !user.can_access_library(&library) {
            return Err(StatusCode::FORBIDDEN.into());
        }
        Ok(Scope {
            library: Some(library),
            library_ids: user.authorized_library_ids(Some(&[id])),
        })
    }

    fn name(&self) -> &str {
        self.library.as_ref().map_or("All libraries", |l| &l.name)
    }

    fn path(&self) -> String {
        match &self.library {
            Some(library) => format!("libraries/{}", library.id),
            None => "libraries".to_owned(),
        }
    }

    fn modified(&self) -> DateTime<Utc> {
        let library = self.library.as_ref();
        library.map_or_else(Utc::now, |l| l.last_modified_date.and_utc())
    }

    /// Only the series of the library, if there is one.
    fn series_condition(&self) -> Option<SeriesCondition> {
        let library = self.library.as_ref()?;
        Some(SeriesCondition::LibraryId(is(library.id.clone())))
    }
}

struct Feeds {
    links: Links,
    generator: WebPubGenerator,
}

impl Feeds {
    fn new(info: &RequestInfo) -> Self {
        Feeds {
            links: Links::new(info, "v2"),
            generator: WebPubGenerator::opds(info),
        }
    }

    /// A link to another feed.
    fn link(&self, title: &str, rel: Option<&'static str>, path: &str) -> WPLinkDto {
        WPLinkDto {
            title: Some(title.to_owned()),
            rel,
            href: Some(self.links.uri(path)),
            media_type: Some(MEDIATYPE_OPDS_JSON_VALUE.to_owned()),
            ..WPLinkDto::default()
        }
    }

    fn link_start(&self) -> WPLinkDto {
        self.link("Home", Some(opds_link_rel::START), "catalog")
    }

    fn link_search(&self) -> WPLinkDto {
        WPLinkDto {
            href: Some(format!("{}{{?query}}", self.links.uri("search"))),
            templated: Some(true),
            ..self.link("Search", Some(opds_link_rel::SEARCH), "search")
        }
    }

    fn library_link(&self, library: &Library) -> WPLinkDto {
        self.link(&library.name, None, &format!("libraries/{}", library.id))
    }

    fn series_link(&self, series: &SeriesDto) -> WPLinkDto {
        self.link(&series.metadata.title, None, &format!("series/{}", series.id))
    }

    fn collection_link(&self, collection: &SeriesCollection) -> WPLinkDto {
        self.link(&collection.name, None, &format!("collections/{}", collection.id))
    }

    fn read_list_link(&self, read_list: &ReadList) -> WPLinkDto {
        self.link(&read_list.name, None, &format!("readlists/{}", read_list.id))
    }

    fn publications(&self, books: Page<BookDto>) -> Page<WPPublicationDto> {
        books.map(|book| self.generator.to_opds_publication_dto(&book))
    }

    /// A feed without any content yet, with the links to the other pages.
    fn feed<T>(&self, title: &str, modified: DateTime<Utc>, path: &str, page: Option<&Page<T>>) -> FeedDto {
        let uri = self.links.uri(path);
        let [previous, next] = page.map(|page| page_uris(&uri, page)).unwrap_or_default();
        let metadata = FeedMetadataDto {
            modified: Some(modified),
            ..FeedMetadataDto::new(title)
        };
        let mut links = vec![link_to(opds_link_rel::SELF, uri), self.link_start(), self.link_search()];
        links.extend(previous.map(|uri| link_to(opds_link_rel::PREVIOUS, uri)));
        links.extend(next.map(|uri| link_to(opds_link_rel::NEXT, uri)));
        FeedDto {
            metadata: match page {
                Some(page) => metadata.with_page(page),
                None => metadata,
            },
            links,
            navigation: vec![],
            facets: vec![],
            groups: vec![],
            publications: vec![],
        }
    }

    /// Same as [`Feeds::feed`], for the libraries. `name` is also the end of the path.
    fn libraries_feed<T>(&self, scope: &Scope, title: &str, name: &str, page: &Page<T>) -> FeedDto {
        let title = format!("{} - {title}", scope.name());
        let path = format!("{}/{name}", scope.path());
        self.feed(&title, scope.modified(), &path, Some(page))
    }

    /// The first elements of another feed. `None` if there are none.
    fn recommended<T>(&self, scope: &Scope, title: &str, name: &str, page: &Page<T>) -> Option<FeedGroupDto> {
        let path = format!("{}/{name}", scope.path());
        (!page.content.is_empty()).then(|| FeedGroupDto {
            metadata: FeedMetadataDto::new(title).with_page(page),
            links: vec![self.link(title, Some(opds_link_rel::SELF), &path)],
            ..FeedGroupDto::default()
        })
    }

    /// Ports `getLibraryNavigation`.
    async fn library_navigation(
        &self,
        c: &mut Conn,
        scope: &Scope,
        user: &KomgaUser,
    ) -> Result<Vec<WPLinkDto>, ApiError> {
        let context = SearchContext::new(user);
        let first = Pageable::paged(0, 1);
        let library_id = scope.library.as_ref().map(|l| vec![l.id.clone()]);
        let collections = series_collection::find_all(c, &context, &first, library_id.as_deref(), None).await?;
        let read_lists = read_list::find_all(c, &context, &first, scope.library_ids.as_deref(), None).await?;
        let path = scope.path();
        let link = |title: &str, path: &str| self.link(title, Some(opds_link_rel::SUBSECTION), path);
        let mut links = vec![link("Recommended", &path), link("Browse", &format!("{path}/browse"))];
        if !collections.content.is_empty() {
            links.push(link("Collections", &format!("{path}/collections")));
        }
        if !read_lists.content.is_empty() {
            links.push(link("Read lists", &format!("{path}/readlists")));
        }
        Ok(links)
    }
}

fn link_to(rel: &'static str, uri: String) -> WPLinkDto {
    WPLinkDto {
        rel: Some(rel),
        href: Some(uri),
        ..WPLinkDto::default()
    }
}

fn navigation_group(title: &str, navigation: Vec<WPLinkDto>) -> FeedGroupDto {
    FeedGroupDto {
        metadata: FeedMetadataDto::new(title),
        navigation,
        ..FeedGroupDto::default()
    }
}

async fn get_libraries_recommended(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    info: RequestInfo,
    library_id: LibraryId,
) -> Feed {
    let (feeds, user) = (Feeds::new(&info), &principal.user);
    let context = SearchContext::new(user);
    let mut c = state.db.read().await?;
    let scope = Scope::new(&mut c, library_id, user).await?;
    let first = Pageable::paged(0, RECOMMENDED_ITEMS_NUMBER);
    let in_library = || Some(BookCondition::LibraryId(is(scope.library.as_ref()?.id.clone())));

    let in_progress = BookCondition::ReadStatus(is(ReadStatus::InProgress));
    let conditions = in_library().into_iter().chain([in_progress]).collect();
    let search = ready_books(Some(BookCondition::AllOf(conditions)));
    let page = first.clone().sorted("readProgress.readDate", false);
    let keep_reading = book_dto::find_all(&mut c, search.condition.as_ref(), &context, &page, None).await?;

    let library_ids = scope.library_ids.as_deref();
    let on_deck = book_dto::find_all_on_deck(&mut c, &user.id, library_ids, &first, &user.restrictions).await?;

    let search = ready_books(in_library());
    let page = first.clone().sorted("createdDate", false);
    let latest_books = book_dto::find_all(&mut c, search.condition.as_ref(), &context, &page, None).await?;

    let search = latest_series(&scope);
    let page = first.sorted("lastModified", false);
    let latest_series = series_dto::find_all(&mut c, &search, &context, &page, None).await?;

    let mut groups = vec![];
    if scope.library.is_none() {
        let libraries = find_libraries(&mut c, user).await?;
        let links = libraries.iter().map(|library| feeds.library_link(library));
        groups.push(FeedGroupDto {
            links: vec![link_to(opds_link_rel::SELF, feeds.links.uri("libraries"))],
            ..navigation_group("Libraries", links.collect())
        });
    }
    for (title, name, books) in [
        ("Keep Reading", "keep-reading", keep_reading),
        ("On Deck", "on-deck", on_deck),
        ("Latest Books", "books/latest", latest_books),
    ] {
        let group = feeds.recommended(&scope, title, name, &books);
        groups.extend(group.map(|group| FeedGroupDto {
            publications: feeds.publications(books).content,
            ..group
        }));
    }
    let group = feeds.recommended(&scope, "Latest Series", "series/latest", &latest_series);
    groups.extend(group.map(|group| FeedGroupDto {
        navigation: latest_series.content.iter().map(|s| feeds.series_link(s)).collect(),
        ..group
    }));

    let title = format!("{} - Recommended", scope.name());
    Ok(Json(FeedDto {
        navigation: feeds.library_navigation(&mut c, &scope, user).await?,
        groups,
        ..feeds.feed(&title, scope.modified(), &scope.path(), None::<&Page<()>>)
    }))
}

/// Like in the original, the books of all libraries, even for a single one.
async fn get_keep_reading(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    info: RequestInfo,
    library_id: LibraryId,
    params: Params,
) -> Feed {
    let feeds = Feeds::new(&info);
    let scope = Scope::new(&mut state.db.read().await?, library_id, &principal.user).await?;
    let search = ready_books(Some(BookCondition::ReadStatus(is(ReadStatus::InProgress))));
    let page = page_request_sorted(&params, false, "readProgress.readDate", false);
    let books = find_all_books(&state, &search, &SearchContext::new(&principal.user), &page).await?;
    let entries = feeds.publications(books);
    let feed = feeds.libraries_feed(&scope, "Keep Reading", "keep-reading", &entries);
    Ok(Json(FeedDto {
        publications: entries.content,
        ..feed
    }))
}

async fn get_on_deck(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    info: RequestInfo,
    library_id: LibraryId,
    params: Params,
) -> Feed {
    let (feeds, user) = (Feeds::new(&info), &principal.user);
    let mut c = state.db.read().await?;
    let scope = Scope::new(&mut c, library_id, user).await?;
    let (library_ids, page) = (scope.library_ids.as_deref(), params.pageable());
    let books = book_dto::find_all_on_deck(&mut c, &user.id, library_ids, &page, &user.restrictions).await?;
    let entries = feeds.publications(books);
    let feed = feeds.libraries_feed(&scope, "On Deck", "on-deck", &entries);
    Ok(Json(FeedDto {
        publications: entries.content,
        ..feed
    }))
}

/// Like in the original, the books of all libraries, even for a single one.
async fn get_latest_books(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    info: RequestInfo,
    library_id: LibraryId,
    params: Params,
) -> Feed {
    let feeds = Feeds::new(&info);
    let scope = Scope::new(&mut state.db.read().await?, library_id, &principal.user).await?;
    let page = page_request_sorted(&params, false, "createdDate", false);
    let books = find_all_books(&state, &ready_books(None), &SearchContext::new(&principal.user), &page).await?;
    let entries = feeds.publications(books);
    let feed = feeds.libraries_feed(&scope, "Latest Books", "books/latest", &entries);
    Ok(Json(FeedDto {
        publications: entries.content,
        ..feed
    }))
}

/// The series of the library, without one-shots.
fn latest_series(scope: &Scope) -> SeriesSearch {
    let one_shot = SeriesCondition::OneShot(BooleanOp::IsFalse);
    existing_series(scope.series_condition().into_iter().chain([one_shot]).collect())
}

async fn get_latest_series(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    info: RequestInfo,
    library_id: LibraryId,
    params: Params,
) -> Feed {
    let feeds = Feeds::new(&info);
    let scope = Scope::new(&mut state.db.read().await?, library_id, &principal.user).await?;
    let page = page_request_sorted(&params, false, "lastModified", false);
    let context = SearchContext::new(&principal.user);
    let series = find_all_series(&state, &latest_series(&scope), &context, &page).await?;
    let entries = series.map(|s| feeds.series_link(&s));
    let feed = feeds.libraries_feed(&scope, "Latest Series", "series/latest", &entries);
    Ok(Json(FeedDto {
        navigation: entries.content,
        ..feed
    }))
}

async fn get_libraries_browse(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    info: RequestInfo,
    library_id: LibraryId,
    params: Params,
) -> Feed {
    let (feeds, user) = (Feeds::new(&info), &principal.user);
    let publishers = params.list("publisher").filter(|publishers| !publishers.is_empty());
    let mut c = state.db.read().await?;
    let scope = Scope::new(&mut c, library_id, user).await?;
    let by_publisher = publishers.map(|publishers| {
        let conditions = publishers.into_iter().map(|p| SeriesCondition::Publisher(is(p)));
        SeriesCondition::AllOf(conditions.collect())
    });
    let search = existing_series(scope.series_condition().into_iter().chain(by_publisher).collect());
    let page = page_request_sorted(&params, false, "metadata.titleSort", true);
    let series = series_dto::find_all(&mut c, &search, &SearchContext::new(user), &page, None).await?;
    let entries = series.map(|s| feeds.series_link(&s));

    let path = format!("{}/browse", scope.path());
    let uri = feeds.links.uri(&path);
    let visible = SearchContext {
        library_ids: scope.library_ids.clone(),
        ..SearchContext::new(user)
    };
    let publishers = referential::find_all_publishers(&mut c, &visible).await?;
    let publisher_links = publishers.iter().map(|publisher| WPLinkDto {
        href: Some(with_query_param(&uri, "publisher", publisher)),
        ..feeds.link(publisher, None, "")
    });
    let publisher_links: Vec<WPLinkDto> = publisher_links.collect();

    let feed = feeds.feed(scope.name(), scope.modified(), &path, Some(&entries));
    let mut groups = vec![navigation_group("Series", entries.content)];
    if !publisher_links.is_empty() {
        groups.push(navigation_group("Publisher", publisher_links));
    }
    Ok(Json(FeedDto {
        navigation: feeds.library_navigation(&mut c, &scope, user).await?,
        groups,
        ..feed
    }))
}

async fn get_libraries_collections(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    info: RequestInfo,
    library_id: LibraryId,
    params: Params,
) -> Feed {
    let (feeds, user) = (Feeds::new(&info), &principal.user);
    let mut c = state.db.read().await?;
    let scope = Scope::new(&mut c, library_id, user).await?;
    let (context, library_ids) = (SearchContext::new(user), scope.library_ids.as_deref());
    let page = page_request_sorted(&params, false, "name", true);
    let collections = series_collection::find_all(&mut c, &context, &page, library_ids, None).await?;
    let entries = collections.map(|collection| feeds.collection_link(&collection));
    let feed = feeds.libraries_feed(&scope, "Collections", "collections", &entries);
    Ok(Json(FeedDto {
        navigation: feeds.library_navigation(&mut c, &scope, user).await?,
        groups: vec![navigation_group("Collections", entries.content)],
        ..feed
    }))
}

async fn get_one_collection(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    info: RequestInfo,
    Path(id): Path<String>,
    params: Params,
) -> Feed {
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
    let entries = series.map(|s| feeds.series_link(&s));
    let modified = collection.last_modified_date.and_utc();
    let feed = feeds.feed(&collection.name, modified, &format!("collections/{id}"), Some(&entries));
    Ok(Json(FeedDto {
        navigation: entries.content,
        ..feed
    }))
}

async fn get_libraries_read_lists(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    info: RequestInfo,
    library_id: LibraryId,
    params: Params,
) -> Feed {
    let (feeds, user) = (Feeds::new(&info), &principal.user);
    let mut c = state.db.read().await?;
    let scope = Scope::new(&mut c, library_id, user).await?;
    let (context, library_ids) = (SearchContext::new(user), scope.library_ids.as_deref());
    let page = page_request_sorted(&params, false, "name", true);
    let read_lists = read_list::find_all(&mut c, &context, &page, library_ids, None).await?;
    let entries = read_lists.map(|read_list| feeds.read_list_link(&read_list));
    let feed = feeds.libraries_feed(&scope, "Read Lists", "readlists", &entries);
    Ok(Json(FeedDto {
        navigation: feeds.library_navigation(&mut c, &scope, user).await?,
        groups: vec![navigation_group("Read Lists", entries.content)],
        ..feed
    }))
}

async fn get_one_read_list(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    info: RequestInfo,
    Path(id): Path<String>,
    params: Params,
) -> Feed {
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
    let entries = feeds.publications(find_all_books(&state, &search, &context, &page).await?);
    let modified = read_list.last_modified_date.and_utc();
    let feed = feeds.feed(&read_list.name, modified, &format!("readlists/{id}"), Some(&entries));
    Ok(Json(FeedDto {
        publications: entries.content,
        ..feed
    }))
}

async fn get_one_series(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    info: RequestInfo,
    Path(id): Path<String>,
    params: Params,
) -> Feed {
    let feeds = Feeds::new(&info);
    let tag = params.text("tag");
    let mut c = state.db.read().await?;
    let series = series_dto::find_by_id_or_null(&mut c, &id, &principal.user.id).await?;
    let series = series.ok_or(StatusCode::NOT_FOUND)?;
    check_content_restriction_series_dto(&principal.user, &series)?;

    let has_tag = tag
        .clone()
        .map(|value| BookCondition::Tag(EqualityNullable::Is { value }));
    let conditions = [BookCondition::SeriesId(is(series.id.clone()))]
        .into_iter()
        .chain(has_tag);
    let search = ready_books(Some(BookCondition::AllOf(conditions.collect())));
    let page = page_request_sorted(&params, false, "metadata.numberSort", true);
    let context = SearchContext::new(&principal.user);
    let books = book_dto::find_all(&mut c, search.condition.as_ref(), &context, &page, None).await?;
    let entries = feeds.publications(books);

    let path = format!("series/{id}");
    let uri = feeds.links.uri(&path);
    let tags = referential::find_all_book_tags_by_series(&mut c, &series.id, &context).await?;
    let tag_links = tags.iter().map(|value| WPLinkDto {
        href: Some(with_query_param(&uri, "tag", value)),
        rel: (Some(value) == tag.as_ref()).then_some(opds_link_rel::SELF),
        ..feeds.link(value, None, "")
    });
    let tag_links: Vec<WPLinkDto> = tag_links.collect();

    let mut feed = feeds.feed(
        &series.metadata.title,
        series.last_modified.and_utc(),
        &path,
        Some(&entries),
    );
    feed.metadata.description = match series.metadata.summary.trim().is_empty() {
        true => series.books_metadata.summary,
        false => series.metadata.summary,
    };
    if !tag_links.is_empty() {
        feed.facets.push(FeedGroupDto {
            metadata: FeedMetadataDto::new("Tag"),
            links: tag_links,
            ..FeedGroupDto::default()
        });
    }
    Ok(Json(FeedDto {
        publications: entries.content,
        ..feed
    }))
}

/// Same as `split("\\s+")`. Spaces at the start or at the end give an empty term.
fn query_terms(query: &str) -> Vec<StringOp> {
    static SPACES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[ \t\n\x0B\f\r]+").expect("constant"));
    let terms = SPACES.split(query);
    terms
        .map(|term| StringOp::Contains { value: term.to_owned() })
        .collect()
}

async fn get_search_results(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    info: RequestInfo,
    params: Params,
) -> Feed {
    let (feeds, user) = (Feeds::new(&info), &principal.user);
    let query = params.text("query");
    let terms = query.as_deref().map(query_terms).unwrap_or_default();
    let page = Pageable {
        sort: sort_by("relevance", true),
        ..Pageable::paged(0, 20)
    };
    let context = SearchContext::new(user);
    let library_ids = user.authorized_library_ids(None);
    let library_ids = library_ids.as_deref();
    let found_collections = search_entities_ids(&state, query.as_deref(), LuceneEntity::Collection).await?;
    let found_read_lists = search_entities_ids(&state, query.as_deref(), LuceneEntity::ReadList).await?;

    let mut conditions = vec![SeriesCondition::OneShot(BooleanOp::IsFalse)];
    conditions.extend(terms.iter().cloned().map(SeriesCondition::Title));
    let search = existing_series(conditions);
    let mut c = state.db.read().await?;
    let series = series_dto::find_all(&mut c, &search, &context, &page, None).await?;

    let mut conditions = vec![BookCondition::Deleted(BooleanOp::IsFalse)];
    conditions.extend(terms.into_iter().map(BookCondition::Title));
    let condition = BookCondition::AllOf(conditions);
    let books = book_dto::find_all(&mut c, Some(&condition), &context, &page, None).await?;
    let collections = series_collection::find_all(&mut c, &context, &page, library_ids, found_collections).await?;
    let read_lists = read_list::find_all(&mut c, &context, &page, library_ids, found_read_lists).await?;

    let groups = [
        navigation_group("Series", series.map(|s| feeds.series_link(&s)).content),
        FeedGroupDto {
            publications: feeds.publications(books).content,
            ..navigation_group("Books", vec![])
        },
        navigation_group("Collections", collections.map(|l| feeds.collection_link(&l)).content),
        navigation_group("Read Lists", read_lists.map(|l| feeds.read_list_link(&l)).content),
    ];
    let has_results = |group: &FeedGroupDto| !(group.navigation.is_empty() && group.publications.is_empty());
    Ok(Json(FeedDto {
        links: vec![feeds.link_start(), feeds.link_search()],
        groups: groups.into_iter().filter(has_results).collect(),
        ..feeds.feed("Search results", Utc::now(), "search", None::<&Page<()>>)
    }))
}

async fn get_auth_document(info: RequestInfo) -> Json<Value> {
    Json(generate_opds_auth_document(&info))
}

/// Page numbers start at 1.
async fn get_book_page(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path((book_id, page_number)): Path<(String, String)>,
    params: Params,
    method: Method,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let page_number = path_int("pageNumber", &page_number)?;
    principal.require(UserRole::PageStreaming)?;
    let convert_to = params.text("convert");
    let request = PageRequest {
        method: &method,
        headers: &headers,
        convert_to: convert_to.as_deref(),
        content_negotiation: false,
    };
    common_book::get_book_page_internal(&state, &principal, &book_id, page_number, request).await
}

type Manifest = Result<Json<WPPublicationDto>, ApiError>;

async fn get_web_pub_manifest(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    info: RequestInfo,
    Path(id): Path<String>,
) -> Manifest {
    let generator = WebPubGenerator::opds(&info);
    let manifest = common_book::get_web_pub_manifest_internal(&state, &principal, &id, &generator).await?;
    Ok(Json(manifest))
}

async fn get_web_pub_manifest_epub(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    info: RequestInfo,
    Path(id): Path<String>,
) -> Manifest {
    let generator = WebPubGenerator::opds(&info);
    let manifest = common_book::get_web_pub_manifest_epub_internal(&state, &principal, &id, &generator).await?;
    Ok(Json(manifest))
}

async fn get_web_pub_manifest_pdf(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    info: RequestInfo,
    Path(id): Path<String>,
) -> Manifest {
    let generator = WebPubGenerator::opds(&info);
    let manifest = common_book::get_web_pub_manifest_pdf_internal(&state, &principal, &id, &generator).await?;
    Ok(Json(manifest))
}

async fn get_web_pub_manifest_divina(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    info: RequestInfo,
    Path(id): Path<String>,
) -> Manifest {
    let generator = WebPubGenerator::opds(&info);
    let manifest = common_book::get_web_pub_manifest_divina_internal(&state, &principal, &id, &generator).await?;
    Ok(Json(manifest))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terms_of_a_query() {
        let terms = |query: &str| -> Vec<String> {
            let value = |term| match term {
                StringOp::Contains { value } => value,
                other => panic!("{other:?}"),
            };
            query_terms(query).into_iter().map(value).collect()
        };
        assert_eq!(terms("harbor \t lights"), ["harbor", "lights"]);
        assert_eq!(terms(" a "), ["", "a", ""]);
        assert_eq!(terms(""), [""]);
        assert_eq!(terms("a\u{a0}b"), ["a\u{a0}b"]);
    }
}

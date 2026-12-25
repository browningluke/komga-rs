//! Ports `SseController.kt`, and the DTOs of `interfaces.sse.dto`.
//!
//! A single task reads the events of the server, and writes each one once, whatever the number of clients. It never waits
//! for them: each client has a queue with a limit. The connection of a client which is too slow is closed, and what it
//! didn't read is forgotten. It can then connect again.
use crate::state::AppState;
use crate::web::security::KomgaPrincipal;
use axum::Router;
use axum::body::Body;
use axum::extract::State;
use axum::http::header;
use axum::response::IntoResponse;
use axum::routing::get;
use bytes::Bytes;
use futures::{Stream, stream};
use komga_core::event::DomainEvent;
use komga_core::model::{Book, KomgaUser, ReadList, ReadProgress, Series, SeriesCollection, Thumbnail};
use komga_core::url::url_to_file_path;
use komga_db::dao;
use komga_service::services::Services;
use serde::Serialize;
use std::collections::{BTreeMap, VecDeque};
use std::convert::Infallible;
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::Duration;
use tokio::sync::Notify;
use tokio::time::{Instant, MissedTickBehavior, interval, sleep_until};
use tokio_util::sync::CancellationToken;

const HEARTBEAT: Duration = Duration::from_secs(15);
const TASK_COUNT: Duration = Duration::from_secs(10);
/// `spring.mvc.async.request-timeout`: clients connect again after that.
const TIMEOUT: Duration = Duration::from_secs(3600);
/// Bytes that a client can be late, which is about 40,000 events. Emptying the trash can send thousands at once.
/// The text of an event is only once in memory, even if it's in many queues.
const MAX_QUEUE_SIZE: usize = 4 << 20;

pub fn router() -> Router<AppState> {
    Router::new().route("/sse/v1/events", get(sse))
}

/// The connected clients. Cheap to clone.
#[derive(Clone, Default)]
pub struct SseEvents(Arc<Mutex<Vec<Weak<Client>>>>);

struct Client {
    user: Arc<KomgaUser>,
    queue: Mutex<Queue>,
    changed: Notify,
}

#[derive(Default)]
struct Queue {
    messages: VecDeque<Bytes>,
    size: usize,
    /// The client was too late, nothing is sent anymore.
    is_closed: bool,
    /// Closed once everything was sent.
    is_ending: bool,
}

impl Client {
    /// Returns false when the client doesn't get events anymore: it is too late, or its stream is ending.
    fn push(&self, message: Bytes) -> bool {
        let mut queue = self.queue.lock().unwrap_or_else(PoisonError::into_inner);
        if queue.is_ending {
            return false;
        }
        queue.size += message.len();
        queue.messages.push_back(message);
        // a single one can be larger, with the content of a huge collection
        if queue.size > MAX_QUEUE_SIZE && queue.messages.len() > 1 {
            // now, because a dead client never asks for the next one
            *queue = Queue {
                is_closed: true,
                ..Default::default()
            };
        }
        self.changed.notify_one();
        !queue.is_closed
    }

    /// What was already published is still sent.
    fn end(&self) {
        self.queue.lock().unwrap_or_else(PoisonError::into_inner).is_ending = true;
        self.changed.notify_one();
    }

    /// `None` when the client was too late, or when its stream ended.
    async fn next(&self) -> Option<Bytes> {
        loop {
            {
                let mut queue = self.queue.lock().unwrap_or_else(PoisonError::into_inner);
                if queue.is_closed {
                    return None;
                }
                if let Some(message) = queue.messages.pop_front() {
                    queue.size -= message.len();
                    if queue.messages.is_empty() {
                        queue.messages.shrink_to(64);
                    }
                    return Some(message);
                }
                if queue.is_ending {
                    return None;
                }
            }
            self.changed.notified().await;
        }
    }
}

struct Message {
    text: Bytes,
    audience: Audience,
}

#[derive(Clone, Debug, PartialEq)]
enum Audience {
    All,
    Admins,
    User(String),
}

impl Audience {
    fn includes(&self, user: &KomgaUser) -> bool {
        match self {
            Audience::All => true,
            Audience::Admins => user.is_admin(),
            Audience::User(id) => user.id == *id,
        }
    }
}

impl SseEvents {
    /// Reads the events until the server stops.
    pub fn start(services: Services, shutdown: CancellationToken) -> Self {
        let clients = SseEvents::default();
        // now, so that no event is missed
        let mut events = services.events.subscribe();
        let this = clients.clone();
        tokio::spawn(async move {
            let (mut heartbeat, mut task_count) = (interval(HEARTBEAT), interval(TASK_COUNT));
            for timer in [&mut heartbeat, &mut task_count] {
                timer.set_missed_tick_behavior(MissedTickBehavior::Skip);
            }
            loop {
                let mut ended_user = None;
                let message = tokio::select! {
                    _ = shutdown.cancelled() => return,
                    _ = heartbeat.tick() => Some(Message {
                        text: Bytes::from_static(b":heartbeat\n\n"),
                        audience: Audience::All,
                    }),
                    _ = task_count.tick() => match this.count() {
                        0 => None,
                        _ => task_queue_status(&services).await,
                    },
                    event = events.recv() => match event {
                        Some(_) if this.count() == 0 => None,
                        Some(event) => {
                            ended_user = user_with_other_rights(&event).map(|u| u.id.clone());
                            handle_sse_event(&services, &event).await
                        }
                        None => return,
                    },
                };
                if let Some(message) = message {
                    this.emit(&message);
                }
                if let Some(user_id) = ended_user {
                    this.end_streams_of(&user_id);
                }
            }
        });
        clients
    }

    /// Number of connected clients.
    fn count(&self) -> usize {
        let clients = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        clients.iter().filter(|c| c.strong_count() > 0).count()
    }

    /// Never waits.
    fn emit(&self, message: &Message) {
        let mut clients = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        clients.retain(|client| match client.upgrade() {
            Some(client) if message.audience.includes(&client.user) => client.push(message.text.clone()),
            client => client.is_some(),
        });
    }

    /// Unlike in the original. The streams were opened with rights which the user doesn't have anymore.
    fn end_streams_of(&self, user_id: &str) {
        let clients = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let clients = clients.iter().filter_map(Weak::upgrade);
        clients.filter(|c| c.user.id == user_id).for_each(|c| c.end());
    }

    /// What a client receives. It ends when the server stops, after an hour, when the client is too late, or when the
    /// rights of the user change.
    fn stream(
        &self,
        user: Arc<KomgaUser>,
        shutdown: CancellationToken,
    ) -> impl Stream<Item = Result<Bytes, Infallible>> + use<> {
        let end = Instant::now() + TIMEOUT;
        let client = Arc::new(Client {
            user,
            queue: Default::default(),
            changed: Notify::new(),
        });
        let mut clients = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        clients.push(Arc::downgrade(&client));
        stream::unfold((client, shutdown), move |(client, shutdown)| async move {
            let message = tokio::select! {
                message = client.next() => message,
                _ = shutdown.cancelled() => None,
                _ = sleep_until(end) => None,
            };
            Some((Ok(message?), (client, shutdown)))
        })
    }
}

async fn sse(State(state): State<AppState>, principal: KomgaPrincipal) -> impl IntoResponse {
    let stream = state.sse_events.stream(principal.user, state.shutdown.clone());
    ([(header::CONTENT_TYPE, "text/event-stream")], Body::from_stream(stream))
}

fn message(name: &str, data: &impl Serialize, audience: Audience) -> Option<Message> {
    let data = serde_json::to_string(data)
        .inspect_err(|e| tracing::error!("Could not write event {name}: {e}"))
        .ok()?;
    tracing::debug!("Publish SSE: '{name}':{data}");
    let text = format!("event:{name}\ndata:{data}\n\n").into();
    Some(Message { text, audience })
}

async fn task_queue_status(services: &Services) -> Option<Message> {
    let count = async {
        let mut c = services.databases.tasks.read().await?;
        dao::tasks::count_by_simple_type(&mut c).await
    };
    let count_by_type = count
        .await
        .inspect_err(|e| tracing::error!("Could not count the tasks: {e}"))
        .ok()?;
    let count_by_type: BTreeMap<String, i64> = count_by_type.into_iter().collect();
    let data = TaskQueueSseDto {
        count: count_by_type.values().sum(),
        count_by_type,
    };
    message("TaskQueueStatus", &data, Audience::Admins)
}

/// The user whose sessions ended with this event.
fn user_with_other_rights(event: &DomainEvent) -> Option<&KomgaUser> {
    match event {
        DomainEvent::UserUpdated {
            user,
            expire_session: true,
        }
        | DomainEvent::UserDeleted(user) => Some(user),
        _ => None,
    }
}

/// `None` for events that clients don't get.
async fn handle_sse_event(services: &Services, event: &DomainEvent) -> Option<Message> {
    use DomainEvent::*;
    let all = Audience::All;
    match event {
        LibraryAdded(l) => message("LibraryAdded", &LibrarySseDto { library_id: &l.id }, all),
        LibraryUpdated(l) => message("LibraryChanged", &LibrarySseDto { library_id: &l.id }, all),
        LibraryDeleted(l) => message("LibraryDeleted", &LibrarySseDto { library_id: &l.id }, all),
        LibraryScanned(_) => None,

        SeriesAdded(s) => message("SeriesAdded", &SeriesSseDto::from(s), all),
        SeriesUpdated(s) => message("SeriesChanged", &SeriesSseDto::from(s), all),
        SeriesDeleted(s) => message("SeriesDeleted", &SeriesSseDto::from(s), all),

        BookAdded(b) => message("BookAdded", &BookSseDto::from(b), all),
        BookUpdated(b) => message("BookChanged", &BookSseDto::from(b), all),
        BookDeleted(b) => message("BookDeleted", &BookSseDto::from(b), all),
        BookImported {
            book,
            source_file,
            success,
            message: text,
        } => {
            let data = BookImportSseDto {
                book_id: book.as_ref().map(|b| b.id.as_str()),
                source_file: url_to_file_path(source_file),
                success: *success,
                message: text.as_deref(),
            };
            message("BookImported", &data, Audience::Admins)
        }

        ReadListAdded(r) => message("ReadListAdded", &ReadListSseDto::from(r), all),
        ReadListUpdated(r) => message("ReadListChanged", &ReadListSseDto::from(r), all),
        ReadListDeleted(r) => message("ReadListDeleted", &ReadListSseDto::from(r), all),

        CollectionAdded(c) => message("CollectionAdded", &CollectionSseDto::from(c), all),
        CollectionUpdated(c) => message("CollectionChanged", &CollectionSseDto::from(c), all),
        CollectionDeleted(c) => message("CollectionDeleted", &CollectionSseDto::from(c), all),

        ReadProgressChanged(p) => read_progress("ReadProgressChanged", p),
        ReadProgressDeleted(p) => read_progress("ReadProgressDeleted", p),
        ReadProgressSeriesChanged { series_id, user_id } => {
            read_progress_series("ReadProgressSeriesChanged", series_id, user_id)
        }
        ReadProgressSeriesDeleted { series_id, user_id } => {
            read_progress_series("ReadProgressSeriesDeleted", series_id, user_id)
        }

        ThumbnailBookAdded(t) => thumbnail_book(services, "ThumbnailBookAdded", t).await,
        ThumbnailBookDeleted(t) => thumbnail_book(services, "ThumbnailBookDeleted", t).await,
        ThumbnailSeriesAdded(t) => message("ThumbnailSeriesAdded", &ThumbnailSeriesSseDto::from(t), all),
        ThumbnailSeriesDeleted(t) => message("ThumbnailSeriesDeleted", &ThumbnailSeriesSseDto::from(t), all),
        ThumbnailCollectionAdded(t) => {
            let data = ThumbnailSeriesCollectionSseDto::from(t);
            message("ThumbnailSeriesCollectionAdded", &data, all)
        }
        ThumbnailCollectionDeleted(t) => {
            let data = ThumbnailSeriesCollectionSseDto::from(t);
            message("ThumbnailSeriesCollectionDeleted", &data, all)
        }
        ThumbnailReadListAdded(t) => message("ThumbnailReadListAdded", &ThumbnailReadListSseDto::from(t), all),
        ThumbnailReadListDeleted(t) => message("ThumbnailReadListDeleted", &ThumbnailReadListSseDto::from(t), all),

        UserUpdated {
            expire_session: false, ..
        } => None,
        UserUpdated { user, .. } | UserDeleted(user) => {
            let data = SessionExpiredDto { user_id: &user.id };
            message("SessionExpired", &data, Audience::User(user.id.clone()))
        }
    }
}

fn read_progress(name: &str, progress: &ReadProgress) -> Option<Message> {
    let data = ReadProgressSseDto {
        book_id: &progress.book_id,
        user_id: &progress.user_id,
    };
    message(name, &data, Audience::User(progress.user_id.clone()))
}

fn read_progress_series(name: &str, series_id: &str, user_id: &str) -> Option<Message> {
    let data = ReadProgressSeriesSseDto { series_id, user_id };
    message(name, &data, Audience::User(user_id.to_owned()))
}

async fn thumbnail_book(services: &Services, name: &str, thumbnail: &Thumbnail) -> Option<Message> {
    let series_id = async {
        let mut c = services.databases.main.read().await?;
        dao::book::get_series_id_or_null(&mut c, &thumbnail.owner_id).await
    };
    let series_id = series_id
        .await
        .inspect_err(|e| tracing::error!("Could not find the series of a book: {e}"));
    let data = ThumbnailBookSseDto {
        book_id: &thumbnail.owner_id,
        // the book can be deleted already
        series_id: series_id.ok().flatten().unwrap_or_default(),
        selected: thumbnail.selected,
    };
    message(name, &data, Audience::All)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct BookImportSseDto<'a> {
    book_id: Option<&'a str>,
    source_file: String,
    success: bool,
    message: Option<&'a str>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct BookSseDto<'a> {
    book_id: &'a str,
    series_id: &'a str,
    library_id: &'a str,
}

impl<'a> From<&'a Book> for BookSseDto<'a> {
    fn from(book: &'a Book) -> Self {
        BookSseDto {
            book_id: &book.id,
            series_id: &book.series_id,
            library_id: &book.library_id,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CollectionSseDto<'a> {
    collection_id: &'a str,
    series_ids: &'a [String],
}

impl<'a> From<&'a SeriesCollection> for CollectionSseDto<'a> {
    fn from(collection: &'a SeriesCollection) -> Self {
        CollectionSseDto {
            collection_id: &collection.id,
            series_ids: &collection.series_ids,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LibrarySseDto<'a> {
    library_id: &'a str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ReadListSseDto<'a> {
    read_list_id: &'a str,
    book_ids: Vec<&'a String>,
}

impl<'a> From<&'a ReadList> for ReadListSseDto<'a> {
    fn from(read_list: &'a ReadList) -> Self {
        ReadListSseDto {
            read_list_id: &read_list.id,
            book_ids: read_list.book_ids.values().collect(),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ReadProgressSeriesSseDto<'a> {
    series_id: &'a str,
    user_id: &'a str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ReadProgressSseDto<'a> {
    book_id: &'a str,
    user_id: &'a str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SeriesSseDto<'a> {
    series_id: &'a str,
    library_id: &'a str,
}

impl<'a> From<&'a Series> for SeriesSseDto<'a> {
    fn from(series: &'a Series) -> Self {
        SeriesSseDto {
            series_id: &series.id,
            library_id: &series.library_id,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SessionExpiredDto<'a> {
    user_id: &'a str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct TaskQueueSseDto {
    count: i64,
    count_by_type: BTreeMap<String, i64>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ThumbnailBookSseDto<'a> {
    book_id: &'a str,
    series_id: String,
    selected: bool,
}

macro_rules! thumbnail_dto {
    ($name:ident, $owner_id:ident) => {
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct $name<'a> {
            $owner_id: &'a str,
            selected: bool,
        }

        impl<'a> From<&'a Thumbnail> for $name<'a> {
            fn from(thumbnail: &'a Thumbnail) -> Self {
                $name {
                    $owner_id: &thumbnail.owner_id,
                    selected: thumbnail.selected,
                }
            }
        }
    };
}

thumbnail_dto!(ThumbnailReadListSseDto, read_list_id);
thumbnail_dto!(ThumbnailSeriesCollectionSseDto, collection_id);
thumbnail_dto!(ThumbnailSeriesSseDto, series_id);

#[cfg(test)]
mod tests;

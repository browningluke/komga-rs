use super::*;
use chrono::NaiveDateTime;
use komga_core::config::Config;
use komga_core::model::{Dimension, Library, ThumbnailType, UserRole};
use komga_core::task::TaskKind;
use std::path::Path;
use std::pin::{Pin, pin};
use tempfile::TempDir;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::timeout;

const SOON: Duration = Duration::from_secs(20);

/// Databases are in memory. The directory is for the search index.
async fn state() -> (AppState, TempDir) {
    let directory = tempfile::tempdir().unwrap();
    let databases = ["komga.database.file", "komga.tasks-db.file", "komga.sessions-db.file"];
    let settings = databases.map(|name| (name.to_owned(), ":memory:".to_owned()));
    let config_dir = directory.path().to_str().unwrap().to_owned();
    let settings = settings
        .into_iter()
        .chain([("komga.config-dir".to_owned(), config_dir)]);
    let nowhere = Path::new("/nonexistent");
    let config = Config::load_from(&[], settings, nowhere).unwrap();
    let state = AppState::with_web_interfaces(config, nowhere.into()).await.unwrap();
    (state, directory)
}

fn user(roles: &[UserRole]) -> Arc<KomgaUser> {
    Arc::new(KomgaUser {
        roles: roles.iter().copied().collect(),
        ..KomgaUser::new("user@example.org", "")
    })
}

fn library_added(id: usize) -> DomainEvent {
    DomainEvent::LibraryAdded(Library {
        id: id.to_string(),
        ..Library::new("library", "file:/")
    })
}

type EventStream = Pin<Box<dyn Stream<Item = Result<Bytes, Infallible>> + Send>>;

fn connect(state: &AppState, user: &Arc<KomgaUser>) -> EventStream {
    Box::pin(state.sse_events.stream(user.clone(), state.shutdown.clone()))
}

/// The next event which is not made by a timer.
async fn next_event(client: &mut EventStream) -> Option<String> {
    use futures::StreamExt;
    loop {
        let text = timeout(SOON, client.next()).await.expect("no event")?.unwrap();
        let text = String::from_utf8(text.to_vec()).unwrap();
        if !text.starts_with(":heartbeat") && !text.starts_with("event:TaskQueueStatus") {
            return Some(text);
        }
    }
}

#[tokio::test]
async fn events_are_the_same_as_the_original() {
    let (state, _directory) = state().await;
    let date = NaiveDateTime::default();
    let library = Library {
        id: "L".into(),
        ..Library::new("library", "file:/")
    };
    let series = Series {
        id: "S".into(),
        library_id: "L".into(),
        ..Series::new("series", "file:/s/", date)
    };
    let book = Book {
        id: "B".into(),
        series_id: "S".into(),
        library_id: "L".into(),
        ..Book::new("book", "file:/s/b.cbz", date)
    };
    let mut c = state.db.begin().await.unwrap();
    dao::library::insert(&mut c, &library).await.unwrap();
    dao::series::insert(&mut c, &series).await.unwrap();
    dao::book::insert(&mut c, &book).await.unwrap();
    c.commit().await.unwrap();
    let collection = SeriesCollection {
        id: "C".into(),
        series_ids: vec!["S".into(), "T".into()],
        ..SeriesCollection::new("collection")
    };
    let read_list = ReadList {
        id: "R".into(),
        book_ids: [(5, "B".into()), (7, "A".into())].into(),
        ..ReadList::new("read list")
    };
    let thumbnail = |owner: &str, selected| Thumbnail {
        selected,
        ..Thumbnail::new(
            owner,
            ThumbnailType::Generated,
            "image/jpeg",
            Dimension { width: 1, height: 1 },
        )
    };
    let progress = ReadProgress::new("B", "U", 1, false);
    let changed_user = KomgaUser {
        id: "U".into(),
        ..KomgaUser::new("user@example.org", "")
    };
    let of_user = || Audience::User("U".into());
    let import = |book: Option<&Book>, message: Option<&str>| DomainEvent::BookImported {
        book: book.cloned(),
        source_file: "file:/a%20b/c.cbz".into(),
        success: message.is_none(),
        message: message.map(String::from),
    };

    use Audience::{Admins, All};
    use DomainEvent::*;
    let (of_library, of_series) = (r#"{"libraryId":"L"}"#, r#"{"seriesId":"S","libraryId":"L"}"#);
    let of_book = r#"{"bookId":"B","seriesId":"S","libraryId":"L"}"#;
    let of_collection = r#"{"collectionId":"C","seriesIds":["S","T"]}"#;
    let of_read_list = r#"{"readListId":"R","bookIds":["B","A"]}"#;
    let (of_progress, of_progress_series) = (r#"{"bookId":"B","userId":"U"}"#, r#"{"seriesId":"S","userId":"U"}"#);
    let ids = || ("S".to_owned(), "U".to_owned());
    let progress_series_changed = |(series_id, user_id)| ReadProgressSeriesChanged { series_id, user_id };
    let progress_series_deleted = |(series_id, user_id)| ReadProgressSeriesDeleted { series_id, user_id };
    let updated = |expire_session| UserUpdated {
        user: changed_user.clone(),
        expire_session,
    };
    for (event, name, data, audience) in [
        (LibraryAdded(library.clone()), "LibraryAdded", of_library, All),
        (LibraryUpdated(library.clone()), "LibraryChanged", of_library, All),
        (LibraryDeleted(library.clone()), "LibraryDeleted", of_library, All),
        (SeriesAdded(series.clone()), "SeriesAdded", of_series, All),
        (SeriesUpdated(series.clone()), "SeriesChanged", of_series, All),
        (SeriesDeleted(series.clone()), "SeriesDeleted", of_series, All),
        (BookAdded(book.clone()), "BookAdded", of_book, All),
        (BookUpdated(book.clone()), "BookChanged", of_book, All),
        (BookDeleted(book.clone()), "BookDeleted", of_book, All),
        (
            import(Some(&book), None),
            "BookImported",
            r#"{"bookId":"B","sourceFile":"/a b/c.cbz","success":true,"message":null}"#,
            Admins,
        ),
        (
            import(None, Some("ERR_1019")),
            "BookImported",
            r#"{"bookId":null,"sourceFile":"/a b/c.cbz","success":false,"message":"ERR_1019"}"#,
            Admins,
        ),
        (ReadListAdded(read_list.clone()), "ReadListAdded", of_read_list, All),
        (ReadListUpdated(read_list.clone()), "ReadListChanged", of_read_list, All),
        (ReadListDeleted(read_list.clone()), "ReadListDeleted", of_read_list, All),
        (
            CollectionAdded(collection.clone()),
            "CollectionAdded",
            of_collection,
            All,
        ),
        (
            CollectionUpdated(collection.clone()),
            "CollectionChanged",
            of_collection,
            All,
        ),
        (
            CollectionDeleted(collection.clone()),
            "CollectionDeleted",
            of_collection,
            All,
        ),
        (
            ReadProgressChanged(progress.clone()),
            "ReadProgressChanged",
            of_progress,
            of_user(),
        ),
        (
            ReadProgressDeleted(progress.clone()),
            "ReadProgressDeleted",
            of_progress,
            of_user(),
        ),
        (
            progress_series_changed(ids()),
            "ReadProgressSeriesChanged",
            of_progress_series,
            of_user(),
        ),
        (
            progress_series_deleted(ids()),
            "ReadProgressSeriesDeleted",
            of_progress_series,
            of_user(),
        ),
        (
            ThumbnailBookAdded(thumbnail("B", true)),
            "ThumbnailBookAdded",
            r#"{"bookId":"B","seriesId":"S","selected":true}"#,
            All,
        ),
        (
            ThumbnailBookDeleted(thumbnail("gone", false)),
            "ThumbnailBookDeleted",
            r#"{"bookId":"gone","seriesId":"","selected":false}"#,
            All,
        ),
        (
            ThumbnailSeriesAdded(thumbnail("S", true)),
            "ThumbnailSeriesAdded",
            r#"{"seriesId":"S","selected":true}"#,
            All,
        ),
        (
            ThumbnailSeriesDeleted(thumbnail("S", false)),
            "ThumbnailSeriesDeleted",
            r#"{"seriesId":"S","selected":false}"#,
            All,
        ),
        (
            ThumbnailCollectionAdded(thumbnail("C", true)),
            "ThumbnailSeriesCollectionAdded",
            r#"{"collectionId":"C","selected":true}"#,
            All,
        ),
        (
            ThumbnailCollectionDeleted(thumbnail("C", false)),
            "ThumbnailSeriesCollectionDeleted",
            r#"{"collectionId":"C","selected":false}"#,
            All,
        ),
        (
            ThumbnailReadListAdded(thumbnail("R", true)),
            "ThumbnailReadListAdded",
            r#"{"readListId":"R","selected":true}"#,
            All,
        ),
        (
            ThumbnailReadListDeleted(thumbnail("R", false)),
            "ThumbnailReadListDeleted",
            r#"{"readListId":"R","selected":false}"#,
            All,
        ),
        (updated(true), "SessionExpired", r#"{"userId":"U"}"#, of_user()),
        (
            UserDeleted(changed_user.clone()),
            "SessionExpired",
            r#"{"userId":"U"}"#,
            of_user(),
        ),
    ] {
        let message = handle_sse_event(&state.services, &event).await.unwrap();
        assert_eq!(message.text, format!("event:{name}\ndata:{data}\n\n"));
        assert_eq!(message.audience, audience, "{name}");
    }
    for event in [LibraryScanned(library), updated(false)] {
        assert!(handle_sse_event(&state.services, &event).await.is_none());
    }
}

#[tokio::test]
async fn clients_only_get_the_events_of_their_user() {
    let (state, _directory) = state().await;
    let (admin, other) = (user(&[UserRole::Admin]), user(&[]));
    let mut clients = [connect(&state, &admin), connect(&state, &other)];
    let progress = |user: &KomgaUser| DomainEvent::ReadProgressChanged(ReadProgress::new("B", &user.id, 1, false));
    state.events.publish(progress(&admin));
    state.events.publish(progress(&other));
    state.events.publish(DomainEvent::BookImported {
        book: None,
        source_file: "file:/x".into(),
        success: false,
        message: None,
    });
    state.events.publish(library_added(1));
    let mut names = vec![];
    for (client, user) in clients.iter_mut().zip([&admin, &other]) {
        loop {
            let text = next_event(client).await.unwrap();
            let name = text.lines().next().unwrap().to_owned();
            assert!(!name.contains("ReadProgress") || text.contains(&user.id));
            names.push(name.replace("event:", ""));
            if names.last().unwrap() == "LibraryAdded" {
                break;
            }
        }
    }
    let expected = [
        "ReadProgressChanged",
        "BookImported",
        "LibraryAdded",
        "ReadProgressChanged",
        "LibraryAdded",
    ];
    assert_eq!(names, expected);
}

#[tokio::test]
async fn timers_send_heartbeats_and_the_number_of_tasks() {
    use futures::StreamExt;
    let (state, _directory) = state().await;
    let tasks = ["a", "b"].map(|id| TaskKind::EmptyTrash { library_id: id.into() }.with_priority(1));
    let scan = TaskKind::ScanLibrary {
        library_id: "a".into(),
        scan_deep: false,
    };
    let mut c = state.services.databases.tasks.write().await.unwrap();
    dao::tasks::save_all(&mut c, &tasks).await.unwrap();
    dao::tasks::save(&mut c, &scan.with_priority(1)).await.unwrap();
    drop(c);
    // the first ones are sent at the start, before the task runs
    let events = SseEvents::start(state.services.clone(), state.shutdown.clone());
    let mut clients =
        [user(&[UserRole::Admin]), user(&[])].map(|user| Box::pin(events.stream(user, state.shutdown.clone())));
    let mut texts = vec![];
    for (client, count) in clients.iter_mut().zip([2, 1]) {
        for _ in 0..count {
            let text = timeout(SOON, client.next()).await.unwrap().unwrap().unwrap();
            texts.push(String::from_utf8(text.to_vec()).unwrap());
        }
    }
    texts.sort();
    let status = r#"{"count":3,"countByType":{"EmptyTrash":2,"ScanLibrary":1}}"#;
    let status = format!("event:TaskQueueStatus\ndata:{status}\n\n");
    assert_eq!(texts, [":heartbeat\n\n", ":heartbeat\n\n", status.as_str()]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_client_which_is_too_slow_does_not_affect_the_others() {
    const BURST: usize = 20_000;
    let (state, _directory) = state().await;
    let user = user(&[]);
    let slow = Arc::new(Client {
        user: user.clone(),
        queue: Default::default(),
        changed: Notify::new(),
    });
    state.sse_events.0.lock().unwrap().push(Arc::downgrade(&slow));
    let mut fast = connect(&state, &user);
    let size = || slow.queue.lock().unwrap().size;
    let (mut was_late, mut largest) = (false, 0);
    for burst in 0..5 {
        // without any pause, like when the trash is emptied
        for i in 0..BURST {
            state.events.publish(library_added(burst * BURST + i));
        }
        for i in 0..BURST {
            let id = burst * BURST + i;
            let expected = format!("event:LibraryAdded\ndata:{{\"libraryId\":\"{id}\"}}\n\n");
            assert_eq!(next_event(&mut fast).await.unwrap(), expected);
        }
        largest = largest.max(size());
        was_late |= slow.queue.lock().unwrap().is_closed;
    }
    // what it didn't read is not kept, even if it never asks for it
    assert!(was_late && largest > 0 && largest <= MAX_QUEUE_SIZE, "{largest}");
    {
        let queue = slow.queue.lock().unwrap();
        assert_eq!((queue.messages.capacity(), queue.size), (0, 0));
    }
    assert_eq!(slow.next().await, None);
    assert_eq!(state.sse_events.0.lock().unwrap().len(), 1);
}

#[test]
fn a_huge_event_can_be_sent() {
    let client = Client {
        user: user(&[]),
        queue: Default::default(),
        changed: Notify::new(),
    };
    assert!(client.push(vec![0; MAX_QUEUE_SIZE + 1].into()));
    assert!(!client.push(Bytes::from_static(b"x")));
}

#[tokio::test]
async fn streams_end_when_the_server_stops() {
    let (state, _directory) = state().await;
    let mut before = connect(&state, &user(&[]));
    state.shutdown.cancel();
    assert_eq!(next_event(&mut before).await, None);
    assert_eq!(next_event(&mut connect(&state, &user(&[]))).await, None);
}

/// They were opened with the rights which the user had then.
#[tokio::test]
async fn streams_end_when_the_rights_of_the_user_change() {
    let (state, _directory) = state().await;
    let (changed, other) = (user(&[UserRole::Admin]), user(&[]));
    let mut others = connect(&state, &other);
    let updated = |expire_session| DomainEvent::UserUpdated {
        user: (*changed).clone(),
        expire_session,
    };
    for event in [updated(true), DomainEvent::UserDeleted((*changed).clone())] {
        let mut streams = [connect(&state, &changed), connect(&state, &changed)];
        // nothing changed for the rights
        state.events.publish(updated(false));
        state.events.publish(library_added(1));
        state.events.publish(event);
        state.events.publish(library_added(2));
        for stream in &mut streams {
            assert!(next_event(stream).await.unwrap().contains("LibraryAdded"));
            assert!(next_event(stream).await.unwrap().contains("SessionExpired"));
            assert_eq!(next_event(stream).await, None);
        }
        for _ in 0..2 {
            assert!(next_event(&mut others).await.unwrap().contains("LibraryAdded"));
        }
    }
}

#[tokio::test]
async fn streams_end_after_an_hour() {
    let (state, _directory) = state().await;
    // without the task and its timers
    state.shutdown.cancel();
    let events = SseEvents::default();
    let mut client = pin!(events.stream(user(&[]), CancellationToken::new()));
    tokio::time::pause();
    let start = Instant::now();
    assert!(futures::StreamExt::next(&mut client).await.is_none());
    assert!(start.elapsed() >= TIMEOUT);
}

/// A real connection, up to the first empty line.
async fn open(address: std::net::SocketAddr) -> (String, BufReader<TcpStream>) {
    let mut connection = TcpStream::connect(address).await.unwrap();
    let request = "GET /sse/v1/events HTTP/1.1\r\nHost: komga\r\nX-API-Key: key\r\n\r\n";
    connection.write_all(request.as_bytes()).await.unwrap();
    let mut reader = BufReader::new(connection);
    let mut head = String::new();
    while !head.ends_with("\r\n\r\n") {
        assert_ne!(timeout(SOON, reader.read_line(&mut head)).await.unwrap().unwrap(), 0);
    }
    (head, reader)
}

async fn wait_for_clients(state: &AppState, count: usize) {
    let wait = async {
        while state.sse_events.count() != count {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    let left = || state.sse_events.count();
    timeout(SOON, wait)
        .await
        .unwrap_or_else(|_| panic!("{} clients instead of {count}", left()));
}

#[tokio::test(flavor = "multi_thread")]
async fn many_clients_connect_and_leave() {
    let (state, _directory) = state().await;
    let (listener, principal) = (
        TcpListener::bind("127.0.0.1:0").await.unwrap(),
        KomgaPrincipal::new((*user(&[])).clone()),
    );
    let address = listener.local_addr().unwrap();
    // without the authentication, which has its own tests
    let app = router().layer(axum::Extension(principal)).with_state(state.clone());
    let stop = state.shutdown.clone().cancelled_owned();
    let server = tokio::spawn(async move { axum::serve(listener, app).with_graceful_shutdown(stop).await });

    let (head, mut staying) = open(address).await;
    assert!(head.starts_with("HTTP/1.1 200 OK\r\n") && head.contains("content-type: text/event-stream\r\n"));
    // these never read
    let mut stalled = vec![];
    for _ in 0..20 {
        stalled.push(open(address).await.1);
    }
    for round in 0..5 {
        let clients = futures::future::join_all((0..100).map(|_| open(address))).await;
        wait_for_clients(&state, 121).await;
        state.events.publish(library_added(round));
        for (_, mut client) in clients.into_iter().take(50) {
            let mut text = String::new();
            while !text.contains(&format!(r#"{{"libraryId":"{round}"}}"#)) {
                assert_ne!(timeout(SOON, client.read_line(&mut text)).await.unwrap().unwrap(), 0);
            }
        }
        // everyone leaves, half of them without having read anything
        wait_for_clients(&state, 21).await;
    }
    drop(stalled);
    wait_for_clients(&state, 1).await;

    state.shutdown.cancel();
    let mut text = String::new();
    timeout(SOON, staying.read_to_string(&mut text)).await.unwrap().unwrap();
    for round in 0..5 {
        assert!(text.contains(&format!(r#"{{"libraryId":"{round}"}}"#)));
    }
    assert!(text.ends_with("\r\n0\r\n\r\n"), "the stream has an end");
    timeout(SOON, server).await.unwrap().unwrap().unwrap();
}

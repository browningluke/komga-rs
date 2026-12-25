//! Keeps the search index up to date. Ports `SearchIndexLifecycle.kt`.
use crate::services::{Services, blocking};
use indexmap::IndexMap;
use komga_core::dto::SeriesDto;
use komga_core::event::DomainEvent;
use komga_core::page::Pageable;
use komga_core::search::{SearchContext, SeriesSearch};
use komga_core::task::LuceneEntity;
use komga_core::{Error, Result};
use komga_db::{Conn, dao};
use komga_search::{Document, INDEX_VERSION};
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::mpsc::UnboundedReceiver;
use tokio_util::sync::CancellationToken;

/// Entities read from the database together.
const BATCH_SIZE: usize = 500;

/// All entities if there are none.
pub async fn rebuild_index(s: &Services, entities: Option<&[LuceneEntity]>) -> Result<()> {
    let entities = entities.unwrap_or(LuceneEntity::ALL);
    tracing::info!("Rebuild index for: {entities:?}");
    for entity in entities {
        rebuild_entity(s, *entity).await?;
    }
    // an index which was never complete still needs the other entities
    let is_complete = LuceneEntity::ALL.iter().all(|e| entities.contains(e));
    if is_complete || s.search_index.version().is_some() {
        let index = s.search_index.clone();
        blocking(move || index.set_version(INDEX_VERSION).map_err(Error::internal)).await?;
    }
    Ok(())
}

async fn rebuild_entity(s: &Services, entity: LuceneEntity) -> Result<()> {
    let start = std::time::Instant::now();
    let ids = {
        let _indexing = s.indexing.lock().await;
        let ids = find_all_ids(s, entity).await?;
        let index = s.search_index.clone();
        blocking(move || index.delete_all(entity).map_err(Error::internal)).await?;
        ids
    };
    tracing::info!("Rebuilding index for {entity}, number of entities: {}", ids.len());
    for (i, ids) in ids.chunks(BATCH_SIZE).enumerate() {
        tracing::debug!("Processing entities from {}", i * BATCH_SIZE);
        let changes = ids.iter().map(|id| ((entity, id.clone()), Change::Update)).collect();
        apply(s, changes).await?;
    }
    tracing::info!("Wrote {entity} index in {:?}", start.elapsed());
    Ok(())
}

async fn find_all_ids(s: &Services, entity: LuceneEntity) -> Result<Vec<String>> {
    let mut c = s.read().await?;
    let (context, all) = (SearchContext::empty(), Pageable::unpaged());
    let mut ids = vec![];
    match entity {
        LuceneEntity::Book => {
            for library in dao::library::find_all(&mut c).await? {
                ids.extend(dao::book::find_all_ids_by_library_id(&mut c, &library.id).await?);
            }
        }
        LuceneEntity::Series => {
            for library in dao::library::find_all(&mut c).await? {
                ids.extend(dao::series::find_all_ids_by_library_id(&mut c, &library.id).await?);
            }
        }
        LuceneEntity::Collection => {
            let page = dao::series_collection::find_all(&mut c, &context, &all, None, None).await?;
            ids.extend(page.content.into_iter().map(|c| c.id));
        }
        LuceneEntity::ReadList => {
            let page = dao::read_list::find_all(&mut c, &context, &all, None, None).await?;
            ids.extend(page.content.into_iter().map(|r| r.id));
        }
    }
    Ok(ids)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Change {
    Update,
    Delete,
}

type Changes = IndexMap<(LuceneEntity, String), Change>;

/// Follows the events until the server stops, and what was published before is indexed.
pub(crate) async fn run(s: Services, mut events: UnboundedReceiver<Arc<DomainEvent>>, stop: CancellationToken) {
    loop {
        let mut changes = Changes::new();
        tokio::select! {
            biased;
            event = events.recv() => match event {
                Some(event) => add_change(&mut changes, &event),
                None => return,
            },
            _ = stop.cancelled() => return,
        }
        // many events are about the same entities
        while changes.len() < BATCH_SIZE
            && let Ok(event) = events.try_recv()
        {
            add_change(&mut changes, &event);
        }
        if let Err(e) = apply(&s, changes).await {
            tracing::error!("Could not update the search index: {e}");
        }
    }
}

fn add_change(changes: &mut Changes, event: &DomainEvent) {
    use DomainEvent::*;
    use LuceneEntity::*;
    let (entity, id, change) = match event {
        SeriesAdded(s) | SeriesUpdated(s) => (Series, &s.id, Change::Update),
        SeriesDeleted(s) => (Series, &s.id, Change::Delete),
        BookAdded(b) | BookUpdated(b) => (Book, &b.id, Change::Update),
        BookDeleted(b) => (Book, &b.id, Change::Delete),
        CollectionAdded(c) | CollectionUpdated(c) => (Collection, &c.id, Change::Update),
        CollectionDeleted(c) => (Collection, &c.id, Change::Delete),
        ReadListAdded(r) | ReadListUpdated(r) => (ReadList, &r.id, Change::Update),
        ReadListDeleted(r) => (ReadList, &r.id, Change::Delete),
        _ => return,
    };
    changes.insert((entity, id.clone()), change);
}

/// Indexes entities as they are in the database now. Those which don't exist anymore are left for the event of their
/// deletion.
async fn apply(s: &Services, changes: Changes) -> Result<()> {
    if changes.is_empty() {
        return Ok(());
    }
    let _indexing = s.indexing.lock().await;
    let mut updated: HashMap<LuceneEntity, Vec<String>> = HashMap::new();
    let mut deleted = vec![];
    for ((entity, id), change) in changes {
        match change {
            Change::Update => updated.entry(entity).or_default().push(id),
            Change::Delete => deleted.push((entity, id)),
        }
    }
    let mut documents = vec![];
    let mut c = s.read().await?;
    for (entity, ids) in updated {
        documents.extend(get_documents(&mut c, entity, ids).await?);
    }
    drop(c);
    let index = s.search_index.clone();
    blocking(move || {
        for (entity, id) in deleted {
            index.delete_document(entity, &id).map_err(Error::internal)?;
        }
        for document in documents {
            index.update_document(document).map_err(Error::internal)?;
        }
        Ok(())
    })
    .await
}

async fn get_documents(c: &mut Conn, entity: LuceneEntity, ids: Vec<String>) -> Result<Vec<Document>> {
    let (context, all) = (SearchContext::empty(), Pageable::unpaged());
    Ok(match entity {
        LuceneEntity::Book => {
            let page = dao::book_dto::find_all(c, None, &SearchContext::anonymous(), &all, Some(ids)).await?;
            let oneshots = page.content.iter().filter(|b| b.oneshot);
            let series_ids: Vec<String> = oneshots.map(|b| b.series_id.clone()).collect();
            let series: HashMap<String, SeriesDto> = get_series(c, series_ids)
                .await?
                .into_iter()
                .map(|s| (s.id.clone(), s))
                .collect();
            let books = page.content.iter();
            books
                .map(|b| Document::from_book(b, series.get(&b.series_id)))
                .collect()
        }
        LuceneEntity::Series => {
            let series = get_series(c, ids).await?;
            series.iter().map(Document::from_series).collect()
        }
        LuceneEntity::Collection => {
            let page = dao::series_collection::find_all(c, &context, &all, None, Some(ids)).await?;
            page.content.iter().map(Document::from_collection).collect()
        }
        LuceneEntity::ReadList => {
            let page = dao::read_list::find_all(c, &context, &all, None, Some(ids)).await?;
            page.content.iter().map(Document::from_read_list).collect()
        }
    })
}

async fn get_series(c: &mut Conn, ids: Vec<String>) -> Result<Vec<SeriesDto>> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    let (search, context, all) = (SeriesSearch::default(), SearchContext::anonymous(), Pageable::unpaged());
    let page = dao::series_dto::find_all(c, &search, &context, &all, Some(ids)).await?;
    Ok(page.content)
}

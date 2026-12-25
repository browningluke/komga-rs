//! Ports `SyncPointLifecycle.kt`, and the order in which `KoboController.kt` sends the items of a sync.
use crate::services::Services;
use komga_core::Result;
use komga_core::model::{KomgaUser, MediaProfile, MediaStatus, SyncPoint, SyncPointBook, SyncPointReadList};
use komga_core::page::{Page, Pageable};
use komga_core::search::{BookCondition, BooleanOp, Equality, SearchContext};
use komga_db::Conn;
use komga_db::book_search_helper::to_condition;
use komga_db::dao::sync_point as dao;

/// Remembers the books and read lists the user can sync at this moment.
pub async fn create_sync_point(
    s: &Services,
    user: &KomgaUser,
    api_key_id: Option<&str>,
    library_ids: Option<&[String]>,
) -> Result<SyncPoint> {
    let context = SearchContext::new(user);
    let mut conditions = vec![];
    if let Some(ids) = library_ids {
        let is = |id: &String| BookCondition::LibraryId(Equality::Is { value: id.clone() });
        conditions.push(BookCondition::AnyOf(ids.iter().map(is).collect()));
    }
    conditions.extend([
        BookCondition::MediaStatus(Equality::Is {
            value: MediaStatus::Ready,
        }),
        BookCondition::MediaProfile(Equality::Is {
            value: MediaProfile::Epub,
        }),
        BookCondition::Deleted(BooleanOp::IsFalse),
    ]);
    let mut c = s.begin().await?;
    // the tables it needs are always joined
    let (condition, _) = to_condition(Some(&BookCondition::AllOf(conditions)), &context, c.dialect());
    let sync_point = dao::create(&mut c, api_key_id, &user.id, condition).await?;
    dao::add_on_deck(&mut c, &sync_point.id, &context, library_ids).await?;
    c.commit().await?;
    Ok(sync_point)
}

/// What to send in one response. Nothing changes until [`mark_synced`].
#[derive(Debug, Default)]
pub struct SyncItems {
    /// For the first sync, all of them.
    pub books_added: Vec<SyncPointBook>,
    pub books_changed: Vec<SyncPointBook>,
    pub books_removed: Vec<SyncPointBook>,
    /// Books which did not change, but with another read progress.
    pub books_read_progress_changed: Vec<SyncPointBook>,
    /// For the first sync, all of them.
    pub read_lists_added: Vec<SyncPointReadList>,
    pub read_lists_changed: Vec<SyncPointReadList>,
    pub read_lists_removed: Vec<SyncPointReadList>,
    /// Whether the device has to ask again.
    pub should_continue: bool,
}

/// How many items still fit in the response.
struct Quota {
    remaining: u32,
    has_more: bool,
}

impl Quota {
    /// `None` when items of the previous kind are left. Once the response is full, it's only to know if there are others.
    fn next(&self) -> Option<Pageable> {
        (!self.has_more).then(|| Pageable::paged(0, self.remaining.max(1)))
    }

    fn take<T>(&mut self, page: Page<T>) -> Vec<T> {
        if self.remaining == 0 {
            self.has_more = !page.content.is_empty();
            return vec![];
        }
        self.has_more = page.total > page.content.len() as u64;
        self.remaining = self.remaining.saturating_sub(page.content.len() as u32);
        page.content
    }
}

/// Finds the next items which were not synced yet, at most `limit`. Without `from_sync_point_id`, everything is new.
pub async fn find_items_to_sync(
    c: &mut Conn,
    from_sync_point_id: Option<&str>,
    to_sync_point_id: &str,
    limit: usize,
) -> Result<SyncItems> {
    let mut quota = Quota {
        // with 0, the device would ask again forever
        remaining: u32::try_from(limit).unwrap_or(u32::MAX).max(1),
        has_more: false,
    };
    let to = to_sync_point_id;
    let mut items = SyncItems::default();
    macro_rules! take {
        ($field:ident, $find:ident($($sync_point:expr),+)) => {
            if let Some(page) = quota.next() {
                items.$field = quota.take(dao::$find(c, $($sync_point,)+ true, &page).await?);
            }
        };
    }
    match from_sync_point_id {
        Some(from) => {
            take!(books_added, find_books_added(from, to));
            take!(books_changed, find_books_changed(from, to));
            take!(books_removed, find_books_removed(from, to));
            take!(books_read_progress_changed, find_books_read_progress_changed(from, to));
            take!(read_lists_added, find_read_lists_added(from, to));
            take!(read_lists_changed, find_read_lists_changed(from, to));
            take!(read_lists_removed, find_read_lists_removed(from, to));
        }
        None => {
            take!(books_added, find_books_by_id(to));
            take!(read_lists_added, find_read_lists_by_id(to));
        }
    }
    items.should_continue = quota.has_more;
    Ok(items)
}

/// To call once the response is ready, so that items are not lost when it fails.
pub async fn mark_synced(c: &mut Conn, to_sync_point_id: &str, items: &SyncItems) -> Result<()> {
    let books = [
        &items.books_added,
        &items.books_changed,
        &items.books_read_progress_changed,
    ];
    let book_ids: Vec<String> = books.into_iter().flatten().map(|b| b.book_id.clone()).collect();
    dao::mark_books_synced(c, to_sync_point_id, false, &book_ids).await?;
    let removed: Vec<String> = items.books_removed.iter().map(|b| b.book_id.clone()).collect();
    dao::mark_books_synced(c, to_sync_point_id, true, &removed).await?;

    let read_lists = items.read_lists_added.iter().chain(&items.read_lists_changed);
    let read_list_ids: Vec<String> = read_lists.map(|r| r.read_list_id.clone()).collect();
    dao::mark_read_lists_synced(c, to_sync_point_id, false, &read_list_ids).await?;
    let removed: Vec<String> = items
        .read_lists_removed
        .iter()
        .map(|r| r.read_list_id.clone())
        .collect();
    Ok(dao::mark_read_lists_synced(c, to_sync_point_id, true, &removed).await?)
}

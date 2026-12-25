//! Tells other parts of the server what happened. Replaces `ApplicationEventPublisher` for [`DomainEvent`].
use komga_core::event::DomainEvent;
use std::sync::{Arc, Mutex, PoisonError};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

/// Cheap to clone. Publish after the transaction is committed, so that subscribers can read the changes.
#[derive(Clone, Default)]
pub struct EventPublisher(Arc<Mutex<Vec<UnboundedSender<Arc<DomainEvent>>>>>);

impl EventPublisher {
    /// Events published from now on, in order. None is ever dropped, because the search index would miss changes: a
    /// subscriber must keep reading, and not wait for slow clients.
    pub fn subscribe(&self) -> UnboundedReceiver<Arc<DomainEvent>> {
        let (sender, receiver) = unbounded_channel();
        self.0.lock().unwrap_or_else(PoisonError::into_inner).push(sender);
        receiver
    }

    /// Never blocks.
    pub fn publish(&self, event: DomainEvent) {
        let event = Arc::new(event);
        let mut subscribers = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        subscribers.retain(|s| s.send(event.clone()).is_ok());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use komga_core::model::Library;

    #[tokio::test]
    async fn subscribers_get_all_events_in_order() {
        let events = EventPublisher::default();
        let (mut slow, dropped) = (events.subscribe(), events.subscribe());
        drop(dropped);
        for i in 0..10_000 {
            events.publish(DomainEvent::LibraryAdded(Library::new(i.to_string(), "file:/")));
        }
        for i in 0..10_000 {
            let event = slow.recv().await.unwrap();
            assert!(matches!(&*event, DomainEvent::LibraryAdded(l) if l.name == i.to_string()));
        }
        assert_eq!(events.0.lock().unwrap().len(), 1);
    }
}

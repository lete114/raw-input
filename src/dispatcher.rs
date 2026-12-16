use crate::event::Event;
use dashmap::DashMap;
use once_cell::sync::Lazy;
use std::sync::Arc;
use std::sync::atomic::AtomicU64;

/// Represents the current lifecycle state of a subscriber.
#[derive(Debug, PartialEq)]
pub enum Status {
    /// Subscriber will receive events.
    Active,
    /// Subscriber is temporarily ignored.
    Paused,
}

/// Internal container for a subscription callback.
pub(crate) struct Subscriber {
    pub(crate) status: Status,
    pub(crate) callback: Arc<dyn Fn(Event) + Send + Sync + 'static>,
}

/// Global counter to generate unique subscription IDs.
pub(crate) static NEXT_ID: AtomicU64 = AtomicU64::new(0);

/// Thread-safe global map storing all active event subscribers.
pub(crate) static CALLBACKS: Lazy<DashMap<u64, Subscriber>> = Lazy::new(DashMap::new);

/// Dispatches an event to all active subscribers.
///
/// This function iterates through all registered callbacks and executes them
/// if their status is set to `Active`.
///
/// No `DashMap` guard is held while a callback runs, so callbacks may safely
/// call `unsubscribe`, `pause`, `resume`, or `unsubscribe_all` on themselves
/// or other subscribers.
pub(crate) fn dispatch(event: Event) {
    let ids: Vec<u64> = CALLBACKS
        .iter()
        .filter(|subscriber| subscriber.status == Status::Active)
        .map(|subscriber| *subscriber.key())
        .collect();

    for id in ids {
        // Re-check the status right before invoking: an earlier callback may
        // have unsubscribed or paused this subscriber during the same round.
        let callback = match CALLBACKS.get(&id) {
            Some(subscriber) if subscriber.status == Status::Active => {
                Arc::clone(&subscriber.callback)
            }
            _ => continue,
        };

        callback(event);
    }
}

/// Clears all subscribers.
///
/// Subscription IDs are never reused, so stale handles from before this call
/// cannot accidentally remove subscribers created afterwards.
pub(crate) fn remove_all() {
    CALLBACKS.clear();
}

#[cfg(test)]
mod tests {
    use serial_test::serial;
    use std::sync::atomic::Ordering;

    use super::*;
    use crate::event::Event;
    use crate::key::Key;

    fn dummy_event() -> Event {
        Event::KeyDown { key: Key::Escape, code: None }
    }

    #[serial]
    #[test]
    fn test_dispatch_calls_active_callbacks() {
        remove_all();
        let called = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let called_clone = called.clone();
        let id = NEXT_ID.fetch_add(1, Ordering::SeqCst);
        CALLBACKS.insert(id, Subscriber {
            status: Status::Active,
            callback: Arc::new(move |_| { called_clone.store(true, Ordering::SeqCst); }),
        });
        dispatch(dummy_event());
        assert!(called.load(Ordering::SeqCst), "active callback should be called");
        remove_all();
    }

    #[serial]
    #[test]
    fn test_dispatch_skips_paused_callbacks() {
        remove_all();
        let called = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let called_clone = called.clone();
        let id = NEXT_ID.fetch_add(1, Ordering::SeqCst);
        CALLBACKS.insert(id, Subscriber {
            status: Status::Paused,
            callback: Arc::new(move |_| { called_clone.store(true, Ordering::SeqCst); }),
        });
        dispatch(dummy_event());
        assert!(!called.load(Ordering::SeqCst), "paused callback should not be called");
        remove_all();
    }

    #[serial]
    #[test]
    fn test_dispatch_calls_only_active_among_mixed() {
        remove_all();
        let active_called = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let paused_called = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let a = active_called.clone();
        let p = paused_called.clone();
        let id1 = NEXT_ID.fetch_add(1, Ordering::SeqCst);
        let id2 = NEXT_ID.fetch_add(1, Ordering::SeqCst);
        CALLBACKS.insert(id1, Subscriber {
            status: Status::Active,
            callback: Arc::new(move |_| { a.store(true, Ordering::SeqCst); }),
        });
        CALLBACKS.insert(id2, Subscriber {
            status: Status::Paused,
            callback: Arc::new(move |_| { p.store(true, Ordering::SeqCst); }),
        });
        dispatch(dummy_event());
        assert!(active_called.load(Ordering::SeqCst), "active callback should be called");
        assert!(!paused_called.load(Ordering::SeqCst), "paused callback should not be called");
        remove_all();
    }

    #[serial]
    #[test]
    fn test_dispatch_releases_registry_lock_before_callback() {
        remove_all();
        let writable = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
        let writable_clone = writable.clone();
        let id = NEXT_ID.fetch_add(1, Ordering::SeqCst);
        CALLBACKS.insert(id, Subscriber {
            status: Status::Active,
            callback: Arc::new(move |_| {
                // Callbacks are allowed to mutate the registry (unsubscribe/pause/resume).
                // If dispatch still held a shard guard, this write attempt would report Locked.
                if CALLBACKS.try_get_mut(&id).is_locked() {
                    writable_clone.store(false, Ordering::SeqCst);
                }
            }),
        });
        dispatch(dummy_event());
        assert!(
            writable.load(Ordering::SeqCst),
            "dispatch must not hold registry locks while invoking callbacks"
        );
        remove_all();
    }

    #[serial]
    #[test]
    fn test_remove_all_clears_callbacks() {
        remove_all();
        let id = NEXT_ID.fetch_add(1, Ordering::SeqCst);
        CALLBACKS.insert(id, Subscriber {
            status: Status::Active,
            callback: Arc::new(|_| {}),
        });
        assert_eq!(CALLBACKS.len(), 1, "callback should exist before remove_all");
        remove_all();
        assert!(CALLBACKS.is_empty(), "callbacks should be empty after remove_all");
    }
}

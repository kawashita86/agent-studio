//! The queue between the daemon link and the desktop page, which **pulls** its events (`next_events` command, `shell.rs`).
//!
//! Tauri delivers an `emit` (and small `Channel` payloads) by evaluating a new script that contains the payload, and WebKitGTK keeps
//! those scripts: terminal output must not travel that way. The response of an async command is the response of a `fetch`, without
//! `eval`, so the page asks for the next batch in a loop.

use std::collections::VecDeque;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde_json::Value;
use tokio::sync::watch;
use tokio::time::Instant;

use crate::link::{DaemonStatus, Outbound};

/// A batch stops growing before it passes this (it always has at least one item).
pub const BATCH_BYTES: usize = 1 << 20;
/// What may wait for a page that does not pull, before it is dropped and the page is told to start over.
pub const QUEUE_BYTES: usize = 16 << 20;
/// How long a request waits for something to happen before it answers with an empty batch.
pub const LONG_POLL: Duration = Duration::from_secs(25);
/// The status error of the made-up disconnect after an overflow. It starts with "connecting", so the banner shows a spinner.
const OVERFLOW_STATUS: &str = "connecting to the daemon again (the window fell behind)";
/// Replaced page sessions that are remembered, so a late request of one cannot take over again.
const RETIRED_SESSIONS: usize = 16;

#[derive(Default)]
struct State {
    items: VecDeque<(Outbound, usize)>,
    bytes: usize,
    /// The newest status ever pushed (what the page must end up with after an overflow).
    status: Option<DaemonStatus>,
    /// The page load that is being served.
    session: Option<String>,
    retired: VecDeque<String>,
}

impl State {
    fn push(&mut self, out: Outbound) {
        let size = size_of_outbound(&out);
        self.bytes += size;
        self.items.push_back((out, size));
    }

    fn clear(&mut self) {
        self.items.clear();
        self.bytes = 0;
    }

    /// Drop everything and leave what makes the page start over: it only re-subscribes on a change to `connected: true`, so a
    /// connected status is preceded by a disconnected one.
    fn overflow(&mut self) {
        tracing::warn!(
            dropped = self.items.len(),
            bytes = self.bytes,
            "the window does not keep up with the daemon: dropping the queued events"
        );
        self.clear();
        let Some(status) = self.status.clone() else {
            return;
        };
        if status.connected {
            self.push(Outbound::Status(DaemonStatus::disconnected(
                OVERFLOW_STATUS,
            )));
        }
        self.push(Outbound::Status(status));
    }

    /// Make `session` the one being served; `false` when it was already replaced by a newer one.
    ///
    /// A new page reads the agents, the config and the buffers itself after its first request, so the events queued before that are
    /// dropped (stale output would be mixed into the fresh buffers); of the queued statuses the newest is kept.
    fn adopt(&mut self, session: &str) -> bool {
        if self.session.as_deref() == Some(session) {
            return true;
        }
        if self.retired.iter().any(|old| old == session) {
            return false;
        }
        if let Some(old) = self.session.replace(session.to_owned()) {
            self.retired.push_back(old);
            if self.retired.len() > RETIRED_SESSIONS {
                self.retired.pop_front();
            }
        }
        let status_queued = self
            .items
            .iter()
            .any(|(out, _)| matches!(out, Outbound::Status(_)));
        self.clear();
        if status_queued && let Some(status) = self.status.clone() {
            self.push(Outbound::Status(status));
        }
        true
    }

    fn take_batch(&mut self) -> Vec<Outbound> {
        let mut batch = Vec::new();
        let mut taken = 0;
        while let Some((_, size)) = self.items.front() {
            if !batch.is_empty() && taken + size > BATCH_BYTES {
                break;
            }
            let Some((out, size)) = self.items.pop_front() else {
                break;
            };
            taken += size;
            self.bytes -= size;
            batch.push(out);
        }
        batch
    }
}

/// Ordered daemon events and status changes waiting for the page.
pub struct EventQueue {
    state: Mutex<State>,
    changed: watch::Sender<()>,
}

impl Default for EventQueue {
    fn default() -> Self {
        Self {
            state: Mutex::default(),
            changed: watch::Sender::new(()),
        }
    }
}

impl EventQueue {
    pub fn new() -> Self {
        Self::default()
    }

    fn state(&self) -> MutexGuard<'_, State> {
        // Nothing here can panic half way through an update.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn push(&self, out: Outbound) {
        {
            let mut state = self.state();
            if let Outbound::Status(status) = &out {
                state.status = Some(status.clone());
            }
            state.push(out);
            if state.bytes > QUEUE_BYTES {
                state.overflow();
            }
        }
        self.changed.send_replace(());
    }

    /// The next batch for the page load `session` (an id the page makes up): at once when something is queued, else when something
    /// arrives, and empty after [`LONG_POLL`] or when a newer page takes over. Items leave the queue only in the poll that returns
    /// them, so dropping the future loses nothing.
    pub async fn next(&self, session: &str) -> Vec<Outbound> {
        let deadline = Instant::now() + LONG_POLL;
        let mut changed = self.changed.subscribe();
        let adopted = self.state().adopt(session);
        if !adopted {
            // A replaced page gets nothing, and not at once: it must not spin.
            tokio::time::sleep_until(deadline).await;
            return Vec::new();
        }
        // Releases the request of the page that was replaced.
        self.changed.send_replace(());
        loop {
            changed.borrow_and_update();
            {
                let mut state = self.state();
                if state.session.as_deref() != Some(session) {
                    return Vec::new();
                }
                if !state.items.is_empty() {
                    return state.take_batch();
                }
            }
            if !matches!(
                tokio::time::timeout_at(deadline, changed.changed()).await,
                Ok(Ok(()))
            ) {
                return Vec::new();
            }
        }
    }
}

/// Roughly the JSON size of an item (the base64 of the output events is what counts).
fn size_of_outbound(out: &Outbound) -> usize {
    const ENVELOPE: usize = 32;
    ENVELOPE
        + match out {
            Outbound::Event(event) => size_of_value(event),
            Outbound::Status(status) => {
                status.error.as_ref().map_or(0, String::len)
                    + status.warning.as_ref().map_or(0, String::len)
            }
        }
}

fn size_of_value(value: &Value) -> usize {
    match value {
        Value::Null | Value::Bool(_) | Value::Number(_) => 8,
        Value::String(text) => text.len() + 2,
        Value::Array(items) => 2 + items.iter().map(|v| size_of_value(v) + 1).sum::<usize>(),
        Value::Object(map) => {
            2 + map
                .iter()
                .map(|(key, v)| key.len() + 4 + size_of_value(v))
                .sum::<usize>()
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use serde_json::json;

    use super::*;

    fn event(n: usize) -> Outbound {
        Outbound::Event(json!({ "type": "e", "payload": n }))
    }

    fn big(n: usize, len: usize) -> Outbound {
        Outbound::Event(json!({ "n": n, "data": "x".repeat(len) }))
    }

    fn numbers(batch: &[Outbound]) -> Vec<u64> {
        batch
            .iter()
            .filter_map(|out| match out {
                Outbound::Event(e) => e["n"].as_u64().or_else(|| e["payload"].as_u64()),
                Outbound::Status(_) => None,
            })
            .collect()
    }

    /// A queue already serving the session `a`.
    async fn serving() -> Arc<EventQueue> {
        let queue = Arc::new(EventQueue::new());
        queue.push(Outbound::Status(DaemonStatus::connected()));
        assert_eq!(queue.next("a").await.len(), 1);
        queue
    }

    fn waiter(
        queue: &Arc<EventQueue>,
        session: &'static str,
    ) -> tokio::task::JoinHandle<Vec<Outbound>> {
        let queue = queue.clone();
        tokio::spawn(async move { queue.next(session).await })
    }

    /// Lets spawned tasks run until they wait (the tests use the single-threaded runtime).
    async fn settle() {
        for _ in 0..5 {
            tokio::task::yield_now().await;
        }
    }

    #[tokio::test]
    async fn events_and_statuses_keep_their_order() {
        let queue = serving().await;
        let status = Outbound::Status(DaemonStatus::disconnected("gone"));
        queue.push(event(1));
        queue.push(status.clone());
        queue.push(event(2));
        assert_eq!(queue.next("a").await, vec![event(1), status, event(2)]);
    }

    #[tokio::test]
    async fn a_batch_stops_at_the_limit_but_has_at_least_one_item() {
        let queue = serving().await;
        queue.push(big(1, BATCH_BYTES * 2));
        for n in 2..=4 {
            queue.push(big(n, BATCH_BYTES * 2 / 5));
        }
        assert_eq!(numbers(&queue.next("a").await), [1]);
        assert_eq!(numbers(&queue.next("a").await), [2, 3]);
        assert_eq!(numbers(&queue.next("a").await), [4]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_waiting_request_is_woken_by_a_push() {
        let queue = serving().await;
        let waiting = waiter(&queue, "a");
        settle().await;
        assert!(!waiting.is_finished());
        let started = Instant::now();
        queue.push(event(1));
        assert_eq!(waiting.await.unwrap(), vec![event(1)]);
        assert_eq!(started.elapsed(), Duration::ZERO);
    }

    #[tokio::test(start_paused = true)]
    async fn an_idle_request_ends_with_an_empty_batch() {
        let queue = serving().await;
        let started = Instant::now();
        assert!(queue.next("a").await.is_empty());
        assert_eq!(started.elapsed(), LONG_POLL);
    }

    #[tokio::test(start_paused = true)]
    async fn a_newer_page_takes_over_and_the_older_one_consumes_nothing() {
        let queue = serving().await;
        let old = waiter(&queue, "a");
        settle().await;
        let new = waiter(&queue, "b");
        assert!(old.await.unwrap().is_empty());
        queue.push(event(1));
        assert_eq!(new.await.unwrap(), vec![event(1)]);
        // A late request of the old page neither takes the queue back nor returns at once.
        queue.push(event(2));
        let started = Instant::now();
        assert!(queue.next("a").await.is_empty());
        assert_eq!(started.elapsed(), LONG_POLL);
        assert_eq!(queue.next("b").await, vec![event(2)]);
    }

    #[tokio::test]
    async fn a_new_page_gets_no_old_events_but_the_latest_queued_status() {
        let queue = serving().await;
        queue.push(event(1));
        queue.push(Outbound::Status(DaemonStatus::disconnected("gone")));
        queue.push(Outbound::Status(DaemonStatus::connected_with_warning(
            "old daemon",
        )));
        queue.push(event(2));
        assert_eq!(
            queue.next("b").await,
            vec![Outbound::Status(DaemonStatus::connected_with_warning(
                "old daemon"
            ))]
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_dropped_request_loses_nothing() {
        let queue = serving().await;
        let waiting = waiter(&queue, "a");
        settle().await;
        queue.push(event(1));
        // Aborted after the wake-up but before it ran again.
        waiting.abort();
        assert!(waiting.await.is_err());
        assert_eq!(queue.next("a").await, vec![event(1)]);
    }

    #[tokio::test]
    async fn overflow_drops_the_events_and_makes_the_page_start_over() {
        let queue = serving().await;
        queue.push(Outbound::Status(DaemonStatus::connected_with_warning("w")));
        for n in 0..=QUEUE_BYTES / (BATCH_BYTES / 4) {
            queue.push(big(n, BATCH_BYTES / 4));
        }
        let batch = queue.next("a").await;
        assert_eq!(
            batch[..2],
            [
                Outbound::Status(DaemonStatus::disconnected(OVERFLOW_STATUS)),
                Outbound::Status(DaemonStatus::connected_with_warning("w")),
            ]
        );
        assert!(queue.state().bytes < QUEUE_BYTES);
    }

    #[tokio::test]
    async fn overflow_while_disconnected_delivers_only_the_current_status() {
        let queue = serving().await;
        let down = Outbound::Status(DaemonStatus::disconnected("gone"));
        queue.push(down.clone());
        queue.push(big(0, QUEUE_BYTES));
        assert_eq!(queue.next("a").await, vec![down]);
    }

    #[test]
    fn a_batch_serializes_like_the_dev_bridge_pushes() {
        let batch = vec![event(1), Outbound::Status(DaemonStatus::connected())];
        assert_eq!(
            serde_json::to_value(&batch).unwrap(),
            json!([{ "event": { "type": "e", "payload": 1 } }, { "status": { "connected": true } }])
        );
    }
}

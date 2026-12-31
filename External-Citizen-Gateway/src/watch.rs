//! What the gateway's agent is told, for its runs: the regular tool
//! calls the outside agent makes, with their results, what it sends,
//! and when it has gone idle.
//!
//! The agent holds one watch open for its whole life (`POST
//! /api/watch`), and opens another when one ends. The rules:
//!
//! 1. **One watch at a time.** A new watch ends the one before it.
//! 2. **Nothing is lost between watches.** While none is open, items
//!    are held, up to [`HELD`], the oldest let go first, and the next
//!    watch is sent them first.
//! 3. **Idle** is sent once [`IDLE`] has passed with no request of the
//!    outside agent in flight, counted from the moment the last one
//!    ended, and nothing sent or enqueued since. It is sent once, until
//!    something happens again. A wait for a message is not a request in
//!    flight: an agent waiting is idle.
//! 4. **Every happening is numbered**: an `idle` carries the number of
//!    the last happening before it, so an `idle` sent before a message
//!    was enqueued can be told from one sent after.

use std::collections::VecDeque;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::{mpsc, watch};
use tokio::time::Instant;

/// How long the outside agent is quiet before its run ends (rule 3).
pub const IDLE: Duration = Duration::from_secs(10);

/// How many items are held while no watch is open (rule 2).
pub const HELD: usize = 256;

/// One thing the agent's run is told.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Item {
    /// A regular tool call, as it was made.
    ToolCall {
        /// The call's own id, which its result carries too.
        call: String,
        /// The tool, as the agent sees it.
        name: String,
        /// What it was called with.
        arguments: Value,
    },
    /// A regular tool call's result, as the tool gave it.
    ToolResult {
        /// The call's id.
        call: String,
        /// The `CallToolResult`, as MCP writes it.
        result: Value,
    },
    /// Text the outside agent sent.
    Text { text: String },
    /// An image the outside agent sent: base64 and its MIME type.
    Image { data: String, mime_type: String },
    /// Audio the outside agent sent: base64 and its MIME type.
    Audio { data: String, mime_type: String },
    /// Reasoning the outside agent sent.
    Reasoning { text: String },
    /// A refusal the outside agent sent.
    Refusal { text: String },
    /// The outside agent has gone idle (rule 3), after the happening of
    /// this number (rule 4).
    Idle { epoch: u64 },
}

/// What the watch holds.
#[derive(Debug)]
struct Inner {
    /// The open watch: its number, and where its items go.
    open: Option<(u64, mpsc::Sender<Item>)>,
    /// The last watch's number.
    number: u64,
    /// Items held while no watch is open (rule 2).
    held: VecDeque<Item>,
    /// Requests of the outside agent in flight.
    busy: usize,
    /// When the last request ended, or the last thing happened.
    last: Instant,
    /// The last happening's number (rule 4).
    epoch: u64,
    /// Whether `idle` has been sent since the last happening.
    idled: bool,
}

/// The watch. What it holds is in a Tokio watch channel for the sake of its
/// lock alone: it is held for a moment and never waited in, so that a
/// request let go of can say so as it is dropped. Nothing subscribes.
#[derive(Debug)]
pub struct Watch {
    inner: watch::Sender<Inner>,
}

impl Default for Watch {
    fn default() -> Self {
        Watch { inner: watch::Sender::new(Inner { open: None, number: 0, held: VecDeque::new(), busy: 0, last: Instant::now(), epoch: 0, idled: true }) }
    }
}

/// A request of the outside agent in flight: held, it is not idle.
pub struct Busy<'a>(&'a Watch);

impl Drop for Busy<'_> {
    fn drop(&mut self) {
        self.0.with(|inner| {
            inner.busy = inner.busy.saturating_sub(1);
            happened(inner);
        });
    }
}

/// Something happened: the idle clock starts again (rules 3 and 4).
fn happened(inner: &mut Inner) -> u64 {
    inner.epoch += 1;
    inner.idled = false;
    inner.last = Instant::now();
    inner.epoch
}

/// An item held while no watch is open (rule 2).
fn hold(inner: &mut Inner, item: Item) {
    if inner.held.len() >= HELD {
        inner.held.pop_front();
    }
    inner.held.push_back(item);
}

impl Watch {
    /// `work`, done on what the watch holds.
    fn with<T>(&self, work: impl FnOnce(&mut Inner) -> T) -> T {
        let mut done = None;
        self.inner.send_if_modified(|inner| {
            done = Some(work(inner));
            false
        });
        done.expect("the work was done")
    }

    /// A request of the outside agent begins.
    pub fn busy(&self) -> Busy<'_> {
        self.with(|inner| {
            inner.busy += 1;
            happened(inner);
        });
        Busy(self)
    }

    /// Something happened that is no item: a message enqueued. Its
    /// number.
    pub fn touch(&self) -> u64 {
        self.with(happened)
    }

    /// An item, to the open watch, or held (rule 2).
    pub fn emit(&self, item: Item) {
        self.with(|inner| {
            happened(inner);
            let Some((_, sender)) = inner.open.as_ref() else { return hold(inner, item) };
            if let Err(mpsc::error::TrySendError::Full(item) | mpsc::error::TrySendError::Closed(item)) = sender.try_send(item) {
                inner.open = None;
                hold(inner, item);
            }
        });
    }

    /// A watch begins (rule 1): its number, and its items, the held
    /// ones first (rule 2).
    pub fn begin(&self) -> (u64, mpsc::Receiver<Item>) {
        let (sender, receiver) = mpsc::channel(HELD * 2);
        let number = self.with(|inner| {
            inner.number += 1;
            while let Some(item) = inner.held.pop_front() {
                let _ = sender.try_send(item);
            }
            inner.open = Some((inner.number, sender));
            inner.number
        });
        (number, receiver)
    }

    /// The watch of the number has ended.
    pub fn end(&self, number: u64) {
        self.with(|inner| {
            if inner.open.as_ref().is_some_and(|(open, _)| *open == number) {
                inner.open = None;
            }
        });
    }

    /// Rule 3, looked at by the watch of the number: its `idle`, if it
    /// is time.
    pub fn idle(&self, number: u64) -> Option<Item> {
        self.with(|inner| {
            let open = inner.open.as_ref().is_some_and(|(open, _)| *open == number);
            if open && inner.busy == 0 && !inner.idled && inner.last.elapsed() >= IDLE {
                inner.idled = true;
                return Some(Item::Idle { epoch: inner.epoch });
            }
            None
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test(start_paused = true)]
    async fn idle_comes_ten_seconds_after_the_last_request_ends() {
        let watch = Watch::default();
        let (number, _items) = watch.begin();
        let busy = watch.busy();
        tokio::time::advance(IDLE * 2).await;
        assert_eq!(watch.idle(number), None, "a request in flight");
        drop(busy);
        tokio::time::advance(IDLE - Duration::from_secs(1)).await;
        assert_eq!(watch.idle(number), None);
        tokio::time::advance(Duration::from_secs(1)).await;
        assert!(matches!(watch.idle(number), Some(Item::Idle { .. })));
        assert_eq!(watch.idle(number), None, "once");
    }

    #[tokio::test(start_paused = true)]
    async fn an_idle_is_numbered_after_what_happened_before_it() {
        let watch = Watch::default();
        let (number, _items) = watch.begin();
        let enqueued = watch.touch();
        tokio::time::advance(IDLE).await;
        assert_eq!(watch.idle(number), Some(Item::Idle { epoch: enqueued }));
        let later = watch.touch();
        assert!(later > enqueued);
    }

    #[tokio::test]
    async fn items_wait_for_the_next_watch() {
        let watch = Watch::default();
        watch.emit(Item::Text { text: "one".into() });
        let (first, mut items) = watch.begin();
        assert_eq!(items.recv().await, Some(Item::Text { text: "one".into() }));
        // A new watch ends the one before.
        let (second, mut newer) = watch.begin();
        assert_eq!(items.recv().await, None);
        watch.end(first);
        watch.emit(Item::Text { text: "two".into() });
        assert_eq!(newer.recv().await, Some(Item::Text { text: "two".into() }));
        watch.end(second);
        watch.emit(Item::Text { text: "three".into() });
        let (_, mut third) = watch.begin();
        assert_eq!(third.recv().await, Some(Item::Text { text: "three".into() }));
    }

    #[test]
    fn items_are_written_so() {
        assert_eq!(serde_json::to_value(Item::ToolCall { call: "c1".into(), name: "notes_get".into(), arguments: json!({}) }).unwrap(), json!({ "type": "tool_call", "call": "c1", "name": "notes_get", "arguments": {} }));
        assert_eq!(serde_json::to_value(Item::Image { data: "AA==".into(), mime_type: "image/png".into() }).unwrap(), json!({ "type": "image", "data": "AA==", "mime_type": "image/png" }));
        assert_eq!(serde_json::to_value(Item::Idle { epoch: 4 }).unwrap(), json!({ "type": "idle", "epoch": 4 }));
    }
}

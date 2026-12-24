//! What the gateway's agent is told, for its runs: the passport's sends,
//! the calls made through it on the agent's tools, with their results,
//! when the home agent's runs begin and end, and the answers to
//! structured decisions.
//!
//! The agent holds one watch open for its whole life (`POST
//! /api/watch`), and opens another when one ends. The rules:
//!
//! 1. **One watch at a time.** A new watch ends the one before it.
//! 2. **Nothing is lost between watches.** While none is open, items
//!    are held, up to [`HELD`], the oldest let go first, and the next
//!    watch is sent them, after how the home agent's runs stand: that
//!    first, so the agent is in step before anything else.

use std::collections::VecDeque;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::{Mutex, mpsc};

/// How many items are held while no watch is open (rule 2).
pub const HELD: usize = 256;

/// One thing the agent's run is told.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Item {
    /// A call made through the passport on one of the agent's tools, as
    /// it was made.
    ToolCall {
        /// The call's own id, which its result carries too.
        call: String,
        /// The tool, as the agent sees it.
        name: String,
        /// What it was called with.
        arguments: Value,
    },
    /// A call's result, as the tool gave it.
    ToolResult {
        /// The call's id.
        call: String,
        /// The `CallToolResult`, as MCP writes it.
        result: Value,
    },
    /// Text the home agent sent.
    Text { text: String },
    /// An image the home agent sent: base64 and its MIME type.
    Image { data: String, mime_type: String },
    /// Audio the home agent sent: base64 and its MIME type.
    Audio { data: String, mime_type: String },
    /// Reasoning the home agent sent.
    Reasoning { text: String },
    /// A refusal the home agent sent.
    Refusal { text: String },
    /// The home agent's run began: by a message the passport delivered
    /// from here, or by anything else.
    Begin { by_delivery: bool },
    /// The home agent's run ended.
    End,
    /// The passport's link ended: the run open ends, with an error.
    Disconnected,
    /// The home agent's answer to the structured decision of the key:
    /// its decisions, as a run's response chunk writes them; or none,
    /// where its run ended without one.
    Decided { key: String, decisions: Option<Value> },
}

/// What the watch holds.
#[derive(Debug, Default)]
struct Inner {
    /// The open watch: its number, and where its items go.
    open: Option<(u64, mpsc::Sender<Item>)>,
    /// The last watch's number.
    number: u64,
    /// Items held while no watch is open (rule 2).
    held: VecDeque<Item>,
}

/// The watch.
#[derive(Debug, Default)]
pub struct Watch {
    inner: Mutex<Inner>,
}

/// An item held while no watch is open (rule 2).
fn hold(inner: &mut Inner, item: Item) {
    if inner.held.len() >= HELD {
        inner.held.pop_front();
    }
    inner.held.push_back(item);
}

impl Watch {
    /// An item, to the open watch, or held (rule 2).
    pub async fn emit(&self, item: Item) {
        let mut inner = self.inner.lock().await;
        if let Some((_, sender)) = inner.open.as_ref() {
            if let Err(mpsc::error::TrySendError::Full(item) | mpsc::error::TrySendError::Closed(item)) = sender.try_send(item) {
                inner.open = None;
                hold(&mut inner, item);
            }
        } else {
            hold(&mut inner, item);
        }
    }

    /// A watch begins (rule 1): its number, and its items: `first`, how
    /// the home agent's runs stand, then the held ones (rule 2).
    pub async fn begin(&self, first: Item) -> (u64, mpsc::Receiver<Item>) {
        let (sender, receiver) = mpsc::channel(HELD * 2 + 1);
        let mut inner = self.inner.lock().await;
        inner.number += 1;
        let number = inner.number;
        let _ = sender.try_send(first);
        while let Some(item) = inner.held.pop_front() {
            let _ = sender.try_send(item);
        }
        inner.open = Some((number, sender));
        (number, receiver)
    }

    /// The watch of the number has ended.
    pub async fn end(&self, number: u64) {
        let mut inner = self.inner.lock().await;
        if inner.open.as_ref().is_some_and(|(open, _)| *open == number) {
            inner.open = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn items_wait_for_the_next_watch() {
        let watch = Watch::default();
        watch.emit(Item::Text { text: "one".into() }).await;
        let (first, mut items) = watch.begin(Item::End).await;
        assert_eq!(items.recv().await, Some(Item::End), "how the runs stand, first");
        assert_eq!(items.recv().await, Some(Item::Text { text: "one".into() }));
        // A new watch ends the one before.
        let (second, mut newer) = watch.begin(Item::End).await;
        assert_eq!(items.recv().await, None);
        assert_eq!(newer.recv().await, Some(Item::End));
        watch.end(first).await;
        watch.emit(Item::End).await;
        assert_eq!(newer.recv().await, Some(Item::End));
        watch.end(second).await;
        watch.emit(Item::Text { text: "three".into() }).await;
        let (_, mut third) = watch.begin(Item::Begin { by_delivery: false }).await;
        assert_eq!(third.recv().await, Some(Item::Begin { by_delivery: false }));
        assert_eq!(third.recv().await, Some(Item::Text { text: "three".into() }));
    }

    #[test]
    fn items_are_written_so() {
        assert_eq!(serde_json::to_value(Item::Begin { by_delivery: true }).unwrap(), json!({ "type": "begin", "by_delivery": true }));
        assert_eq!(serde_json::to_value(Item::End).unwrap(), json!({ "type": "end" }));
        assert_eq!(serde_json::to_value(Item::Disconnected).unwrap(), json!({ "type": "disconnected" }));
        assert_eq!(serde_json::to_value(Item::Decided { key: "k".into(), decisions: None }).unwrap(), json!({ "type": "decided", "key": "k", "decisions": null }));
    }
}

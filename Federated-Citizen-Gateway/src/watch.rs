//! What the gateway's agent is told, on the one watch it holds: how its
//! link to the home agent stands, what became of what it delivered, the
//! home agent's answers, and what the home agent does as the citizen.
//!
//! The agent holds one watch open for its whole life (`POST
//! /api/watch`), and opens another when one ends. The rules:
//!
//! 1. **One watch at a time.** A new watch ends the one before it.
//! 2. **One order.** Everything the agent is told goes down the watch, in
//!    the order it happened; nothing it is told travels any other way.
//! 3. **A watch begins with how things stand**: one `state`, first.
//! 4. **Only what the home agent does is kept between watches.** While
//!    no watch is open, its sends and the calls it makes are held, up to
//!    [`HELD`], the oldest let go first, and the next watch is sent them
//!    after its `state`. A `state`, an outcome or an answer is never
//!    held: the next watch's `state` says how things stand then, and the
//!    agent forgets everything when it loses its watch.

use std::collections::VecDeque;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::{Mutex, mpsc};

/// How many items are held while no watch is open (rule 4).
pub const HELD: usize = 256;

/// One thing the agent is told.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Item {
    /// How the link stands: whether the passport is connected, and
    /// whether, as it last said, the home agent is in a run.
    State { connected: bool, home: bool },
    /// What became of the delivery of the id: `delivered`, `joined`,
    /// `not_carried` or `not_delivered` ([`link`](crate::link)).
    Outcome { id: u64, result: String },
    /// The home agent's answer to the structured decision of the key: its
    /// decisions, as a run's response chunk writes them; or none, where
    /// its run ended without one.
    Decided { key: String, decisions: Option<Value> },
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
}

impl Item {
    /// Rule 4: whether the item is what the home agent does, and so kept
    /// between watches.
    fn kept(&self) -> bool {
        !matches!(self, Item::State { .. } | Item::Outcome { .. } | Item::Decided { .. })
    }
}

/// What the watch holds.
#[derive(Debug, Default)]
struct Inner {
    /// The open watch: its number, and where its items go.
    open: Option<(u64, mpsc::UnboundedSender<Item>)>,
    /// The last watch's number.
    number: u64,
    /// Items held while no watch is open (rule 4).
    held: VecDeque<Item>,
}

/// The watch.
#[derive(Debug, Default)]
pub struct Watch {
    inner: Mutex<Inner>,
}

impl Watch {
    /// An item, to the open watch; or held, or let go (rule 4).
    pub async fn emit(&self, item: Item) {
        let mut inner = self.inner.lock().await;
        if let Some((_, sender)) = inner.open.as_ref() {
            match sender.send(item) {
                Ok(()) => return,
                Err(mpsc::error::SendError(item)) => {
                    inner.open = None;
                    if item.kept() {
                        hold(&mut inner, item);
                    }
                }
            }
        } else if item.kept() {
            hold(&mut inner, item);
        }
    }

    /// A watch begins (rule 1): its number, and its items: `state` first
    /// (rule 3), then the held ones (rule 4).
    pub async fn begin(&self, state: Item) -> (u64, mpsc::UnboundedReceiver<Item>) {
        let (sender, receiver) = mpsc::unbounded_channel();
        let mut inner = self.inner.lock().await;
        inner.number += 1;
        let number = inner.number;
        let _ = sender.send(state);
        while let Some(item) = inner.held.pop_front() {
            let _ = sender.send(item);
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

/// An item held while no watch is open (rule 4).
fn hold(inner: &mut Inner, item: Item) {
    if inner.held.len() >= HELD {
        inner.held.pop_front();
    }
    inner.held.push_back(item);
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn state(connected: bool, home: bool) -> Item {
        Item::State { connected, home }
    }

    #[tokio::test]
    async fn a_watch_begins_with_how_things_stand_then_what_was_kept() {
        let watch = Watch::default();
        watch.emit(Item::Text { text: "kept".into() }).await;
        watch.emit(state(false, false)).await;
        watch.emit(Item::Outcome { id: 1, result: "not_carried".into() }).await;
        let (_, mut items) = watch.begin(state(true, true)).await;
        assert_eq!(items.recv().await, Some(state(true, true)));
        assert_eq!(items.recv().await, Some(Item::Text { text: "kept".into() }), "only what the home agent does was kept");
        assert!(items.try_recv().is_err());
    }

    #[tokio::test]
    async fn a_new_watch_ends_the_one_before() {
        let watch = Watch::default();
        let (first, mut items) = watch.begin(state(false, false)).await;
        assert_eq!(items.recv().await, Some(state(false, false)));
        let (_, mut newer) = watch.begin(state(false, false)).await;
        assert_eq!(items.recv().await, None);
        watch.end(first).await;
        watch.emit(state(true, false)).await;
        assert_eq!(newer.recv().await, Some(state(false, false)));
        assert_eq!(newer.recv().await, Some(state(true, false)));
    }

    #[test]
    fn items_are_written_so() {
        assert_eq!(serde_json::to_value(state(true, false)).unwrap(), json!({ "type": "state", "connected": true, "home": false }));
        assert_eq!(serde_json::to_value(Item::Outcome { id: 3, result: "joined".into() }).unwrap(), json!({ "type": "outcome", "id": 3, "result": "joined" }));
        assert_eq!(serde_json::to_value(Item::Decided { key: "k".into(), decisions: None }).unwrap(), json!({ "type": "decided", "key": "k", "decisions": null }));
    }
}

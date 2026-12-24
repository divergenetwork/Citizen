//! What the gateway's agent is told, on the one watch it holds: how its
//! link to the home agent stands, what became of what it delivered, the
//! home agent's answers, and what the home agent does as the citizen.
//!
//! The agent holds one watch open for its whole life (`POST
//! /api/watch`), and opens another when one ends. The rules:
//!
//! 1. **One watch at a time, each numbered.** A new watch ends the one
//!    before it.
//! 2. **One order.** Everything the agent is told goes down the watch, in
//!    the order it happened; nothing it is told travels any other way.
//! 3. **A watch begins with how things stand**: one `state`, first, with
//!    the watch's number.
//! 4. **Nothing is kept between watches.** What is told while no watch is
//!    open is told to nobody: the next watch's `state` says how things
//!    stand then, and what the home agent does reaches the agent only as
//!    an emission, which fails where no watch takes it
//!    ([`link`](crate::link)).

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::{Mutex, mpsc};

/// What the home agent does as the citizen, as the passport emits it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Content {
    /// A call made on one of the agent's tools, as it was made.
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

impl Content {
    /// The content, as the item of the emission of the id.
    pub fn item(self, id: u64) -> Item {
        match self {
            Content::ToolCall { call, name, arguments } => Item::ToolCall { id, call, name, arguments },
            Content::ToolResult { call, result } => Item::ToolResult { id, call, result },
            Content::Text { text } => Item::Text { id, text },
            Content::Image { data, mime_type } => Item::Image { id, data, mime_type },
            Content::Audio { data, mime_type } => Item::Audio { id, data, mime_type },
            Content::Reasoning { text } => Item::Reasoning { id, text },
            Content::Refusal { text } => Item::Refusal { id, text },
        }
    }
}

/// One thing the agent is told. What the home agent does carries the id
/// of its emission, which the agent acknowledges.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Item {
    /// How the link stands: whether the passport is connected, and
    /// whether, as it last said, the home agent is in a run; and the
    /// number of the watch it is told on.
    State { connected: bool, home: bool, watch: u64 },
    /// What became of the delivery of the id: `accepted`, `not_carried` or
    /// `not_delivered` ([`link`](crate::link)).
    Outcome { id: u64, result: String },
    /// The accepted delivery of the id landed in the home agent's log:
    /// whether the run it landed in is still going.
    Echoed { id: u64, going: bool },
    /// The accepted delivery of the id will never land.
    Dropped { id: u64 },
    /// The home agent's answer to the structured decision of the key: its
    /// decisions, as a run's response chunk writes them; or none, where
    /// its run ended without one.
    Decided { key: String, decisions: Option<Value> },
    ToolCall { id: u64, call: String, name: String, arguments: Value },
    ToolResult { id: u64, call: String, result: Value },
    Text { id: u64, text: String },
    Image { id: u64, data: String, mime_type: String },
    Audio { id: u64, data: String, mime_type: String },
    Reasoning { id: u64, text: String },
    Refusal { id: u64, text: String },
}

/// What the watch holds.
#[derive(Debug, Default)]
struct Inner {
    /// The open watch: its number, and where its items go.
    open: Option<(u64, mpsc::UnboundedSender<Item>)>,
    /// The last watch's number.
    number: u64,
}

/// The watch.
#[derive(Debug, Default)]
pub struct Watch {
    inner: Mutex<Inner>,
}

impl Watch {
    /// An item, to the open watch: the watch's number, or `None` where
    /// none took it (rule 4).
    pub async fn emit(&self, item: Item) -> Option<u64> {
        let mut inner = self.inner.lock().await;
        let (number, sender) = inner.open.as_ref()?;
        if sender.send(item).is_ok() {
            return Some(*number);
        }
        inner.open = None;
        None
    }

    /// A watch begins (rule 1): its number, and its items, `state` first,
    /// made by `state` from the number (rule 3).
    pub async fn begin(&self, state: impl FnOnce(u64) -> Item) -> (u64, mpsc::UnboundedReceiver<Item>) {
        let (sender, receiver) = mpsc::unbounded_channel();
        let mut inner = self.inner.lock().await;
        inner.number += 1;
        let number = inner.number;
        let _ = sender.send(state(number));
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

    /// The open watch's number.
    pub async fn current(&self) -> Option<u64> {
        let inner = self.inner.lock().await;
        inner.open.as_ref().filter(|(_, sender)| !sender.is_closed()).map(|(number, _)| *number)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn nothing_is_kept_between_watches() {
        let watch = Watch::default();
        assert_eq!(watch.emit(Content::Text { text: "lost".into() }.item(1)).await, None);
        let (number, mut items) = watch.begin(|watch| Item::State { connected: true, home: true, watch }).await;
        assert_eq!(items.recv().await, Some(Item::State { connected: true, home: true, watch: number }));
        assert!(items.try_recv().is_err());
        assert_eq!(watch.emit(Content::Text { text: "told".into() }.item(2)).await, Some(number));
    }

    #[tokio::test]
    async fn a_new_watch_ends_the_one_before() {
        let watch = Watch::default();
        let state = |watch| Item::State { connected: false, home: false, watch };
        let (first, mut items) = watch.begin(state).await;
        items.recv().await;
        let (second, mut newer) = watch.begin(state).await;
        assert_eq!(items.recv().await, None);
        watch.end(first).await;
        assert_eq!(watch.current().await, Some(second));
        newer.recv().await;
        watch.end(second).await;
        assert_eq!(watch.current().await, None);
    }

    #[test]
    fn items_are_written_so() {
        assert_eq!(serde_json::to_value(Item::State { connected: true, home: false, watch: 2 }).unwrap(), json!({ "type": "state", "connected": true, "home": false, "watch": 2 }));
        assert_eq!(serde_json::to_value(Content::Text { text: "hi".into() }.item(3)).unwrap(), json!({ "type": "text", "id": 3, "text": "hi" }));
        let content: Content = serde_json::from_value(json!({ "type": "tool_call", "call": "c1", "name": "n", "arguments": {} })).unwrap();
        assert_eq!(serde_json::to_value(content.item(4)).unwrap()["id"], 4);
    }
}

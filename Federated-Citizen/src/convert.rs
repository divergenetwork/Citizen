//! What the gateway's watch says, as what the agent's state and runs
//! take.
//!
//! The rules:
//!
//! 1. `state` is how the link to the home agent stands, and the watch's
//!    number; `outcome` what became of a delivery; `echoed` that an
//!    accepted delivery landed in the home agent's log, and `dropped` that
//!    it never will; `decided` the home agent's answer to a structured
//!    decision ([`pump`](crate::pump)).
//! 2. What the home agent does is an emission, under the id the agent
//!    acknowledges it by: `tool_call` is the agent's tool call, under the
//!    passport's id for the call, and `tool_result` the tool's response
//!    under the same call id.
//! 3. `text`, `image`, `audio`, `reasoning` and `refusal` are emissions
//!    too: what the agent says, its text, image, audio, reasoning or
//!    refusal.
//! 4. `decided` with decisions is the answer chunk; with none, or with
//!    what is not an answer, a fatal notification.
//! 5. Anything else, or what is not JSON, is a notification, not fatal,
//!    of what it was.

use diverge_sdk::provider::endpoints::containers::agents::run::server::response::{
    AgenticLoopChunk, AssistantAudioContentChunk, AssistantImageContentChunk, AssistantReasoningChunk, AssistantRefusalChunk, AssistantTextContentChunk, AssistantToolCallChunk, NotificationChunk, StructuredDecisionsResponseChunk, ToolResponseChunk,
};
use rmcp::model::{AudioContent, CallToolResult, ContentBlock, ImageContent, TextContent};
use serde::Deserialize;
use serde_json::{Value, json};

/// One item of the gateway's watch, as it writes it.
#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Item {
    State { connected: bool, home: bool, watch: u64 },
    Outcome { id: u64, result: String },
    Echoed { id: u64, going: bool },
    Dropped { id: u64 },
    Decided { key: String, decisions: Option<Value> },
    ToolCall { id: u64, call: String, name: String, arguments: Value },
    ToolResult { id: u64, call: String, result: Value },
    Text { id: u64, text: String },
    Image { id: u64, data: String, mime_type: String },
    Audio { id: u64, data: String, mime_type: String },
    Reasoning { id: u64, text: String },
    Refusal { id: u64, text: String },
}

/// What became of a delivery.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Delivery {
    /// The home agent's program accepted it.
    Accepted,
    /// The link was lost before the home agent had it.
    NotCarried,
    /// The home agent could not be messaged.
    NotDelivered,
}

impl Delivery {
    /// A failure's kind, as a refusal names it; `None` for a success.
    pub fn failure(self) -> Option<&'static str> {
        match self {
            Delivery::Accepted => None,
            Delivery::NotCarried => Some("not_carried"),
            Delivery::NotDelivered => Some("not_delivered"),
        }
    }

    fn of(result: &str) -> Delivery {
        match result {
            "accepted" => Delivery::Accepted,
            "not_carried" => Delivery::NotCarried,
            _ => Delivery::NotDelivered,
        }
    }
}

/// What one item is.
#[derive(Debug, Clone, PartialEq)]
pub enum Converted {
    /// Rule 1: how the link stands, told on the watch of the number.
    State { connected: bool, home: bool, watch: u64 },
    /// Rule 1: what became of the delivery of the id.
    Outcome { id: u64, delivery: Delivery },
    /// Rule 1: the accepted delivery of the id landed: whether the home
    /// agent's run it landed in is still going.
    Echoed { id: u64, going: bool },
    /// Rule 1: the accepted delivery of the id never will.
    Dropped { id: u64 },
    /// Rules 1 and 4: the answer to the decision of the key, or the fatal
    /// notification of none.
    Decided { key: String, answer: Result<AgenticLoopChunk, AgenticLoopChunk> },
    /// Rules 2 and 3: the emission of the id.
    Emit { id: u64, chunk: AgenticLoopChunk },
    /// Rule 5: chunks to emit.
    Chunks(Vec<AgenticLoopChunk>),
}

/// A notification whose message is `message`.
pub fn notification(message: Value, is_fatal: bool) -> AgenticLoopChunk {
    AgenticLoopChunk::Notification(NotificationChunk { r#type: Default::default(), is_fatal, message, meta: None })
}

/// Rule 2: a tool's response, from the result as MCP writes it, and as
/// text where it is not one.
fn response(id: String, result: Value) -> AgenticLoopChunk {
    let inner = serde_json::from_value::<CallToolResult>(result.clone()).unwrap_or_else(|_| CallToolResult::success(vec![ContentBlock::text(result.to_string())]));
    AgenticLoopChunk::ToolResponse(ToolResponseChunk { r#type: Default::default(), parent_tool_call_id: None, id, inner })
}

/// Rule 4.
fn answer(key: &str, decisions: Option<Value>) -> Result<AgenticLoopChunk, AgenticLoopChunk> {
    let Some(decisions) = decisions else {
        return Err(notification(json!({ "kind": "decision", "key": key, "error": "the home agent's run ended without answering the structured decision" }), true));
    };
    match serde_json::from_value(decisions) {
        Ok(decisions) => Ok(AgenticLoopChunk::StructuredDecisionsResponse(StructuredDecisionsResponseChunk { r#type: Default::default(), key: Some(key.to_string()), decisions, meta: None })),
        Err(error) => Err(notification(json!({ "kind": "decision", "key": key, "error": format!("the home agent's answer is not one: {error}") }), true)),
    }
}

/// Rules 1 to 5: what the data of one event of the watch is.
pub fn convert(data: &str) -> Converted {
    let item = match serde_json::from_str::<Item>(data) {
        Ok(item) => item,
        // Rule 5.
        Err(_) => {
            let value = serde_json::from_str::<Value>(data).unwrap_or_else(|_| Value::String(data.to_string()));
            return Converted::Chunks(vec![notification(json!({ "kind": "unknown", "value": value }), false)]);
        }
    };
    let (id, chunk) = match item {
        Item::State { connected, home, watch } => return Converted::State { connected, home, watch },
        Item::Outcome { id, result } => return Converted::Outcome { id, delivery: Delivery::of(&result) },
        Item::Echoed { id, going } => return Converted::Echoed { id, going },
        Item::Dropped { id } => return Converted::Dropped { id },
        Item::Decided { key, decisions } => {
            let answer = answer(&key, decisions);
            return Converted::Decided { key, answer };
        }
        Item::ToolCall { id, call, name, arguments } => (id, AgenticLoopChunk::AssistantToolCall(AssistantToolCallChunk { r#type: Default::default(), parent_tool_call_id: None, id: call, meta: None, name, arguments: Some(arguments.to_string()) })),
        Item::ToolResult { id, call, result } => (id, response(call, result)),
        Item::Text { id, text } => (id, AgenticLoopChunk::AssistantTextContent(AssistantTextContentChunk { r#type: Default::default(), parent_tool_call_id: None, logprobs: None, inner: TextContent::new(text) })),
        Item::Image { id, data, mime_type } => (id, AgenticLoopChunk::AssistantImageContent(AssistantImageContentChunk { r#type: Default::default(), parent_tool_call_id: None, inner: ImageContent::new(data, mime_type) })),
        Item::Audio { id, data, mime_type } => (id, AgenticLoopChunk::AssistantAudioContent(AssistantAudioContentChunk { r#type: Default::default(), parent_tool_call_id: None, inner: AudioContent::new(data, mime_type) })),
        Item::Reasoning { id, text } => (id, AgenticLoopChunk::AssistantReasoning(AssistantReasoningChunk { r#type: Default::default(), parent_tool_call_id: None, logprobs: None, inner: TextContent::new(text) })),
        Item::Refusal { id, text } => (id, AgenticLoopChunk::AssistantRefusal(AssistantRefusalChunk { r#type: Default::default(), parent_tool_call_id: None, logprobs: None, inner: TextContent::new(text) })),
    };
    Converted::Emit { id, chunk }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn only(converted: Converted) -> Value {
        match converted {
            Converted::Emit { chunk, .. } => serde_json::to_value(&chunk).unwrap(),
            Converted::Chunks(chunks) => {
                assert_eq!(chunks.len(), 1);
                serde_json::to_value(&chunks[0]).unwrap()
            }
            other => panic!("not a chunk: {other:?}"),
        }
    }

    #[test]
    fn the_link_and_the_deliveries_are_read() {
        assert_eq!(convert(r#"{"type":"state","connected":true,"home":false,"watch":2}"#), Converted::State { connected: true, home: false, watch: 2 });
        assert_eq!(convert(r#"{"type":"outcome","id":4,"result":"accepted"}"#), Converted::Outcome { id: 4, delivery: Delivery::Accepted });
        assert_eq!(convert(r#"{"type":"echoed","id":4,"going":true}"#), Converted::Echoed { id: 4, going: true });
        assert_eq!(convert(r#"{"type":"dropped","id":4}"#), Converted::Dropped { id: 4 });
        assert_eq!(convert(r#"{"type":"outcome","id":4,"result":"not_carried"}"#), Converted::Outcome { id: 4, delivery: Delivery::NotCarried });
    }

    #[test]
    fn a_call_and_its_result_share_an_id() {
        let call = only(convert(r#"{"type":"tool_call","id":1,"call":"call1","name":"notes_get","arguments":{"key":"a"}}"#));
        assert_eq!(call["type"], "assistant_tool_call");
        assert_eq!(call["id"], "call1");
        let result = only(convert(r#"{"type":"tool_result","id":2,"call":"call1","result":{"content":[{"type":"text","text":"x"}],"isError":false}}"#));
        assert_eq!(result["id"], "call1");
    }

    #[test]
    fn what_is_sent_is_the_agents_own() {
        assert!(matches!(convert(r#"{"type":"text","id":5,"text":"hello"}"#), Converted::Emit { id: 5, .. }));
        assert_eq!(only(convert(r#"{"type":"text","id":5,"text":"hello"}"#))["type"], "assistant_text_content");
        assert_eq!(only(convert(r#"{"type":"image","id":6,"data":"AA==","mime_type":"image/png"}"#))["type"], "assistant_image_content");
    }

    #[test]
    fn a_decision_is_answered_or_fatal() {
        let Converted::Decided { answer: Ok(chunk), .. } = convert(r#"{"type":"decided","key":"k","decisions":{"q":{"noul":"0.5"}}}"#) else { panic!("an answer") };
        assert_eq!(serde_json::to_value(chunk).unwrap()["type"], "structured_decisions_response");
        let Converted::Decided { answer: Err(chunk), .. } = convert(r#"{"type":"decided","key":"k","decisions":null}"#) else { panic!("fatal") };
        assert_eq!(serde_json::to_value(chunk).unwrap()["is_fatal"], true);
    }

    #[test]
    fn anything_else_is_a_notification() {
        assert_eq!(only(convert("not json"))["is_fatal"], false);
    }
}

//! What the gateway's watch says, as the chunks the agent's run emits.
//!
//! The rules:
//!
//! 1. `tool_call` is the agent's tool call, under the gateway's id for
//!    it, and `tool_result` the tool's response under the same id.
//! 2. `text`, `image`, `audio`, `reasoning` and `refusal` are what the
//!    agent says: its text, image, audio, reasoning or refusal.
//! 3. `idle` is the end of the run, unless it is from before the
//!    messages the run was last handed (see [`pump`](crate::pump)).
//! 4. Anything else, or what is not JSON, is a notification, not fatal,
//!    of what it was.

use diverge_sdk::provider::endpoints::containers::agents::run::server::response::{
    AgenticLoopChunk, AssistantAudioContentChunk, AssistantImageContentChunk, AssistantReasoningChunk, AssistantRefusalChunk, AssistantTextContentChunk, AssistantToolCallChunk, NotificationChunk, ToolResponseChunk,
};
use rmcp::model::{AudioContent, CallToolResult, ContentBlock, ImageContent, TextContent};
use serde::Deserialize;
use serde_json::{Value, json};

/// One item of the gateway's watch, as it writes it.
#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Item {
    ToolCall { call: String, name: String, arguments: Value },
    ToolResult { call: String, result: Value },
    Text { text: String },
    Image { data: String, mime_type: String },
    Audio { data: String, mime_type: String },
    Reasoning { text: String },
    Refusal { text: String },
    Idle { epoch: u64 },
}

/// What one item is, for the run.
#[derive(Debug, Clone, PartialEq)]
pub enum Converted {
    /// Chunks to emit.
    Chunks(Vec<AgenticLoopChunk>),
    /// Rule 3: the outside agent went idle, after the gateway's
    /// happening of this number.
    Idle(u64),
}

/// A notification whose message is `message`.
pub fn notification(message: Value, is_fatal: bool) -> AgenticLoopChunk {
    AgenticLoopChunk::Notification(NotificationChunk { r#type: Default::default(), is_fatal, message, meta: None })
}

/// Rule 1: a tool's response, from the result as MCP writes it, and as
/// text where it is not one.
fn response(id: String, result: Value) -> AgenticLoopChunk {
    let inner = serde_json::from_value::<CallToolResult>(result.clone()).unwrap_or_else(|_| CallToolResult::success(vec![ContentBlock::text(result.to_string())]));
    AgenticLoopChunk::ToolResponse(ToolResponseChunk { r#type: Default::default(), parent_tool_call_id: None, id, inner })
}

/// Rules 1 to 4: what the data of one event of the watch is.
pub fn convert(data: &str) -> Converted {
    let item = match serde_json::from_str::<Item>(data) {
        Ok(item) => item,
        // Rule 4.
        Err(_) => {
            let value = serde_json::from_str::<Value>(data).unwrap_or_else(|_| Value::String(data.to_string()));
            return Converted::Chunks(vec![notification(json!({ "kind": "unknown", "value": value }), false)]);
        }
    };
    let chunk = match item {
        Item::ToolCall { call, name, arguments } => AgenticLoopChunk::AssistantToolCall(AssistantToolCallChunk { r#type: Default::default(), parent_tool_call_id: None, id: call, meta: None, name, arguments: Some(arguments.to_string()) }),
        Item::ToolResult { call, result } => response(call, result),
        Item::Text { text } => AgenticLoopChunk::AssistantTextContent(AssistantTextContentChunk { r#type: Default::default(), parent_tool_call_id: None, logprobs: None, inner: TextContent::new(text) }),
        Item::Image { data, mime_type } => AgenticLoopChunk::AssistantImageContent(AssistantImageContentChunk { r#type: Default::default(), parent_tool_call_id: None, inner: ImageContent::new(data, mime_type) }),
        Item::Audio { data, mime_type } => AgenticLoopChunk::AssistantAudioContent(AssistantAudioContentChunk { r#type: Default::default(), parent_tool_call_id: None, inner: AudioContent::new(data, mime_type) }),
        Item::Reasoning { text } => AgenticLoopChunk::AssistantReasoning(AssistantReasoningChunk { r#type: Default::default(), parent_tool_call_id: None, logprobs: None, inner: TextContent::new(text) }),
        Item::Refusal { text } => AgenticLoopChunk::AssistantRefusal(AssistantRefusalChunk { r#type: Default::default(), parent_tool_call_id: None, logprobs: None, inner: TextContent::new(text) }),
        Item::Idle { epoch } => return Converted::Idle(epoch),
    };
    Converted::Chunks(vec![chunk])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn only(converted: Converted) -> Value {
        let Converted::Chunks(chunks) = converted else { panic!("chunks") };
        assert_eq!(chunks.len(), 1);
        serde_json::to_value(&chunks[0]).unwrap()
    }

    #[test]
    fn a_call_and_its_result_share_an_id() {
        let call = only(convert(r#"{"type":"tool_call","call":"call1","name":"notes_get","arguments":{"key":"a"}}"#));
        assert_eq!(call["type"], "assistant_tool_call");
        assert_eq!(call["id"], "call1");
        assert_eq!(call["name"], "notes_get");
        assert_eq!(call["arguments"], r#"{"key":"a"}"#);
        let result = only(convert(r#"{"type":"tool_result","call":"call1","result":{"content":[{"type":"text","text":"x"}],"isError":false}}"#));
        assert_eq!(result["type"], "tool_response");
        assert_eq!(result["id"], "call1");
        assert_eq!(result["content"], json!([{ "type": "text", "text": "x" }]));
    }

    #[test]
    fn what_is_sent_is_the_agents_own() {
        assert_eq!(only(convert(r#"{"type":"text","text":"hello"}"#))["type"], "assistant_text_content");
        assert_eq!(only(convert(r#"{"type":"reasoning","text":"hm"}"#))["type"], "assistant_reasoning");
        assert_eq!(only(convert(r#"{"type":"refusal","text":"no"}"#))["type"], "assistant_refusal");
        let image = only(convert(r#"{"type":"image","data":"AA==","mime_type":"image/png"}"#));
        assert_eq!(image["type"], "assistant_image_content");
        assert_eq!(image["mimeType"], "image/png");
        assert_eq!(only(convert(r#"{"type":"audio","data":"AA==","mime_type":"audio/wav"}"#))["type"], "assistant_audio_content");
    }

    #[test]
    fn idle_carries_its_number() {
        assert_eq!(convert(r#"{"type":"idle","epoch":9}"#), Converted::Idle(9));
    }

    #[test]
    fn anything_else_is_a_notification() {
        let note = only(convert("not json"));
        assert_eq!(note["type"], "notification");
        assert_eq!(note["is_fatal"], false);
    }
}

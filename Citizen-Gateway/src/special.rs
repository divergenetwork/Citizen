//! The gateway's own tools on the outside agent's MCP server, beside the
//! agent's regular ones: sending, the messages, and who it is.
//!
//! None of them is told to the agent's run as a tool call. What a send
//! sends is: as the agent's own text, image, audio, reasoning or
//! refusal. A message is in the agent's log from when it arrived.

use std::sync::Arc;
use std::time::Duration;

use diverge_sdk::civilization::endpoints::agents;
use rmcp::model::{CallToolResult, ContentBlock, JsonObject, Tool};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::state::{INBOX, WATCH};
use crate::store::Stored;
use crate::watch::Item;
use crate::{civilization, register};

/// The tools, by name.
pub const SEND_TEXT: &str = "send_text";
pub const SEND_IMAGE: &str = "send_image";
pub const SEND_AUDIO: &str = "send_audio";
pub const SEND_REASONING: &str = "send_reasoning";
pub const SEND_REFUSAL: &str = "send_refusal";
pub const LIST_MESSAGES: &str = "list_messages";
pub const OPEN_MESSAGE: &str = "open_message";
pub const WAIT_OPEN_NEXT_MESSAGE: &str = "wait_open_next_message";
pub const WHOAMI: &str = "whoami";

/// Every one of them.
pub const NAMES: [&str; 9] = [SEND_TEXT, SEND_IMAGE, SEND_AUDIO, SEND_REASONING, SEND_REFUSAL, LIST_MESSAGES, OPEN_MESSAGE, WAIT_OPEN_NEXT_MESSAGE, WHOAMI];

/// The longest a wait may be asked to last, in seconds.
pub const LONGEST_WAIT: u64 = 3600;

/// Whether `name` is one of the gateway's own tools.
pub fn special(name: &str) -> bool {
    NAMES.contains(&name)
}

/// What a text send takes.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Text {
    /// What to send.
    text: String,
}

/// What an image or audio send takes.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Media {
    /// The bytes, in base64.
    data: String,
    /// Their MIME type, as `image/png` or `audio/wav`.
    mime_type: String,
}

/// What an open takes.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Open {
    /// The message's id, as `list_messages` gives it.
    id: i64,
}

/// What a wait takes.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Wait {
    /// How long to wait for a message, in seconds, when none is waiting
    /// already: 1 to 3600.
    #[schemars(range(min = 1, max = 3600))]
    timeout_seconds: u64,
}

/// What a tool that takes nothing takes.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Nothing {}

/// A tool, its input schema the JSON Schema of its parameters.
fn tool<P: JsonSchema>(name: &'static str, description: &'static str) -> Tool {
    let schema = serde_json::to_value(schemars::schema_for!(P)).ok().and_then(|value| value.as_object().cloned()).unwrap_or_default();
    Tool::new(name, description, Arc::new(schema))
}

/// The gateway's own tools.
pub fn tools() -> Vec<Tool> {
    vec![
        tool::<Text>(SEND_TEXT, "Say something as this Diverge agent: the text is the agent's own output, which whoever messaged it reads. Text you write outside this tool is not seen in Diverge."),
        tool::<Media>(SEND_IMAGE, "Send an image as this Diverge agent's own output: its bytes in base64, and its MIME type."),
        tool::<Media>(SEND_AUDIO, "Send audio as this Diverge agent's own output: its bytes in base64, and its MIME type."),
        tool::<Text>(SEND_REASONING, "Record reasoning as this Diverge agent's: shown in its log as reasoning, apart from what it says."),
        tool::<Text>(SEND_REFUSAL, "Refuse, as this Diverge agent: the text says what is refused and why."),
        tool::<Nothing>(LIST_MESSAGES, "The messages this Diverge agent has been sent and you have not opened, oldest first: each one's id, when it arrived, and what its parts are. Their content is not shown until opened."),
        tool::<Open>(OPEN_MESSAGE, "Open one message by its id: its id and when it arrived, then the message as it was sent. Opening it deletes it: it is not listed, and cannot be opened, again."),
        tool::<Wait>(WAIT_OPEN_NEXT_MESSAGE, "Open the oldest unopened message, at once if there is one; otherwise wait up to timeout_seconds for one to arrive, and open it. \"none\" if none came. Opening deletes it, as open_message does."),
        tool::<Nothing>(WHOAMI, "Which Diverge agent you are: its name, its template and index, and a link to its log."),
    ]
}

/// The call's arguments, read as the tool's parameters.
fn parameters<P: serde::de::DeserializeOwned>(arguments: JsonObject) -> Result<P, String> {
    serde_json::from_value(Value::Object(arguments)).map_err(|error| format!("the parameters are not what this takes: {error}"))
}

/// A message opened, as a result: a first block of its id and when it
/// arrived, then the message's own blocks.
pub fn opened(message: Stored) -> CallToolResult {
    let mut content = vec![ContentBlock::text(json!({ "id": message.id, "received": message.received }).to_string())];
    content.extend(message.content);
    CallToolResult::success(content)
}

/// What was sent, told to the agent's run.
fn sent(item: Item) -> Result<CallToolResult, String> {
    WATCH.emit(item);
    Ok(CallToolResult::success(vec![ContentBlock::text("sent")]))
}

/// Who the agent is, from the civilization.
async fn whoami() -> Result<CallToolResult, String> {
    let registered = register::registered().ok_or("the gateway is not registered")?;
    let handle = civilization::handle().await?;
    let request = agents::get::client::request::Frame { agent: registered.agent.reference(), relay: None };
    let agent = match agents::get::client::execute::execute(&handle, &request).await {
        Ok(agents::get::server::response::Frame::Found(item)) => match item {
            agents::list::server::response::Item::Agent(agent) => agent,
            agents::list::server::response::Item::Deleted(_) => return Err("the civilization says this agent is deleted".to_string()),
        },
        Ok(other) => return Err(format!("the civilization answered {}", serde_json::to_string(&other).unwrap_or_default())),
        Err(error) => {
            civilization::forget().await;
            return Err(error.to_string());
        }
    };
    let link = format!("diverge://agents/{}/{}/logs", agent.template, agent.index);
    Ok(CallToolResult::structured(json!({ "name": agent.name, "template": agent.template, "index": agent.index, "link": link })))
}

/// One of the gateway's own tools, called. A failure is the tool's
/// error result, for the outside agent to read.
pub async fn call(name: &str, arguments: JsonObject) -> CallToolResult {
    let outcome = async {
        match name {
            SEND_TEXT => {
                let Text { text } = parameters(arguments)?;
                sent(Item::Text { text })
            }
            SEND_REASONING => {
                let Text { text } = parameters(arguments)?;
                sent(Item::Reasoning { text })
            }
            SEND_REFUSAL => {
                let Text { text } = parameters(arguments)?;
                sent(Item::Refusal { text })
            }
            SEND_IMAGE | SEND_AUDIO => {
                let Media { data, mime_type } = parameters(arguments)?;
                if data.is_empty() || mime_type.is_empty() {
                    return Err("`data` and `mime_type` are both required, and neither is empty".to_string());
                }
                sent(if name == SEND_IMAGE { Item::Image { data, mime_type } } else { Item::Audio { data, mime_type } })
            }
            LIST_MESSAGES => {
                let Nothing {} = parameters(arguments)?;
                let listed = INBOX.list().await?;
                let messages: Vec<Value> = listed.into_iter().map(|message| json!({ "id": message.id, "received": message.received, "parts": message.parts })).collect();
                Ok(CallToolResult::structured(json!({ "messages": messages })))
            }
            OPEN_MESSAGE => {
                let Open { id } = parameters(arguments)?;
                match INBOX.open(id).await? {
                    Some(message) => Ok(opened(message)),
                    None => Err(format!("no message has the id {id}: it was opened already, or never was")),
                }
            }
            WAIT_OPEN_NEXT_MESSAGE => {
                let Wait { timeout_seconds } = parameters(arguments)?;
                if !(1..=LONGEST_WAIT).contains(&timeout_seconds) {
                    return Err(format!("`timeout_seconds` is 1 to {LONGEST_WAIT}"));
                }
                match INBOX.wait(Duration::from_secs(timeout_seconds)).await? {
                    Some(message) => Ok(opened(message)),
                    None => Ok(CallToolResult::success(vec![ContentBlock::text("none")])),
                }
            }
            WHOAMI => {
                let Nothing {} = parameters(arguments)?;
                whoami().await
            }
            _ => Err(format!("the gateway has no tool named {name}")),
        }
    }
    .await;
    outcome.unwrap_or_else(|why| CallToolResult::error(vec![ContentBlock::text(why)]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_tool_is_listed_once() {
        let listed: Vec<String> = tools().into_iter().map(|tool| tool.name.to_string()).collect();
        assert_eq!(listed, NAMES.map(str::to_string).to_vec());
    }

    #[test]
    fn an_opened_message_says_its_id_first() {
        let received = chrono::DateTime::parse_from_rfc3339("2026-12-16T10:00:00Z").unwrap().to_utc();
        let result = opened(Stored { id: 7, key: "k".into(), received, content: vec![ContentBlock::text("hello")] });
        assert_eq!(result.content.len(), 2);
        let ContentBlock::Text(first) = &result.content[0] else { panic!("the first block is text") };
        assert_eq!(serde_json::from_str::<Value>(&first.text).unwrap(), json!({ "id": 7, "received": "2026-12-16T10:00:00Z" }));
        assert_eq!(result.content[1], ContentBlock::text("hello"));
    }
}

//! The MCP server the agent is a Federated Citizen through, at `/mcp`,
//! named `citizen-{id}`, `{id}` the civilization's.
//!
//! The rules:
//!
//! 1. **The passport's own tools are always there**: `whoami`, and the
//!    sends, which are what the citizen says. While the passport is not
//!    connected, each answers that it is not, or with the refusal that
//!    keeps it so. A send answers only once the
//!    citizen's run has emitted it, and fails where it has not
//!    ([`link::emit`]).
//! 2. **The citizen's tools and resources are there while the passport is
//!    connected**, and calling or reading one is the citizen's own call,
//!    emitted in its run as the call, then its result. Where the call
//!    cannot be emitted, the tool is not called; where its result cannot
//!    be, the call fails, though the tool ran. The agent is told whenever
//!    the lists change.
//! 3. An answer the citizen's civilization gives is the agent's to read: a
//!    tool's error is its error result.
//! 4. **A request ends with the link it is made over**: one waiting when
//!    the link is lost is answered at once that it was lost.

use std::sync::Arc;

use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, EmbeddedResource, Implementation, InitializeRequestParams, InitializeResult, JsonObject, ListResourceTemplatesResult, ListResourcesResult, ListToolsResult, PaginatedRequestParams,
    ReadResourceRequestParams, ReadResourceResponse, ReadResourceResult, ServerCapabilities, ServerConfig, SubscriptionFilter, Tool,
};
use rmcp::service::{NotificationContext, RequestContext, SubscriptionContext};
use rmcp::transport::common::http_header::HEADER_SESSION_ID;
use rmcp::transport::streamable_http_server::session::SessionId;
use rmcp::{ErrorData, RoleServer, ServerHandler};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::link;
use crate::peers::PEERS;
use crate::register;
use crate::remote;

/// `whoami`.
pub const WHOAMI: &str = "whoami";
/// `send_text`.
pub const SEND_TEXT: &str = "send_text";
/// `send_image`.
pub const SEND_IMAGE: &str = "send_image";
/// `send_audio`.
pub const SEND_AUDIO: &str = "send_audio";
/// `send_reasoning`.
pub const SEND_REASONING: &str = "send_reasoning";
/// `send_refusal`.
pub const SEND_REFUSAL: &str = "send_refusal";

/// Rule 1: the passport's own tools, by name.
pub const OWN: [&str; 6] = [WHOAMI, SEND_TEXT, SEND_IMAGE, SEND_AUDIO, SEND_REASONING, SEND_REFUSAL];

/// What `send_text`, `send_reasoning` and `send_refusal` take.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Text {
    /// The text.
    text: String,
}

/// What `send_image` and `send_audio` take.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Media {
    /// The bytes, in base64.
    data: String,
    /// Their MIME type, as `image/png` or `audio/wav`.
    mime_type: String,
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

/// Rule 1.
pub fn own() -> Vec<Tool> {
    vec![
        tool::<Nothing>(WHOAMI, "Which Federated Citizen you are on the other civilization: its name, its template and index there, and a link to its log there."),
        tool::<Text>(SEND_TEXT, "Say something as the Federated Citizen: the text is the citizen's own output on the other civilization, which whoever messaged it reads. Nothing else you write is seen there."),
        tool::<Media>(SEND_IMAGE, "Send an image as the Federated Citizen's own output: its bytes in base64, and its MIME type."),
        tool::<Media>(SEND_AUDIO, "Send audio as the Federated Citizen's own output: its bytes in base64, and its MIME type."),
        tool::<Text>(SEND_REASONING, "Record reasoning as the Federated Citizen's: shown in its log there as reasoning, apart from what it says."),
        tool::<Text>(SEND_REFUSAL, "Refuse, as the Federated Citizen: the text says what is refused and why."),
    ]
}

/// The server's name: `citizen-{id}`.
pub fn name() -> String {
    match register::registered() {
        Some(registered) => format!("citizen-{}", registered.arguments.civilization),
        None => "citizen".to_string(),
    }
}

/// What the server tells a client of itself.
fn instructions() -> String {
    let id = register::registered().map(|registered| registered.arguments.civilization.to_string()).unwrap_or_default();
    format!(
        "You are a Federated Citizen of another Diverge civilization, `{id}`. Messages its members send the citizen reach you between <Citizen-{id}> and </Citizen-{id}>. \
What you want them to read, say with send_text: nothing else you write is seen there. The other tools here are the citizen's own there, and using them is recorded in its log there."
    )
}

/// The call's arguments, read as the tool's parameters.
fn parameters<P: serde::de::DeserializeOwned>(arguments: JsonObject) -> Result<P, String> {
    serde_json::from_value(Value::Object(arguments)).map_err(|error| format!("the parameters are not what this takes: {error}"))
}

/// Rule 4: one request of the gateway, over the link open now.
async fn over_link(path: &str, body: &Value) -> Result<Value, String> {
    let Some(connection) = link::connected().await else { return Err(link::not_connected().await) };
    match link::guarded(connection.link, remote::ask(&connection.gateway, path, body)).await {
        Some(answer) => answer.map_err(|refused| refused.to_string()),
        None => Err(link::lost().await),
    }
}

/// Rule 1: one of the passport's own tools, called. A failure is the
/// tool's error result.
async fn call_own(name: &str, arguments: JsonObject) -> CallToolResult {
    let outcome = async {
        let sent = match name {
            WHOAMI => {
                let Nothing {} = parameters(arguments)?;
                let answer = over_link("/api/passport/whoami", &json!({})).await?;
                return Ok(CallToolResult::structured(answer));
            }
            SEND_TEXT | SEND_REASONING | SEND_REFUSAL => {
                let Text { text } = parameters(arguments)?;
                let kind = match name {
                    SEND_TEXT => "text",
                    SEND_REASONING => "reasoning",
                    _ => "refusal",
                };
                json!({ "type": kind, "text": text })
            }
            SEND_IMAGE | SEND_AUDIO => {
                let Media { data, mime_type } = parameters(arguments)?;
                if data.is_empty() || mime_type.is_empty() {
                    return Err("`data` and `mime_type` are both required, and neither is empty".to_string());
                }
                json!({ "type": if name == SEND_IMAGE { "image" } else { "audio" }, "data": data, "mime_type": mime_type })
            }
            _ => return Err(format!("the passport has no tool named {name}")),
        };
        link::emit(sent).await?;
        Ok(CallToolResult::success(vec![ContentBlock::text("sent")]))
    }
    .await;
    outcome.unwrap_or_else(|why: String| CallToolResult::error(vec![ContentBlock::text(why)]))
}

/// Rule 3: the gateway's answer to one of the citizen's own MCP
/// requests, as the agent reads it.
async fn citizens<T: serde::de::DeserializeOwned>(path: &str, body: Value) -> Result<T, ErrorData> {
    let answer = over_link(path, &body).await.map_err(|why| ErrorData::internal_error(why, None))?;
    if let Some(error) = answer.get("error") {
        return Err(serde_json::from_value(error.clone()).unwrap_or_else(|_| ErrorData::internal_error(error.to_string(), None)));
    }
    let result = answer.get("result").cloned().ok_or_else(|| ErrorData::internal_error(format!("the citizen's gateway answered {answer}"), None))?;
    serde_json::from_value(result).map_err(|error| ErrorData::internal_error(format!("the citizen's answer is not one: {error}"), None))
}

/// A result, as MCP writes it, for the citizen's run.
fn written(result: &CallToolResult) -> Value {
    serde_json::to_value(result).unwrap_or(Value::Null)
}

/// An error, as a result, for the citizen's run.
fn failed(error: &ErrorData) -> Value {
    written(&CallToolResult::error(vec![ContentBlock::text(error.message.to_string())]))
}

/// Rule 2: one of the citizen's calls: emitted, made by `call`, and its
/// result, as `result` writes it, emitted. Where the call is not emitted
/// it is not made, and where its result is not emitted, it fails.
async fn emitted<T>(name: &str, arguments: Value, call: impl Future<Output = Result<T, ErrorData>>, result: impl FnOnce(&Result<T, ErrorData>) -> Value) -> Result<T, ErrorData> {
    let id = link::call_id();
    link::emit(json!({ "type": "tool_call", "call": id, "name": name, "arguments": arguments }))
        .await
        .map_err(|why| ErrorData::internal_error(format!("the call was not made: {why}"), None))?;
    let called = call.await;
    link::emit(json!({ "type": "tool_result", "call": id, "result": result(&called) }))
        .await
        .map_err(|why| ErrorData::internal_error(format!("the call was made, but its result was not recorded in the citizen's run: {why}"), None))?;
    called
}

/// The server: everything it holds is the passport's.
#[derive(Debug, Clone, Default)]
pub struct Passport;

impl ServerHandler for Passport {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_resources().enable_resources_list_changed().enable_tools().enable_tool_list_changed().build())
            .with_server_info(Implementation::new(name(), env!("CARGO_PKG_VERSION")))
            .with_instructions(instructions())
    }

    async fn initialize(&self, request: InitializeRequestParams, context: RequestContext<RoleServer>) -> Result<InitializeResult, ErrorData> {
        context.peer.set_peer_info(request.clone());
        self.negotiate_initialize(&request)
    }

    /// Rule 2: the session, kept to be told when the lists change.
    async fn on_initialized(&self, context: NotificationContext<RoleServer>) {
        let session = context.extensions.get::<axum::http::request::Parts>().and_then(|parts| parts.headers.get(HEADER_SESSION_ID)).and_then(|value| value.to_str().ok()).map(SessionId::from);
        PEERS.insert(context.peer, session).await;
    }

    fn accepted_subscription_filter(&self, requested: &SubscriptionFilter) -> Option<SubscriptionFilter> {
        Some(requested.clone())
    }

    /// Rule 2: a listen stream, told whenever the lists change, until the
    /// client lets go of it.
    async fn listen(&self, context: SubscriptionContext) -> Result<(), ErrorData> {
        let id = PEERS.listen(context.sink().clone()).await;
        context.cancelled().await;
        PEERS.unlisten(id).await;
        Ok(())
    }

    /// Rules 1 and 2.
    async fn list_tools(&self, _request: Option<PaginatedRequestParams>, _context: RequestContext<RoleServer>) -> Result<ListToolsResult, ErrorData> {
        let mut tools = link::TOOLS.lock().await.clone();
        tools.retain(|tool| !OWN.contains(&tool.name.as_ref()));
        tools.extend(own());
        Ok(ListToolsResult::with_all_items(tools))
    }

    /// Rules 1 to 3.
    async fn call_tool(&self, request: CallToolRequestParams, _context: RequestContext<RoleServer>) -> Result<CallToolResponse, ErrorData> {
        let arguments = request.arguments.unwrap_or_default();
        if OWN.contains(&request.name.as_ref()) {
            return Ok(CallToolResponse::from(call_own(&request.name, arguments).await));
        }
        let body = json!({ "name": request.name, "arguments": arguments });
        let call = citizens::<CallToolResult>("/api/passport/tools/call", body.clone());
        let result = emitted(&request.name, Value::Object(arguments), call, |called| called.as_ref().map(written).unwrap_or_else(failed)).await?;
        Ok(CallToolResponse::from(result))
    }

    /// Rule 2.
    async fn list_resources(&self, _request: Option<PaginatedRequestParams>, _context: RequestContext<RoleServer>) -> Result<ListResourcesResult, ErrorData> {
        Ok(ListResourcesResult::with_all_items(link::RESOURCES.lock().await.clone()))
    }

    /// There are no resource templates: the civilization carries none.
    async fn list_resource_templates(&self, _request: Option<PaginatedRequestParams>, _context: RequestContext<RoleServer>) -> Result<ListResourceTemplatesResult, ErrorData> {
        Ok(ListResourceTemplatesResult::with_all_items(Vec::new()))
    }

    /// Rules 2 and 3.
    async fn read_resource(&self, request: ReadResourceRequestParams, _context: RequestContext<RoleServer>) -> Result<ReadResourceResponse, ErrorData> {
        let call = citizens::<ReadResourceResult>("/api/passport/resources/read", json!({ "uri": request.uri }));
        let shown = |read: &Result<ReadResourceResult, ErrorData>| match read {
            Ok(read) => written(&CallToolResult::success(read.contents.iter().cloned().map(|contents| ContentBlock::Resource(EmbeddedResource::new(contents))).collect())),
            Err(error) => failed(error),
        };
        let read = emitted("resources/read", json!({ "uri": request.uri }), call, shown).await?;
        Ok(ReadResourceResponse::from(read))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_own_tool_is_listed_once() {
        let listed: Vec<String> = own().into_iter().map(|tool| tool.name.to_string()).collect();
        assert_eq!(listed, OWN.map(str::to_string).to_vec());
    }
}

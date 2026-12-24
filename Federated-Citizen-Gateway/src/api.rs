//! The gateway's API, beneath `/api`.
//!
//! For the gateway's own agent alone, any other caller `403`:
//!
//! 1. `POST /api/watch`: the stream of [`Item`]s for its runs, as
//!    server-sent events, each one item as JSON ([`watch`](crate::watch)).
//! 2. `POST /api/deliver`, `{"messages":[{"key":…,"content":[…]}]}`: the
//!    messages delivered to the passport, answered once the passport has
//!    messaged its agent with them, `{}`; or `502`, its kind one of the
//!    three failures of [`link`](crate::link). None, or one with no
//!    content, is `400`.
//! 3. `POST /api/decide`, a structured decision: delivered the same way;
//!    its answer comes later, as a `decided` item on the watch.
//!
//! For the passport, which comes as an account, any other caller `403`:
//!
//! 4. `POST /api/passport/messages`: the stream of deliveries, as
//!    server-sent events, each one delivery as JSON. While it is open, the
//!    passport is connected.
//! 5. `POST /api/passport/outcome`, `{"id":…,"outcome":"delivered" |
//!    "not_delivered"}`: what became of a delivery. One not waited for is
//!    `404`.
//! 6. `POST /api/passport/decided`, `{"link":…,"key":…,"decisions":{…} |
//!    null}`: the home agent's answer to a structured decision, or none.
//! 7. `POST /api/passport/run`, `{"state":"begin","link":…,"by_delivery":…}`
//!    or `{"state":"end","link":…}`: the home agent's run began or ended.
//!
//! What 6 and 7 carry is the number of the stream of rule 4 the passport is
//! connected by, which that stream says first; one not the open stream's is
//! ignored ([`link`](crate::link)). When the open stream ends, the agent's
//! run is told so (`disconnected`), and ends with an error.
//! 8. `POST /api/passport/notifications`: the stream of the agent's MCP
//!    notifications, as server-sent events, each one notification as MCP
//!    writes it; it ends when the scope does ([`scope`](crate::scope)).
//! 9. `POST /api/passport/tools/list`, `/tools/call`, `/resources/list`,
//!    `/resources/read`: the agent's own MCP, answered `{"result":…}` or
//!    `{"error":…}` as MCP writes either. A call and a read are told to
//!    the agent's run, as a tool call and its result.
//! 10. `POST /api/passport/send`, one of `text`, `image`, `audio`,
//!     `reasoning`, `refusal`, written as an [`Item`]: told to the
//!     agent's run.
//! 11. `POST /api/passport/whoami`: the agent's name, template, index and
//!     a link to its log.

use std::convert::Infallible;
use std::sync::LazyLock;

use axum::Json;
use axum::http::{HeaderMap, StatusCode};
use axum::response::sse::{Event, KeepAlive, Sse};
use diverge_sdk::civilization::endpoints::agents;
use diverge_sdk::container_proxy::inside::agent::run::request::Message;
use diverge_sdk::shared::containers::structured_decisions::Decision;
use futures_util::Stream;
use rmcp::ErrorData;
use rmcp::model::{CallToolRequestParams, CallToolResult, ContentBlock, EmbeddedResource};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::link::{Delivery, Link, Outcome};
use crate::watch::{Item, Watch};
use crate::{caller, civilization, register, scope};

/// The passport's link.
pub static LINK: LazyLock<Link> = LazyLock::new(Link::default);

/// What the agent's runs are told.
pub static WATCH: LazyLock<Watch> = LazyLock::new(Watch::default);

/// A refusal: its status, and a body of its kind and why.
pub type Refusal = (StatusCode, Json<Value>);

/// A refusal, with its kind and why.
pub fn refused(status: StatusCode, kind: &str, error: &str) -> Refusal {
    (status, Json(json!({ "kind": kind, "error": error })))
}

/// The registration, or `409` before it.
fn registered() -> Result<&'static register::Registered, Refusal> {
    register::registered().ok_or_else(|| refused(StatusCode::CONFLICT, "unregistered", "the gateway is not registered"))
}

/// Rules 1 to 3: the caller is the gateway's own agent.
fn own_agent(headers: &HeaderMap) -> Result<(), Refusal> {
    caller::own_agent(headers, &registered()?.agent).map_err(|why| refused(StatusCode::FORBIDDEN, "forbidden", &why))
}

/// Rules 4 to 11: the caller is an account, as the passport comes.
fn passport(headers: &HeaderMap) -> Result<(), Refusal> {
    registered()?;
    caller::passport(headers).map_err(|why| refused(StatusCode::FORBIDDEN, "forbidden", &why))
}

/// The open watch, for as long as this lives.
struct Watching(u64);

impl Drop for Watching {
    fn drop(&mut self) {
        let number = self.0;
        tokio::spawn(async move { WATCH.end(number).await });
    }
}

/// `POST /api/watch`: rule 1.
pub async fn watch(headers: HeaderMap) -> Result<Sse<impl Stream<Item = Result<Event, Infallible>>>, Refusal> {
    own_agent(&headers)?;
    // How the home agent's runs stand, first.
    let first = if LINK.home().await { Item::Begin { by_delivery: false } } else { Item::End };
    let (number, mut items) = WATCH.begin(first).await;
    let events = async_stream::stream! {
        let _open = Watching(number);
        while let Some(item) = items.recv().await {
            if let Ok(data) = serde_json::to_string(&item) {
                yield Ok(Event::default().data(data));
            }
        }
    };
    Ok(Sse::new(events).keep_alive(KeepAlive::default()))
}

/// What `POST /api/deliver` takes.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Delivered {
    messages: Vec<Message>,
}

/// A delivery made, or the failure's refusal (rules 2 and 3).
async fn delivered(make: impl FnOnce(u64) -> Delivery) -> Result<Json<Value>, Refusal> {
    LINK.deliver(make).await.map(|()| Json(json!({}))).map_err(|failure| refused(StatusCode::BAD_GATEWAY, failure.kind(), failure.said()))
}

/// `POST /api/deliver`: rule 2.
pub async fn deliver(headers: HeaderMap, Json(body): Json<Delivered>) -> Result<Json<Value>, Refusal> {
    own_agent(&headers)?;
    if body.messages.is_empty() || body.messages.iter().any(|message| message.content.is_empty()) {
        return Err(refused(StatusCode::BAD_REQUEST, "content", "messages are needed, each with content"));
    }
    delivered(|id| Delivery::Chat { id, messages: body.messages }).await
}

/// `POST /api/decide`: rule 3.
pub async fn decide(headers: HeaderMap, Json(decision): Json<Decision>) -> Result<Json<Value>, Refusal> {
    own_agent(&headers)?;
    delivered(|id| Delivery::Decision { id, decision }).await
}

/// The open stream of deliveries, for as long as this lives.
struct Linked(u64);

impl Drop for Linked {
    fn drop(&mut self) {
        let number = self.0;
        tokio::spawn(async move {
            if LINK.close(number).await {
                WATCH.emit(Item::Disconnected).await;
            }
        });
    }
}

/// `POST /api/passport/messages`: rule 4.
pub async fn messages(headers: HeaderMap) -> Result<Sse<impl Stream<Item = Result<Event, Infallible>>>, Refusal> {
    passport(&headers)?;
    let (number, mut deliveries) = LINK.open().await;
    let events = async_stream::stream! {
        let _open = Linked(number);
        while let Some(delivery) = deliveries.recv().await {
            if let Ok(data) = serde_json::to_string(&delivery) {
                yield Ok(Event::default().data(data));
            }
        }
    };
    Ok(Sse::new(events).keep_alive(KeepAlive::default()))
}

/// What `POST /api/passport/outcome` takes.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Answered {
    id: u64,
    outcome: Outcome,
}

/// `POST /api/passport/outcome`: rule 5.
pub async fn outcome(headers: HeaderMap, Json(body): Json<Answered>) -> Result<Json<Value>, Refusal> {
    passport(&headers)?;
    if !LINK.answer(body.id, body.outcome).await {
        return Err(refused(StatusCode::NOT_FOUND, "not_waited", "no delivery of that id is waited for"));
    }
    Ok(Json(json!({})))
}

/// What `POST /api/passport/decided` takes.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Decided {
    link: u64,
    key: String,
    decisions: Option<Value>,
}

/// `POST /api/passport/decided`: rule 6.
pub async fn decided(headers: HeaderMap, Json(body): Json<Decided>) -> Result<Json<Value>, Refusal> {
    passport(&headers)?;
    if LINK.current(body.link).await {
        WATCH.emit(Item::Decided { key: body.key, decisions: body.decisions }).await;
    }
    Ok(Json(json!({})))
}

/// What `POST /api/passport/run` takes.
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case", deny_unknown_fields)]
pub enum Run {
    /// The home agent's run began.
    Begin { link: u64, by_delivery: bool },
    /// The home agent's run ended.
    End { link: u64 },
}

/// `POST /api/passport/run`: rule 7.
pub async fn run(headers: HeaderMap, Json(body): Json<Run>) -> Result<Json<Value>, Refusal> {
    passport(&headers)?;
    let (link, item) = match body {
        Run::Begin { link, by_delivery } => (link, Item::Begin { by_delivery }),
        Run::End { link } => (link, Item::End),
    };
    if LINK.ran(link, matches!(item, Item::Begin { .. })).await {
        WATCH.emit(item).await;
    }
    Ok(Json(json!({})))
}

/// `POST /api/passport/notifications`: rule 8.
pub async fn notifications(headers: HeaderMap) -> Result<Sse<impl Stream<Item = Result<Event, Infallible>>>, Refusal> {
    passport(&headers)?;
    let mut notices = scope::NOTICES.subscribe();
    let scope = scope::upstream().await.map_err(|error| refused(StatusCode::BAD_GATEWAY, "agent", &error.message))?;
    let mut ended = scope.ended.subscribe();
    let events = async_stream::stream! {
        loop {
            let notice = tokio::select! {
                notice = notices.recv() => notice,
                () = async { let _ = ended.wait_for(|ended| *ended).await; } => break,
            };
            match notice {
                Ok(notice) => yield Ok(Event::default().data(notice.to_string())),
                // Notifications missed: the lists are no longer known, so
                // the passport is told to read them again.
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                    yield Ok(Event::default().data(json!({ "method": "notifications/tools/list_changed" }).to_string()));
                    yield Ok(Event::default().data(json!({ "method": "notifications/resources/list_changed" }).to_string()));
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    };
    Ok(Sse::new(events).keep_alive(KeepAlive::default()))
}

/// An MCP answer, as rule 9 writes it.
fn answered<T: Serialize>(answer: Result<T, ErrorData>) -> Json<Value> {
    Json(match answer {
        Ok(result) => json!({ "result": result }),
        Err(error) => json!({ "error": error }),
    })
}

/// An id for one call or read, the gateway's own.
fn numbered(what: &str) -> String {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    format!("{what}{}", NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
}

/// A result, as MCP writes it, for the run.
fn written(result: &CallToolResult) -> Value {
    serde_json::to_value(result).unwrap_or(Value::Null)
}

/// An error, as a result, for the run.
fn failed(error: &ErrorData) -> Value {
    written(&CallToolResult::error(vec![ContentBlock::text(error.message.to_string())]))
}

/// `POST /api/passport/tools/list`: rule 9.
pub async fn list_tools(headers: HeaderMap) -> Result<Json<Value>, Refusal> {
    passport(&headers)?;
    Ok(answered(scope::list_tools().await))
}

/// `POST /api/passport/tools/call`: rule 9.
pub async fn call_tool(headers: HeaderMap, Json(params): Json<CallToolRequestParams>) -> Result<Json<Value>, Refusal> {
    passport(&headers)?;
    let call = numbered("call");
    let arguments = params.arguments.clone().unwrap_or_default();
    WATCH.emit(Item::ToolCall { call: call.clone(), name: params.name.to_string(), arguments: Value::Object(arguments) }).await;
    let called = scope::call_tool(params).await;
    WATCH.emit(Item::ToolResult { call, result: called.as_ref().map(written).unwrap_or_else(failed) }).await;
    Ok(answered(called))
}

/// `POST /api/passport/resources/list`: rule 9.
pub async fn list_resources(headers: HeaderMap) -> Result<Json<Value>, Refusal> {
    passport(&headers)?;
    Ok(answered(scope::list_resources().await))
}

/// What `POST /api/passport/resources/read` takes.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Read {
    uri: String,
}

/// `POST /api/passport/resources/read`: rule 9.
pub async fn read_resource(headers: HeaderMap, Json(body): Json<Read>) -> Result<Json<Value>, Refusal> {
    passport(&headers)?;
    let call = numbered("read");
    WATCH.emit(Item::ToolCall { call: call.clone(), name: "resources/read".to_string(), arguments: json!({ "uri": body.uri }) }).await;
    let read = scope::read_resource(body.uri).await;
    let result = match &read {
        Ok(read) => written(&CallToolResult::success(read.contents.iter().cloned().map(|contents| ContentBlock::Resource(EmbeddedResource::new(contents))).collect())),
        Err(error) => failed(error),
    };
    WATCH.emit(Item::ToolResult { call, result }).await;
    Ok(answered(read))
}

/// `POST /api/passport/send`: rule 10.
pub async fn send(headers: HeaderMap, Json(item): Json<Item>) -> Result<Json<Value>, Refusal> {
    passport(&headers)?;
    match &item {
        Item::Text { .. } | Item::Reasoning { .. } | Item::Refusal { .. } => {}
        Item::Image { data, mime_type } | Item::Audio { data, mime_type } if !data.is_empty() && !mime_type.is_empty() => {}
        Item::Image { .. } | Item::Audio { .. } => return Err(refused(StatusCode::BAD_REQUEST, "send", "`data` and `mime_type` are both required, and neither is empty")),
        _ => return Err(refused(StatusCode::BAD_REQUEST, "send", "only text, image, audio, reasoning and refusal are sent")),
    }
    WATCH.emit(item).await;
    Ok(Json(json!({})))
}

/// `POST /api/passport/whoami`: rule 11.
pub async fn whoami(headers: HeaderMap) -> Result<Json<Value>, Refusal> {
    passport(&headers)?;
    let unreached = |why: String| refused(StatusCode::BAD_GATEWAY, "civilization", &why);
    let own = registered()?.agent.reference();
    let handle = civilization::handle().await.map_err(unreached)?;
    let request = agents::get::client::request::Frame { agent: own, relay: None };
    let agent = match agents::get::client::execute::execute(&handle, &request).await {
        Ok(agents::get::server::response::Frame::Found(agents::list::server::response::Item::Agent(agent))) => agent,
        Ok(other) => return Err(unreached(format!("the civilization answered {}", serde_json::to_string(&other).unwrap_or_default()))),
        Err(error) => {
            civilization::forget().await;
            return Err(unreached(error.to_string()));
        }
    };
    let link = format!("diverge://agents/{}/{}/logs", agent.template, agent.index);
    Ok(Json(json!({ "name": agent.name, "template": agent.template, "index": agent.index, "link": link })))
}

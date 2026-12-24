//! The gateway's API, beneath `/api`.
//!
//! For the gateway's own agent alone, any other caller `403`:
//!
//! 1. `POST /api/watch`: everything the agent is told, as server-sent
//!    events, each one item as JSON, how the link stands first
//!    ([`watch`](crate::watch)).
//! 2. `POST /api/deliver`, `{"watch":…,"messages":[{"key":…,"content":[…]}]}`,
//!    and `POST /api/decide`, `{"watch":…,"decision":{…}}`: answered at
//!    once, `{"id":…}` while the passport is connected, `502`
//!    `not_connected` while it is not, `409` `stale_watch` where `watch` is
//!    not the open watch's number. What became of it comes on the watch, as
//!    an `outcome` of its id ([`link`](crate::link)). A chat of no messages,
//!    or a message with no content, is `400`.
//! 3. `POST /api/emitted`, `{"watch":…,"id":…,"emitted":…}`: the agent's
//!    acknowledgement of an emission; `409` `stale_watch` as above.
//!
//! For the passport, which comes as an account, any other caller `403`:
//!
//! 4. `POST /api/passport/messages`: the link, a stream of deliveries as
//!    server-sent events, its number first. While it is open, the
//!    passport is connected.
//! 5. `POST /api/passport/outcome`, `{"link":…,"id":…,"outcome":"accepted" |
//!    "not_delivered"}`; `POST /api/passport/echoed`,
//!    `{"link":…,"id":…,"going":…}`; `POST /api/passport/dropped`,
//!    `{"link":…,"id":…}`; `POST /api/passport/decided`,
//!    `{"link":…,"key":…,"decisions":{…} | null}`; and `POST
//!    /api/passport/run`, `{"link":…,"running":…}`: what the passport
//!    reports. A report by a link not open, of a delivery or a decision
//!    not waited for, changes nothing.
//! 6. `POST /api/passport/notifications`: the stream of the agent's MCP
//!    notifications, as server-sent events, each one notification as MCP
//!    writes it; it ends when the scope does ([`scope`](crate::scope)).
//! 7. `POST /api/passport/tools/list`, `/tools/call`, `/resources/list`,
//!    `/resources/read`: the agent's own MCP, answered `{"result":…}` or
//!    `{"error":…}` as MCP writes either. Nothing of them is told to the
//!    agent here: the passport emits the call and its result itself.
//! 8. `POST /api/passport/emit`, `{"link":…,"item":{…}}`, the item one of
//!    `tool_call`, `tool_result`, `text`, `image`, `audio`, `reasoning`,
//!    `refusal`, written as a [`Content`]: handed to the agent, and
//!    answered at once, `{"id":…}`; `502` `not_emitted` where no watch
//!    takes it, `502` `not_connected` where the link is not the open one,
//!    `409` `busy` while another is outstanding. `POST
//!    /api/passport/emission`, `{"link":…,"id":…}`: answered once the agent
//!    acknowledges it, `{}` where it was emitted, `502` `not_emitted` where
//!    it was not; once for each emission.
//! 9. `POST /api/passport/whoami`: the agent's name, template, index and
//!    a link to its log.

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
use rmcp::model::CallToolRequestParams;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::link::{Delivery, Link, NotEmitted, Outcome, Stale};
use crate::watch::{Content, Watch};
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

/// Rules 1 and 2: the caller is the gateway's own agent.
fn own_agent(headers: &HeaderMap) -> Result<(), Refusal> {
    caller::own_agent(headers, &registered()?.agent).map_err(|why| refused(StatusCode::FORBIDDEN, "forbidden", &why))
}

/// Rules 3 to 8: the caller is an account, as the passport comes.
fn passport(headers: &HeaderMap) -> Result<(), Refusal> {
    registered()?;
    caller::passport(headers).map_err(|why| refused(StatusCode::FORBIDDEN, "forbidden", &why))
}

/// The open watch, for as long as this lives.
struct Watching(u64);

impl Drop for Watching {
    fn drop(&mut self) {
        let number = self.0;
        tokio::spawn(async move { LINK.unwatch(number, &WATCH).await });
    }
}

/// `POST /api/watch`: rule 1.
pub async fn watch(headers: HeaderMap) -> Result<Sse<impl Stream<Item = Result<Event, Infallible>>>, Refusal> {
    own_agent(&headers)?;
    let (number, mut items) = LINK.watch(&WATCH).await;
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
    watch: u64,
    messages: Vec<Message>,
}

/// What `POST /api/decide` takes.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Decide {
    watch: u64,
    decision: Decision,
}

/// Rule 2: a request by a watch no longer open.
fn stale(why: Stale) -> Refusal {
    match why {
        Stale::NotConnected => refused(StatusCode::BAD_GATEWAY, "not_connected", "the citizen's passport is not connected"),
        Stale::Watch => refused(StatusCode::CONFLICT, "stale_watch", "the watch this was asked by is no longer the open one"),
    }
}

/// Rule 2: a delivery made, its id; or refused at once.
async fn delivered(by: u64, make: impl FnOnce(u64) -> Delivery) -> Result<Json<Value>, Refusal> {
    let id = LINK.deliver(by, &WATCH, make).await.map_err(stale)?;
    Ok(Json(json!({ "id": id })))
}

/// `POST /api/deliver`: rule 2.
pub async fn deliver(headers: HeaderMap, Json(body): Json<Delivered>) -> Result<Json<Value>, Refusal> {
    own_agent(&headers)?;
    if body.messages.is_empty() || body.messages.iter().any(|message| message.content.is_empty()) {
        return Err(refused(StatusCode::BAD_REQUEST, "content", "messages are needed, each with content"));
    }
    delivered(body.watch, |id| Delivery::Chat { id, messages: body.messages }).await
}

/// `POST /api/decide`: rule 2.
pub async fn decide(headers: HeaderMap, Json(body): Json<Decide>) -> Result<Json<Value>, Refusal> {
    own_agent(&headers)?;
    let decision = body.decision;
    delivered(body.watch, |id| Delivery::Decision { id, decision }).await
}

/// What `POST /api/emitted` takes.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Emitted {
    watch: u64,
    id: u64,
    emitted: bool,
}

/// `POST /api/emitted`: rule 3.
pub async fn emitted(headers: HeaderMap, Json(body): Json<Emitted>) -> Result<Json<Value>, Refusal> {
    own_agent(&headers)?;
    LINK.emitted(body.watch, body.id, body.emitted, &WATCH).await.map_err(stale)?;
    Ok(Json(json!({})))
}

/// The open link, for as long as this lives.
struct Linked(u64);

impl Drop for Linked {
    fn drop(&mut self) {
        let number = self.0;
        tokio::spawn(async move { LINK.close(number, &WATCH).await });
    }
}

/// `POST /api/passport/messages`: rule 3.
pub async fn messages(headers: HeaderMap) -> Result<Sse<impl Stream<Item = Result<Event, Infallible>>>, Refusal> {
    passport(&headers)?;
    let (number, mut deliveries) = LINK.open(&WATCH).await;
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
    link: u64,
    id: u64,
    outcome: Outcome,
}

/// `POST /api/passport/outcome`: rule 4.
pub async fn outcome(headers: HeaderMap, Json(body): Json<Answered>) -> Result<Json<Value>, Refusal> {
    passport(&headers)?;
    LINK.outcome(body.link, body.id, body.outcome, &WATCH).await;
    Ok(Json(json!({})))
}

/// What `POST /api/passport/echoed` takes.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Echoed {
    link: u64,
    id: u64,
    going: bool,
}

/// `POST /api/passport/echoed`: rule 4.
pub async fn echoed(headers: HeaderMap, Json(body): Json<Echoed>) -> Result<Json<Value>, Refusal> {
    passport(&headers)?;
    LINK.echoed(body.link, body.id, body.going, &WATCH).await;
    Ok(Json(json!({})))
}

/// What `POST /api/passport/dropped` takes.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Dropped {
    link: u64,
    id: u64,
}

/// `POST /api/passport/dropped`: rule 4.
pub async fn dropped(headers: HeaderMap, Json(body): Json<Dropped>) -> Result<Json<Value>, Refusal> {
    passport(&headers)?;
    LINK.dropped(body.link, body.id, &WATCH).await;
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

/// `POST /api/passport/decided`: rule 4.
pub async fn decided(headers: HeaderMap, Json(body): Json<Decided>) -> Result<Json<Value>, Refusal> {
    passport(&headers)?;
    LINK.decided(body.link, body.key, body.decisions, &WATCH).await;
    Ok(Json(json!({})))
}

/// What `POST /api/passport/run` takes.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ran {
    link: u64,
    running: bool,
}

/// `POST /api/passport/run`: rule 4.
pub async fn run(headers: HeaderMap, Json(body): Json<Ran>) -> Result<Json<Value>, Refusal> {
    passport(&headers)?;
    LINK.ran(body.link, body.running, &WATCH).await;
    Ok(Json(json!({})))
}

/// `POST /api/passport/notifications`: rule 5.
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

/// An MCP answer, as rule 6 writes it.
fn answered<T: Serialize>(answer: Result<T, ErrorData>) -> Json<Value> {
    Json(match answer {
        Ok(result) => json!({ "result": result }),
        Err(error) => json!({ "error": error }),
    })
}

/// `POST /api/passport/tools/list`: rule 6.
pub async fn list_tools(headers: HeaderMap) -> Result<Json<Value>, Refusal> {
    passport(&headers)?;
    Ok(answered(scope::list_tools().await))
}

/// `POST /api/passport/tools/call`: rule 6.
pub async fn call_tool(headers: HeaderMap, Json(params): Json<CallToolRequestParams>) -> Result<Json<Value>, Refusal> {
    passport(&headers)?;
    Ok(answered(scope::call_tool(params).await))
}

/// `POST /api/passport/resources/list`: rule 6.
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

/// `POST /api/passport/resources/read`: rule 6.
pub async fn read_resource(headers: HeaderMap, Json(body): Json<Read>) -> Result<Json<Value>, Refusal> {
    passport(&headers)?;
    Ok(answered(scope::read_resource(body.uri).await))
}

/// What `POST /api/passport/emit` takes.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Emit {
    link: u64,
    item: Content,
}

/// `POST /api/passport/emit`: rule 8.
pub async fn emit(headers: HeaderMap, Json(body): Json<Emit>) -> Result<Json<Value>, Refusal> {
    passport(&headers)?;
    if let Content::Image { data, mime_type } | Content::Audio { data, mime_type } = &body.item
        && (data.is_empty() || mime_type.is_empty())
    {
        return Err(refused(StatusCode::BAD_REQUEST, "content", "`data` and `mime_type` are both required, and neither is empty"));
    }
    let id = LINK.emit(body.link, body.item, &WATCH).await.map_err(not_emitted)?;
    Ok(Json(json!({ "id": id })))
}

/// Rule 8: an emission refused.
fn not_emitted(why: NotEmitted) -> Refusal {
    match why {
        NotEmitted::NotConnected => refused(StatusCode::BAD_GATEWAY, "not_connected", "the link is not the open one"),
        NotEmitted::Busy => refused(StatusCode::CONFLICT, "busy", "another emission is outstanding"),
        NotEmitted::Unwatched => refused(StatusCode::BAD_GATEWAY, "not_emitted", "the citizen's run did not emit it"),
        NotEmitted::Unknown => refused(StatusCode::NOT_FOUND, "unknown", "no emission of that id is waited for"),
    }
}

/// What `POST /api/passport/emission` takes.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Emission {
    link: u64,
    id: u64,
}

/// `POST /api/passport/emission`: rule 8.
pub async fn emission(headers: HeaderMap, Json(body): Json<Emission>) -> Result<Json<Value>, Refusal> {
    passport(&headers)?;
    let answered = LINK.emission(body.link, body.id).await.map_err(not_emitted)?;
    match answered.await {
        Ok(true) => Ok(Json(json!({}))),
        _ => Err(not_emitted(NotEmitted::Unwatched)),
    }
}

/// `POST /api/passport/whoami`: rule 8.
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

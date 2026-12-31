//! The gateway's API, beneath `/api`, for a person's own account: the
//! URL the outside agent reaches its MCP server at, and the key it
//! reaches it with.
//!
//! The rules:
//!
//! 1. `GET /api/url` and `GET /api/key` are a person's own account's
//!    alone: any other caller, the public among them, is `403`.
//! 2. `/api/url` answers `{"url":"<the API's public URL>/mcp"}`. The
//!    public URL is read from the civilization at each request, never kept, so
//!    it is the one open now. Where it cannot be read, or the exposure is
//!    closed, it is `503`, with why.
//! 3. `/api/key` answers `{"key":…}`.
//!
//! And for the gateway's own agent alone, any other caller `403`:
//!
//! 4. `POST /api/watch` is the stream of [`Item`]s for its runs, as
//!    server-sent events, each one item as JSON ([`watch`](crate::watch)).
//! 5. `POST /api/enqueue`, `{"messages":[{"key":…,"content":[…]}]}`,
//!    hands the gateway the messages the agent was sent. None, or one
//!    with no content, is `400`. It answers `{"epoch":…}`: an `idle`
//!    of a lower number was sent before these arrived.

use std::convert::Infallible;
use std::time::Duration;

use axum::Json;
use axum::http::{HeaderMap, StatusCode};
use axum::response::sse::{Event, KeepAlive, Sse};
use diverge_sdk::container_proxy::inside::agent::run::request::Message;
use futures_util::Stream;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::state::{self, INBOX, STORE};
use crate::watch::Watch;
use crate::{caller, own, register};

/// A refusal: its status, and a body of its kind and why.
pub type Refusal = (StatusCode, Json<Value>);

/// A refusal, with its kind and why.
pub fn refused(status: StatusCode, kind: &str, error: &str) -> Refusal {
    (status, Json(json!({ "kind": kind, "error": error })))
}

/// The registration, or `409` before it.
pub fn registered() -> Result<&'static register::Registered, Refusal> {
    register::registered().ok_or_else(|| refused(StatusCode::CONFLICT, "unregistered", "the gateway is not registered"))
}

/// Rule 1.
fn person(headers: &HeaderMap) -> Result<(), Refusal> {
    caller::person(headers).map_err(|why| refused(StatusCode::FORBIDDEN, "forbidden", &why))
}

/// `GET /api/url`: rules 1 and 2.
pub async fn url(headers: HeaderMap) -> Result<Json<Value>, Refusal> {
    person(&headers)?;
    let address = own::address(registered()?).await.map_err(|fault| refused(StatusCode::SERVICE_UNAVAILABLE, "url", &fault.to_string()))?;
    Ok(Json(json!({ "url": format!("{address}/mcp") })))
}

/// `GET /api/key`: rules 1 and 3.
pub async fn key(headers: HeaderMap) -> Result<Json<Value>, Refusal> {
    person(&headers)?;
    let key = STORE.key().await.map_err(|why| refused(StatusCode::SERVICE_UNAVAILABLE, "store", &why))?;
    Ok(Json(json!({ "key": key })))
}

/// Rules 4 and 5: the caller is the gateway's own agent.
fn own_agent(headers: &HeaderMap) -> Result<(), Refusal> {
    caller::own_agent(headers, &registered()?.agent).map_err(|why| refused(StatusCode::FORBIDDEN, "forbidden", &why))
}

/// The open watch, for as long as this lives.
struct Open(&'static Watch, u64);

impl Drop for Open {
    fn drop(&mut self) {
        self.0.end(self.1);
    }
}

/// How often the watch looks whether the outside agent is idle.
const LOOK: Duration = Duration::from_secs(1);

/// `POST /api/watch`: rule 4.
pub async fn watch(headers: HeaderMap) -> Result<Sse<impl Stream<Item = Result<Event, Infallible>>>, Refusal> {
    own_agent(&headers)?;
    let watch = state::watch().await;
    let (number, mut items) = watch.begin();
    let events = async_stream::stream! {
        let _open = Open(watch, number);
        let mut look = tokio::time::interval(LOOK);
        look.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            let item = tokio::select! {
                item = items.recv() => match item {
                    Some(item) => item,
                    // A newer watch ended this one.
                    None => break,
                },
                _ = look.tick() => match watch.idle(number) {
                    Some(idle) => idle,
                    None => continue,
                },
            };
            if let Ok(data) = serde_json::to_string(&item) {
                yield Ok(Event::default().data(data));
            }
        }
    };
    Ok(Sse::new(events).keep_alive(KeepAlive::default()))
}

/// What `POST /api/enqueue` takes.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Enqueued {
    messages: Vec<Message>,
}

/// `POST /api/enqueue`: rule 5.
pub async fn enqueue(headers: HeaderMap, Json(enqueued): Json<Enqueued>) -> Result<Json<Value>, Refusal> {
    own_agent(&headers)?;
    if enqueued.messages.is_empty() || enqueued.messages.iter().any(|message| message.content.is_empty()) {
        return Err(refused(StatusCode::BAD_REQUEST, "content", "messages are needed, each with content"));
    }
    let watch = state::watch().await;
    let busy = watch.busy();
    INBOX.enqueue(enqueued.messages.into_iter().map(|message| (message.key, message.content)).collect()).await.map_err(|why| refused(StatusCode::SERVICE_UNAVAILABLE, "store", &why))?;
    drop(busy);
    Ok(Json(json!({ "epoch": watch.touch() })))
}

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
//!    it is the one open now. While the exposure is closed it is `503`,
//!    with the civilization's reason.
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
use diverge_sdk::civilization::endpoints::tools;
use diverge_sdk::civilization::expose::Door;
use futures_util::Stream;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::state::{INBOX, STORE, WATCH};
use crate::{caller, civilization, register};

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

/// The API's public URL as the civilization has it open now, with no `/` at
/// its end; or why there is none.
pub async fn address() -> Result<String, Refusal> {
    let unreached = |why: String| refused(StatusCode::SERVICE_UNAVAILABLE, "civilization", &why);
    let own = registered()?.own.clone();
    let handle = civilization::handle().await.map_err(unreached)?;
    let request = tools::get::client::request::Frame { tool: own, arguments: false, relay: None };
    let found = match tools::get::client::execute::execute(&handle, &request).await {
        Ok(tools::get::server::response::Frame::Found(found)) => found,
        Ok(other) => return Err(unreached(format!("the civilization answered the gateway's own record with {}", serde_json::to_string(&other).unwrap_or_default()))),
        Err(error) => {
            civilization::forget().await;
            return Err(unreached(error.to_string()));
        }
    };
    let Some(exposure) = found.exposures.into_iter().find(|exposure| exposure.door == Door::Api) else {
        return Err(refused(StatusCode::SERVICE_UNAVAILABLE, "unexposed", "the gateway's API is not exposed: its template names no exposure"));
    };
    match exposure.url {
        Some(url) => Ok(url.trim_end_matches('/').to_string()),
        None => Err(refused(StatusCode::SERVICE_UNAVAILABLE, "closed", exposure.closed.as_deref().unwrap_or("the exposure is closed"))),
    }
}

/// `GET /api/url`: rules 1 and 2.
pub async fn url(headers: HeaderMap) -> Result<Json<Value>, Refusal> {
    person(&headers)?;
    Ok(Json(json!({ "url": format!("{}/mcp", address().await?) })))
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
struct Open(u64);

impl Drop for Open {
    fn drop(&mut self) {
        WATCH.end(self.0);
    }
}

/// How often the watch looks whether the outside agent is idle.
const LOOK: Duration = Duration::from_secs(1);

/// `POST /api/watch`: rule 4.
pub async fn watch(headers: HeaderMap) -> Result<Sse<impl Stream<Item = Result<Event, Infallible>>>, Refusal> {
    own_agent(&headers)?;
    let (number, mut items) = WATCH.begin();
    let events = async_stream::stream! {
        let _open = Open(number);
        let mut look = tokio::time::interval(LOOK);
        look.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            let item = tokio::select! {
                item = items.recv() => match item {
                    Some(item) => item,
                    // A newer watch ended this one.
                    None => break,
                },
                _ = look.tick() => match WATCH.idle(number) {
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
    let busy = WATCH.busy();
    INBOX.enqueue(enqueued.messages.into_iter().map(|message| (message.key, message.content)).collect()).await.map_err(|why| refused(StatusCode::SERVICE_UNAVAILABLE, "store", &why))?;
    drop(busy);
    Ok(Json(json!({ "epoch": WATCH.touch() })))
}

//! `POST /run` and `POST /enqueue`: a run is the home agent's run, as
//! the gateway carries it here, and an enqueue a message delivered into
//! it.
//!
//! The rules:
//!
//! 1. A run while another is open is `409`, `busy`.
//! 2. **A chat run delivers its messages before it is answered**: the
//!    gateway carries them to the passport, which messages the home agent
//!    with them. A delivery that fails is the run's `502`, its kind one of
//!    `not_connected`, `not_carried` and `not_delivered`; a gateway not
//!    reached, `gateway`.
//! 3. **A structured decision** is `400`, `content`, where the agent's
//!    `structured_decisions` is `false`. Otherwise it is delivered as a
//!    chat run's messages are, its run begins with the decision itself,
//!    and its answer comes when the home agent gives it
//!    ([`convert`](crate::convert)). The home agent's run ending without
//!    one is fatal.
//! 4. A run of the agent's own begins with what the watch held
//!    ([`pump`](crate::pump)).
//! 5. Otherwise the run is `200`, server-sent events: a chat run's
//!    messages first, as their user parts, each under its key, so each
//!    is credited to its sender; then what the watch says, in its order.
//! 6. **The run ends when the home agent's run does**, when the watch
//!    ends, or after a fatal chunk.
//! 7. A comment goes out on the stream when it is quiet, so the
//!    connection is never idle for long; the proxy reads only data.
//! 8. An enqueue goes into the open run: its user parts are put into the
//!    run, then it is delivered as rule 2 or 3 says, `204`. With no run
//!    open it is `409`, `closed`, and nothing is delivered, so the proxy
//!    starts the next run on it.

use std::convert::Infallible;

use axum::Json;
use axum::http::StatusCode;
use axum::response::sse::{Event, KeepAlive, Sse};
use diverge_sdk::container_proxy::inside::agent::enqueue;
use diverge_sdk::container_proxy::inside::agent::run;
use diverge_sdk::container_proxy::inside::agent::run::request::Message;
use diverge_sdk::provider::endpoints::containers::agents::run::server::response::{AgenticLoopChunk, UserStructuredDecisionsChunk, user_parts};
use diverge_sdk::shared::containers::structured_decisions::Decision;
use futures_util::Stream;
use serde_json::{Value, json};

use crate::pump::{self, Handed};
use crate::register;
use crate::tool::{self, Refused};

/// A refusal: the status, and a JSON reason.
type Refusal = (StatusCode, Json<Value>);

/// Rule 2: the run's refusal for the gateway's. The gateway's failures
/// of delivery are said as they are, and no more.
fn refusal(refused: Refused) -> Refusal {
    match refused {
        Refused::Unregistered => (StatusCode::CONFLICT, Json(json!({ "kind": "unregistered", "error": "the agent is not registered" }))),
        Refused::Answered(_, reason) if matches!(reason.get("kind").and_then(Value::as_str), Some("not_connected" | "not_carried" | "not_delivered")) => (StatusCode::BAD_GATEWAY, Json(reason)),
        Refused::Answered(status, reason) => (StatusCode::BAD_GATEWAY, Json(json!({ "kind": "gateway", "status": status, "reason": reason }))),
        Refused::Unreached(why) => (StatusCode::BAD_GATEWAY, Json(json!({ "kind": "gateway", "reason": { "error": why } }))),
    }
}

/// Rule 3.
fn no_decisions() -> Refusal {
    (StatusCode::BAD_REQUEST, Json(json!({ "kind": "content", "error": "this Federated Citizen takes no structured decisions" })))
}

/// One chunk, as the event it is sent as.
fn event(chunk: &AgenticLoopChunk) -> Result<Event, Infallible> {
    Ok(Event::default().data(serde_json::to_string(chunk).unwrap_or_default()))
}

/// Rule 5: the user parts of `messages`, each under its key.
pub fn parts(messages: &[Message]) -> Vec<AgenticLoopChunk> {
    messages.iter().flat_map(|message| user_parts(&message.key, message.content.clone())).collect()
}

/// Rule 3: the decision itself, as the run begins with it.
fn asked(decision: &Decision) -> AgenticLoopChunk {
    AgenticLoopChunk::UserStructuredDecisions(UserStructuredDecisionsChunk { r#type: Default::default(), decision: decision.clone(), meta: None })
}

/// Rules 1 to 7.
pub async fn run(Json(request): Json<run::request::Request>) -> Result<Sse<impl Stream<Item = Result<Event, Infallible>>>, Refusal> {
    let busy = || (StatusCode::CONFLICT, Json(json!({ "kind": "busy", "error": "a run is open" })));
    let (mut handed, first) = match request {
        run::request::Request::Chat { messages } => {
            let handed = pump::begin(false).await.ok_or_else(busy)?;
            // Rule 2.
            tool::deliver(&messages).await.map_err(refusal)?;
            (handed, parts(&messages))
        }
        run::request::Request::StructuredDecisions(decision) => {
            // Rule 3.
            if !register::structured_decisions() {
                return Err(no_decisions());
            }
            let handed = pump::begin(false).await.ok_or_else(busy)?;
            tool::decide(&decision).await.map_err(refusal)?;
            (handed, vec![asked(&decision)])
        }
        // Rule 4.
        run::request::Request::Autonomous => (pump::begin(true).await.ok_or_else(busy)?, Vec::new()),
    };
    // Rule 5.
    let events = async_stream::stream! {
        for chunk in &first {
            yield event(chunk);
        }
        // Rule 6.
        while let Some(next) = handed.next().await {
            match next {
                Handed::Chunks(chunks) => {
                    for chunk in &chunks {
                        yield event(chunk);
                    }
                }
                Handed::Fatal(chunk) => {
                    yield event(&chunk);
                    break;
                }
                Handed::Ended => break,
            }
        }
        // Over, so that the next run may begin at once, and what it did
        // not read is held again.
        drop(handed);
    };
    Ok(Sse::new(events).keep_alive(KeepAlive::default()))
}

/// Rule 8.
pub async fn enqueue(Json(request): Json<enqueue::request::Request>) -> Result<StatusCode, Refusal> {
    let closed = || (StatusCode::CONFLICT, Json(json!({ "kind": "closed", "error": "no run is open" })));
    match request {
        enqueue::request::Request::Chat { messages } => {
            if !pump::push(parts(&messages)).await {
                return Err(closed());
            }
            tool::deliver(&messages).await.map_err(refusal)?;
        }
        enqueue::request::Request::StructuredDecisions(decision) => {
            if !register::structured_decisions() {
                return Err(no_decisions());
            }
            if !pump::push(vec![asked(&decision)]).await {
                return Err(closed());
            }
            tool::decide(&decision).await.map_err(refusal)?;
        }
    }
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rmcp::model::ContentBlock;

    #[test]
    fn each_message_is_its_parts_under_its_key() {
        let messages = vec![Message { key: "k1".into(), content: vec![ContentBlock::text("one"), ContentBlock::text("two")] }, Message { key: "k2".into(), content: vec![ContentBlock::text("three")] }];
        let written: Vec<Value> = parts(&messages).iter().map(|chunk| serde_json::to_value(chunk).unwrap()).collect();
        assert_eq!(written.len(), 3);
        assert_eq!(written[0], json!({ "type": "user_text_content", "key": "k1", "text": "one" }));
        assert_eq!(written[2]["key"], "k2");
    }

    #[test]
    fn the_gateways_failures_are_said_as_they_are() {
        let (status, Json(body)) = refusal(Refused::Answered(502, json!({ "kind": "not_connected", "error": "the citizen's passport is not connected" })));
        assert_eq!(status, StatusCode::BAD_GATEWAY);
        assert_eq!(body["kind"], "not_connected");
        let (_, Json(body)) = refusal(Refused::Answered(500, json!({ "kind": "other" })));
        assert_eq!(body["kind"], "gateway");
    }
}

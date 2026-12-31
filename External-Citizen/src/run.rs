//! `POST /run` and `POST /enqueue`: a run is the outside agent at work,
//! as its gateway sees it, and an enqueue a message handed to it.
//!
//! The rules:
//!
//! 1. A structured decision is `400`, `content`. A chat run, and a run
//!    of the agent's own, are each one run, the same but for the
//!    messages a chat run brings. A run while another is open is `409`,
//!    `busy`.
//! 2. A chat run hands its messages to the gateway before it is
//!    answered; a gateway that refuses them, or is not reached, is the
//!    run's `502`, with why.
//! 3. Otherwise the run is `200`, server-sent events: a chat run's
//!    messages first, as their user parts, each under its key, so each
//!    is credited to its sender; then each item of the watch
//!    ([`pump`](crate::pump)) as the chunks it is
//!    ([`convert`](crate::convert)), in the watch's order.
//! 4. The run ends at the first `idle` that is not from before its
//!    latest messages, or when the watch ends. Where the agent's
//!    authorizer refuses the watch, the run ends in a fatal notification
//!    that says so.
//! 5. A comment goes out on the stream when it is quiet, so the
//!    connection is never idle for long; the proxy reads only data.
//! 6. An enqueue goes into the open run: its user parts are put into the
//!    run, then its messages are handed to the gateway. With no run
//!    open it is `409`, `closed`, and nothing is handed over, so the
//!    proxy starts the next run on it. A gateway that refuses it is
//!    `502`.

use std::convert::Infallible;

use axum::Json;
use axum::http::StatusCode;
use axum::response::sse::{Event, KeepAlive, Sse};
use diverge_sdk::container_proxy::inside::agent::enqueue;
use diverge_sdk::container_proxy::inside::agent::run;
use diverge_sdk::container_proxy::inside::agent::run::request::Message;
use diverge_sdk::provider::endpoints::containers::agents::run::server::response::{AgenticLoopChunk, user_parts};
use futures_util::Stream;
use serde_json::{Value, json};

use crate::convert::{Converted, notification};
use crate::pump::{self, Handed};
use crate::tool::{self, Refused};

/// A refusal: the status, and a JSON reason.
type Refusal = (StatusCode, Json<Value>);

/// Rules 2 and 6: the run's refusal for the gateway's.
fn refusal(refused: Refused) -> Refusal {
    match refused {
        Refused::Unregistered => (StatusCode::CONFLICT, Json(json!({ "kind": "unregistered", "error": "the agent is not registered" }))),
        Refused::Answered(status, reason) => (StatusCode::BAD_GATEWAY, Json(json!({ "kind": "gateway", "status": status, "reason": reason }))),
        Refused::Unauthorized(why) => (StatusCode::BAD_GATEWAY, Json(json!({ "kind": "unauthorized", "error": why }))),
        Refused::Undecided(why) | Refused::Unreached(why) => (StatusCode::BAD_GATEWAY, Json(json!({ "kind": "gateway", "reason": { "error": why } }))),
    }
}

/// One chunk, as the event it is sent as.
fn event(chunk: &AgenticLoopChunk) -> Result<Event, Infallible> {
    Ok(Event::default().data(serde_json::to_string(chunk).unwrap_or_default()))
}

/// Rule 3: the user parts of `messages`, each under its key.
pub fn parts(messages: &[Message]) -> Vec<AgenticLoopChunk> {
    messages.iter().flat_map(|message| user_parts(&message.key, message.content.clone())).collect()
}

/// Rules 1 to 5.
pub async fn run(Json(request): Json<run::request::Request>) -> Result<Sse<impl Stream<Item = Result<Event, Infallible>>>, Refusal> {
    let busy = || (StatusCode::CONFLICT, Json(json!({ "kind": "busy", "error": "a run is open" })));
    // Rule 1.
    let (mut handed, first) = match request {
        run::request::Request::Chat { messages } => {
            let handed = pump::begin(false).await.ok_or_else(busy)?;
            pump::messaged();
            // Rule 2.
            pump::enqueued(tool::enqueue(&messages).await.map_err(refusal)?);
            (handed, parts(&messages))
        }
        run::request::Request::Autonomous => (pump::begin(true).await.ok_or_else(busy)?, Vec::new()),
        run::request::Request::StructuredDecisions(_) => return Err((StatusCode::BAD_REQUEST, Json(json!({ "kind": "content", "error": "structured decisions are not supported by this agent" })))),
    };
    // Rule 3.
    let events = async_stream::stream! {
        for chunk in &first {
            yield event(chunk);
        }
        while let Some(next) = handed.next().await {
            match next {
                Handed::Item(Converted::Chunks(chunks)) => {
                    for chunk in &chunks {
                        yield event(chunk);
                    }
                }
                // Rule 4.
                Handed::Item(Converted::Idle(epoch)) if pump::fresh(epoch) => break,
                Handed::Item(Converted::Idle(_)) => {}
                Handed::Unauthorized(why) => {
                    yield event(&notification(json!({ "kind": "unauthorized", "error": why }), true));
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

/// Rule 6.
pub async fn enqueue(Json(request): Json<enqueue::request::Request>) -> Result<StatusCode, Refusal> {
    let messages = match request {
        enqueue::request::Request::Chat { messages } => messages,
        enqueue::request::Request::StructuredDecisions(_) => return Err((StatusCode::BAD_REQUEST, Json(json!({ "kind": "content", "error": "this agent takes no structured decisions" })))),
    };
    if !pump::push(parts(&messages)).await {
        return Err((StatusCode::CONFLICT, Json(json!({ "kind": "closed", "error": "no run is open" }))));
    }
    pump::enqueued(tool::enqueue(&messages).await.map_err(refusal)?);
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
        assert_eq!(written[1]["key"], "k1");
        assert_eq!(written[2], json!({ "type": "user_text_content", "key": "k2", "text": "three" }));
    }
}

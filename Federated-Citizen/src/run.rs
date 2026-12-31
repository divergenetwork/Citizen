//! `POST /run` and `POST /enqueue`: a run is the home agent's run, as
//! the gateway carries it here, and an enqueue a message delivered into
//! it. What a run may be, and when it ends, is [`pump`](crate::pump)'s.
//!
//! The rules:
//!
//! 1. A run while another is open is `409`, `busy`. A chat run or a
//!    decision run while the passport is not connected is `502`,
//!    `not_connected`, at once; or `unauthorized`, with what the agent's
//!    authorizer said, where it refused the agent its gateway.
//! 2. **A chat run is answered only once the home agent's program has
//!    accepted its messages**: they are delivered, and the run waits for
//!    what became of them. `accepted` opens the run; `not_carried` and
//!    `not_delivered` are its `502`, of that kind; a gateway not reached,
//!    `gateway`.
//! 3. **A structured decision** is `400`, `content`, where the agent's
//!    `structured_decisions` is `false`. Otherwise it is delivered as a
//!    chat run's messages are, and its run begins with the decision itself
//!    and ends with the home agent's answer.
//! 4. A run of the agent's own begins with what was held.
//! 5. A run is `200`, server-sent events: what it is handed, in order,
//!    until it ends. A chat run's messages, as their user parts, each under
//!    its key, so each is credited to its sender, and a decision run's
//!    decision, are handed to it once the home agent's log shows them
//!    landed ([`pump`](crate::pump)). An emission is acknowledged in the step that
//!    sends it on, so one the stream never sends is never acknowledged as
//!    emitted ([`pump`](crate::pump)).
//! 6. A comment goes out on the stream when it is quiet, so the
//!    connection is never idle for long; the proxy reads only data.
//! 7. An enqueue is delivered as rules 2 and 3 say, and answered `204`
//!    once accepted; its parts, or its decision, are put into the open run
//!    once the home agent's log shows them landed. With no run open that takes it, it is `409`, `closed`,
//!    and nothing is delivered, so the proxy starts the next run on it.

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

use crate::convert::Delivery;
use crate::pump::{self, Handed, Refused, Shown, Taken};
use crate::register;
use crate::tool;

/// A refusal: the status, and a JSON reason.
type Refusal = (StatusCode, Json<Value>);

/// Rule 2: the gateway not reached, or refusing.
fn unreached(refused: tool::Refused) -> Refusal {
    match refused {
        tool::Refused::Unregistered => (StatusCode::CONFLICT, Json(json!({ "kind": "unregistered", "error": "the agent is not registered" }))),
        tool::Refused::Answered(_, reason) if matches!(reason.get("kind").and_then(Value::as_str), Some("not_connected" | "stale_watch")) => {
            (StatusCode::BAD_GATEWAY, Json(json!({ "kind": "not_connected", "error": "the citizen's passport is not connected" })))
        }
        tool::Refused::Answered(status, reason) => (StatusCode::BAD_GATEWAY, Json(json!({ "kind": "gateway", "status": status, "reason": reason }))),
        tool::Refused::Unauthorized(why) => unauthorized(&why),
        tool::Refused::Undecided(why) | tool::Refused::Unreached(why) => (StatusCode::BAD_GATEWAY, Json(json!({ "kind": "gateway", "reason": { "error": why } }))),
    }
}

/// The agent's authorizer refused it its gateway, in these words.
fn unauthorized(why: &str) -> Refusal {
    (StatusCode::BAD_GATEWAY, Json(json!({ "kind": "unauthorized", "error": why })))
}

/// Rule 1, for a run begun by a message or a decision.
async fn not_opened(refused: Refused) -> Refusal {
    if refused == Refused::NotConnected
        && let Some(why) = pump::refusal().await
    {
        return unauthorized(&why);
    }
    not_begun(refused)
}

/// Rule 1.
fn not_begun(refused: Refused) -> Refusal {
    match refused {
        Refused::Busy => (StatusCode::CONFLICT, Json(json!({ "kind": "busy", "error": "a run is open" }))),
        Refused::NotConnected => (StatusCode::BAD_GATEWAY, Json(json!({ "kind": "not_connected", "error": "the citizen's passport is not connected" }))),
    }
}

/// Rule 2: a delivery that did not reach the home agent.
fn failed(kind: &str) -> Refusal {
    let error = match kind {
        "not_carried" => "the message did not reach the citizen's passport",
        _ => "the citizen's passport could not deliver the message",
    };
    (StatusCode::BAD_GATEWAY, Json(json!({ "kind": kind, "error": error })))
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

/// Rule 5: the decision itself, as its run begins with it.
fn asked(decision: &Decision) -> AgenticLoopChunk {
    AgenticLoopChunk::UserStructuredDecisions(UserStructuredDecisionsChunk { r#type: Default::default(), decision: decision.clone(), meta: None })
}

/// Rule 2: the outcome of the delivery of the id, made in the generation,
/// waited for; a refusal where the home agent's program did not accept it.
async fn reached(id: u64, generation: u64) -> Result<Delivery, Refusal> {
    let outcome = pump::outcome(id, generation).await;
    match outcome.failure() {
        Some(kind) => Err(failed(kind)),
        None => Ok(outcome),
    }
}

/// Rules 5 and 6: the run's stream.
fn stream(mut taken: Taken) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let events = async_stream::stream! {
        while let Some(next) = taken.next().await {
            match next {
                Handed::Chunks(chunks) => {
                    for chunk in &chunks {
                        yield event(chunk);
                    }
                }
                // Acknowledged in the step that sends it on: dropped
                // before then, it is acknowledged as not emitted.
                Handed::Emit(chunk, sent) => {
                    let sent_on = event(&chunk);
                    let _ = sent.send(());
                    yield sent_on;
                }
                Handed::Fatal(chunk) => {
                    yield event(&chunk);
                    break;
                }
                Handed::Ended => break,
            }
        }
        drop(taken);
    };
    Sse::new(events).keep_alive(KeepAlive::default())
}

/// Rules 1 to 6.
pub async fn run(Json(request): Json<run::request::Request>) -> Result<Sse<impl Stream<Item = Result<Event, Infallible>>>, Refusal> {
    match request {
        run::request::Request::Chat { messages } => {
            let taken = match pump::chat().await {
                Ok(taken) => taken,
                Err(refused) => return Err(not_opened(refused).await),
            };
            let id = tool::deliver(taken.watch(), &messages).await.map_err(unreached)?;
            pump::delivering(taken.number(), id, parts(&messages)).await;
            reached(id, taken.generation()).await?;
            Ok(stream(taken))
        }
        run::request::Request::StructuredDecisions(decision) => {
            if !register::structured_decisions() {
                return Err(no_decisions());
            }
            let taken = match pump::decision(decision.key.clone()).await {
                Ok(taken) => taken,
                Err(refused) => return Err(not_opened(refused).await),
            };
            let id = tool::decide(taken.watch(), &decision).await.map_err(unreached)?;
            pump::delivering(taken.number(), id, vec![asked(&decision)]).await;
            reached(id, taken.generation()).await?;
            Ok(stream(taken))
        }
        run::request::Request::Autonomous => Ok(stream(pump::own().await.map_err(not_begun)?)),
    }
}

/// Rule 7.
pub async fn enqueue(Json(request): Json<enqueue::request::Request>) -> Result<StatusCode, Refusal> {
    let closed = || (StatusCode::CONFLICT, Json(json!({ "kind": "closed", "error": "no run is open" })));
    match request {
        enqueue::request::Request::Chat { messages } => {
            let Some((generation, watch)) = pump::enqueue(Shown::Chat(parts(&messages))).await else { return Err(closed()) };
            let id = match tool::deliver(watch, &messages).await {
                Ok(id) => id,
                Err(refused) => {
                    pump::enqueue_failed().await;
                    return Err(unreached(refused));
                }
            };
            pump::enqueue_delivering(id).await;
            reached(id, generation).await?;
        }
        enqueue::request::Request::StructuredDecisions(decision) => {
            if !register::structured_decisions() {
                return Err(no_decisions());
            }
            let Some((generation, watch)) = pump::enqueue(Shown::Decision(decision.key.clone(), asked(&decision))).await else { return Err(closed()) };
            let id = match tool::decide(watch, &decision).await {
                Ok(id) => id,
                Err(refused) => {
                    pump::enqueue_failed().await;
                    return Err(unreached(refused));
                }
            };
            pump::enqueue_delivering(id).await;
            reached(id, generation).await?;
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
    fn a_delivery_that_did_not_reach_the_home_agent_says_how() {
        assert_eq!(failed("not_carried").1["kind"], "not_carried");
        assert_eq!(failed("not_delivered").1["kind"], "not_delivered");
        assert_eq!(not_begun(Refused::NotConnected).1["kind"], "not_connected");
    }
}

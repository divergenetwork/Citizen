//! The agent's requests of its gateway, through the civilization's `tools
//! api`.
//!
//! The rules:
//!
//! 1. Every request is a `POST` of a JSON body to the gateway's API, as
//!    the agent.
//! 2. **The watch** ([`watch`]) is a stream of server-sent events, read
//!    for as long as it lasts ([`pump`](crate::pump)).
//! 3. **A delivery** ([`deliver`], [`decide`]) hands the gateway what the
//!    agent was sent, for its passport, and is answered at once with the
//!    delivery's id: what became of it comes on the watch.
//! 4. **An acknowledgement** ([`emitted`]) tells the gateway whether an
//!    emission was emitted.
//! 5. Each of these names the watch it is made by, and the gateway refuses
//!    one by a watch that is no longer open.
//! 6. An answer that is not `200` is a refusal, with its status and its
//!    JSON reason. A gateway that cannot be reached at all is a refusal
//!    too, with why.
//! 7. **Every request says why it is made**, for the agent's authorizer.
//!    One the authorizer refuses is [`Refused::Unauthorized`], and is not
//!    made again here. One it could not decide on was not done, and is
//!    made once more.

use diverge_sdk::civilization::endpoints::tools::api;
use diverge_sdk::civilization::endpoints::tools::api::server::response::Frame;
use diverge_sdk::civilization::reference;
use diverge_sdk::container_proxy::inside::agent::run::request::Message;
use diverge_sdk::shared::containers::api::request::Head;
use diverge_sdk::shared::containers::structured_decisions::Decision;
use diverge_sdk::shared::error::Error;
use futures_util::StreamExt as _;
use serde_json::{Value, json};

use crate::{civilization, register};

/// Why a request was not answered `200` (rules 6 and 7).
#[derive(Debug, Clone, PartialEq)]
pub enum Refused {
    /// The agent is not registered, so it has no gateway yet.
    Unregistered,
    /// The gateway answered, and not with `200`: its status, and its
    /// reason.
    Answered(u16, Value),
    /// The agent's authorizer refused the request, in these words.
    Unauthorized(String),
    /// The agent's authorizer could not decide, and why. Nothing was done.
    Undecided(String),
    /// The gateway was not reached, with why.
    Unreached(String),
}

/// An error in the words of whoever gave it.
fn said(error: &Error) -> String {
    error.0.as_str().map_or_else(|| error.0.to_string(), str::to_string)
}

/// What the first frame of an answer comes to: `None` where it is a head,
/// which is the gateway's own.
fn unanswered(frame: &Frame) -> Option<Refused> {
    Some(match frame {
        Frame::Head(_) => return None,
        Frame::NotFound => Refused::Unreached("the civilization finds no gateway of this agent's: the agent's template lists in its `tools` the template its `gateway` argument names".to_string()),
        Frame::Unauthorized => Refused::Unauthorized("this agent is not authorized to use its gateway".to_string()),
        Frame::UnauthorizedWithMessage(message) => Refused::Unauthorized(format!("this agent is not authorized to use its gateway: {message}")),
        Frame::UnauthorizedWithError(error) => Refused::Undecided(format!("whether this agent may use its gateway could not be decided by its authorizer: {}", said(error))),
        Frame::NoApi => Refused::Unreached("the tool the `gateway` argument names has no API, so it is no gateway".to_string()),
        Frame::Error(error) => Refused::Unreached(said(error)),
        Frame::Body(_) => Refused::Unreached("the gateway answered a body before a head".to_string()),
    })
}

/// Rules 1 and 6: one request, and the stream the rest of its `200` answer
/// comes down.
async fn once(request: &api::client::request::Frame, body: &[u8]) -> Result<api::client::execute::ExecuteStream, Refused> {
    let (mut answers, way) = civilization::open(|handle| async move { api::client::execute::execute(&handle, request).await }).await.map_err(Refused::Unreached)?;
    // A body that does not go out whole is no failure of its own: a request
    // refused is over at once, and its answer says so.
    if way.body(body).await.is_ok() {
        let _ = way.end().await;
    }
    match answers.next().await {
        Some(Ok(Frame::Head(head))) if head.status == 200 => Ok(answers),
        Some(Ok(Frame::Head(head))) => Err(Refused::Answered(head.status, whole(&mut answers).await)),
        Some(Ok(frame)) => Err(unanswered(&frame).unwrap_or_else(|| Refused::Unreached("the gateway did not answer".to_string()))),
        Some(Err(error)) => Err(Refused::Unreached(error.to_string())),
        None => Err(Refused::Unreached("the gateway did not answer".to_string())),
    }
}

/// The request at `path`, of `tool`, whose body is `length` bytes, made
/// to do `doing`.
fn request(tool: &reference::Tool, path: &str, length: usize, doing: &str) -> api::client::request::Frame {
    api::client::request::Frame {
        justification: Some(format!("To use this citizen's own gateway: {doing}.")),
        tool: tool.clone(),
        head: Head {
            method: "POST".to_string(),
            path: path.to_string(),
            headers: vec![("content-type".to_string(), "application/json".to_string()), ("content-length".to_string(), length.to_string())],
        },
        relay: None,
    }
}

/// Rules 1, 6 and 7: one request at `path` with `body`, to do `doing`.
async fn post(path: &str, body: Vec<u8>, doing: &str) -> Result<api::client::execute::ExecuteStream, Refused> {
    let Some(tool) = register::gateway_tool() else {
        return Err(Refused::Unregistered);
    };
    let request = request(tool, path, body.len(), doing);
    match once(&request, &body).await {
        Err(Refused::Undecided(_)) => once(&request, &body).await,
        done => done,
    }
}

/// An answer's body, whole: the JSON it is, or, where it is not JSON,
/// its text under `error`.
async fn whole(answers: &mut api::client::execute::ExecuteStream) -> Value {
    let mut body: Vec<u8> = Vec::new();
    while let Some(Ok(Frame::Body(bytes))) = answers.next().await {
        body.extend_from_slice(&bytes);
    }
    serde_json::from_slice(&body).unwrap_or_else(|_| json!({ "error": String::from_utf8_lossy(&body) }))
}

/// Rule 2: the watch opened, and the stream its events come down.
pub async fn watch() -> Result<api::client::execute::ExecuteStream, Refused> {
    post("/api/watch", b"{}".to_vec(), "to hear what its home agent does").await
}

/// Rule 3: the delivery's id, from its answer.
async fn id(mut answers: api::client::execute::ExecuteStream) -> Result<u64, Refused> {
    let answer = whole(&mut answers).await;
    answer.get("id").and_then(Value::as_u64).ok_or_else(|| Refused::Unreached(format!("the gateway answered no delivery: {answer}")))
}

/// Rules 3 and 5: `messages` delivered to the passport, by the watch of
/// the number; the delivery's id.
pub async fn deliver(watch: u64, messages: &[Message]) -> Result<u64, Refused> {
    id(post("/api/deliver", json!({ "watch": watch, "messages": messages }).to_string().into_bytes(), "to hand its passport the messages this agent was sent").await?).await
}

/// Rules 3 and 5: a structured decision delivered to the passport, by the
/// watch of the number; the delivery's id. Its answer comes later, on the
/// watch.
pub async fn decide(watch: u64, decision: &Decision) -> Result<u64, Refused> {
    id(post("/api/decide", json!({ "watch": watch, "decision": decision }).to_string().into_bytes(), "to hand its passport the structured decision this agent was sent").await?).await
}

/// Rules 4 and 5: the emission of the id, emitted or not, acknowledged by
/// the watch of the number.
pub async fn emitted(watch: u64, id: u64, emitted: bool) -> Result<(), Refused> {
    let mut answers = post("/api/emitted", json!({ "watch": watch, "id": id, "emitted": emitted }).to_string().into_bytes(), "to say what was shown in this agent's run").await?;
    whole(&mut answers).await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_clean_refusal_is_told_from_one_that_could_not_be_decided() {
        assert_eq!(unanswered(&Frame::Unauthorized), Some(Refused::Unauthorized("this agent is not authorized to use its gateway".into())));
        assert_eq!(unanswered(&Frame::UnauthorizedWithMessage("ask Ronald".into())), Some(Refused::Unauthorized("this agent is not authorized to use its gateway: ask Ronald".into())));
        assert_eq!(unanswered(&Frame::UnauthorizedWithError(Error(json!("it did not start")))), Some(Refused::Undecided("whether this agent may use its gateway could not be decided by its authorizer: it did not start".into())));
        assert!(matches!(unanswered(&Frame::NotFound), Some(Refused::Unreached(_))));
    }

    #[test]
    fn a_request_says_why_it_is_made() {
        let tool = reference::Tool { template: "66cc".into(), owner: reference::Owner::Template };
        assert_eq!(request(&tool, "/api/watch", 2, "to look").justification.as_deref(), Some("To use this citizen's own gateway: to look."));
    }
}

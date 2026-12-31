//! The citizen's civilization, reached by relay: every request of the
//! citizen's gateway carries `relay`, the id of this civilization's record
//! of it, and is served there as the account the record names.
//!
//! The rules:
//!
//! 1. **The gateway is the one the passport's arguments name**
//!    ([`gateway`]), owned by the citizen they name.
//! 2. **Every request of the gateway is a `POST` of a JSON body to its
//!    API** ([`post`]). An answer that is not `200` is a refusal, with its
//!    status and its JSON reason; a gateway not reached is one too, with
//!    why.
//! 3. **Every request says why it is made**, for the authorizers it is put
//!    to: the passport's here, and this civilization's account's there. One
//!    either refuses is [`Refused::Unauthorized`], and is not made again
//!    here. One that could not be decided on was not done, and is made once
//!    more.

use diverge_sdk::civilization::endpoints::tools::api;
use diverge_sdk::civilization::endpoints::tools::api::server::response::Frame;
use diverge_sdk::civilization::reference;
use diverge_sdk::shared::containers::api::request::Head;
use diverge_sdk::shared::relay::Relay;
use futures_util::StreamExt as _;
use serde_json::{Value, json};

use crate::fault::{Fault, said};
use crate::register::Registered;
use crate::{civilization, register};

/// Rule 1: the citizen's gateway.
pub fn gateway(registered: &Registered) -> reference::Tool {
    let citizen = &registered.arguments.agent;
    let citizen = reference::Agent::TemplateIndex { template: citizen.template.clone(), index: citizen.index };
    reference::Tool { template: registered.arguments.gateway.clone(), owner: reference::Owner::Agent(citizen) }
}

/// Why a request of the gateway was not answered `200` (rules 2 and 3).
#[derive(Debug)]
pub enum Refused {
    /// The gateway answered, and not with `200`: its status, and its
    /// reason.
    Answered(u16, Value),
    /// The gateway is not there: the citizen was deleted, or has none of
    /// that template.
    Gone,
    /// An authorizer refused the request, in these words.
    Unauthorized(String),
    /// An authorizer could not decide, and why. Nothing was done.
    Undecided(String),
    /// The gateway was not reached, with why.
    Unreached(String),
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Refused::Answered(status, reason) => write!(f, "the citizen's gateway answered {status}: {reason}"),
            Refused::Gone => f.write_str("the citizen's gateway is not there"),
            Refused::Unauthorized(why) | Refused::Undecided(why) => f.write_str(why),
            Refused::Unreached(why) => write!(f, "the citizen's gateway was not reached: {why}"),
        }
    }
}

impl From<Refused> for Fault {
    fn from(refused: Refused) -> Fault {
        match refused {
            Refused::Unauthorized(why) => Fault::Refused(why),
            Refused::Undecided(why) => Fault::Undecided(why),
            refused => Fault::Failed(refused.to_string()),
        }
    }
}

/// Rule 3: which step a request at `path` is.
fn step(path: &str) -> &'static str {
    match path {
        "/api/passport/messages" => "to receive what the citizen is sent",
        "/api/passport/notifications" => "to hear when the citizen's tools change",
        "/api/passport/tools/list" | "/api/passport/resources/list" => "to list what the citizen can use",
        "/api/passport/tools/call" => "to call one of the citizen's tools",
        "/api/passport/resources/read" => "to read one of the citizen's resources",
        "/api/passport/run" => "to say whether its agent is in a run",
        "/api/passport/outcome" | "/api/passport/echoed" | "/api/passport/dropped" => "to say what became of a message",
        "/api/passport/decided" => "to give its agent's answer to a structured decision",
        "/api/passport/emit" | "/api/passport/emission" => "to show in the citizen's run what its agent does",
        "/api/passport/whoami" => "to say which agent the citizen is",
        _ => "to act as the citizen",
    }
}

/// Rules 2 and 3: the request at `path`, whose body is `length` bytes.
fn request(registered: &Registered, gateway: &reference::Tool, path: &str, length: usize) -> api::client::request::Frame {
    api::client::request::Frame {
        justification: Some(format!("To reach the citizen's gateway, as its passport: {}.", step(path))),
        tool: gateway.clone(),
        head: Head {
            method: "POST".to_string(),
            path: path.to_string(),
            headers: vec![("content-type".to_string(), "application/json".to_string()), ("content-length".to_string(), length.to_string())],
        },
        relay: Some(Relay(vec![registered.arguments.civilization])),
    }
}

/// What the first frame of an answer comes to: `None` where it is a head,
/// which is the gateway's own.
fn unanswered(frame: &Frame) -> Option<Refused> {
    const DOING: &str = "use the citizen's gateway";
    Some(match frame {
        Frame::Head(_) => return None,
        Frame::NotFound => Refused::Gone,
        Frame::Unauthorized => Refused::Unauthorized(Fault::refused(DOING, None).to_string()),
        Frame::UnauthorizedWithMessage(message) => Refused::Unauthorized(Fault::refused(DOING, Some(message.clone())).to_string()),
        Frame::UnauthorizedWithError(error) => Refused::Undecided(Fault::undecided(DOING, error).to_string()),
        Frame::NoApi => Refused::Unreached("the tool the `gateway` argument names has no API, so it is no gateway".to_string()),
        Frame::Error(error) => Refused::Unreached(said(error)),
        Frame::Body(_) => Refused::Unreached("the gateway answered a body before a head".to_string()),
    })
}

/// Rule 2: one request, and the stream the rest of its `200` answer comes
/// down.
async fn once(request: &api::client::request::Frame, body: &[u8]) -> Result<api::client::execute::ExecuteStream, Refused> {
    let (mut answers, way) = civilization::open(|handle| async move { api::client::execute::execute(&handle, request).await }).await.map_err(|fault| Refused::Unreached(fault.to_string()))?;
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

/// Rules 2 and 3: one request of `gateway` at `path` with `body`, and the
/// stream the rest of its `200` answer comes down.
pub async fn post(gateway: &reference::Tool, path: &str, body: &Value) -> Result<api::client::execute::ExecuteStream, Refused> {
    let registered = register::registered().ok_or_else(|| Refused::Unreached("the passport is not registered".to_string()))?;
    let body = body.to_string().into_bytes();
    let request = request(registered, gateway, path, body.len());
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

/// Rule 2: one request of `gateway` answered whole, as JSON.
pub async fn ask(gateway: &reference::Tool, path: &str, body: &Value) -> Result<Value, Refused> {
    let mut answers = post(gateway, path, body).await?;
    Ok(whole(&mut answers).await)
}

/// The data of one server-sent event: its `data` lines, joined by
/// newlines; `None` where it has none, as a comment has none.
fn data(event: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(event);
    let lines: Vec<&str> = text.lines().filter_map(|line| line.strip_prefix("data:")).map(|line| line.strip_prefix(' ').unwrap_or(line)).collect();
    (!lines.is_empty()).then(|| lines.join("\n"))
}

/// A stream of server-sent events, as its bytes come.
#[derive(Debug, Default)]
pub struct Events {
    /// What has come and is not yet a whole event.
    buffer: Vec<u8>,
    /// How far into it is known to hold no event's end, so that a large
    /// event is looked through once.
    looked: usize,
}

impl Events {
    /// The data of each event that `bytes` completes.
    pub fn take(&mut self, bytes: &[u8]) -> Vec<String> {
        self.buffer.extend_from_slice(bytes);
        let mut found = Vec::new();
        while let Some(at) = self.buffer[self.looked..].windows(2).position(|pair| pair == b"\n\n") {
            let event: Vec<u8> = self.buffer.drain(..self.looked + at + 2).collect();
            self.looked = 0;
            found.extend(data(&event));
        }
        self.looked = self.buffer.len().saturating_sub(1);
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn registered() -> Registered {
        let arguments = json!({ "civilization": "4fT9qZ", "agent": { "template": "9f2c", "index": 3 }, "gateway": "66cc", "structured_decisions": true });
        Registered { agent: register::Agent { template: "11aa".into(), index: 0 }, template: "22bb".into(), arguments: serde_json::from_value(arguments).expect("arguments") }
    }

    #[test]
    fn a_request_is_of_the_citizens_own_gateway_relayed_with_why() {
        let registered = registered();
        let request = serde_json::to_value(request(&registered, &gateway(&registered), "/api/passport/run", 2)).expect("JSON");
        assert_eq!(request["tool"], json!({ "template": "66cc", "owner": { "agent": { "template": "9f2c", "index": 3 } } }));
        assert_eq!(request["relay"], json!(["4fT9qZ"]));
        assert_eq!(request["justification"], "To reach the citizen's gateway, as its passport: to say whether its agent is in a run.");
    }

    #[test]
    fn only_a_clean_refusal_is_one() {
        let error = diverge_sdk::shared::error::Error(json!("it did not start"));
        assert!(matches!(unanswered(&Frame::UnauthorizedWithMessage("ask Ronald".into())), Some(Refused::Unauthorized(why)) if why.ends_with(": ask Ronald")));
        assert!(matches!(unanswered(&Frame::Unauthorized), Some(Refused::Unauthorized(_))));
        assert!(matches!(unanswered(&Frame::UnauthorizedWithError(error)), Some(Refused::Undecided(_))));
        assert!(matches!(Fault::from(Refused::Gone), Fault::Failed(_)));
    }

    #[test]
    fn events_are_taken_whole() {
        let mut events = Events::default();
        assert_eq!(events.take(b": keep-alive\n\ndata: {\"a\":1}\n\ndata: {\"b\""), ["{\"a\":1}"]);
        // Its end cut in two.
        assert!(events.take(b":2}\n").is_empty());
        assert_eq!(events.take(b"\ndata: 3\ndata: 4\n\n"), ["{\"b\":2}", "3\n4"]);
        assert!(events.buffer.is_empty());
    }
}

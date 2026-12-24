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

use std::sync::OnceLock;

use diverge_sdk::civilization::endpoints::tools::api;
use diverge_sdk::civilization::endpoints::tools::api::server::response::Frame;
use diverge_sdk::container_proxy::inside::Client;
use diverge_sdk::container_proxy::inside::agent::run::request::Message;
use diverge_sdk::shared::containers::api::request::Head;
use diverge_sdk::shared::containers::structured_decisions::Decision;
use diverge_sdk::wire::client::handle::Handle;
use futures_util::StreamExt as _;
use serde_json::{Value, json};
use tokio::sync::Mutex;

use crate::register;

/// The most of an answer's body that is read whole.
const REASON: usize = 64 * 1024;

/// The proxy beside the program, which the civilization is dialled
/// through.
pub fn client() -> &'static Client {
    static CLIENT: OnceLock<Client> = OnceLock::new();
    CLIENT.get_or_init(Client::new)
}

/// The connection to the civilization: dialled on first use, kept, and
/// dialled again when a request finds it gone.
static HANDLE: Mutex<Option<Handle>> = Mutex::const_new(None);

/// Why a request was not answered `200` (rule 6).
#[derive(Debug)]
pub enum Refused {
    /// The agent is not registered, so it has no gateway yet.
    Unregistered,
    /// The gateway answered, and not with `200`: its status, and its
    /// reason.
    Answered(u16, Value),
    /// The gateway was not reached, with why.
    Unreached(String),
}

/// The connection held, or a new one dialled.
async fn handle() -> Result<Handle, String> {
    let mut held = HANDLE.lock().await;
    if let Some(handle) = held.as_ref() {
        return Ok(handle.clone());
    }
    let handle = client().civilization().await.map_err(|error| error.to_string())?;
    *held = Some(handle.clone());
    Ok(handle)
}

/// Forget the held connection, so the next request dials again.
async fn forget() {
    *HANDLE.lock().await = None;
}

/// Rules 1 and 4: one request at `path` with `body`, and the stream the
/// rest of its `200` answer comes down.
async fn post(path: &str, body: Vec<u8>) -> Result<api::client::execute::ExecuteStream, Refused> {
    let Some(tool) = register::gateway_tool() else {
        return Err(Refused::Unregistered);
    };
    let handle = handle().await.map_err(Refused::Unreached)?;
    let request = api::client::request::Frame {
        tool: tool.clone(),
        head: Head {
            method: "POST".to_string(),
            path: path.to_string(),
            headers: vec![("content-type".to_string(), "application/json".to_string()), ("content-length".to_string(), body.len().to_string())],
        },
        relay: None,
    };
    let (mut answers, way) = match api::client::execute::execute(&handle, &request).await {
        Ok(opened) => opened,
        Err(error) => {
            forget().await;
            return Err(Refused::Unreached(error.to_string()));
        }
    };
    if way.body(&body).await.is_err() || way.end().await.is_err() {
        forget().await;
        return Err(Refused::Unreached("the connection to the civilization was lost".to_string()));
    }
    match answers.next().await {
        Some(Ok(Frame::Head(head))) if head.status == 200 => Ok(answers),
        Some(Ok(Frame::Head(head))) => Err(Refused::Answered(head.status, whole(&mut answers).await)),
        Some(Ok(Frame::NotFound)) => Err(Refused::Unreached("the civilization finds no gateway of this agent's".to_string())),
        Some(Ok(Frame::Forbidden)) => Err(Refused::Unreached("the agent may not reach its gateway".to_string())),
        Some(Ok(Frame::NoApi)) => Err(Refused::Unreached("the gateway's image declares no API".to_string())),
        Some(Ok(Frame::Error(error))) => Err(Refused::Unreached(error.0.to_string())),
        Some(Ok(Frame::Body(_))) => Err(Refused::Unreached("the gateway answered a body before a head".to_string())),
        Some(Err(error)) => Err(Refused::Unreached(error.to_string())),
        None => Err(Refused::Unreached("the gateway did not answer".to_string())),
    }
}

/// An answer's body, whole: the JSON it is, or, where it is not JSON,
/// its text under `error`.
async fn whole(answers: &mut api::client::execute::ExecuteStream) -> Value {
    let mut body: Vec<u8> = Vec::new();
    while let Some(Ok(Frame::Body(bytes))) = answers.next().await {
        body.extend_from_slice(&bytes);
        if body.len() > REASON {
            break;
        }
    }
    serde_json::from_slice(&body).unwrap_or_else(|_| json!({ "error": String::from_utf8_lossy(&body) }))
}

/// Rule 2: the watch opened, and the stream its events come down.
pub async fn watch() -> Result<api::client::execute::ExecuteStream, Refused> {
    post("/api/watch", b"{}".to_vec()).await
}

/// Rule 3: the delivery's id, from its answer.
async fn id(mut answers: api::client::execute::ExecuteStream) -> Result<u64, Refused> {
    let answer = whole(&mut answers).await;
    answer.get("id").and_then(Value::as_u64).ok_or_else(|| Refused::Unreached(format!("the gateway answered no delivery: {answer}")))
}

/// Rules 3 and 5: `messages` delivered to the passport, by the watch of
/// the number; the delivery's id.
pub async fn deliver(watch: u64, messages: &[Message]) -> Result<u64, Refused> {
    id(post("/api/deliver", json!({ "watch": watch, "messages": messages }).to_string().into_bytes()).await?).await
}

/// Rules 3 and 5: a structured decision delivered to the passport, by the
/// watch of the number; the delivery's id. Its answer comes later, on the
/// watch.
pub async fn decide(watch: u64, decision: &Decision) -> Result<u64, Refused> {
    id(post("/api/decide", json!({ "watch": watch, "decision": decision }).to_string().into_bytes()).await?).await
}

/// Rules 4 and 5: the emission of the id, emitted or not, acknowledged by
/// the watch of the number.
pub async fn emitted(watch: u64, id: u64, emitted: bool) -> Result<(), Refused> {
    let mut answers = post("/api/emitted", json!({ "watch": watch, "id": id, "emitted": emitted }).to_string().into_bytes()).await?;
    whole(&mut answers).await;
    Ok(())
}

//! The agent's requests of its gateway, through the civilization's `tools api`.
//!
//! The rules:
//!
//! 1. Every request is a `POST` of a JSON body to the gateway's API, as
//!    the agent.
//! 2. **The watch** ([`begin`]) is a stream of server-sent events, read
//!    for as long as it lasts ([`pump`](crate::pump)).
//! 3. **An enqueue** ([`enqueue`]) hands the gateway the messages the
//!    agent was sent, and answers the number of the gateway's last
//!    happening: an `idle` of a lower number is from before them.
//! 4. An answer that is not `200` is a refusal, with its status and its
//!    JSON reason. A gateway that cannot be reached at all is a refusal
//!    too, with why.

use std::sync::OnceLock;

use diverge_sdk::container_proxy::inside::Client;
use diverge_sdk::container_proxy::inside::agent::run::request::Message;
use diverge_sdk::civilization::endpoints::tools::api;
use diverge_sdk::civilization::endpoints::tools::api::server::response::Frame;
use diverge_sdk::shared::containers::api::request::Head;
use diverge_sdk::wire::client::handle::Handle;
use futures_util::StreamExt as _;
use serde_json::{Value, json};
use tokio::sync::Mutex;

use crate::register;

/// The path of the watch (rule 2).
const WATCH: &str = "/api/watch";
/// The path messages are handed over at (rule 3).
const ENQUEUE: &str = "/api/enqueue";

/// The most of an answer's body that is read whole.
const REASON: usize = 64 * 1024;

/// The proxy beside the program, which the civilization is dialled through.
pub fn client() -> &'static Client {
    static CLIENT: OnceLock<Client> = OnceLock::new();
    CLIENT.get_or_init(Client::new)
}

/// The connection to the civilization: dialled on first use, kept, and
/// dialled again when a request finds it gone.
static HANDLE: Mutex<Option<Handle>> = Mutex::const_new(None);

/// Why a request was not answered `200` (rule 4).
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
pub async fn begin() -> Result<api::client::execute::ExecuteStream, Refused> {
    post(WATCH, b"{}".to_vec()).await
}

/// Rule 3: `messages` handed to the gateway; the number of its last
/// happening.
pub async fn enqueue(messages: &[Message]) -> Result<u64, Refused> {
    let body = json!({ "messages": messages }).to_string().into_bytes();
    let mut answers = post(ENQUEUE, body).await?;
    let answer = whole(&mut answers).await;
    answer.get("epoch").and_then(Value::as_u64).ok_or_else(|| Refused::Unreached(format!("the gateway's enqueue answered no number: {answer}")))
}

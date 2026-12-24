//! The citizen's civilization, reached by relay: every request of the
//! citizen and its gateway carries `relay`, the id of this civilization's
//! record of it, and is served there as the account the record names.
//!
//! The rules:
//!
//! 1. **The gateway is found by asking for the citizen** ([`gateway`]):
//!    its first dependency is its gateway's template, owned by it.
//! 2. **Every request of the gateway is a `POST` of a JSON body to its
//!    API** ([`post`]). An answer that is not `200` is a refusal, with its
//!    status and its JSON reason; a gateway not reached is one too, with
//!    why.

use diverge_sdk::civilization::endpoints::agents;
use diverge_sdk::civilization::endpoints::tools::api;
use diverge_sdk::civilization::endpoints::tools::api::server::response::Frame;
use diverge_sdk::civilization::reference;
use diverge_sdk::shared::containers::api::request::Head;
use diverge_sdk::shared::relay::Relay;
use futures_util::StreamExt as _;
use serde_json::{Value, json};

use crate::{civilization, register};

/// The most of an answer's body that is read whole.
const WHOLE: usize = 16 * 1024 * 1024;

/// The relay every request carries.
fn relay() -> Result<Relay, String> {
    let registered = register::registered().ok_or("the passport is not registered")?;
    Ok(Relay(vec![registered.arguments.civilization]))
}

/// The citizen, as a request of its civilization names it.
fn citizen() -> Result<reference::Agent, String> {
    let registered = register::registered().ok_or("the passport is not registered")?;
    let agent = &registered.arguments.agent;
    Ok(reference::Agent::TemplateIndex { template: agent.template.clone(), index: agent.index })
}

/// Rule 1: the citizen's gateway.
pub async fn gateway() -> Result<reference::Tool, String> {
    let handle = civilization::handle().await?;
    let request = agents::get::client::request::Frame { agent: citizen()?, relay: Some(relay()?) };
    match agents::get::client::execute::execute(&handle, &request).await {
        Ok(agents::get::server::response::Frame::Found(agents::list::server::response::Item::Agent(agent))) => {
            let template = agent.dependencies.first().cloned().ok_or("the citizen declares no gateway")?;
            Ok(reference::Tool { template, owner: reference::Owner::Agent(citizen()?) })
        }
        Ok(other) => Err(format!("the citizen's civilization answered {}", serde_json::to_string(&other).unwrap_or_default())),
        Err(error) => {
            civilization::forget().await;
            Err(error.to_string())
        }
    }
}

/// Why a request of the gateway was not answered `200` (rule 2).
#[derive(Debug)]
pub enum Refused {
    /// The gateway answered, and not with `200`: its status, and its
    /// reason.
    Answered(u16, Value),
    /// The gateway is not there: the citizen was made again, or is gone.
    Gone,
    /// The gateway was not reached, with why.
    Unreached(String),
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Refused::Answered(status, reason) => write!(f, "the citizen's gateway answered {status}: {reason}"),
            Refused::Gone => f.write_str("the citizen's gateway is not there"),
            Refused::Unreached(why) => write!(f, "the citizen's gateway was not reached: {why}"),
        }
    }
}

/// Rule 2: one request of `gateway` at `path` with `body`, and the stream
/// the rest of its `200` answer comes down.
pub async fn post(gateway: &reference::Tool, path: &str, body: &Value) -> Result<api::client::execute::ExecuteStream, Refused> {
    let body = body.to_string().into_bytes();
    let handle = civilization::handle().await.map_err(Refused::Unreached)?;
    let request = api::client::request::Frame {
        tool: gateway.clone(),
        head: Head {
            method: "POST".to_string(),
            path: path.to_string(),
            headers: vec![("content-type".to_string(), "application/json".to_string()), ("content-length".to_string(), body.len().to_string())],
        },
        relay: Some(relay().map_err(Refused::Unreached)?),
    };
    let (mut answers, way) = match api::client::execute::execute(&handle, &request).await {
        Ok(opened) => opened,
        Err(error) => {
            civilization::forget().await;
            return Err(Refused::Unreached(error.to_string()));
        }
    };
    if way.body(&body).await.is_err() || way.end().await.is_err() {
        civilization::forget().await;
        return Err(Refused::Unreached("the connection to the civilization was lost".to_string()));
    }
    match answers.next().await {
        Some(Ok(Frame::Head(head))) if head.status == 200 => Ok(answers),
        Some(Ok(Frame::Head(head))) => Err(Refused::Answered(head.status, whole(&mut answers).await)),
        Some(Ok(Frame::NotFound)) => Err(Refused::Gone),
        Some(Ok(Frame::Forbidden)) => Err(Refused::Unreached("this civilization's account there may not use the citizen's gateway".to_string())),
        Some(Ok(Frame::NoApi)) => Err(Refused::Unreached("the citizen's gateway declares no API".to_string())),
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
        if body.len() > WHOLE {
            break;
        }
    }
    serde_json::from_slice(&body).unwrap_or_else(|_| json!({ "error": String::from_utf8_lossy(&body) }))
}

/// Rule 2: one request of `gateway` answered whole, as JSON.
pub async fn ask(gateway: &reference::Tool, path: &str, body: &Value) -> Result<Value, Refused> {
    let mut answers = post(gateway, path, body).await?;
    Ok(whole(&mut answers).await)
}

/// The data of each whole server-sent event in `buffer`, taken out of
/// it: its `data` lines, joined by newlines. A comment has none.
pub fn events(buffer: &mut Vec<u8>) -> Vec<String> {
    let mut found = Vec::new();
    while let Some(at) = buffer.windows(2).position(|pair| pair == b"\n\n") {
        let event: Vec<u8> = buffer.drain(..at + 2).collect();
        let text = String::from_utf8_lossy(&event);
        let lines: Vec<&str> = text.lines().filter_map(|line| line.strip_prefix("data:")).map(|line| line.strip_prefix(' ').unwrap_or(line)).collect();
        if !lines.is_empty() {
            found.push(lines.join("\n"));
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_are_taken_whole() {
        let mut buffer = b": keep-alive\n\ndata: {\"a\":1}\n\ndata: {\"b\"".to_vec();
        assert_eq!(events(&mut buffer), vec!["{\"a\":1}".to_string()]);
        buffer.extend_from_slice(b":2}\n\n");
        assert_eq!(events(&mut buffer), vec!["{\"b\":2}".to_string()]);
        assert!(buffer.is_empty());
    }
}

//! The consulate's requests, as the civilization takes them: its own, and
//! those relayed to the civilization a citizen is on. Each is written as
//! the CLI writes its body, and each answer is read as the CLI prints it.

use diverge_sdk::civilization::endpoints::{agents, tools};
use futures_util::StreamExt as _;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::civilization;
use crate::consulate::{Civilization, Found, Holder};

/// The registry every image the consulate names is at.
const REGISTRY: &str = "registry.diverge.network";

/// The `federated-citizen` image a citizen is made of: the digest of its
/// release, set before the consulate is released. None is released yet.
const CITIZEN_DIGEST: &str = "sha256:0000000000000000000000000000000000000000000000000000000000000000";

/// The `federated-citizen-passport` image a passport is made of, as
/// [`CITIZEN_DIGEST`].
const PASSPORT_DIGEST: &str = "sha256:0000000000000000000000000000000000000000000000000000000000000000";

/// The civilization, through the proxy beside the program.
pub struct Diverge;

/// A request, from the body the CLI would take.
fn request<T: DeserializeOwned>(body: Value) -> Result<T, String> {
    serde_json::from_value(body).map_err(|error| format!("the request was not one: {error}"))
}

/// An answer, as the CLI prints it.
fn answer<T: Serialize>(frame: &T) -> Value {
    serde_json::to_value(frame).unwrap_or(Value::Null)
}

/// An answer that is not the one wanted, in words.
fn unwanted(answer: &Value) -> String {
    match answer {
        Value::String(kind) => kind.replace('_', " "),
        other => other.to_string(),
    }
}

/// A request that did not reach an answer: the connection is let go of.
async fn unreached(error: impl std::fmt::Display) -> String {
    civilization::forget().await;
    error.to_string()
}

/// The `id` of an answer `{"created":…}` or `{"exists":…}`.
fn made(answer: &Value) -> Result<String, String> {
    answer.get("created").or_else(|| answer.get("exists")).and_then(Value::as_str).map(str::to_string).ok_or_else(|| unwanted(answer))
}

/// The image of the repository at the digest.
fn image(repository: &str, digest: &str) -> Value {
    json!({ "digest": digest, "references": [{ "registry": REGISTRY, "name": repository }] })
}

impl Civilization for Diverge {
    async fn foreign_template(&self, civilization: &str, structured_decisions: bool) -> Result<String, String> {
        let handle = civilization::handle().await?;
        let frame: agents::templates::create::client::request::Frame = request(json!({
            "type": "agent",
            "image": image("diverge/federated-citizen", CITIZEN_DIGEST),
            "extra_memory": 0,
            "extra_disk": 0,
            "arguments": { "structured_decisions": structured_decisions },
            "relay": [civilization],
        }))?;
        match agents::templates::create::client::execute::execute(&handle, &frame).await {
            Ok(frame) => made(&answer(&frame)),
            Err(error) => Err(unreached(error).await),
        }
    }

    async fn foreign_create(&self, civilization: &str, template: &str, name: &str) -> Result<bool, String> {
        let handle = civilization::handle().await?;
        let frame: agents::create::client::request::Frame = request(json!({ "template": template, "name": name, "relay": [civilization] }))?;
        match agents::create::client::execute::execute(&handle, &frame).await {
            Ok(frame) => match answer(&frame) {
                Value::String(created) if created == "created" => Ok(true),
                Value::String(in_use) if in_use == "in_use" => Ok(false),
                other => Err(unwanted(&other)),
            },
            Err(error) => Err(unreached(error).await),
        }
    }

    async fn foreign_find(&self, civilization: &str, agent: Value) -> Result<Option<Found>, String> {
        let handle = civilization::handle().await?;
        let frame: agents::get::client::request::Frame = request(json!({ "agent": agent, "relay": [civilization] }))?;
        match agents::get::client::execute::execute(&handle, &frame).await {
            Ok(agents::get::server::response::Frame::Found(agents::list::server::response::Item::Agent(agent))) => Ok(Some(Found { template: agent.template, index: agent.index, name: agent.name })),
            // An agent deleted, or another civilization's: not a citizen there.
            Ok(agents::get::server::response::Frame::Found(_) | agents::get::server::response::Frame::NotFound) => Ok(None),
            Ok(other) => Err(unwanted(&answer(&other))),
            Err(error) => Err(unreached(error).await),
        }
    }

    async fn foreign_delete(&self, civilization: &str, template: &str, index: u64) -> Result<(), String> {
        let handle = civilization::handle().await?;
        let frame: agents::delete::client::request::Frame = request(json!({ "agent": { "template": template, "index": index }, "relay": [civilization] }))?;
        match agents::delete::client::execute::execute(&handle, &frame).await {
            Ok(frame) => match answer(&frame) {
                Value::String(done) if done == "deleted" || done == "not_found" => Ok(()),
                other => Err(unwanted(&other)),
            },
            Err(error) => Err(unreached(error).await),
        }
    }

    async fn passport(&self, civilization: &str, template: &str, index: u64, structured_decisions: bool) -> Result<String, String> {
        let handle = civilization::handle().await?;
        let frame: tools::templates::create::client::request::Frame = request(json!({
            "image": image("diverge/federated-citizen-passport", PASSPORT_DIGEST),
            "extra_memory": 0,
            "extra_disk": 0,
            "arguments": { "civilization": civilization, "agent": { "template": template, "index": index }, "structured_decisions": structured_decisions },
        }))?;
        match tools::templates::create::client::execute::execute(&handle, &frame).await {
            Ok(frame) => made(&answer(&frame)),
            Err(error) => Err(unreached(error).await),
        }
    }

    async fn template_exists(&self, id: &str) -> Result<bool, String> {
        let handle = civilization::handle().await?;
        let frame: tools::templates::get::client::request::Frame = request(json!({ "id": id, "arguments": false }))?;
        match tools::templates::get::client::execute::execute(&handle, &frame).await {
            Ok(frame) => match answer(&frame) {
                Value::String(not_found) if not_found == "not_found" => Ok(false),
                found if found.get("found").is_some() => Ok(true),
                other => Err(unwanted(&other)),
            },
            Err(error) => Err(unreached(error).await),
        }
    }

    async fn delete_template(&self, id: &str) -> Result<(), String> {
        let handle = civilization::handle().await?;
        let frame: tools::templates::delete::client::request::Frame = request(json!({ "id": id }))?;
        match tools::templates::delete::client::execute::execute(&handle, &frame).await {
            Ok(frame) => match answer(&frame) {
                Value::String(done) if done == "deleted" || done == "not_found" => Ok(()),
                other => Err(unwanted(&other)),
            },
            Err(error) => Err(unreached(error).await),
        }
    }

    async fn holders(&self, id: &str) -> Result<Vec<Holder>, String> {
        let handle = civilization::handle().await?;
        let frame: tools::list::client::request::Frame = request(json!({ "ids": [id], "arguments": false }))?;
        let (mut listed, _cancel) = match tools::list::client::execute::execute(&handle, &frame).await {
            Ok(opened) => opened,
            Err(error) => return Err(unreached(error).await),
        };
        let mut holders = Vec::new();
        while let Some(frame) = listed.next().await {
            let frame = frame.map_err(|error| error.to_string())?;
            match frame {
                tools::list::server::response::Frame::Added(tool) => {
                    let tool = answer(&tool);
                    if let Some(agent) = tool.pointer("/owner/agent") {
                        let name = agent.get("name").and_then(Value::as_str).map(str::to_string);
                        holders.push(Holder { agent: json!({ "template": agent["template"], "index": agent["index"] }), name });
                    }
                }
                tools::list::server::response::Frame::Listed => break,
                other => return Err(unwanted(&answer(&other))),
            }
        }
        Ok(holders)
    }

    async fn attach(&self, agent: &str, id: &str) -> Result<(), String> {
        edit(json!({ "name": agent }), json!([{ "op": "add", "path": format!("/tools/{id}"), "value": {} }]), false).await
    }

    async fn detach(&self, holder: &Holder, id: &str) -> Result<(), String> {
        edit(holder.agent.clone(), json!([{ "op": "remove", "path": format!("/tools/{id}") }]), true).await
    }

    async fn random(&self) -> Result<String, String> {
        use tokio::io::AsyncReadExt as _;
        let mut bytes = [0u8; 6];
        let mut source = tokio::fs::File::open("/dev/urandom").await.map_err(|error| format!("the system's randomness could not be opened: {error}"))?;
        source.read_exact(&mut bytes).await.map_err(|error| format!("the system's randomness could not be read: {error}"))?;
        Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
    }
}

/// An agent here edited by `patch`; an agent not found counts as done
/// where `gone` says so.
async fn edit(agent: Value, patch: Value, gone: bool) -> Result<(), String> {
    let handle = civilization::handle().await?;
    let frame: agents::edit::client::request::Frame = request(json!({ "agent": agent, "patch": patch }))?;
    match agents::edit::client::execute::execute(&handle, &frame).await {
        Ok(frame) => match answer(&frame) {
            Value::String(edited) if edited == "edited" => Ok(()),
            Value::String(not_found) if not_found == "not_found" && gone => Ok(()),
            Value::String(not_found) if not_found == "not_found" => Err("there is no such agent".to_string()),
            other => Err(unwanted(&other)),
        },
        Err(error) => Err(unreached(error).await),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_request_is_one() {
        assert!(request::<agents::templates::create::client::request::Frame>(json!({ "type": "agent", "image": image("diverge/federated-citizen", CITIZEN_DIGEST), "extra_memory": 0, "extra_disk": 0, "arguments": { "structured_decisions": true }, "relay": ["4fT9qZ"] })).is_ok());
        assert!(request::<agents::create::client::request::Frame>(json!({ "template": "t", "name": "ann", "relay": ["4fT9qZ"] })).is_ok());
        assert!(request::<agents::get::client::request::Frame>(json!({ "agent": { "template": "t", "index": 0 }, "relay": ["4fT9qZ"] })).is_ok());
        assert!(request::<agents::get::client::request::Frame>(json!({ "agent": { "name": "ann" }, "relay": ["4fT9qZ"] })).is_ok());
        assert!(request::<agents::delete::client::request::Frame>(json!({ "agent": { "template": "t", "index": 0 }, "relay": ["4fT9qZ"] })).is_ok());
        assert!(request::<tools::templates::create::client::request::Frame>(json!({ "image": image("diverge/federated-citizen-passport", PASSPORT_DIGEST), "extra_memory": 0, "extra_disk": 0, "arguments": { "civilization": "4fT9qZ", "agent": { "template": "t", "index": 0 }, "structured_decisions": true } })).is_ok());
        assert!(request::<tools::templates::get::client::request::Frame>(json!({ "id": "p", "arguments": false })).is_ok());
        assert!(request::<tools::templates::delete::client::request::Frame>(json!({ "id": "p" })).is_ok());
        assert!(request::<tools::list::client::request::Frame>(json!({ "ids": ["p"], "arguments": false })).is_ok());
        assert!(request::<agents::edit::client::request::Frame>(json!({ "agent": { "name": "alice" }, "patch": [{ "op": "add", "path": "/tools/p", "value": {} }] })).is_ok());
        assert!(request::<agents::edit::client::request::Frame>(json!({ "agent": { "template": "t", "index": 1 }, "patch": [{ "op": "remove", "path": "/tools/p" }] })).is_ok());
    }

    #[test]
    fn made_reads_either_answer() {
        assert_eq!(made(&json!({ "created": "a" })), Ok("a".to_string()));
        assert_eq!(made(&json!({ "exists": "b" })), Ok("b".to_string()));
        assert_eq!(made(&json!("forbidden")), Err("forbidden".to_string()));
    }
}

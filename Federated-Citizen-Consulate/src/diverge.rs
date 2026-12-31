//! The consulate's requests, as the civilization takes them: its own, and
//! those relayed to the civilization a citizen is on. Each is written as
//! the CLI writes its body, and each answer is read as the CLI prints it.
//!
//! Every request says why it is made. One the authorizer refuses, here or
//! there, is not made again; one it could not decide on was not done, and is
//! made once more ([`once_more`]).

use diverge_sdk::civilization::authorizer::Authorizer;
use diverge_sdk::civilization::endpoints::{agents, tools};
use futures_util::StreamExt as _;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::consulate::{Civilization, Found, Holder};
use crate::fault::{Fault, once_more, said};
use crate::store::Record;
use crate::{civilization, register};

/// The registry every image the consulate names is at.
const REGISTRY: &str = "registry.diverge.network";

/// The `federated-citizen` image a citizen is made of: the digest of its
/// release, set before the consulate is released. Version 1.0.0.
const CITIZEN_DIGEST: &str = "sha256:b5fcba28a49a9119629bd1e17909d51c7c612a238844c170f7fbc413d1fdacb2";

/// The `federated-citizen-gateway` image a citizen's gateway is made of, as
/// [`CITIZEN_DIGEST`]. Version 1.0.0.
const CITIZEN_GATEWAY_DIGEST: &str = "sha256:ac97b7b30fd5ddf534b2c4d90c0d5cec9b0ea41af26631d0c34ab5ee417d3cb8";

/// The `federated-citizen-passport` image a passport is made of, as
/// [`CITIZEN_DIGEST`]. Version 1.0.0.
const PASSPORT_DIGEST: &str = "sha256:4a18e3010335e59698a66d8ec1a4a96e2fbe8cebe3c6c6a3f82d3a37d19afee8";

/// The civilization, through the proxy beside the program.
pub struct Diverge;

/// A request, from the body the CLI would take.
fn request<T: DeserializeOwned>(body: Value) -> Result<T, Fault> {
    serde_json::from_value(body).map_err(|error| Fault::Failed(format!("the request was not one: {error}")))
}

/// An answer, as the CLI prints it.
fn answer<T: Serialize>(frame: &T) -> Value {
    serde_json::to_value(frame).unwrap_or(Value::Null)
}

/// An answer to a request made to do `doing`: a refusal or a failure told
/// from the rest, which is the request's own to read.
fn read(doing: &str, answer: Value) -> Result<Value, Fault> {
    let error = |error: &Value| diverge_sdk::shared::error::Error(error.clone());
    if answer == "unauthorized" {
        return Err(Fault::refused(doing, None));
    }
    if let Some(message) = answer.get("unauthorized_with_message") {
        return Err(Fault::refused(doing, Some(said(&error(message)))));
    }
    if let Some(why) = answer.get("unauthorized_with_error") {
        return Err(Fault::undecided(doing, &error(why)));
    }
    if let Some(why) = answer.get("error") {
        return Err(Fault::failed(doing, &error(why)));
    }
    Ok(answer)
}

/// An answer that is not the one wanted of `doing`, in words.
fn unwanted(doing: &str, answer: &Value) -> Fault {
    let why = match answer.as_str() {
        Some("not_found") => "there is none".to_string(),
        Some("active") => "it is in use right now".to_string(),
        Some("authorizer_not_found") => "there is no such authorizer there".to_string(),
        Some("template_not_found") => "there is no such tool template".to_string(),
        Some(kind) => kind.replace('_', " "),
        None => answer.to_string(),
    };
    Fault::Failed(format!("the civilization did not {doing}: {why}"))
}

/// The id of a template made, or there already.
fn made(doing: &str, answer: &Value) -> Result<String, Fault> {
    answer.get("created").or_else(|| answer.get("exists")).and_then(Value::as_str).map(str::to_string).ok_or_else(|| unwanted(doing, answer))
}

/// Whether what was to be gone is: deleted, taken, or not there.
fn gone(doing: &str, answer: &Value) -> Result<(), Fault> {
    match answer.as_str() {
        Some("deleted" | "detached" | "not_found") => Ok(()),
        _ => Err(unwanted(doing, answer)),
    }
}

/// The image of the repository at the digest.
fn image(repository: &str, digest: &str) -> Value {
    json!({ "digest": digest, "references": [{ "registry": REGISTRY, "name": repository }] })
}

/// One request with one answer, of the family `$family`, to do `$doing`: its
/// answer, read ([`read`]).
macro_rules! asked {
    ($($family:ident)::+, $doing:expr, $body:expr) => {{
        let frame: $($family)::+::client::request::Frame = request($body)?;
        let frame = &frame;
        once_more(|| async move { read($doing, answer(&civilization::ask(|handle| async move { $($family)::+::client::execute::execute(&handle, frame).await }).await?)) }).await
    }};
}

/// A citizen's gateway's template, as the civilization it is made on takes
/// it.
fn gateway_body(civilization: &str, authorizer: &Authorizer, why: &str) -> Value {
    json!({
        "justification": why,
        "relay": [civilization],
        "image": image("diverge/federated-citizen-gateway", CITIZEN_GATEWAY_DIGEST),
        "extra_memory": 0,
        "extra_disk": 0,
        "arguments": {},
        "authorizer": authorizer,
    })
}

/// A citizen's template, as the civilization it is made on takes it.
fn citizen_body(civilization: &str, gateway: &str, structured_decisions: bool, authorizer: &Authorizer, why: &str) -> Value {
    json!({
        "justification": why,
        "relay": [civilization],
        "type": "agent",
        "image": image("diverge/federated-citizen", CITIZEN_DIGEST),
        "extra_memory": 0,
        "extra_disk": 0,
        "arguments": { "gateway": gateway, "structured_decisions": structured_decisions },
        "authorizer": authorizer,
        "tools": [gateway],
    })
}

/// The passport's template of a record, whose authorizer is the consulate
/// `own`.
fn passport_body(record: &Record, own: &register::Registered, why: &str) -> Value {
    json!({
        "justification": why,
        "image": image("diverge/federated-citizen-passport", PASSPORT_DIGEST),
        "extra_memory": 0,
        "extra_disk": 0,
        "arguments": {
            "civilization": record.civilization,
            "agent": { "template": record.foreign_template, "index": record.foreign_index },
            "gateway": record.foreign_gateway,
            "structured_decisions": record.structured_decisions,
        },
        "authorizer": { "template": own.template, "agent": { "template": own.agent.template, "index": own.agent.index } },
    })
}

impl Civilization for Diverge {
    async fn foreign_gateway(&self, civilization: &str, authorizer: &Authorizer, why: &str) -> Result<String, Fault> {
        const DOING: &str = "make the citizen's gateway's template";
        made(DOING, &asked!(tools::templates::create, DOING, gateway_body(civilization, authorizer, why))?)
    }

    async fn foreign_template(&self, civilization: &str, gateway: &str, structured_decisions: bool, authorizer: &Authorizer, why: &str) -> Result<String, Fault> {
        const DOING: &str = "make the citizen's template";
        made(DOING, &asked!(agents::templates::create, DOING, citizen_body(civilization, gateway, structured_decisions, authorizer, why))?)
    }

    async fn foreign_create(&self, civilization: &str, template: &str, name: &str, why: &str) -> Result<Option<u64>, Fault> {
        const DOING: &str = "make the citizen";
        let answer = asked!(agents::create, DOING, json!({ "justification": why, "relay": [civilization], "template": template, "name": name }))?;
        if answer == "in_use" {
            return Ok(None);
        }
        answer.pointer("/created/index").and_then(Value::as_u64).map(Some).ok_or_else(|| unwanted(DOING, &answer))
    }

    async fn foreign_find(&self, civilization: &str, agent: Value, why: &str) -> Result<Option<Found>, Fault> {
        const DOING: &str = "read the citizen";
        let answer = asked!(agents::get, DOING, json!({ "justification": why, "relay": [civilization], "agent": agent }))?;
        if answer == "not_found" {
            return Ok(None);
        }
        let found = answer.get("found").ok_or_else(|| unwanted(DOING, &answer))?;
        match (found["template"].as_str(), found["index"].as_u64()) {
            (Some(template), Some(index)) => Ok(Some(Found { template: template.to_string(), index, name: found["name"].as_str().map(str::to_string) })),
            _ => Err(unwanted(DOING, &answer)),
        }
    }

    async fn foreign_delete(&self, civilization: &str, template: &str, index: u64, why: &str) -> Result<(), Fault> {
        const DOING: &str = "delete the citizen";
        gone(DOING, &asked!(agents::delete, DOING, json!({ "justification": why, "relay": [civilization], "agent": { "template": template, "index": index } }))?)
    }

    async fn passport(&self, record: &Record, why: &str) -> Result<String, Fault> {
        const DOING: &str = "make a passport's template";
        let own = register::registered().ok_or_else(|| Fault::Failed("the consulate is not registered".to_string()))?;
        made(DOING, &asked!(tools::templates::create, DOING, passport_body(record, own, why))?)
    }

    async fn template_exists(&self, id: &str, why: &str) -> Result<bool, Fault> {
        const DOING: &str = "read a passport's template";
        let answer = asked!(tools::templates::get, DOING, json!({ "justification": why, "id": id, "arguments": false }))?;
        match answer.get("found") {
            Some(_) => Ok(true),
            None if answer == "not_found" => Ok(false),
            None => Err(unwanted(DOING, &answer)),
        }
    }

    async fn delete_template(&self, id: &str, why: &str) -> Result<(), Fault> {
        const DOING: &str = "delete a passport's template";
        gone(DOING, &asked!(tools::templates::delete, DOING, json!({ "justification": why, "id": id }))?)
    }

    async fn holders(&self, id: &str, attached: bool, why: &str) -> Result<Vec<Holder>, Fault> {
        const DOING: &str = "list which agents have a passport";
        let mut body = json!({ "justification": why, "ids": [id], "arguments": false });
        if attached {
            body["attached"] = Value::Bool(true);
        }
        let frame: &tools::list::client::request::Frame = &request(body)?;
        once_more(|| async move {
            let (mut listed, _cancel) = civilization::open(|handle| async move { tools::list::client::execute::execute(&handle, frame).await }).await?;
            let mut holders = Vec::new();
            while let Some(frame) = listed.next().await {
                let answer = read(DOING, answer(&frame.map_err(|error| Fault::Failed(error.to_string()))?))?;
                if answer == "listed" {
                    return Ok(holders);
                }
                let Some(tool) = answer.get("added") else { return Err(unwanted(DOING, &answer)) };
                if let Some(agent) = tool.pointer("/owner/agent") {
                    let name = agent.get("name").and_then(Value::as_str).map(str::to_string);
                    holders.push(Holder { agent: json!({ "template": agent["template"], "index": agent["index"] }), name });
                }
            }
            Err(Fault::Failed(format!("the civilization stopped answering, asked to {DOING}")))
        })
        .await
    }

    async fn attach(&self, agent: &str, id: &str, why: &str) -> Result<(), Fault> {
        const DOING: &str = "give the passport to the agent";
        match asked!(agents::attach, DOING, json!({ "justification": why, "agent": { "name": agent }, "template": id }))? {
            answer if answer == "attached" => Ok(()),
            answer if answer == "not_found" => Err(Fault::Failed("there is no such agent".to_string())),
            answer => Err(unwanted(DOING, &answer)),
        }
    }

    async fn detach(&self, holder: &Holder, id: &str, why: &str) -> Result<(), Fault> {
        const DOING: &str = "take a passport from an agent";
        gone(DOING, &asked!(agents::detach, DOING, json!({ "justification": why, "agent": holder.agent, "templates": [id] }))?)
    }

    async fn delete_tool(&self, holder: &Holder, id: &str, why: &str) -> Result<(), Fault> {
        const DOING: &str = "delete a passport";
        gone(DOING, &asked!(tools::delete, DOING, json!({ "justification": why, "tool": { "template": id, "owner": { "agent": holder.agent } } }))?)
    }

    async fn random(&self) -> Result<String, Fault> {
        use tokio::io::AsyncReadExt as _;
        let failed = |error: std::io::Error| Fault::Failed(format!("the system's randomness could not be read: {error}"));
        let mut bytes = [0u8; 6];
        tokio::fs::File::open("/dev/urandom").await.map_err(failed)?.read_exact(&mut bytes).await.map_err(failed)?;
        Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record() -> Record {
        Record { id: 1, civilization: "4fT9qZ".into(), foreign_template: "ft".into(), foreign_index: 3, foreign_gateway: "fg".into(), structured_decisions: true, passport: None, status: None, deleting: false }
    }

    #[test]
    fn each_template_is_one_the_civilization_takes() {
        let gateway: tools::templates::create::client::request::Frame = request(gateway_body("4fT9qZ", &Authorizer::ADMIN, "why")).unwrap();
        assert_eq!(serde_json::to_value(&gateway).unwrap()["authorizer"], "admin");
        let citizen: agents::templates::create::client::request::Frame = request(citizen_body("4fT9qZ", "fg", true, &Authorizer::ADMIN, "why")).unwrap();
        let citizen = serde_json::to_value(&citizen).unwrap();
        assert_eq!((&citizen["tools"], &citizen["arguments"]), (&json!(["fg"]), &json!({ "gateway": "fg", "structured_decisions": true })));
        assert_eq!((&citizen["relay"], &citizen["justification"]), (&json!(["4fT9qZ"]), &json!("why")));
        let own = register::Registered { template: "ct".into(), agent: diverge_sdk::civilization::key::exact::Agent { template: "at".into(), index: 5 } };
        let passport: tools::templates::create::client::request::Frame = request(passport_body(&record(), &own, "why")).unwrap();
        let passport = serde_json::to_value(&passport).unwrap();
        assert_eq!(passport["authorizer"], json!({ "template": "ct", "agent": { "template": "at", "index": 5 } }), "this very consulate");
        assert_eq!(passport["arguments"], json!({ "civilization": "4fT9qZ", "agent": { "template": "ft", "index": 3 }, "gateway": "fg", "structured_decisions": true }));
        assert!(passport.get("relay").is_none());
    }

    #[test]
    fn every_other_request_is_one() {
        assert!(request::<agents::create::client::request::Frame>(json!({ "justification": "why", "template": "t", "name": "ann", "relay": ["4fT9qZ"] })).is_ok());
        for agent in [json!({ "template": "t", "index": 0 }), json!({ "name": "ann" })] {
            assert!(request::<agents::get::client::request::Frame>(json!({ "justification": "why", "agent": agent, "relay": ["4fT9qZ"] })).is_ok());
        }
        assert!(request::<agents::delete::client::request::Frame>(json!({ "justification": "why", "agent": { "template": "t", "index": 0 }, "relay": ["4fT9qZ"] })).is_ok());
        assert!(request::<tools::templates::get::client::request::Frame>(json!({ "justification": "why", "id": "p", "arguments": false })).is_ok());
        assert!(request::<tools::templates::delete::client::request::Frame>(json!({ "justification": "why", "id": "p" })).is_ok());
        let listed: tools::list::client::request::Frame = request(json!({ "justification": "why", "ids": ["p"], "arguments": false, "attached": true })).unwrap();
        assert_eq!((listed.filter.ids, listed.filter.attached), (vec!["p".to_string()], Some(true)));
        assert!(request::<agents::attach::client::request::Frame>(json!({ "justification": "why", "agent": { "name": "alice" }, "template": "p" })).is_ok());
        assert!(request::<agents::detach::client::request::Frame>(json!({ "justification": "why", "agent": { "template": "t", "index": 1 }, "templates": ["p"] })).is_ok());
        assert!(request::<tools::delete::client::request::Frame>(json!({ "justification": "why", "tool": { "template": "p", "owner": { "agent": { "template": "t", "index": 1 } } } })).is_ok());
    }

    #[test]
    fn a_refusal_is_told_from_a_failure_and_from_no_decision() {
        use agents::attach::server::response::Frame;
        let error = || diverge_sdk::shared::error::Error(json!("it did not start"));
        let read = |frame: Frame| read("do it", answer(&frame));
        assert_eq!(read(Frame::Attached), Ok(json!("attached")));
        assert!(matches!(read(Frame::Unauthorized), Err(Fault::Refused(_))));
        assert_eq!(read(Frame::UnauthorizedWithMessage("ask Ronald".into())), Err(Fault::Refused("this consulate is not authorized to do it: ask Ronald".into())));
        assert!(matches!(read(Frame::UnauthorizedWithError(error())), Err(Fault::Undecided(why)) if why.ends_with("it did not start")));
        assert!(matches!(read(Frame::Error(error())), Err(Fault::Failed(why)) if why.ends_with("it did not start")));
    }

    #[test]
    fn what_was_to_be_gone_is_gone_or_why_not() {
        assert_eq!(made("make it", &json!({ "exists": "b" })), Ok("b".to_string()));
        assert!(made("make it", &json!("authorizer_not_found")).unwrap_err().to_string().contains("no such authorizer"));
        assert_eq!(gone("delete it", &json!("not_found")), Ok(()));
        assert!(gone("delete it", &json!({ "in_use": { "agent_templates": ["x"] } })).unwrap_err().to_string().contains("in_use"));
    }
}

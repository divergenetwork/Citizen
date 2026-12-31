//! `POST /authorizer`: what the passports this consulate makes may ask of
//! the civilization.
//!
//! Every passport's template names the consulate as its authorizer, so the
//! civilization puts each request a passport makes to it. The rules:
//!
//! 1. **The caller is a passport this consulate made**: a tool of the
//!    template one of its records names, owned by an agent. The civilization
//!    states who is asking, and no caller can state another.
//! 2. **`tools/api`**: a `POST` beneath `/api/passport/`, of the gateway of
//!    the citizen the record is of, relayed to that citizen's civilization
//!    alone.
//! 3. **`agents/message` and `logs/list`**: of the agent that owns the
//!    passport, here, and of no other.
//! 4. **Anything else is refused**, with what a passport may do.
//! 5. **Where the database does not answer, there is no answer**: `500`,
//!    which the civilization tells the passport as an authorizer that could
//!    not decide, so the passport asks again.
//! 6. **It waits for no tool call of the consulate's**: attaching a passport
//!    starts it, and it asks at once, before the attach is answered.

use axum::Json;
use axum::http::StatusCode;
use diverge_sdk::civilization::creator::Creator;
use diverge_sdk::civilization::endpoints::logs::Subject;
use diverge_sdk::civilization::endpoints::{agents, logs, tools};
use diverge_sdk::civilization::{key, reference};
use diverge_sdk::shared::containers::authorizer::request::Request;
use diverge_sdk::shared::containers::authorizer::response::Answer;
use serde_json::{Value, json};

use crate::mcp::CONSULATE;
use crate::store::{Record, Store};

/// What anything refused is told.
const REFUSED: &str = "a consulate authorizes only the passports it made, and each only to reach its own citizen's gateway, and to message its own agent and read that agent's log";

/// What a passport's own requests are beneath, at its citizen's gateway.
const BENEATH: &str = "/api/passport/";

/// Rules 2 and 3: whether the passport of the record, owned by the agent,
/// may make the request at `path`.
fn may(record: &Record, agent: &key::Agent, path: &str, request: Value) -> bool {
    let own = reference::Agent::TemplateIndex { template: agent.template.clone(), index: agent.index };
    match path {
        "tools/api" => serde_json::from_value::<tools::api::client::request::Frame>(request).is_ok_and(|request| {
            let citizen = reference::Agent::TemplateIndex { template: record.foreign_template.clone(), index: record.foreign_index };
            let gateway = reference::Tool { template: record.foreign_gateway.clone(), owner: reference::Owner::Agent(citizen) };
            // The civilizations it is relayed through, as they are written.
            let relayed = serde_json::to_value(&request.relay).is_ok_and(|relay| relay == json!([record.civilization]));
            relayed && request.tool == gateway && request.head.method == "POST" && request.head.path.starts_with(BENEATH) && !request.head.path.contains("..")
        }),
        "agents/message" => serde_json::from_value::<agents::message::client::request::Frame>(request).is_ok_and(|request| request.relay.is_none() && request.agent == own),
        "logs/list" => serde_json::from_value::<logs::list::client::request::Frame>(request).is_ok_and(|request| request.relay.is_none() && request.of == Subject::Agent(own)),
        _ => false,
    }
}

/// The module's rules, by the records of `store`.
async fn decide(store: &Store, asked: Request) -> Result<bool, String> {
    let Creator::Tool(tool) = asked.caller else { return Ok(false) };
    let key::Owner::Agent(agent) = tool.owner else { return Ok(false) };
    Ok(store.of_passport(&tool.template).await?.is_some_and(|record| may(&record, &agent, &asked.path, asked.request)))
}

/// `POST /authorizer`: the module's rules.
pub async fn authorize(Json(asked): Json<Request>) -> Result<Json<Answer>, (StatusCode, Json<Value>)> {
    match decide(&CONSULATE.store, asked).await {
        Ok(authorized) => Ok(Json(Answer { authorized, message: (!authorized).then(|| REFUSED.to_string()) })),
        // Rule 5.
        Err(why) => Err((StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "kind": "database", "error": why })))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A store of one citizen, whose passport is `p`.
    async fn store() -> Store {
        let store = Store::memory();
        let record = Record { id: 0, civilization: "4fT9qZ".into(), foreign_template: "ft".into(), foreign_index: 3, foreign_gateway: "fg".into(), structured_decisions: true, passport: None, status: None, deleting: false };
        let id = store.add(&record).await.unwrap();
        store.set_passport(id, Some("p")).await.unwrap();
        store
    }

    fn passport() -> Value {
        json!({ "type": "tool", "template": "p", "owner": { "agent": { "template": "at", "index": 1, "name": "alice" } } })
    }

    fn api() -> Value {
        json!({ "justification": "why", "relay": ["4fT9qZ"], "tool": { "template": "fg", "owner": { "agent": { "template": "ft", "index": 3 } } }, "method": "POST", "path": "/api/passport/run", "headers": [] })
    }

    fn message() -> Value {
        json!({ "justification": "why", "agent": { "template": "at", "index": 1 }, "type": "chat", "content": [{ "type": "text", "text": "hello" }] })
    }

    fn log() -> Value {
        json!({ "justification": "why", "of": { "type": "agent", "template": "at", "index": 1 }, "last": 1, "include": ["active"] })
    }

    async fn asked(caller: Value, path: &str, request: Value) -> bool {
        let asked: Request = serde_json::from_value(json!({ "caller": caller, "path": path, "request": request })).expect("a question");
        decide(&store().await, asked).await.expect("an answer")
    }

    /// The request with one member of it, by its pointer, changed.
    fn with(mut request: Value, at: &str, value: Value) -> Value {
        match request.pointer_mut(at) {
            Some(member) => *member = value,
            None => request[&at[1..]] = value,
        }
        request
    }

    #[tokio::test]
    async fn a_passport_does_its_own_three_things() {
        assert!(asked(passport(), "tools/api", api()).await);
        assert!(asked(passport(), "agents/message", message()).await);
        assert!(asked(passport(), "logs/list", log()).await);
    }

    #[tokio::test]
    async fn one_thing_wrong_is_refused() {
        let mut unrelayed = api();
        unrelayed.as_object_mut().unwrap().remove("relay");
        for request in [
            unrelayed,
            with(api(), "/relay", json!(["other"])),
            with(api(), "/relay", json!(["4fT9qZ", "4fT9qZ"])),
            with(api(), "/tool/template", json!("another")),
            with(api(), "/tool/owner", json!("template")),
            with(api(), "/tool/owner/agent/index", json!(4)),
            with(api(), "/tool/owner/agent/template", json!("another")),
            with(api(), "/method", json!("GET")),
            with(api(), "/path", json!("/api/deliver")),
            with(api(), "/path", json!("/api/passport")),
            with(api(), "/path", json!("/api/passport/../deliver")),
        ] {
            assert!(!asked(passport(), "tools/api", request.clone()).await, "{request}");
        }
        for (path, request) in [
            ("agents/message", with(message(), "/agent/index", json!(2))),
            ("agents/message", with(message(), "/agent", json!({ "name": "alice" }))),
            ("agents/message", with(message(), "/relay", json!(["4fT9qZ"]))),
            ("logs/list", with(log(), "/of/template", json!("another"))),
            ("logs/list", with(log(), "/of", json!({ "type": "tool", "template": "p", "owner": { "agent": { "template": "at", "index": 1 } } }))),
            ("logs/list", with(log(), "/relay", json!(["4fT9qZ"]))),
            // A request at another's path, and one no passport makes.
            ("tools/frontend", api()),
            ("agents/message", log()),
            ("agents/delete", json!({ "agent": { "template": "at", "index": 1 } })),
        ] {
            assert!(!asked(passport(), path, request.clone()).await, "{path} {request}");
        }
    }

    #[tokio::test]
    async fn only_a_passport_made_here_is_authorized() {
        for caller in [
            json!({ "type": "tool", "template": "another", "owner": { "agent": { "template": "at", "index": 1 } } }),
            json!({ "type": "tool", "template": "p", "owner": "template" }),
            json!({ "type": "agent", "template": "at", "index": 1 }),
            json!({ "type": "agent", "template": "p", "index": 1 }),
            json!({ "type": "client", "identity": { "issuer": "i", "subject": "s" } }),
        ] {
            assert!(!asked(caller.clone(), "agents/message", message()).await, "{caller}");
        }
    }
}

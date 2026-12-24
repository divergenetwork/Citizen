//! `POST /register`: who the gateway is, once, and what it asks of the
//! civilization.
//!
//! The rules:
//!
//! 1. Arguments that are not [`Arguments`] are `400`.
//! 2. The gateway is one agent's: its image's scope is `instance`. A
//!    registration that says it is owned by anything but an agent is
//!    `400`.
//! 3. A second registration, whatever it carries, is `409`.
//! 4. Otherwise `200`, declaring no dependency, and [`permissions`].

use std::sync::OnceLock;

use axum::Json;
use axum::http::StatusCode;
use diverge_sdk::civilization::{key, reference};
use diverge_sdk::container_proxy::inside::register;
use diverge_sdk::container_proxy::inside::register::response::Response;
use diverge_sdk::shared::containers::request::Which;
use diverge_sdk::shared::permission::{Grant, agents};
use serde_json::{Value, json};

use crate::arguments::Arguments;

/// The agent the gateway is of: its template and its index.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Agent {
    /// Its agent template.
    pub template: String,
    /// Its index under that template.
    pub index: u64,
}

impl Agent {
    /// The agent, as a request of the civilization names it.
    pub fn reference(&self) -> reference::Agent {
        reference::Agent::TemplateIndex { template: self.template.clone(), index: self.index }
    }
}

/// What the one registration gave.
#[derive(Debug, Clone)]
pub struct Registered {
    /// The agent the gateway is of.
    pub agent: Agent,
}

/// The one registration.
static REGISTERED: OnceLock<Registered> = OnceLock::new();

/// The registration; `None` before it.
pub fn registered() -> Option<&'static Registered> {
    REGISTERED.get()
}

/// What the gateway asks of the civilization, over the agent that has it:
/// `get`, for `whoami`, and `connect`, to use its tools as it.
pub fn permissions() -> Vec<Grant> {
    vec![Grant::Agents(agents::Permission::Over { actions: vec![agents::Over::Get, agents::Over::Connect], within: agents::Within::Attached })]
}

/// A refusal, with its kind and why.
fn refused(status: StatusCode, kind: &str, error: &str) -> (StatusCode, Json<Value>) {
    (status, Json(json!({ "kind": kind, "error": error })))
}

/// Rule 2: the agent a registration says the gateway is owned by.
pub fn owner(which: &Which) -> Option<Agent> {
    match which {
        Which::Owner(key::Owner::Agent(agent)) => Some(Agent { template: agent.template.clone(), index: agent.index }),
        _ => None,
    }
}

/// `POST /register`: rules 1 to 4.
pub async fn register(Json(request): Json<register::request::Request>) -> Result<(StatusCode, Json<Response>), (StatusCode, Json<Value>)> {
    // Rule 1.
    serde_json::from_value::<Arguments>(request.arguments).map_err(|error| refused(StatusCode::BAD_REQUEST, "arguments", &error.to_string()))?;
    // Rule 2.
    let Some(agent) = owner(&request.which) else {
        return Err(refused(StatusCode::BAD_REQUEST, "owner", "the gateway is one agent's, and this registration says otherwise"));
    };
    // Rules 3 and 4.
    if REGISTERED.set(Registered { agent }).is_err() {
        return Err(refused(StatusCode::CONFLICT, "registered", "the gateway is registered, and it never changes"));
    }
    Ok((StatusCode::OK, Json(Response { dependencies: Vec::new(), permissions: permissions() })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn permissions_are_these_and_no_more() {
        assert_eq!(serde_json::to_value(permissions()).unwrap(), json!([{ "agents": { "actions": ["get", "connect"], "within": "attached" } }]));
    }

    #[test]
    fn only_an_agent_owns_it() {
        let which: Which = serde_json::from_value(json!({ "owner": { "agent": { "template": "t", "index": 3 } } })).unwrap();
        assert_eq!(owner(&which), Some(Agent { template: "t".into(), index: 3 }));
        let which: Which = serde_json::from_value(json!({ "owner": "template" })).unwrap();
        assert_eq!(owner(&which), None);
    }
}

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
//! 4. Otherwise `200`, declaring no dependency, and [`permissions`]:
//!    among them, one `request` grant for each of the arguments'
//!    `requests`.

use std::sync::OnceLock;

use axum::Json;
use axum::http::StatusCode;
use diverge_sdk::container_proxy::inside::register;
use diverge_sdk::container_proxy::inside::register::response::Response;
use diverge_sdk::civilization::{key, reference};
use diverge_sdk::shared::containers::request::Which;
use diverge_sdk::shared::permission::{Grant, agents, tools};
use serde_json::{Value, json};

use crate::arguments::{Arguments, Request};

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
    /// The gateway itself, as a request of the civilization names it.
    pub own: reference::Tool,
    /// Whom it may ask to connect an agent of their own.
    pub requests: Vec<Request>,
}

/// The one registration.
static REGISTERED: OnceLock<Registered> = OnceLock::new();

/// The registration; `None` before it.
pub fn registered() -> Option<&'static Registered> {
    REGISTERED.get()
}

/// What the gateway asks of the civilization:
///
/// - over the agent that has it: `get`, for `whoami`, and `connect`, to
///   use its tools as it;
/// - over itself: `get`, to read the URL its API is exposed at;
/// - `request`, over each of `requests`, to ask for an agent of one's
///   own to be connected.
pub fn permissions(requests: &[Request]) -> Vec<Grant> {
    let mut grants = vec![
        Grant::Agents(agents::Permission::Over { actions: vec![agents::Over::Get, agents::Over::Connect], within: agents::Within::Attached }),
        Grant::Tools(tools::Permission::Over { actions: vec![tools::Over::Get], within: tools::Within::Itself }),
    ];
    grants.extend(requests.iter().cloned().map(Grant::from));
    grants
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
    let arguments = serde_json::from_value::<Arguments>(request.arguments).map_err(|error| refused(StatusCode::BAD_REQUEST, "arguments", &error.to_string()))?;
    // Rule 2.
    let Some(agent) = owner(&request.which) else {
        return Err(refused(StatusCode::BAD_REQUEST, "owner", "the gateway is one agent's, and this registration says otherwise"));
    };
    let own = reference::Tool { template: request.template, owner: reference::Owner::Agent(agent.reference()) };
    // Rules 3 and 4.
    let permissions = permissions(&arguments.requests);
    if REGISTERED.set(Registered { agent, own, requests: arguments.requests }).is_err() {
        return Err(refused(StatusCode::CONFLICT, "registered", "the gateway is registered, and it never changes"));
    }
    tokio::spawn(crate::asked::run());
    Ok((StatusCode::OK, Json(Response { dependencies: Vec::new(), permissions })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn permissions_are_these_and_no_more() {
        let written = serde_json::to_value(permissions(&[])).unwrap();
        assert_eq!(written, json!([{ "agents": { "actions": ["get", "connect"], "within": "attached" } }, { "tools": { "actions": ["get"], "within": "self" } }]));
        let written = serde_json::to_value(permissions(&[Request::Accounts(diverge_sdk::shared::permission::Reach::Any)])).unwrap();
        assert_eq!(written[2], json!({ "accounts": { "actions": ["request"], "within": "any" } }));
    }

    #[test]
    fn only_an_agent_owns_it() {
        let which: Which = serde_json::from_value(json!({ "owner": { "agent": { "template": "t", "index": 3 } } })).unwrap();
        assert_eq!(owner(&which), Some(Agent { template: "t".into(), index: 3 }));
        let which: Which = serde_json::from_value(json!({ "owner": "template" })).unwrap();
        assert_eq!(owner(&which), None);
    }
}

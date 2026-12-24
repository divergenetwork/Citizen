//! `POST /register`: who the passport is, once, and what it asks of the
//! civilization.
//!
//! The rules:
//!
//! 1. Arguments that are not [`Arguments`] are `400`.
//! 2. The passport is one agent's: its image's scope is `instance`. A
//!    registration that says it is owned by anything but an agent is
//!    `400`.
//! 3. A second registration, whatever it carries, is `409`.
//! 4. Otherwise `200`, declaring no dependency, and [`permissions`].
//! 5. The link to the citizen and the watch on the agent's runs are
//!    begun then, beside the answer, and not waited for: the civilization
//!    reads nothing the passport sends it until this answer is out.

use std::sync::OnceLock;

use axum::Json;
use axum::http::StatusCode;
use diverge_sdk::civilization::endpoints::civilizations::CivilizationId;
use diverge_sdk::civilization::{key, reference};
use diverge_sdk::container_proxy::inside::register;
use diverge_sdk::container_proxy::inside::register::response::Response;
use diverge_sdk::shared::containers::request::Which;
use diverge_sdk::shared::permission::{Grant, Reach, agents, civilizations};
use serde_json::{Value, json};

use crate::arguments::Arguments;

/// The agent the passport is of: its template and its index.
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
    /// The agent the passport is of.
    pub agent: Agent,
    /// The passport's own tool template, by id: how its messages are
    /// told from others' in the agent's log.
    pub template: String,
    /// The arguments.
    pub arguments: Arguments,
}

/// The one registration.
static REGISTERED: OnceLock<Registered> = OnceLock::new();

/// The registration; `None` before it.
pub fn registered() -> Option<&'static Registered> {
    REGISTERED.get()
}

/// What the passport asks of the civilization: `relay` to the citizen's
/// civilization, which every request of the citizen is; and, over the agent
/// that has it, `message`, to deliver to it, and `logs`, to know when its
/// runs begin and end.
pub fn permissions(civilization: CivilizationId) -> Vec<Grant> {
    vec![
        Grant::Civilizations(civilizations::Permission::Over { actions: vec![civilizations::Over::Relay], within: Reach::Listed(civilizations::Listed { ids: vec![civilization] }) }),
        Grant::Agents(agents::Permission::Over { actions: vec![agents::Over::Message, agents::Over::Logs], within: agents::Within::Attached }),
    ]
}

/// A refusal, with its kind and why.
fn refused(status: StatusCode, kind: &str, error: &str) -> (StatusCode, Json<Value>) {
    (status, Json(json!({ "kind": kind, "error": error })))
}

/// Rule 2: the agent a registration says the passport is owned by.
pub fn owner(which: &Which) -> Option<Agent> {
    match which {
        Which::Owner(key::Owner::Agent(agent)) => Some(Agent { template: agent.template.clone(), index: agent.index }),
        _ => None,
    }
}

/// `POST /register`: rules 1 to 5.
pub async fn register(Json(request): Json<register::request::Request>) -> Result<(StatusCode, Json<Response>), (StatusCode, Json<Value>)> {
    // Rule 1.
    let arguments = serde_json::from_value::<Arguments>(request.arguments).map_err(|error| refused(StatusCode::BAD_REQUEST, "arguments", &error.to_string()))?;
    // Rule 2.
    let Some(agent) = owner(&request.which) else {
        return Err(refused(StatusCode::BAD_REQUEST, "owner", "the passport is one agent's, and this registration says otherwise"));
    };
    let permissions = permissions(arguments.civilization);
    // Rule 3.
    if REGISTERED.set(Registered { agent, template: request.template, arguments }).is_err() {
        return Err(refused(StatusCode::CONFLICT, "registered", "the passport is registered, and it never changes"));
    }
    // Rule 5.
    tokio::spawn(crate::link::run());
    tokio::spawn(crate::runs::run());
    // Rule 4.
    Ok((StatusCode::OK, Json(Response { dependencies: Vec::new(), permissions })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn permissions_are_these_and_no_more() {
        let civilization: CivilizationId = serde_json::from_value(json!("4fT9qZ")).unwrap();
        assert_eq!(
            serde_json::to_value(permissions(civilization)).unwrap(),
            json!([{ "civilizations": { "actions": ["relay"], "within": { "ids": ["4fT9qZ"] } } }, { "agents": { "actions": ["message", "logs"], "within": "attached" } }])
        );
    }

    #[test]
    fn only_an_agent_owns_it() {
        let which: Which = serde_json::from_value(json!({ "owner": { "agent": { "template": "t", "index": 3 } } })).unwrap();
        assert_eq!(owner(&which), Some(Agent { template: "t".into(), index: 3 }));
        let which: Which = serde_json::from_value(json!({ "owner": "template" })).unwrap();
        assert_eq!(owner(&which), None);
    }
}

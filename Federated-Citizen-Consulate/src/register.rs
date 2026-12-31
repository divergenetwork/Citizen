//! `POST /register`: who the consulate is, once.
//!
//! The rules:
//!
//! 1. Arguments that are not [`Arguments`] are `400`.
//! 2. The consulate is one agent's: its image's scope is `instance`. A
//!    registration that says it is owned by anything but an agent is
//!    `400`.
//! 3. A second registration, whatever it carries, is `409`.
//! 4. Otherwise `204`.

use axum::Json;
use axum::http::StatusCode;
use diverge_sdk::civilization::key::{self, exact};
use diverge_sdk::container_proxy::inside::register;
use diverge_sdk::shared::containers::request::Which;
use serde_json::{Value, json};
use tokio::sync::OnceCell;

use crate::arguments::Arguments;

/// What the one registration gave: which tool the consulate is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Registered {
    /// Its tool template.
    pub template: String,
    /// The agent it is of.
    pub agent: exact::Agent,
}

/// The one registration.
static REGISTERED: OnceCell<Registered> = OnceCell::const_new();

/// The registration; `None` before it.
pub fn registered() -> Option<&'static Registered> {
    REGISTERED.get()
}

/// A refusal, with its kind and why.
fn refused(status: StatusCode, kind: &str, error: &str) -> (StatusCode, Json<Value>) {
    (status, Json(json!({ "kind": kind, "error": error })))
}

/// `POST /register`: rules 1 to 4.
pub async fn register(Json(request): Json<register::request::Request>) -> Result<StatusCode, (StatusCode, Json<Value>)> {
    // Rule 1.
    serde_json::from_value::<Arguments>(request.arguments).map_err(|error| refused(StatusCode::BAD_REQUEST, "arguments", &error.to_string()))?;
    // Rule 2.
    let Which::Owner(key::Owner::Agent(agent)) = request.which else {
        return Err(refused(StatusCode::BAD_REQUEST, "owner", "the consulate is one agent's, and this registration says otherwise"));
    };
    // Rule 3.
    if REGISTERED.set(Registered { template: request.template, agent: exact::Agent { template: agent.template, index: agent.index } }).is_err() {
        return Err(refused(StatusCode::CONFLICT, "registered", "the consulate is registered, and it never changes"));
    }
    // Rule 4.
    Ok(StatusCode::NO_CONTENT)
}

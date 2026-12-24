//! `POST /register`: who the consulate is, once, and what it asks of the
//! civilization.
//!
//! The rules:
//!
//! 1. Arguments that are not [`Arguments`] are `400`.
//! 2. The consulate is one agent's: its image's scope is `instance`. A
//!    registration that says it is owned by anything but an agent is
//!    `400`.
//! 3. A second registration, whatever it carries, is `409`.
//! 4. Otherwise `200`, declaring no dependency, and [`permissions`].

use std::sync::OnceLock;

use axum::Json;
use axum::http::StatusCode;
use diverge_sdk::civilization::key;
use diverge_sdk::container_proxy::inside::register;
use diverge_sdk::container_proxy::inside::register::response::Response;
use diverge_sdk::shared::containers::request::Which;
use diverge_sdk::shared::permission::Grant;
use serde_json::{Value, json};

use crate::arguments::Arguments;

/// The one registration.
static REGISTERED: OnceLock<()> = OnceLock::new();

/// What the consulate asks of the civilization:
///
/// - `relay` to any remote civilization: a citizen is made on the one a
///   request names, and every request of its is relayed there;
/// - `create`, `get` and `delete` over tool templates: the passports;
/// - `attach` and `detach` of any tool template to any agent: handing a
///   passport to an agent, and taking it back;
/// - `list` over tools: which agents have a passport.
pub fn permissions() -> Vec<Grant> {
    serde_json::from_value(json!([
        { "civilizations": { "actions": ["relay"], "within": "any" } },
        { "tools_templates": ["create"] },
        { "tools_templates": { "actions": ["get", "delete"], "within": "any" } },
        { "tools_templates": { "actions": ["attach", "detach"], "within": "any", "agents": "any" } },
        { "tools": { "actions": ["list"], "within": "any" } },
    ]))
    .expect("the consulate's grants are grants")
}

/// A refusal, with its kind and why.
fn refused(status: StatusCode, kind: &str, error: &str) -> (StatusCode, Json<Value>) {
    (status, Json(json!({ "kind": kind, "error": error })))
}

/// `POST /register`: rules 1 to 4.
pub async fn register(Json(request): Json<register::request::Request>) -> Result<(StatusCode, Json<Response>), (StatusCode, Json<Value>)> {
    // Rule 1.
    serde_json::from_value::<Arguments>(request.arguments).map_err(|error| refused(StatusCode::BAD_REQUEST, "arguments", &error.to_string()))?;
    // Rule 2.
    if !matches!(request.which, Which::Owner(key::Owner::Agent(_))) {
        return Err(refused(StatusCode::BAD_REQUEST, "owner", "the consulate is one agent's, and this registration says otherwise"));
    }
    // Rule 3.
    if REGISTERED.set(()).is_err() {
        return Err(refused(StatusCode::CONFLICT, "registered", "the consulate is registered, and it never changes"));
    }
    // Rule 4.
    Ok((StatusCode::OK, Json(Response { dependencies: Vec::new(), permissions: permissions() })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn permissions_are_these_and_no_more() {
        assert_eq!(
            serde_json::to_value(permissions()).unwrap(),
            json!([
                { "civilizations": { "actions": ["relay"], "within": "any" } },
                { "tools_templates": ["create"] },
                { "tools_templates": { "actions": ["get", "delete"], "within": "any" } },
                { "tools_templates": { "actions": ["attach", "detach"], "within": "any", "agents": "any" } },
                { "tools": { "actions": ["list"], "within": "any" } },
            ])
        );
    }
}

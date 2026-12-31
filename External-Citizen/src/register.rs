//! `POST /register`: who the agent is and which its gateway is, once.
//!
//! The rules:
//!
//! 1. Arguments that are not [`Arguments`] are `400`, and so is a
//!    registration with no index, which is not an agent's.
//! 2. The agent's gateway is the tool its `gateway` argument names, owned
//!    by this very agent: the gateway's image is of scope `instance`, and
//!    the agent's template lists it.
//! 3. A second registration, whatever it carries, is `409`.
//! 4. Otherwise `204`.
//! 5. The watch on the gateway is begun then, beside the answer
//!    ([`pump`](crate::pump)), and not waited for: the civilization reads
//!    nothing the agent sends it until this answer is out.

use axum::Json;
use axum::http::StatusCode;
use diverge_sdk::civilization::reference;
use diverge_sdk::container_proxy::inside::register::request::Request;
use diverge_sdk::shared::containers::request::Which;
use serde_json::{Value, json};
use tokio::sync::OnceCell;

use crate::arguments::Arguments;

/// The agent's gateway, as the civilization's requests name it, kept at the
/// one registration.
static GATEWAY: OnceCell<reference::Tool> = OnceCell::const_new();

/// The agent's gateway; `None` before the registration.
pub fn gateway_tool() -> Option<&'static reference::Tool> {
    GATEWAY.get()
}

/// A refusal, with its kind and why.
fn refused(status: StatusCode, kind: &str, error: &str) -> (StatusCode, Json<Value>) {
    (status, Json(json!({ "kind": kind, "error": error })))
}

/// Rules 1 and 2: the gateway of the agent a registration is of.
fn gateway(request: Request) -> Result<reference::Tool, (StatusCode, Json<Value>)> {
    let arguments = serde_json::from_value::<Arguments>(request.arguments).map_err(|error| refused(StatusCode::BAD_REQUEST, "arguments", &error.to_string()))?;
    let Which::Index(index) = request.which else {
        return Err(refused(StatusCode::BAD_REQUEST, "which", "an agent is registered with its index"));
    };
    let own = reference::Agent::TemplateIndex { template: request.template, index };
    Ok(reference::Tool { template: arguments.gateway, owner: reference::Owner::Agent(own) })
}

/// `POST /register`: rules 1 to 5.
pub async fn register(Json(request): Json<Request>) -> Result<StatusCode, (StatusCode, Json<Value>)> {
    if GATEWAY.set(gateway(request)?).is_err() {
        return Err(refused(StatusCode::CONFLICT, "registered", "the agent is registered, and it never changes"));
    }
    // Rule 5.
    tokio::spawn(crate::pump::pump());
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn registration(which: Value, arguments: Value) -> Request {
        let mut request = json!({ "kind": "agent", "template": "9f2c", "image": { "digest": "sha256:aa", "references": [] }, "arguments": arguments });
        request.as_object_mut().expect("an object").extend(which.as_object().expect("an object").clone());
        serde_json::from_value(request).expect("a registration")
    }

    #[test]
    fn the_gateway_is_the_one_named_and_this_agents_own() {
        let gateway = gateway(registration(json!({ "index": 3 }), json!({ "gateway": "66cc" }))).expect("the gateway");
        assert_eq!(serde_json::to_value(gateway).expect("JSON"), json!({ "template": "66cc", "owner": { "agent": { "template": "9f2c", "index": 3 } } }));
    }

    #[test]
    fn what_is_not_a_registration_of_it_is_400() {
        assert_eq!(gateway(registration(json!({ "index": 3 }), json!({}))).expect_err("refused").0, StatusCode::BAD_REQUEST);
    }
}

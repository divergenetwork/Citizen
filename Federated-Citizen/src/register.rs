//! `POST /register`: the arguments, once; the gateway the agent depends
//! on and what it asks of the civilization, answered.
//!
//! The rules:
//!
//! 1. Arguments that are not [`Arguments`] are `400`.
//! 2. The agent declares its gateway ([`gateway`]), which is its own:
//!    the gateway's image is of scope `instance`. It is kept by the name
//!    the civilization's requests give it: the template's id, owned by
//!    this agent.
//! 3. A second registration, whatever it carries, is `409`.
//! 4. Otherwise `200`, declaring the gateway and nothing else, and
//!    [`permissions`].
//! 5. The watch on the gateway is begun then, beside the answer
//!    ([`pump`](crate::pump)), and not waited for: the civilization reads
//!    nothing the agent sends it until this answer is out.

use std::sync::OnceLock;

use axum::Json;
use axum::http::StatusCode;
use diverge_sdk::civilization::reference;
use diverge_sdk::container_proxy::inside::register;
use diverge_sdk::container_proxy::inside::register::response::Response;
use diverge_sdk::shared::canonical;
use diverge_sdk::shared::containers::dependencies::Template;
use diverge_sdk::shared::containers::request::{Image, Reference, Which};
use diverge_sdk::shared::permission::{Grant, tools};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};

use crate::arguments::Arguments;

/// What the one registration gave.
struct Registered {
    /// The agent's gateway, as the civilization's requests name it.
    gateway: reference::Tool,
    /// The agent's arguments.
    arguments: Arguments,
}

/// The one registration.
static REGISTERED: OnceLock<Registered> = OnceLock::new();

/// The agent's gateway; `None` before the registration.
pub fn gateway_tool() -> Option<&'static reference::Tool> {
    REGISTERED.get().map(|registered| &registered.gateway)
}

/// Whether the agent takes structured decisions; `false` before the
/// registration.
pub fn structured_decisions() -> bool {
    REGISTERED.get().is_some_and(|registered| registered.arguments.structured_decisions)
}

/// Diverge's own registry, as an image reference names it.
const REGISTRY: &str = "registry.diverge.network";

/// Where the gateway's releases are published there.
const REPOSITORY: &str = "diverge/federated-citizen-gateway";

/// The gateway this agent is for: the digest of the release of
/// `federated-citizen-gateway` it was built against. The two images are
/// released as a pair, the gateway first, and this is set to what that
/// release published before the agent is released. None is released
/// yet: a test build sets it to a gateway built beside it.
const GATEWAY_DIGEST: &str = "sha256:0000000000000000000000000000000000000000000000000000000000000000";

/// The gateway template the agent declares: the gateway's image, with
/// nothing beyond what it needs, no mount, no exposure, and no
/// arguments. Every Federated Citizen agent declares the same template,
/// and each has its own gateway of it.
pub fn gateway() -> Template {
    let image = Image { digest: GATEWAY_DIGEST.to_string(), references: vec![Reference { registry: REGISTRY.to_string(), name: REPOSITORY.to_string() }] };
    Template {
        image,
        extra_memory: 0,
        extra_disk: 0,
        arguments: json!({}),
        provider: None,
        fuse_file_mounts: Vec::new(),
        fuse_directory_mounts: Vec::new(),
        agent_fuse_file_mounts: Vec::new(),
        agent_fuse_directory_mounts: Vec::new(),
        expose: Vec::new(),
    }
}

/// A tool template's id, as the civilization names it: the lowercase
/// hexadecimal SHA-256 of the canonical bytes of the template as it is
/// hashed, its image's references absent.
fn id(template: &Template) -> Result<String, serde_json::Error> {
    Ok(hex::encode(Sha256::digest(canonical::bytes(&template.hashed())?)))
}

/// What the agent asks of the civilization: `api` over the tools it has,
/// which is how it reaches its gateway.
pub fn permissions() -> Vec<Grant> {
    vec![Grant::Tools(tools::Permission::Over { actions: vec![tools::Over::Api], within: tools::Within::Attached })]
}

/// A refusal, with its kind and why.
fn refused(status: StatusCode, kind: &str, error: &str) -> (StatusCode, Json<Value>) {
    (status, Json(json!({ "kind": kind, "error": error })))
}

/// `POST /register`: rules 1 to 5.
pub async fn register(Json(request): Json<register::request::Request>) -> Result<(StatusCode, Json<Response>), (StatusCode, Json<Value>)> {
    // Rule 1.
    let arguments = serde_json::from_value::<Arguments>(request.arguments).map_err(|error| refused(StatusCode::BAD_REQUEST, "arguments", &error.to_string()))?;
    let Which::Index(index) = request.which else {
        return Err(refused(StatusCode::BAD_REQUEST, "which", "an agent is registered with its index"));
    };
    // Rule 2.
    let template = gateway();
    let id = id(&template).map_err(|error| refused(StatusCode::BAD_REQUEST, "arguments", &error.to_string()))?;
    let own = reference::Agent::TemplateIndex { template: request.template, index };
    // Rule 3.
    let gateway = reference::Tool { template: id, owner: reference::Owner::Agent(own) };
    if REGISTERED.set(Registered { gateway, arguments }).is_err() {
        return Err(refused(StatusCode::CONFLICT, "registered", "the agent is registered, and it never changes"));
    }
    // Rule 5.
    tokio::spawn(crate::pump::pump());
    // Rule 4.
    Ok((StatusCode::OK, Json(Response { dependencies: vec![template], permissions: permissions() })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_gateway_takes_nothing_and_is_exposed_nowhere() {
        let written = serde_json::to_value(gateway()).unwrap();
        assert_eq!(written["arguments"], json!({}));
        assert_eq!(written["image"]["references"], json!([{ "registry": "registry.diverge.network", "name": "diverge/federated-citizen-gateway" }]));
        assert!(written.get("expose").is_none_or(|expose| expose == &json!([])));
    }

    #[test]
    fn permissions_are_these_and_no_more() {
        assert_eq!(serde_json::to_value(permissions()).unwrap(), json!([{ "tools": { "actions": ["api"], "within": "attached" } }]));
    }
}

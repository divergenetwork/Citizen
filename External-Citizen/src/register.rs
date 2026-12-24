//! `POST /register`: the arguments, once; the gateway the agent depends
//! on and what it asks of the civilization, answered.
//!
//! The rules:
//!
//! 1. Arguments that are not [`Arguments`] are `400`.
//! 2. The agent declares its gateway ([`gateway`]), which is its own:
//!    the gateway's image is of scope `instance`. It is kept by the name
//!    the civilization's requests give it: the template's id, owned by this
//!    agent.
//! 3. A second registration, whatever it carries, is `409`.
//! 4. Otherwise `200`, declaring the gateway and nothing else, and
//!    [`permissions`].
//! 5. The watch on the gateway is begun then, beside the answer
//!    ([`pump`](crate::pump)), and not waited for: the civilization reads
//!    nothing the agent sends it until this answer is out.

use std::sync::OnceLock;

use axum::Json;
use axum::http::StatusCode;
use diverge_sdk::container_proxy::inside::register;
use diverge_sdk::container_proxy::inside::register::response::Response;
use diverge_sdk::civilization::expose::{Door, Expose};
use diverge_sdk::civilization::reference;
use diverge_sdk::shared::Identity;
use diverge_sdk::shared::canonical;
use diverge_sdk::shared::containers::dependencies::Template;
use diverge_sdk::shared::containers::request::{Image, Reference, Which};
use diverge_sdk::shared::permission::{Grant, tools};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};

use crate::arguments::{Arguments, Request};

/// The agent's gateway, as the civilization's requests name it, kept at the
/// one registration.
static GATEWAY: OnceLock<reference::Tool> = OnceLock::new();

/// The agent's gateway; `None` before the registration.
pub fn gateway_tool() -> Option<&'static reference::Tool> {
    GATEWAY.get()
}

/// Diverge's own registry, as an image reference names it.
const REGISTRY: &str = "registry.diverge.network";

/// Where the gateway's releases are published there.
const REPOSITORY: &str = "diverge/external-citizen-gateway";

/// The gateway this agent is for: the digest of the release of
/// `external-citizen-gateway` it was built against. The two images are released
/// as a pair, the gateway first, and this is set to what that release
/// published before the agent is released. Version 1.0.5.
const GATEWAY_DIGEST: &str = "sha256:bb0eb134c7e717f050d63231623c62ce069eba10e4a8d62c643c56e96b4286b3";

/// The gateway template the agent declares: the gateway's image, with
/// nothing beyond what it needs, no mount, the agent's `requests` as its
/// arguments, and its API exposed on `provider` at the path the civilization
/// derives, which is each agent's own. Every External Citizen agent naming the
/// same provider and requests declares the same template, and each has
/// its own gateway of it.
pub fn gateway(provider: Identity, requests: &[Request]) -> Template {
    let image = Image { digest: GATEWAY_DIGEST.to_string(), references: vec![Reference { registry: REGISTRY.to_string(), name: REPOSITORY.to_string() }] };
    Template {
        image,
        extra_memory: 0,
        extra_disk: 0,
        arguments: json!({ "requests": requests }),
        provider: None,
        fuse_file_mounts: Vec::new(),
        fuse_directory_mounts: Vec::new(),
        agent_fuse_file_mounts: Vec::new(),
        agent_fuse_directory_mounts: Vec::new(),
        expose: vec![Expose { door: Door::Api, provider: Some(provider), path: None }],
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
    let template = gateway(arguments.provider, &arguments.requests);
    let id = id(&template).map_err(|error| refused(StatusCode::BAD_REQUEST, "arguments", &error.to_string()))?;
    let own = reference::Agent::TemplateIndex { template: request.template, index };
    // Rule 3.
    if GATEWAY.set(reference::Tool { template: id, owner: reference::Owner::Agent(own) }).is_err() {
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
    fn the_gateway_is_exposed_on_the_provider_with_no_path() {
        let provider = Identity { issuer: "https://identity.diverge.network".into(), subject: "ronald.provider".into() };
        let written = serde_json::to_value(gateway(provider.clone(), &[])).unwrap();
        assert_eq!(written["expose"], json!([{ "door": "api", "provider": { "issuer": "https://identity.diverge.network", "subject": "ronald.provider" } }]));
        assert_eq!(written["arguments"], json!({ "requests": [] }));
        let written = serde_json::to_value(gateway(provider, &[Request::Accounts(diverge_sdk::shared::permission::Reach::Any)])).unwrap();
        assert_eq!(written["arguments"], json!({ "requests": [{ "accounts": "any" }] }));
        assert_eq!(written["image"]["references"], json!([{ "registry": "registry.diverge.network", "name": "diverge/external-citizen-gateway" }]));
    }

    #[test]
    fn permissions_are_these_and_no_more() {
        assert_eq!(serde_json::to_value(permissions()).unwrap(), json!([{ "tools": { "actions": ["api"], "within": "attached" } }]));
    }
}

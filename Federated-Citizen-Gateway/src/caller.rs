//! Who is asking: the caller of an API request, as the civilization attests
//! it in the `diverge.network` header, and never as the request says.
//!
//! The rules:
//!
//! 1. **The passport** reaches the gateway by relay from the citizen's
//!    home civilization, and arrives as the account that civilization
//!    holds here: a `client` caller ([`passport`]). Which accounts may
//!    is this civilization's grants' to say, not the gateway's.
//! 2. **The gateway's own agent** is an `agent` caller whose template
//!    and index are the agent the gateway is of ([`own_agent`]).

use axum::http::HeaderMap;
use diverge_sdk::shared::mcp::attestation::Caller;

use crate::register::Agent;

/// The caller, from the header the civilization stamped the request with, or
/// why it has none.
pub fn caller(headers: &HeaderMap) -> Result<Caller, String> {
    let stamp = headers.get(diverge_sdk::shared::mcp::KEY).ok_or_else(|| "the request carries no stamp".to_string())?;
    let text = stamp.to_str().map_err(|error| error.to_string())?;
    serde_json::from_str::<Caller>(text).map_err(|error| error.to_string())
}

/// Rule 1: whether the caller is an account.
pub fn passport(headers: &HeaderMap) -> Result<(), String> {
    match caller(headers)? {
        Caller::Client { .. } => Ok(()),
        Caller::Agent(_) => Err("an agent asked: this is for the passport, which comes as an account".to_string()),
        Caller::Tool { .. } => Err("a tool asked: this is for the passport, which comes as an account".to_string()),
        Caller::Public { .. } => Err("the public asked: this is for the passport, which comes as an account".to_string()),
    }
}

/// Rule 2: whether the caller is the agent the gateway is of.
pub fn own_agent(headers: &HeaderMap, own: &Agent) -> Result<(), String> {
    match caller(headers)? {
        Caller::Agent(agent) if agent.key.template == own.template && agent.key.index == own.index => Ok(()),
        Caller::Agent(_) => Err("another agent asked: this is the gateway's own agent's".to_string()),
        _ => Err("not an agent: this is the gateway's own agent's".to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;
    use serde_json::json;

    fn stamped(caller: serde_json::Value) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(diverge_sdk::shared::mcp::KEY, HeaderValue::from_str(&caller.to_string()).unwrap());
        headers
    }

    fn agent(template: &str, index: u64) -> serde_json::Value {
        json!({ "kind": "agent", "image": { "digest": "sha256:0", "references": [] }, "template": template, "index": index })
    }

    fn client() -> serde_json::Value {
        json!({ "kind": "client", "identity": { "issuer": "https://identity.diverge.network", "subject": "ronald.home" }, "scope": "s" })
    }

    fn public() -> serde_json::Value {
        json!({ "kind": "public", "scope": "s" })
    }

    #[test]
    fn only_an_account_is_the_passport() {
        assert!(passport(&stamped(client())).is_ok());
        assert!(passport(&stamped(agent("t", 0))).is_err());
        assert!(passport(&stamped(public())).is_err());
        assert!(passport(&HeaderMap::new()).is_err());
    }

    #[test]
    fn only_its_own_agent_is_its_agent() {
        let own = Agent { template: "t".into(), index: 2 };
        assert!(own_agent(&stamped(agent("t", 2)), &own).is_ok());
        assert!(own_agent(&stamped(agent("t", 3)), &own).is_err());
        assert!(own_agent(&stamped(client()), &own).is_err());
    }
}

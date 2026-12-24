//! Who is asking: the caller of an API request, as the civilization attests
//! it in the `diverge.network` header, and never as the request says.
//!
//! The rules:
//!
//! 1. **A person's own account** is a `client` caller: the URL and the
//!    key are given to it alone ([`person`]).
//! 2. **The gateway's own agent** is an `agent` caller whose template
//!    and index are the agent the gateway is of: the watch and the
//!    enqueue are its alone ([`own_agent`]).
//! 3. **The outside agent** comes through the public URL, as a `public`
//!    caller. It is let in by its key, which [`keyed`] checks.

use axum::http::{HeaderMap, header};
use diverge_sdk::shared::mcp::attestation::Caller;

use crate::register::Agent;

/// The caller, from the header the civilization stamped the request with, or
/// why it has none.
pub fn caller(headers: &HeaderMap) -> Result<Caller, String> {
    let stamp = headers.get(diverge_sdk::shared::mcp::KEY).ok_or_else(|| "the request carries no stamp".to_string())?;
    let text = stamp.to_str().map_err(|error| error.to_string())?;
    serde_json::from_str::<Caller>(text).map_err(|error| error.to_string())
}

/// Rule 1: whether the caller is a person's own account.
pub fn person(headers: &HeaderMap) -> Result<(), String> {
    match caller(headers)? {
        Caller::Client { .. } => Ok(()),
        Caller::Agent(_) => Err("an agent asked: this is for a person's own account".to_string()),
        Caller::Tool { .. } => Err("a tool asked: this is for a person's own account".to_string()),
        Caller::Public { .. } => Err("the public asked: this is for a person's own account".to_string()),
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

/// The key a request carries, as `Authorization: Bearer <key>`.
pub fn bearer(headers: &HeaderMap) -> Option<String> {
    headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split_once(' '))
        .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("bearer"))
        .map(|(_, key)| key.trim().to_string())
        .filter(|key| !key.is_empty())
}

/// Rule 3: whether `given` is `key`, compared in a time that does not
/// tell how much of it matched.
pub fn keyed(given: &str, key: &str) -> bool {
    let (given, key) = (given.as_bytes(), key.as_bytes());
    if given.len() != key.len() {
        return false;
    }
    given.iter().zip(key).fold(0u8, |different, (a, b)| different | (a ^ b)) == 0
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
        json!({ "kind": "client", "identity": { "issuer": "https://identity.diverge.network", "subject": "ronald.cli" }, "scope": "s" })
    }

    fn tool() -> serde_json::Value {
        json!({ "kind": "tool", "tool": { "kind": "tool", "image": { "digest": "sha256:0", "references": [] }, "template": "g", "owner": "template" }, "scope": "s" })
    }

    fn public() -> serde_json::Value {
        json!({ "kind": "public", "scope": "s" })
    }

    #[test]
    fn only_a_person_gets_the_url_and_the_key() {
        assert!(person(&stamped(client())).is_ok());
        assert!(person(&stamped(agent("t", 0))).is_err());
        assert!(person(&stamped(tool())).is_err());
        assert!(person(&stamped(public())).is_err());
        assert!(person(&HeaderMap::new()).is_err());
    }

    #[test]
    fn only_its_own_agent_watches_and_enqueues() {
        let own = Agent { template: "t".into(), index: 2 };
        assert!(own_agent(&stamped(agent("t", 2)), &own).is_ok());
        assert!(own_agent(&stamped(agent("t", 3)), &own).is_err());
        assert!(own_agent(&stamped(agent("u", 2)), &own).is_err());
        assert!(own_agent(&stamped(client()), &own).is_err());
        assert!(own_agent(&stamped(public()), &own).is_err());
    }

    #[test]
    fn the_key_is_compared_whole() {
        assert!(keyed("abcd", "abcd"));
        assert!(!keyed("abce", "abcd"));
        assert!(!keyed("abc", "abcd"));
        assert!(!keyed("", "abcd"));
    }

    #[test]
    fn the_bearer_is_read() {
        let mut headers = HeaderMap::new();
        assert_eq!(bearer(&headers), None);
        headers.insert(header::AUTHORIZATION, HeaderValue::from_static("Bearer  k1 "));
        assert_eq!(bearer(&headers).as_deref(), Some("k1"));
        headers.insert(header::AUTHORIZATION, HeaderValue::from_static("Basic k1"));
        assert_eq!(bearer(&headers), None);
    }
}

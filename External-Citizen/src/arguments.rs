//! The agent's arguments.

use diverge_sdk::shared::Identity;
use diverge_sdk::shared::permission::{Reach, accounts, agents, tools};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Where your own agent reaches this External Citizen from, and whom it asks to
/// connect one. Both are required, and any other is refused.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(example = example())]
pub struct Arguments {
    /// The provider the External Citizen's MCP server is published on, at a
    /// public URL of its own: the provider's identity, as `diverge run
    /// providers list` shows it. It must be connected and offer
    /// `expose`, or the agent does not start.
    pub provider: Identity,
    /// Whom the External Citizen may ask, once, to connect an agent of their own
    /// to it: the request holds the MCP server's URL and its key, which
    /// let whoever has them act as this agent. A list of none asks
    /// nobody.
    pub requests: Vec<Request>,
}

/// Some of what a civilization has that the External Citizen may make a request of:
/// an object of one member, named for the kind, whose value is how far
/// into the kind it reaches, as `{"accounts": "any"}` or `{"agents":
/// {"any_tags": ["oncall"]}}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Request {
    /// Accounts, which are people at their viewers: `"any"`, a list as
    /// `{"identities": [{"issuer": "…", "subject": "…"}]}`, or tags.
    Accounts(Reach<accounts::Listed>),
    /// Agents: `"any"`, `"attached"`, which is the agent the gateway is
    /// of, a list as `{"agents": [{"template": "…", "index": 0}]}`, or
    /// tags.
    Agents(agents::Within),
    /// Tools: `"any"`, a list as `{"tools": [{"template": "…",
    /// "owner": "template"}]}`, or tags.
    Tools(tools::Within),
}

fn example() -> Arguments {
    let me = Identity { issuer: "https://identity.diverge.network".to_string(), subject: "ronald.admin".to_string() };
    Arguments {
        provider: Identity { issuer: "https://identity.diverge.network".to_string(), subject: "ronald.provider".to_string() },
        requests: vec![Request::Accounts(serde_json::from_value(serde_json::json!({ "identities": [me] })).expect("a list of identities"))],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The page states the schema the program takes.
    #[test]
    fn the_page_agrees_with_the_program() {
        let page = include_str!("../.diverge/DIVERGE.md");
        let front = page.strip_prefix("---\n").and_then(|rest| rest.split_once("\n---\n")).map(|(front, _)| front).expect("frontmatter");
        let front: serde_json::Value = serde_json::from_str(front).expect("frontmatter is JSON");
        assert_eq!(front["schema"], serde_json::to_value(schemars::schema_for!(Arguments)).unwrap());
        // The civilization refuses a description of more than 132 characters.
        assert!(front["description"].as_str().expect("a description").chars().count() <= 132);
    }
}

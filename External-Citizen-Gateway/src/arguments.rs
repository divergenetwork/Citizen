//! The gateway's arguments: whom it may ask to connect an agent of
//! their own. An External Citizen agent passes on its own `requests`.

use diverge_sdk::shared::permission::{Grant, Reach, accounts, agents, tools};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Whom the gateway may ask to connect an agent of their own. An External Citizen
/// agent gives it its own `requests`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(example = example())]
pub struct Arguments {
    /// Whom the gateway may ask, once, to connect an agent of their own
    /// to it: the request holds the MCP server's URL and its key, which
    /// let whoever has them act as this agent. A list of none asks
    /// nobody.
    pub requests: Vec<Request>,
}

fn example() -> Value {
    json!({ "requests": [{ "accounts": { "identities": [{ "issuer": "https://identity.diverge.network", "subject": "ronald.admin" }] } }] })
}

/// Some of what a civilization has that the gateway may make a request of:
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

impl From<Request> for Grant {
    /// The civilization's grant it is: `request`, over that kind, that far.
    fn from(request: Request) -> Grant {
        match request {
            Request::Accounts(within) => Grant::Accounts(accounts::Permission::Over { actions: vec![accounts::Over::Request], within }),
            Request::Agents(within) => Grant::Agents(agents::Permission::Over { actions: vec![agents::Over::Request], within }),
            Request::Tools(within) => Grant::Tools(tools::Permission::Over { actions: vec![tools::Over::Request], within }),
        }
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

    #[test]
    fn requests_are_required_and_each_is_its_grant() {
        assert!(serde_json::from_value::<Arguments>(json!({})).is_err());
        let given: Arguments = serde_json::from_value(json!({ "requests": [{ "accounts": "any" }, { "agents": "attached" }, { "tools": { "any_tags": ["ops"] } }] })).expect("arguments");
        let grants: Vec<Grant> = given.requests.into_iter().map(Grant::from).collect();
        assert_eq!(
            serde_json::to_value(grants).unwrap(),
            json!([
                { "accounts": { "actions": ["request"], "within": "any" } },
                { "agents": { "actions": ["request"], "within": "attached" } },
                { "tools": { "actions": ["request"], "within": { "any_tags": ["ops"] } } }
            ])
        );
        assert!(serde_json::from_value::<Arguments>(json!({ "requests": [{ "roles": "any" }] })).is_err());
        assert_eq!(serde_json::from_value::<Arguments>(example()).expect("the example").requests.len(), 1);
    }
}

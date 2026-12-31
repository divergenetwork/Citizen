//! The gateway's arguments: whom it asks to connect an agent of their own.

use diverge_sdk::civilization::endpoints::requests::create::client::request::Only;
use diverge_sdk::civilization::key::exact;
use diverge_sdk::civilization::reference;
use diverge_sdk::shared::Identity;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Whom the gateway asks to connect an agent of their own. Required, and any
/// other member is refused.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(example = example())]
pub struct Arguments {
    /// Who is asked, once, to connect an agent of their own. The request
    /// holds the MCP server's URL and its key, which let whoever has them
    /// act as this agent. With every list empty, nobody is asked.
    pub requests: Requests,
}

/// Who is asked. Every member is required.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Requests {
    /// The accounts: people, and programs that act as one.
    pub accounts: Accounts,
    /// The agents.
    pub agents: Agents,
    /// The tools.
    pub tools: Tools,
}

impl Requests {
    /// Whom a request is made of; `None` where every list is empty.
    pub fn to(&self) -> Option<Only> {
        let only = Only {
            accounts: self.accounts.identities.clone(),
            account_tags: self.accounts.tags.clone(),
            agents: self.agents.instances.iter().map(agent).collect(),
            agent_tags: self.agents.tags.clone(),
            tools: self.tools.instances.iter().map(tool).collect(),
            tool_tags: self.tools.tags.clone(),
        };
        (only != Only::default()).then_some(only)
    }
}

/// An agent, as a request of the civilization names it.
fn agent(agent: &exact::Agent) -> reference::Agent {
    reference::Agent::TemplateIndex { template: agent.template.clone(), index: agent.index }
}

/// A tool, as a request of the civilization names it.
fn tool(tool: &Tool) -> reference::Tool {
    reference::Tool { template: tool.template.clone(), owner: tool.owner.as_ref().map_or(reference::Owner::Template, |owner| reference::Owner::Agent(agent(owner))) }
}

/// Some accounts. Both lists are required, and may be empty.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Accounts {
    /// These accounts.
    pub identities: Vec<Identity>,
    /// The accounts that carry any one of these tags.
    pub tags: Vec<String>,
}

/// Some agents. Both lists are required, and may be empty.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Agents {
    /// These agents.
    pub instances: Vec<exact::Agent>,
    /// The agents that carry any one of these tags.
    pub tags: Vec<String>,
}

/// Some tools. Both lists are required, and may be empty.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Tools {
    /// These tools.
    pub instances: Vec<Tool>,
    /// The tools that carry any one of these tags.
    pub tags: Vec<String>,
}

/// One tool.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Tool {
    /// Its tool template, by id.
    pub template: String,
    /// The agent whose own it is. Absent for a shared tool, which is no
    /// one agent's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<exact::Agent>,
}

fn example() -> Value {
    json!({ "requests": {
        "accounts": { "identities": [{ "issuer": "https://identity.diverge.network", "subject": "ronald.admin" }], "tags": [] },
        "agents": { "instances": [], "tags": [] },
        "tools": { "instances": [], "tags": [] },
    } })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The page states the schema the program takes.
    #[test]
    fn the_page_agrees_with_the_program() {
        let page = include_str!("../.diverge/DIVERGE.md");
        let front = page.strip_prefix("---\n").and_then(|rest| rest.split_once("\n---\n")).map(|(front, _)| front).expect("frontmatter");
        let front: Value = serde_json::from_str(front).expect("frontmatter is JSON");
        assert_eq!(front["schema"], serde_json::to_value(schemars::schema_for!(Arguments)).unwrap());
        // The civilization refuses a description of more than 132 characters.
        assert!(front["description"].as_str().expect("a description").chars().count() <= 132);
    }

    fn read(requests: Value) -> Result<Requests, String> {
        serde_json::from_value::<Arguments>(json!({ "requests": requests })).map(|arguments| arguments.requests).map_err(|error| error.to_string())
    }

    fn none() -> Value {
        json!({ "accounts": { "identities": [], "tags": [] }, "agents": { "instances": [], "tags": [] }, "tools": { "instances": [], "tags": [] } })
    }

    #[test]
    fn whoever_is_named_is_asked_and_nobody_else() {
        assert_eq!(read(none()).expect("requests").to(), None, "nobody");
        let given = read(json!({
            "accounts": { "identities": [{ "issuer": "i", "subject": "s" }], "tags": ["oncall"] },
            "agents": { "instances": [{ "template": "9f2c", "index": 2 }], "tags": ["helpers"] },
            "tools": { "instances": [{ "template": "66cc" }, { "template": "77aa", "owner": { "template": "9f2c", "index": 2 } }], "tags": ["desk"] },
        }))
        .expect("requests");
        assert_eq!(
            serde_json::to_value(given.to()).unwrap(),
            json!({
                "accounts": [{ "issuer": "i", "subject": "s" }],
                "account_tags": ["oncall"],
                "agents": [{ "template": "9f2c", "index": 2 }],
                "agent_tags": ["helpers"],
                "tools": [{ "template": "66cc", "owner": "template" }, { "template": "77aa", "owner": { "agent": { "template": "9f2c", "index": 2 } } }],
                "tool_tags": ["desk"],
            })
        );
        assert!(serde_json::from_value::<Arguments>(example()).expect("the example").requests.to().is_some());
    }

    #[test]
    fn everyone_a_name_and_what_is_left_out_are_refused() {
        let with = |kind: &str, value: Value| {
            let mut requests = none();
            requests[kind] = value;
            requests
        };
        for wrong in [
            json!("all"),
            json!([]),
            json!({}),
            json!({ "accounts": { "identities": [], "tags": [] } }),
            with("accounts", json!("all")),
            with("accounts", json!({ "tags": [] })),
            with("agents", json!({ "instances": [{ "name": "helper" }], "tags": [] })),
            with("tools", json!({ "instances": [{ "template": "77aa", "owner": { "name": "helper" } }], "tags": [] })),
            with("volumes", json!([])),
        ] {
            assert!(read(wrong.clone()).is_err(), "{wrong}");
        }
        assert!(serde_json::from_value::<Arguments>(json!({})).is_err());
    }
}

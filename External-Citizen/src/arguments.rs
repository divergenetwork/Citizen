//! The agent's arguments.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Which tool is this External Citizen's gateway. Required, and any other
/// member is refused.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(example = example())]
pub struct Arguments {
    /// The External Citizen gateway's tool template, by id. The agent's
    /// template lists the same id in its `tools`, so that each agent has a
    /// gateway of its own.
    pub gateway: String,
}

fn example() -> Value {
    json!({ "gateway": "<the gateway's tool template id>" })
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

    #[test]
    fn the_gateway_is_required_and_nothing_else_is_taken() {
        assert!(serde_json::from_value::<Arguments>(example()).is_ok());
        for wrong in [json!({}), json!({ "gateway": 1 }), json!({ "gateway": "66cc", "requests": [] }), json!({ "provider": { "issuer": "i", "subject": "s" }, "requests": [] })] {
            assert!(serde_json::from_value::<Arguments>(wrong.clone()).is_err(), "{wrong}");
        }
    }
}

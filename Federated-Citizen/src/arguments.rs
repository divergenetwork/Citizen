//! The agent's arguments: its gateway, and whether it takes structured
//! decisions.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Which tool is this Federated Citizen's gateway, and whether it takes
/// structured decisions. Both are required, and any other member is refused.
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(example = example())]
pub struct Arguments {
    /// The Federated Citizen gateway's tool template, by id. The agent's
    /// template lists the same id in its `tools`, so that each agent has a
    /// gateway of its own.
    pub gateway: String,
    /// Whether a structured decision sent to this citizen is carried to
    /// its home agent to answer. With `false` it is refused here. Its
    /// passport has the same switch, and a decision is answered only
    /// where both are `true`.
    pub structured_decisions: bool,
}

fn example() -> Value {
    json!({ "gateway": "<the gateway's tool template id>", "structured_decisions": true })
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
    fn both_are_required_and_nothing_else_is_taken() {
        for wrong in [json!({}), json!({ "structured_decisions": false }), json!({ "gateway": "66cc" }), json!({ "gateway": "66cc", "structured_decisions": false, "x": 1 })] {
            assert!(serde_json::from_value::<Arguments>(wrong.clone()).is_err(), "{wrong}");
        }
        assert!(serde_json::from_value::<Arguments>(example()).expect("the example").structured_decisions);
    }
}

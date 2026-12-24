//! The agent's arguments: whether it takes structured decisions.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Whether this Federated Citizen takes structured decisions. Required,
/// and any other member is refused.
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(example = example())]
pub struct Arguments {
    /// Whether a structured decision sent to this citizen is carried to
    /// its home agent to answer. With `false` it is refused here. Its
    /// passport has the same switch, and a decision is answered only
    /// where both are `true`.
    pub structured_decisions: bool,
}

fn example() -> Value {
    json!({ "structured_decisions": true })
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
    fn the_switch_is_required() {
        assert!(serde_json::from_value::<Arguments>(json!({})).is_err());
        assert!(serde_json::from_value::<Arguments>(json!({ "structured_decisions": false, "x": 1 })).is_err());
        assert!(serde_json::from_value::<Arguments>(example()).expect("the example").structured_decisions);
    }
}

//! The gateway's arguments: none. A Federated Citizen agent declares it
//! with `{}`.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// The gateway takes no arguments: `{}`. Any member is refused.
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Arguments {}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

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
    fn nothing_is_taken() {
        assert!(serde_json::from_value::<Arguments>(json!({})).is_ok());
        assert!(serde_json::from_value::<Arguments>(json!({ "requests": [] })).is_err());
    }
}

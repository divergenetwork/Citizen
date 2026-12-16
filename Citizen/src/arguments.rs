//! The agent's arguments.

use diverge_sdk::shared::Identity;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Where your own agent reaches this Citizen from. The argument is
/// required, and any other is refused.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(example = example())]
pub struct Arguments {
    /// The provider the Citizen's MCP server is published on, at a
    /// public URL of its own: the provider's identity, as `diverge run
    /// providers list` shows it. It must be connected and offer
    /// `expose`, or the agent does not start.
    pub provider: Identity,
}

fn example() -> Arguments {
    Arguments { provider: Identity { issuer: "https://identity.diverge.network".to_string(), subject: "ronald.provider".to_string() } }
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
        // The daemon refuses a description of more than 132 characters.
        assert!(front["description"].as_str().expect("a description").chars().count() <= 132);
    }
}

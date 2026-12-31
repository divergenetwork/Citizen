//! The passport's arguments: the civilization its agent is a citizen of,
//! the citizen there with its gateway, and whether structured decisions are
//! taken.

use diverge_sdk::civilization::endpoints::civilizations::CivilizationId;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Where this agent is a Federated Citizen, and of what kind. Each
/// member is required, and any other is refused.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(example = example())]
pub struct Arguments {
    /// The civilization the citizen is on: the id of this civilization's
    /// record of it. Every request to the citizen is relayed there.
    pub civilization: CivilizationId,
    /// The Federated Citizen on that civilization, by its template and its
    /// index there.
    pub agent: Citizen,
    /// The citizen's gateway: its tool template there, by id, as the
    /// citizen's own `gateway` argument names it.
    pub gateway: String,
    /// Whether a structured decision sent to the citizen is given to this
    /// agent to answer. With `false` it is refused. The citizen has the
    /// same switch, and a decision is answered only where both are
    /// `true`.
    pub structured_decisions: bool,
}

/// The Federated Citizen, on its civilization.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Citizen {
    /// Its agent template there, by id.
    pub template: String,
    /// Its index under that template there.
    pub index: u64,
}

fn example() -> Value {
    json!({ "civilization": "4fT9qZ", "agent": { "template": "<the citizen's template id>", "index": 0 }, "gateway": "<the citizen's gateway's template id>", "structured_decisions": true })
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
    fn every_member_is_required() {
        assert!(serde_json::from_value::<Arguments>(example()).is_ok());
        for member in ["civilization", "agent", "gateway", "structured_decisions"] {
            let mut without = example();
            without.as_object_mut().expect("an object").remove(member);
            assert!(serde_json::from_value::<Arguments>(without).is_err(), "{member}");
        }
        assert!(serde_json::from_value::<Arguments>(json!({ "civilization": "not an id!", "agent": { "template": "t", "index": 0 }, "gateway": "g", "structured_decisions": true })).is_err());
    }
}

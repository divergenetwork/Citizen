//! The consulate's arguments: none. What it makes, it is told when it is
//! asked to make it.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// The consulate takes no arguments: an empty object, and any member is
/// refused.
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Arguments {}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn nothing_is_taken() {
        assert!(serde_json::from_value::<Arguments>(json!({})).is_ok());
        assert!(serde_json::from_value::<Arguments>(json!({ "civilization": "4fT9qZ" })).is_err());
    }
}

//! The gateway's arguments: none. A Citizen agent declares it with `{}`.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// The gateway takes no arguments: every Citizen agent's gateway is
/// made from the same template, and each is that agent's own.
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Arguments {}

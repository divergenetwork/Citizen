//! The agent's arguments.

use diverge_sdk::shared::Identity;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Where the agent's gateway is reached from outside. The argument is
/// required, and any other is refused.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(example = example())]
pub struct Arguments {
    /// The provider the gateway's API is exposed on, at a public URL:
    /// its identity, as the daemon knows it. It must be connected and
    /// offer `expose`, or the agent is not registered. The last part of
    /// the URL is the daemon's to derive, and is each agent's own.
    pub provider: Identity,
}

fn example() -> Arguments {
    Arguments { provider: Identity { issuer: "https://identity.diverge.network".to_string(), subject: "ronald.provider".to_string() } }
}

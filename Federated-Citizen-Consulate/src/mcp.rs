//! The MCP server the consulate is used through, at `/mcp`, named
//! `consulate`.
//!
//! The rules:
//!
//! 1. **Five tools**: `list_citizens`, `create_citizen`,
//!    `delete_citizen`, `attach_citizen` and `detach_citizen`
//!    ([`consulate`](crate::consulate)).
//! 2. **One call at a time**: a call waits for the one before it to end,
//!    so no two interleave.
//! 3. An answer is the call's structured result; a failure is its error
//!    result, in words.

use std::sync::Arc;

use diverge_sdk::civilization::endpoints::civilizations::CivilizationId;
use rmcp::model::{CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, Implementation, JsonObject, ListToolsResult, PaginatedRequestParams, ServerCapabilities, ServerConfig, Tool};
use rmcp::service::RequestContext;
use rmcp::{ErrorData, RoleServer, ServerHandler};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::Mutex;

use crate::consulate::Consulate;
use crate::diverge::Diverge;
use crate::store::Store;

/// The consulate, working through the civilization.
static CONSULATE: Consulate<Diverge> = Consulate { civilization: Diverge, store: Store::Postgres };

/// Rule 2.
static ONE: Mutex<()> = Mutex::const_new(());

/// `list_citizens`.
pub const LIST: &str = "list_citizens";
/// `create_citizen`.
pub const CREATE: &str = "create_citizen";
/// `delete_citizen`.
pub const DELETE: &str = "delete_citizen";
/// `attach_citizen`.
pub const ATTACH: &str = "attach_citizen";
/// `detach_citizen`.
pub const DETACH: &str = "detach_citizen";

/// What a tool that takes nothing takes.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Nothing {}

/// What `create_citizen` takes.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Create {
    /// The civilization to make the citizen on: the id of this
    /// civilization's record of it, as `diverge run civilizations list`
    /// shows it.
    civilization: CivilizationId,
    /// The citizen's name there, an agent name not taken there; or none,
    /// for `federated-citizen-<civilization>-<random>`. A name taken there
    /// is refused, never taken from the agent that has it.
    name: Option<String>,
    /// Whether the citizen takes structured decisions, for the agent it is
    /// attached to here to answer.
    structured_decisions: bool,
}

/// What `delete_citizen` and `detach_citizen` take.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Citizen {
    /// The citizen, by the id `list_citizens` shows.
    id: i64,
}

/// What `attach_citizen` takes.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Attach {
    /// The citizen, by the id `list_citizens` shows.
    id: i64,
    /// The agent here to give its passport to, by name.
    agent: String,
}

/// A tool, its input schema the JSON Schema of its parameters.
fn tool<P: JsonSchema>(name: &'static str, description: &'static str) -> Tool {
    let schema = serde_json::to_value(schemars::schema_for!(P)).ok().and_then(|value| value.as_object().cloned()).unwrap_or_default();
    Tool::new(name, description, Arc::new(schema))
}

/// Rule 1.
pub fn tools() -> Vec<Tool> {
    vec![
        tool::<Nothing>(
            LIST,
            "List the Federated Citizens this consulate made, each brought up to date first: a citizen gone from its civilization is cleaned up here and left out. Each shows its id, name, civilization, its template and index there, its status (active; inactive, its civilization not reached; failed, with what failed and why) and the agents here that have its passport.",
        ),
        tool::<Create>(
            CREATE,
            "Make a Federated Citizen on another civilization, under a name not taken there (or none, for one made), and its passport here, attached to no agent yet. Give it to an agent with attach_citizen.",
        ),
        tool::<Citizen>(DELETE, "Delete a Federated Citizen: on its civilization first, then its passport here, from every agent that has it. A delete that stops part way is finished the next time the citizens are listed."),
        tool::<Attach>(ATTACH, "Give a Federated Citizen's passport to an agent here, taking it from every other agent first: a citizen is one agent's at a time. That agent is then the citizen."),
        tool::<Citizen>(DETACH, "Take a Federated Citizen's passport from every agent here that has it."),
    ]
}

/// The call's arguments, read as the tool's parameters.
fn parameters<P: serde::de::DeserializeOwned>(arguments: JsonObject) -> Result<P, String> {
    serde_json::from_value(Value::Object(arguments)).map_err(|error| format!("the parameters are not what this takes: {error}"))
}

/// Rules 2 and 3: one call.
async fn call(name: &str, arguments: JsonObject) -> CallToolResult {
    let _one = ONE.lock().await;
    let answer: Result<Value, String> = async {
        match name {
            LIST => {
                let Nothing {} = parameters(arguments)?;
                Ok(json!({ "citizens": CONSULATE.list().await? }))
            }
            CREATE => {
                let Create { civilization, name, structured_decisions } = parameters(arguments)?;
                let civilization = serde_json::to_value(civilization).ok().and_then(|id| id.as_str().map(str::to_string)).ok_or("the civilization is not one")?;
                CONSULATE.create(&civilization, name.as_deref(), structured_decisions).await
            }
            DELETE => {
                let Citizen { id } = parameters(arguments)?;
                CONSULATE.delete(id).await
            }
            ATTACH => {
                let Attach { id, agent } = parameters(arguments)?;
                CONSULATE.attach(id, &agent).await
            }
            DETACH => {
                let Citizen { id } = parameters(arguments)?;
                CONSULATE.detach(id).await
            }
            _ => Err(format!("the consulate has no tool named {name}")),
        }
    }
    .await;
    match answer {
        Ok(answer) => CallToolResult::structured(answer),
        Err(why) => CallToolResult::error(vec![ContentBlock::text(why)]),
    }
}

/// The server: everything it holds is the consulate's.
#[derive(Debug, Clone, Default)]
pub struct Server;

impl ServerHandler for Server {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("consulate", env!("CARGO_PKG_VERSION")))
            .with_instructions("Make Federated Citizens on other civilizations and hand their passports to agents here: one agent per citizen at a time. list_citizens shows them, brought up to date.")
    }

    async fn list_tools(&self, _request: Option<PaginatedRequestParams>, _context: RequestContext<RoleServer>) -> Result<ListToolsResult, ErrorData> {
        Ok(ListToolsResult::with_all_items(tools()))
    }

    async fn call_tool(&self, request: CallToolRequestParams, _context: RequestContext<RoleServer>) -> Result<CallToolResponse, ErrorData> {
        Ok(CallToolResponse::from(call(&request.name, request.arguments.unwrap_or_default()).await))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_tool_is_listed_once() {
        let listed: Vec<String> = tools().into_iter().map(|tool| tool.name.to_string()).collect();
        assert_eq!(listed, [LIST, CREATE, DELETE, ATTACH, DETACH]);
    }

    #[test]
    fn a_civilization_is_checked_for_what_it_is() {
        assert!(parameters::<Create>(json!({ "civilization": "4fT9qZ", "name": "ann", "structured_decisions": true }).as_object().unwrap().clone()).is_ok());
        assert!(parameters::<Create>(json!({ "civilization": "not one!", "name": "ann", "structured_decisions": true }).as_object().unwrap().clone()).is_err());
    }
}

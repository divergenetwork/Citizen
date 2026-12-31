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
//! 4. **What changes something takes a `justification`**, which every
//!    request made for it carries ([`why`]).

use std::sync::Arc;

use diverge_sdk::civilization::authorizer::Authorizer;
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
use crate::register;
use crate::store::Store;

/// The consulate, working through the civilization.
pub static CONSULATE: Consulate<Diverge> = Consulate { civilization: Diverge, store: Store::Postgres };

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
    /// The civilization to make it on, by its id here.
    civilization: CivilizationId,
    /// Its name there, not one taken there; or none, for one made.
    name: Option<String>,
    /// Whether it takes structured decisions.
    structured_decisions: bool,
    /// What judges the requests of the citizen and its gateway there:
    /// "admin", or an authorizer tool on that civilization.
    #[schemars(schema_with = "authorizer")]
    authorizer: Authorizer,
    /// Why, for whoever authorizes it.
    justification: String,
}

/// What `delete_citizen` takes.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Delete {
    /// The citizen, by its id in `list_citizens`.
    id: i64,
    /// Why, for whoever authorizes it.
    justification: String,
}

/// What `detach_citizen` takes.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Citizen {
    /// The citizen, by its id in `list_citizens`.
    id: i64,
}

/// What `attach_citizen` takes.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Attach {
    /// The citizen, by its id in `list_citizens`.
    id: i64,
    /// The agent here to give its passport to, by name.
    agent: String,
    /// Why, for whoever authorizes it.
    justification: String,
}

/// The schema of an authorizer a citizen may have: the civilization's own is
/// long, and takes `"none"`, which a citizen could do nothing under.
fn authorizer(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    schemars::json_schema!({ "anyOf": [
        { "const": "admin" },
        { "type": "object", "required": ["template"], "additionalProperties": false, "properties": {
            "template": { "type": "string", "description": "Its tool template." },
            "agent": { "type": "object", "description": "The agent it is of, where it is one agent's.", "required": ["template", "index"], "additionalProperties": false, "properties": { "template": { "type": "string" }, "index": { "type": "integer", "minimum": 0 } } },
        } },
    ] })
}

/// Rule 4: why the requests of a call to do `doing` are made; `reason` is
/// the agent's own, where the tool takes one.
fn why(doing: &str, reason: Option<&str>) -> String {
    let agent = register::registered().map(|own| format!(" {}:{}", own.agent.template, own.agent.index)).unwrap_or_default();
    match reason {
        Some(reason) => format!("To {doing}, for the agent{agent}. The agent's reason: {reason}"),
        None => format!("To {doing}, for the agent{agent}, which asked for it."),
    }
}

/// A tool, its input schema the JSON Schema of its parameters.
fn tool<P: JsonSchema>(name: &'static str, description: &'static str) -> Tool {
    let mut schema = serde_json::to_value(schemars::schema_for!(P)).ok().and_then(|value| value.as_object().cloned()).unwrap_or_default();
    // What says nothing to the agent.
    for word in ["$schema", "title", "description"] {
        schema.remove(word);
    }
    Tool::new(name, description, Arc::new(schema))
}

/// Rule 1.
pub fn tools() -> Vec<Tool> {
    vec![
        tool::<Nothing>(
            LIST,
            "List the Federated Citizens this consulate made, brought up to date first: one gone from its civilization is cleaned up here and left out. `status` is active; inactive, where it could not be read there; or failed, with `why`. `agents` are those here that have its passport.",
        ),
        tool::<Create>(
            CREATE,
            "Make a Federated Citizen on another civilization, and its passport here, which no agent has yet: give it to one with attach_citizen.",
        ),
        tool::<Delete>(DELETE, "Delete a Federated Citizen on its civilization, then its passport here. One that stops part way is finished when the citizens are next listed."),
        tool::<Attach>(ATTACH, "Give a Federated Citizen's passport to an agent here, which is then the citizen. It is taken from any other agent first."),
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
                Ok(json!({ "citizens": CONSULATE.list(&why("bring the citizens it made up to date", None)).await? }))
            }
            CREATE => {
                let Create { civilization, name, structured_decisions, authorizer, justification } = parameters(arguments)?;
                if authorizer == Authorizer::NONE {
                    return Err("a citizen whose authorizer is \"none\" could not reach its own gateway: give \"admin\", or an authorizer tool on that civilization".to_string());
                }
                let civilization = serde_json::to_value(civilization).ok().and_then(|id| id.as_str().map(str::to_string)).ok_or("the civilization is not one")?;
                CONSULATE.create(&civilization, name.as_deref(), structured_decisions, &authorizer, &why("make a Federated Citizen and its passport", Some(&justification))).await
            }
            DELETE => {
                let Delete { id, justification } = parameters(arguments)?;
                CONSULATE.delete(id, &why("delete a Federated Citizen and its passport", Some(&justification))).await
            }
            ATTACH => {
                let Attach { id, agent, justification } = parameters(arguments)?;
                CONSULATE.attach(id, &agent, &why("give a citizen's passport to an agent", Some(&justification))).await
            }
            DETACH => {
                let Citizen { id } = parameters(arguments)?;
                CONSULATE.detach(id, &why("take a citizen's passport from the agents that have it", None)).await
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
    fn a_tool_says_which_it_takes_a_justification_for() {
        let justified: Vec<String> = tools().into_iter().filter(|tool| tool.input_schema.get("properties").is_some_and(|given| given.get("justification").is_some())).map(|tool| tool.name.to_string()).collect();
        assert_eq!(justified, [CREATE, DELETE, ATTACH]);
    }

    #[test]
    fn what_a_citizen_is_made_of_is_checked() {
        let given = |member: &str, value: Value| {
            let mut given = json!({ "civilization": "4fT9qZ", "name": "ann", "structured_decisions": true, "authorizer": "admin", "justification": "why" });
            given[member] = value;
            parameters::<Create>(given.as_object().unwrap().clone())
        };
        assert!(given("name", Value::Null).is_ok());
        assert!(given("authorizer", json!({ "template": "aa" })).is_ok());
        assert!(given("authorizer", json!({ "template": "aa", "agent": { "template": "bb", "index": 0 } })).is_ok());
        for (member, wrong) in [("civilization", json!("not one!")), ("authorizer", json!("everyone")), ("authorizer", json!({ "template": "aa", "agent": { "name": "ann" } })), ("justification", Value::Null)] {
            assert!(given(member, wrong.clone()).is_err(), "{member} {wrong}");
        }
    }

    #[tokio::test]
    async fn a_citizen_that_could_do_nothing_is_not_made() {
        let given = json!({ "civilization": "4fT9qZ", "structured_decisions": true, "authorizer": "none", "justification": "why" });
        let answer = call(CREATE, given.as_object().unwrap().clone()).await;
        assert_eq!(answer.is_error, Some(true));
        assert!(serde_json::to_string(&answer).unwrap().contains("could not reach its own gateway"));
    }

    #[test]
    fn why_carries_the_agents_own_reason() {
        assert_eq!(why("do it", Some("for the desk")), "To do it, for the agent. The agent's reason: for the desk");
        assert_eq!(why("do it", None), "To do it, for the agent, which asked for it.");
    }
}

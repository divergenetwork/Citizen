//! The citizen's own tools, reached as it: one `agents connect` scope on
//! the agent the gateway is of, for the passport to list and call them
//! through, and the scope's notifications, for the passport to hear.
//!
//! The rules:
//!
//! 1. **One scope, opened when first needed**, and opened again after it
//!    ends.
//! 2. **An exchange the scope did not answer is asked once more**, on a
//!    new scope, except a tool call, which is never made twice. What the
//!    agent's tools refuse is the answer, and is not asked again.
//! 3. **Its notifications go to every passport listening** ([`notices`]),
//!    as MCP writes them. When they end, the scope has ended: listeners
//!    are told ([`Scope::ended`]), and connect again.

use std::sync::Arc;

use diverge_sdk::civilization::endpoints::agents::connect;
use diverge_sdk::provider::endpoints::containers::client::UnaryError;
use futures_util::StreamExt as _;
use rmcp::ErrorData;
use rmcp::model::{CallToolRequestParams, CallToolResult, ListResourcesResult, ListToolsResult, ReadResourceRequestParams, ReadResourceResult};
use serde_json::Value;
use tokio::sync::{Mutex, OnceCell, broadcast, watch};

use crate::fault::{Fault, once_more, said};
use crate::register::Agent;
use crate::{civilization, register};

/// The scope on the agent.
pub struct Scope {
    /// The scope.
    agent: connect::client::execute::ExecuteHandle,
    /// Turned `true` when it ends (rule 3).
    pub ended: watch::Sender<bool>,
}

/// The open scope.
static SCOPE: Mutex<Option<Arc<Scope>>> = Mutex::const_new(None);

/// Rule 3: the scope's notifications, to every passport listening.
pub async fn notices() -> &'static broadcast::Sender<Value> {
    static NOTICES: OnceCell<broadcast::Sender<Value>> = OnceCell::const_new();
    NOTICES.get_or_init(|| async { broadcast::channel(256).0 }).await
}

/// Why the agent is connected to.
const USING: &str = "To use this agent's tools as it, for the agent connected to it.";

/// The scope let go of, where it is still the one open.
async fn gone(scope: &Arc<Scope>) {
    {
        let mut held = SCOPE.lock().await;
        if held.as_ref().is_some_and(|held| Arc::ptr_eq(held, scope)) {
            *held = None;
        }
    }
    scope.ended.send_replace(true);
    let _ = scope.agent.disconnect().await;
}

/// Rule 1: a connect scope on `of`.
async fn connect(of: &Agent) -> Result<connect::client::execute::ExecuteHandle, Fault> {
    use connect::client::execute::ExecuteError;
    const DOING: &str = "use this agent's tools";
    let request = &connect::client::request::Frame { justification: Some(USING.to_string()), relay: None, agent: of.reference() };
    once_more(|| async move {
        let opened = civilization::sent(|handle| async move { connect::client::execute::execute(&handle, request).await }, |error| matches!(error, ExecuteError::Send(_))).await?;
        opened.map_err(|error| match error {
            ExecuteError::Unauthorized => Fault::refused(DOING, None),
            ExecuteError::UnauthorizedWithMessage(message) => Fault::refused(DOING, Some(message)),
            ExecuteError::UnauthorizedWithError(error) => Fault::undecided(DOING, &error),
            ExecuteError::Civilization(error) => Fault::Failed(format!("the agent could not be connected to: {}", said(&error))),
            error => Fault::Failed(format!("the agent could not be connected to: {error}")),
        })
    })
    .await
}

/// Rule 1: the scope, opened where none is.
pub async fn upstream() -> Result<Arc<Scope>, ErrorData> {
    let mut held = SCOPE.lock().await;
    if let Some(scope) = held.as_ref() {
        return Ok(Arc::clone(scope));
    }
    let registered = register::registered().ok_or_else(|| ErrorData::internal_error("the gateway is not registered", None))?;
    let agent = connect(&registered.agent).await.map_err(|fault| ErrorData::internal_error(fault.to_string(), None))?;
    let scope = Arc::new(Scope { agent, ended: watch::Sender::new(false) });
    *held = Some(Arc::clone(&scope));
    tokio::spawn(notified(Arc::clone(&scope)));
    Ok(scope)
}

/// Rule 3.
async fn notified(scope: Arc<Scope>) {
    if let Ok(mut notifications) = scope.agent.notifications().await {
        while let Some(Ok(notification)) = notifications.next().await {
            // One too large to be sent is let go.
            let Some(notification) = notification else { continue };
            if let Ok(written) = serde_json::to_value(&notification) {
                let _ = notices().await.send(written);
            }
        }
    }
    gone(&scope).await;
}

/// One exchange on the scope (rule 2). `$again` is whether an exchange
/// the scope did not answer is asked once more, on a new scope.
macro_rules! ask {
    ($again:expr, |$scope:ident| $exchange:expr) => {{
        let mut again: bool = $again;
        loop {
            let $scope = upstream().await?;
            match $exchange.await {
                Ok(answer) => break Ok(answer),
                Err(UnaryError::Refused(error)) => break Err(error),
                Err(error) => {
                    gone(&$scope).await;
                    if !std::mem::replace(&mut again, false) {
                        break Err(ErrorData::internal_error(format!("the agent did not answer: {error}"), None));
                    }
                }
            }
        }
    }};
}

/// The agent's tools.
pub async fn list_tools() -> Result<ListToolsResult, ErrorData> {
    ask!(true, |scope| scope.agent.list_tools(None))
}

/// One of the agent's tools, called once (rule 2).
pub async fn call_tool(params: CallToolRequestParams) -> Result<CallToolResult, ErrorData> {
    ask!(false, |scope| scope.agent.call_tool(params.clone()))
}

/// The agent's resources.
pub async fn list_resources() -> Result<ListResourcesResult, ErrorData> {
    ask!(true, |scope| scope.agent.list_resources(None))
}

/// One of the agent's resources, read.
pub async fn read_resource(uri: String) -> Result<ReadResourceResult, ErrorData> {
    ask!(true, |scope| scope.agent.read_resource(ReadResourceRequestParams::new(uri.clone())))
}

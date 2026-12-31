//! The outside agent's MCP server, beneath `/api/mcp`: it is how an
//! agent of your own is the gateway's Diverge agent.
//!
//! The gateway's template exposes its API on a provider, so `/api` has a
//! public URL, and that URL's `/mcp` is this path. The rules:
//!
//! 1. **Every request carries `Authorization: Bearer <key>`**, the
//!    gateway's key. One with none, or another, is `401`, before
//!    anything of MCP is read. The first with the key that is answered
//!    with success is the first connection, which ends the request for
//!    one ([`asked`](crate::asked)).
//! 2. **The regular tools and resources are the agent's**, as the civilization
//!    serves them to it, asked for over one connect scope on the agent,
//!    shared by every session. Its notifications are linked to the
//!    outside agent's, whatever MCP version each outside client speaks:
//!    - **An outside client that listens opens the scope**, where none is
//!      open: a session of 2025-11-25 or before as it initializes, and a
//!      `subscriptions/listen` stream of 2026-07-28 as it opens. Where
//!      the scope cannot be opened, the initialize or the listen fails,
//!      saying why, the authorizer's refusal among it, and the client may
//!      try again.
//!    - **The scope ending ends every outside listener**: each listen
//!      stream fails, and each session is closed. A client that connects
//!      again opens a new scope, so nothing is heard on a scope that is
//!      gone.
//!    - **With no outside listener**, the scope is closed once [`IDLE`]
//!      has passed with no request. A request opens it where none is.
//!
//!    While it is open the agent's container is held up. A scope found
//!    gone is opened again: a list or a read once more on a new one, a
//!    call never.
//! 3. **The gateway's own tools** ([`special`]) are listed after them.
//!    A regular tool of the same name as one of them is not listed.
//! 4. **A regular call is told to the agent's run**, as `tool_call` when
//!    it arrives and `tool_result` when its result goes back; a resource
//!    read the same, as a call of `resources/read`. The gateway's own
//!    tools are not.
//! 5. **The notice.** A regular call's result is given a first block,
//!    `<Citizen>…</Citizen>`, saying how many messages arrived while it
//!    ran and were not announced by another call ([`inbox`]). What the
//!    run is told is the result without it.
//! 6. **Every request but a wait for a message is the outside agent
//!    busy**, for the idle clock ([`watch`]).
//! 7. **What the agent's tools notify of reaches the outside agent on
//!    either version**: every session of 2025-11-25 or before, and every
//!    `subscriptions/listen` stream of 2026-07-28; progress reaches the
//!    call it is about, whose `progressToken` is carried to the agent's
//!    tool ([`peers`]).
//! 8. **The scope holds the agent's lists of tools and of resources**,
//!    each listed once and kept, so that a client's list is answered at
//!    once however long the agent's tools take to be asked. Each is
//!    listed as the scope opens. When the agent's tools say a list
//!    changed, it is listed again first, and the change is said to the
//!    outside agent only once the new list is held. A list that could not
//!    be listed again is held by none, and the next client's list asks.
//!
//! [`peers`]: crate::peers
//!
//! [`inbox`]: crate::inbox
//! [`watch`]: crate::watch

use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::Router;
use axum::extract::Request;
use axum::http::{StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use diverge_sdk::civilization::endpoints::agents::connect;
use diverge_sdk::provider::endpoints::containers::client::UnaryError;
use futures_util::StreamExt as _;
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, EmbeddedResource, Implementation, ListResourceTemplatesResult, ListResourcesResult, ListToolsResult, PaginatedRequestParams, ReadResourceRequestParams,
    ReadResourceResponse, Resource, ServerCapabilities, ServerConfig, ServerNotification, SubscriptionFilter, Tool,
};
use rmcp::model::{InitializeRequestParams, InitializeResult};
use rmcp::service::{NotificationContext, RequestContext, SubscriptionContext};
use rmcp::transport::common::http_header::HEADER_SESSION_ID;
use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
use rmcp::transport::streamable_http_server::session::{SessionId, SessionManager as _};
use tokio::sync::{Mutex, OnceCell, watch};
use rmcp::transport::StreamableHttpService;
use rmcp::{ErrorData, RoleServer, ServerHandler};
use serde_json::{Value, json};

use crate::inbox::notice;
use crate::peers::PEERS;
use crate::state::{self, INBOX, STORE};
use crate::watch::Item;
use crate::fault::{Fault, once_more, said};
use crate::register::Agent;
use crate::{caller, civilization, register, special};

/// The path of the server.
pub const PATH: &str = "/api/mcp";

/// How long the scope is kept with no request (rule 2).
pub const IDLE: Duration = Duration::from_secs(300);

/// Why the agent is connected to.
const USING: &str = "To use this agent's tools as it, for the agent connected to it.";

/// What the server tells a client of itself.
const INSTRUCTIONS: &str = "You are a Diverge agent: a member of a Diverge network, with the tools it gives you and the messages it sends you. \
Tools named `<server>_<tool>` are this agent's Diverge tools; using them is part of your work there, and is recorded in the agent's log. \
What you want whoever messaged you to read, say with send_text: nothing else you write is seen in Diverge. \
Messages sent to you wait until you open them: list_messages and open_message, or wait_open_next_message to wait for the next. \
A tool result may begin with a <Citizen> notice saying new messages have arrived.";

/// The connect scope on the agent (rule 2).
struct Scope {
    /// The scope.
    agent: connect::client::execute::ExecuteHandle,
    /// When it last answered a request.
    used: Mutex<Instant>,
    /// Turned `true` when it ends, which ends every listen stream on it.
    ended: watch::Sender<bool>,
    /// The agent's tools, as last listed on this scope: rule 8.
    tools: Mutex<Option<Vec<Tool>>>,
    /// The agent's resources, as last listed on this scope: rule 8.
    resources: Mutex<Option<Vec<Resource>>>,
}

/// Rule 8: the scope's tools listed again. Where they cannot be, the
/// scope holds none, and the next list asks.
async fn refresh_tools(scope: &Scope) {
    let mut held = scope.tools.lock().await;
    *held = match scope.agent.list_tools(None).await {
        Ok(listed) => Some(listed.tools),
        Err(error) => {
            eprintln!("mcp: the agent's tools could not be listed again: {error}");
            None
        }
    };
}

/// Rule 8: the scope's resources listed again; none held where they
/// cannot be.
async fn refresh_resources(scope: &Scope) {
    let mut held = scope.resources.lock().await;
    *held = match scope.agent.list_resources(None).await {
        Ok(listed) => Some(listed.resources),
        Err(error) => {
            eprintln!("mcp: the agent's resources could not be listed again: {error}");
            None
        }
    };
}

/// The outside sessions, to close them by when the scope ends (rule 2).
static SESSIONS: OnceCell<Arc<LocalSessionManager>> = OnceCell::const_new();

/// The open scope.
static SCOPE: tokio::sync::Mutex<Option<Arc<Scope>>> = tokio::sync::Mutex::const_new(None);

/// The routes: the server at [`PATH`] and beneath it, behind rule 1.
pub fn routes() -> Router {
    let sessions = crate::sessions();
    let _ = SESSIONS.set(Arc::clone(&sessions));
    let served = StreamableHttpService::new(|| Ok(Proxy), sessions, crate::unlimited());
    Router::new().nest_service(PATH, served).layer(axum::middleware::from_fn(keyed))
}

/// A refusal before MCP: the status, and why.
fn turned_away(status: StatusCode, why: &str) -> Response {
    let body = json!({ "jsonrpc": "2.0", "id": null, "error": { "code": -32001, "message": why } });
    (status, [(header::CONTENT_TYPE, "application/json"), (header::WWW_AUTHENTICATE, "Bearer")], body.to_string()).into_response()
}

/// Rule 1.
async fn keyed(request: Request, next: Next) -> Response {
    let Some(given) = caller::bearer(request.headers()) else {
        return turned_away(StatusCode::UNAUTHORIZED, "this MCP server takes the gateway's key: send `Authorization: Bearer <key>`");
    };
    match STORE.key().await {
        Ok(key) if caller::keyed(&given, &key) => {
            let response = next.run(request).await;
            if response.status().is_success() {
                crate::asked::connected().await;
            }
            response
        }
        Ok(_) => turned_away(StatusCode::UNAUTHORIZED, "that is not the gateway's key"),
        Err(why) => turned_away(StatusCode::SERVICE_UNAVAILABLE, &format!("the key could not be read: {why}")),
    }
}

/// Rule 2: the scope let go of, where it is still the one open, and
/// every listen stream on it ended.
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

/// Rule 2: a connect scope on `of`.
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

/// Rule 2: the scope, opened where none is.
async fn upstream() -> Result<Arc<Scope>, ErrorData> {
    let mut held = SCOPE.lock().await;
    if let Some(scope) = held.as_ref() {
        *scope.used.lock().await = Instant::now();
        return Ok(Arc::clone(scope));
    }
    let registered = register::registered().ok_or_else(|| ErrorData::internal_error("the gateway is not registered", None))?;
    let agent = connect(&registered.agent).await.map_err(|fault| ErrorData::internal_error(fault.to_string(), None))?;
    let scope = Arc::new(Scope { agent, used: Mutex::new(Instant::now()), ended: watch::Sender::new(false), tools: Mutex::new(None), resources: Mutex::new(None) });
    *held = Some(Arc::clone(&scope));
    // Rule 8: the lists made ready before anyone asks.
    tokio::spawn({
        let scope = Arc::clone(&scope);
        async move {
            tokio::join!(refresh_tools(&scope), refresh_resources(&scope));
        }
    });
    tokio::spawn(notified(Arc::clone(&scope)));
    tokio::spawn(reaped(Arc::clone(&scope)));
    Ok(scope)
}

/// Rule 7: the scope's notifications, sent on to the outside agent,
/// until the scope ends.
async fn notified(scope: Arc<Scope>) {
    if let Ok(mut notifications) = scope.agent.notifications().await {
        while let Some(Ok(notification)) = notifications.next().await {
            // One too large to be sent is let go.
            let Some(notification) = notification else { continue };
            match notification {
                // Rule 8: the list is listed again first, and the change
                // said once it is held, so that every client's next list
                // is answered at once.
                ServerNotification::ToolListChangedNotification(_) => {
                    let scope = Arc::clone(&scope);
                    tokio::spawn(async move {
                        refresh_tools(&scope).await;
                        PEERS.broadcast(notification).await;
                    });
                }
                ServerNotification::ResourceListChangedNotification(_) => {
                    let scope = Arc::clone(&scope);
                    tokio::spawn(async move {
                        refresh_resources(&scope).await;
                        PEERS.broadcast(notification).await;
                    });
                }
                notification => PEERS.broadcast(notification).await,
            }
        }
    }
    // The notifications ended, which is the scope's end or its fault.
    // Every outside listener ends with it, and connects again on a new
    // one; a request opens another.
    gone(&scope).await;
    if let Some(sessions) = SESSIONS.get() {
        for session in PEERS.drop_sessions().await {
            let _ = sessions.close_session(&session).await;
        }
    }
}

/// Rule 2: the scope closed once it has gone [`IDLE`].
async fn reaped(scope: Arc<Scope>) {
    loop {
        tokio::time::sleep(Duration::from_secs(30)).await;
        let held = SCOPE.lock().await.as_ref().is_some_and(|held| Arc::ptr_eq(held, &scope));
        if !held {
            return;
        }
        if scope.used.lock().await.elapsed() >= IDLE && !PEERS.listened().await {
            gone(&scope).await;
            return;
        }
    }
}

/// One exchange on the scope (rule 2). `$again` is whether an exchange
/// the scope did not answer is asked once more, on a new scope. What the
/// civilization refuses is the answer, and is never asked again.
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

/// Rule 8: the agent's tools, as the scope holds them; listed, once,
/// where it holds none. Lists asked for meanwhile wait for that one.
async fn tools() -> Result<Vec<Tool>, ErrorData> {
    let scope = upstream().await?;
    let mut held = scope.tools.lock().await;
    if let Some(tools) = held.as_ref() {
        return Ok(tools.clone());
    }
    let listed: ListToolsResult = ask!(true, |scope| scope.agent.list_tools(None))?;
    *held = Some(listed.tools.clone());
    Ok(listed.tools)
}

/// Rule 8: the agent's resources, as the scope holds them; listed, once,
/// where it holds none.
async fn resources() -> Result<Vec<Resource>, ErrorData> {
    let scope = upstream().await?;
    let mut held = scope.resources.lock().await;
    if let Some(resources) = held.as_ref() {
        return Ok(resources.clone());
    }
    let listed: ListResourcesResult = ask!(true, |scope| scope.agent.list_resources(None))?;
    *held = Some(listed.resources.clone());
    Ok(listed.resources)
}

/// Rule 7: the outside agent's `progressToken`, and nothing else of
/// its request's `_meta`, carried to the agent's tool.
fn carried<P: rmcp::model::RequestParamsMeta>(mut params: P, token: Option<rmcp::model::ProgressToken>) -> P {
    if let Some(token) = token {
        params.set_progress_token(token);
    }
    params
}

/// An id for one call or read, the gateway's own.
fn numbered(what: &str) -> String {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    format!("{what}{}", NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
}

/// A result, as MCP writes it, for the run (rule 4).
fn written(result: &CallToolResult) -> Value {
    serde_json::to_value(result).unwrap_or(Value::Null)
}

/// An error, as a result, for the run (rule 4).
fn failed(error: &ErrorData) -> Value {
    written(&CallToolResult::error(vec![ContentBlock::text(error.message.to_string())]))
}

/// Rule 5: the notice, put first.
pub fn noticed(mut result: CallToolResult, count: usize) -> CallToolResult {
    if count > 0 {
        result.content.insert(0, ContentBlock::text(notice(count)));
    }
    result
}

/// The server: everything it holds is the gateway's.
#[derive(Debug, Clone, Default)]
pub struct Proxy;

impl ServerHandler for Proxy {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_resources().enable_resources_list_changed().enable_tools().enable_tool_list_changed().build())
            .with_server_info(Implementation::new(crate::mcp::NAME, env!("CARGO_PKG_VERSION")))
            .with_instructions(INSTRUCTIONS)
    }

    /// Rule 2: a session of 2025-11-25 or before listens from the moment
    /// it initializes, so the scope is opened for it first; where it cannot
    /// be, the initialize fails, saying why.
    async fn initialize(&self, request: InitializeRequestParams, context: RequestContext<RoleServer>) -> Result<InitializeResult, ErrorData> {
        upstream().await?;
        context.peer.set_peer_info(request.clone());
        self.negotiate_initialize(&request)
    }

    /// Rules 2 and 7: the session, kept for the agent's notifications, by
    /// its id, to be closed when the scope ends.
    async fn on_initialized(&self, context: NotificationContext<RoleServer>) {
        let session = context.extensions.get::<axum::http::request::Parts>().and_then(|parts| parts.headers.get(HEADER_SESSION_ID)).and_then(|value| value.to_str().ok()).map(SessionId::from);
        PEERS.insert(context.peer, session.clone()).await;
        // The scope may have ended between the initialize and now: it is
        // opened again, and where it cannot be, the session is closed, as
        // it would have been had it ended a moment later.
        if upstream().await.is_err()
            && let (Some(sessions), Some(session)) = (SESSIONS.get(), session)
        {
            let _ = sessions.close_session(&session).await;
        }
    }

    /// Rule 7: a client of 2026-07-28 hears the agent's notifications on
    /// a listen stream. Whatever it asks for is accepted, and rmcp trims
    /// it to what [`get_info`](Self::get_info) advertises: the tool-list
    /// and resource-list changes.
    fn accepted_subscription_filter(&self, requested: &SubscriptionFilter) -> Option<SubscriptionFilter> {
        Some(requested.clone())
    }

    /// Rules 2 and 7: one listen stream, on the scope it opens or finds
    /// open, for as long as both are. Where the scope cannot be opened,
    /// the listen fails; where it ends, the listen stream does.
    async fn listen(&self, context: SubscriptionContext) -> Result<(), ErrorData> {
        let scope = upstream().await?;
        let mut ended = scope.ended.subscribe();
        let id = PEERS.listen(context.sink().clone()).await;
        let outcome = tokio::select! {
            () = context.cancelled() => Ok(()),
            _ = ended.wait_for(|ended| *ended) => Err(ErrorData::internal_error("the agent's notifications ended: listen again", None)),
        };
        PEERS.unlisten(id).await;
        outcome
    }

    /// Rules 2, 3 and 6.
    async fn list_tools(&self, _request: Option<PaginatedRequestParams>, _context: RequestContext<RoleServer>) -> Result<ListToolsResult, ErrorData> {
        let _busy = state::watch().await.busy();
        let mut tools = match tools().await {
            Ok(tools) => tools,
            // The gateway's own tools all the same: the messages are
            // there whether or not the agent's tools are.
            Err(error) => {
                eprintln!("mcp: the agent's tools could not be listed: {}", error.message);
                Vec::new()
            }
        };
        tools.retain(|tool| !special::special(&tool.name));
        tools.extend(special::tools());
        Ok(ListToolsResult::with_all_items(tools))
    }

    /// Rules 2 to 6.
    async fn call_tool(&self, request: CallToolRequestParams, context: RequestContext<RoleServer>) -> Result<CallToolResponse, ErrorData> {
        let arguments = request.arguments.unwrap_or_default();
        // Rules 3 and 6.
        if special::special(&request.name) {
            let watch = state::watch().await;
            let _busy = (request.name != special::WAIT_OPEN_NEXT_MESSAGE).then(|| watch.busy());
            return Ok(CallToolResponse::from(special::call(&request.name, arguments).await));
        }
        let _busy = state::watch().await.busy();
        let begun = INBOX.begin().await;
        let name = request.name;
        // Rule 4.
        let call = numbered("call");
        state::watch().await.emit(Item::ToolCall { call: call.clone(), name: name.to_string(), arguments: Value::Object(arguments.clone()) });
        // Rule 7.
        let token = PEERS.call(context.meta.get_progress_token(), context.peer.clone()).await;
        let called: Result<CallToolResult, ErrorData> = ask!(false, |scope| scope.agent.call_tool(carried(CallToolRequestParams::new(name.clone()).with_arguments(arguments.clone()), token.clone())));
        PEERS.called(token).await;
        state::watch().await.emit(Item::ToolResult { call, result: called.as_ref().map(written).unwrap_or_else(failed) });
        // Rule 5.
        let result = called?;
        let count = INBOX.announce(begun).await;
        Ok(CallToolResponse::from(noticed(result, count)))
    }

    /// Rules 2 and 6.
    async fn list_resources(&self, _request: Option<PaginatedRequestParams>, _context: RequestContext<RoleServer>) -> Result<ListResourcesResult, ErrorData> {
        let _busy = state::watch().await.busy();
        Ok(ListResourcesResult::with_all_items(resources().await?))
    }

    /// There are no resource templates: the civilization carries none.
    async fn list_resource_templates(&self, _request: Option<PaginatedRequestParams>, _context: RequestContext<RoleServer>) -> Result<ListResourceTemplatesResult, ErrorData> {
        Ok(ListResourceTemplatesResult::with_all_items(Vec::new()))
    }

    /// Rules 2, 4 and 6.
    async fn read_resource(&self, request: ReadResourceRequestParams, context: RequestContext<RoleServer>) -> Result<ReadResourceResponse, ErrorData> {
        let _busy = state::watch().await.busy();
        let uri = request.uri;
        let call = numbered("read");
        state::watch().await.emit(Item::ToolCall { call: call.clone(), name: "resources/read".to_string(), arguments: json!({ "uri": uri }) });
        // Rule 7.
        let token = PEERS.call(context.meta.get_progress_token(), context.peer.clone()).await;
        let read: Result<_, ErrorData> = ask!(true, |scope| scope.agent.read_resource(carried(ReadResourceRequestParams::new(uri.clone()), token.clone())));
        PEERS.called(token).await;
        let result = match &read {
            Ok(read) => written(&CallToolResult::success(read.contents.iter().cloned().map(|contents| ContentBlock::Resource(EmbeddedResource::new(contents))).collect())),
            Err(error) => failed(error),
        };
        state::watch().await.emit(Item::ToolResult { call, result });
        Ok(ReadResourceResponse::from(read?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_notice_comes_first_and_only_when_there_is_news() {
        let result = CallToolResult::success(vec![ContentBlock::text("done")]);
        assert_eq!(noticed(result.clone(), 0).content, vec![ContentBlock::text("done")]);
        assert_eq!(noticed(result, 2).content, vec![ContentBlock::text("<Citizen>\nYou have 2 new messages.\n</Citizen>\n\n"), ContentBlock::text("done")]);
    }
}

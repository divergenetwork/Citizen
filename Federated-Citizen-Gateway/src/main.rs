//! Federated Citizen gateway: the tool a Federated Citizen's passport
//! reaches it through.
//!
//! One gateway is one Federated Citizen agent's (its image's scope is
//! `instance`). The passport, a tool of the citizen's home agent on
//! another civilization, reaches its API by relay, as the account that
//! civilization holds here: it receives the messages and structured
//! decisions the citizen is sent, says when the home agent's runs begin
//! and end, and uses the citizen's tools through it.
//!
//! `federated-citizen-gateway` serves; `federated-citizen-gateway
//! --schema` prints the JSON Schema of its arguments.

mod api;
mod arguments;
mod civilization;
mod fault;
mod link;
mod mcp;
mod own;
mod register;
mod scope;
mod watch;

use std::sync::Arc;

use axum::routing::post;
use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
use rmcp::transport::{StreamableHttpServerConfig, StreamableHttpService};

use crate::arguments::Arguments;

fn main() {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    match arguments.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        [] => {
            let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build().expect("the runtime");
            if let Err(error) = runtime.block_on(serve()) {
                eprintln!("federated-citizen-gateway: {error}");
                std::process::exit(1);
            }
        }
        ["--schema"] => match serde_json::to_string_pretty(&schemars::schema_for!(Arguments)) {
            Ok(schema) => println!("{schema}"),
            Err(error) => {
                eprintln!("federated-citizen-gateway: {error}");
                std::process::exit(1);
            }
        },
        _ => {
            eprintln!("usage: federated-citizen-gateway [--schema]");
            std::process::exit(2);
        }
    }
}

/// MCP sessions that last as long as their client: no idle limit, and
/// no limit on how long one takes to begin.
fn sessions() -> Arc<LocalSessionManager> {
    let mut sessions = LocalSessionManager::default();
    sessions.session_config.keep_alive = None;
    sessions.session_config.init_timeout = None;
    Arc::new(sessions)
}

/// An MCP server that takes a request of any size the civilization lets
/// through.
fn unlimited() -> StreamableHttpServerConfig {
    StreamableHttpServerConfig::default().with_max_request_body_bytes(usize::MAX)
}

async fn serve() -> Result<(), String> {
    let served = StreamableHttpService::new(|| Ok(mcp::Server), sessions(), unlimited());
    let app = axum::Router::new()
        .route("/register", post(register::register))
        .nest_service("/mcp", served)
        .route("/api/watch", post(api::watch))
        .route("/api/deliver", post(api::deliver))
        .route("/api/decide", post(api::decide))
        .route("/api/emitted", post(api::emitted))
        .route("/api/passport/messages", post(api::messages))
        .route("/api/passport/outcome", post(api::outcome))
        .route("/api/passport/echoed", post(api::echoed))
        .route("/api/passport/dropped", post(api::dropped))
        .route("/api/passport/decided", post(api::decided))
        .route("/api/passport/run", post(api::run))
        .route("/api/passport/notifications", post(api::notifications))
        .route("/api/passport/tools/list", post(api::list_tools))
        .route("/api/passport/tools/call", post(api::call_tool))
        .route("/api/passport/resources/list", post(api::list_resources))
        .route("/api/passport/resources/read", post(api::read_resource))
        .route("/api/passport/emit", post(api::emit))
        .route("/api/passport/emission", post(api::emission))
        .route("/api/passport/whoami", post(api::whoami))
        // As above.
        .layer(axum::extract::DefaultBodyLimit::disable());
    let address = std::net::SocketAddr::from(([127, 0, 0, 1], diverge_sdk::container_proxy::inside::port()));
    let listener = tokio::net::TcpListener::bind(address).await.map_err(|error| format!("{address} could not be bound: {error}"))?;
    axum::serve(listener, app).await.map_err(|error| error.to_string())
}

#[cfg(test)]
mod page {
    /// The page is a document the registry takes, as the SDK reads it.
    #[test]
    fn the_page_is_a_document() {
        let page = include_str!("../.diverge/DIVERGE.md");
        if let Err(error) = diverge_sdk::shared::containers::info::Document::parse(page, false) {
            panic!("the page is not a document: {error:?}");
        }
    }
}

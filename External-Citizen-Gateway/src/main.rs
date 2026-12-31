//! External Citizen gateway: the tool an agent of your own reaches Diverge
//! through.
//!
//! One gateway is one External Citizen agent's (its image's scope is `instance`).
//! Its API is exposed at a public URL of its own, and the outside agent
//! adds that URL's `/mcp` as an MCP server, with the gateway's key. A
//! person's own account reads both from the API.
//!
//! `external-citizen-gateway` serves; `external-citizen-gateway --schema` prints the JSON
//! Schema of its arguments.

mod api;
mod asked;
mod arguments;
mod caller;
mod civilization;
mod fault;
mod inbox;
mod mcp;
mod own;
mod peers;
mod proxy;
mod register;
mod special;
mod state;
mod store;
mod watch;

use std::sync::Arc;

use axum::routing::{get, post};
use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
use rmcp::transport::{StreamableHttpServerConfig, StreamableHttpService};

use crate::arguments::Arguments;

fn main() {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    match arguments.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        [] => {
            let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build().expect("the runtime");
            if let Err(error) = runtime.block_on(serve()) {
                eprintln!("external-citizen-gateway: {error}");
                std::process::exit(1);
            }
        }
        ["--schema"] => match serde_json::to_string_pretty(&schemars::schema_for!(Arguments)) {
            Ok(schema) => println!("{schema}"),
            Err(error) => {
                eprintln!("external-citizen-gateway: {error}");
                std::process::exit(1);
            }
        },
        _ => {
            eprintln!("usage: external-citizen-gateway [--schema]");
            std::process::exit(2);
        }
    }
}

/// MCP sessions that last as long as their client: no idle limit, and
/// no limit on how long one takes to begin.
pub fn sessions() -> Arc<LocalSessionManager> {
    let mut sessions = LocalSessionManager::default();
    sessions.session_config.keep_alive = None;
    sessions.session_config.init_timeout = None;
    Arc::new(sessions)
}

/// An MCP server that takes a request of any size the civilization lets
/// through.
pub fn unlimited() -> StreamableHttpServerConfig {
    StreamableHttpServerConfig::default().with_max_request_body_bytes(usize::MAX)
}

async fn serve() -> Result<(), String> {
    let served = StreamableHttpService::new(|| Ok(mcp::Server), sessions(), unlimited());
    let app = axum::Router::new()
        .route("/register", post(register::register))
        .nest_service("/mcp", served)
        .route("/api/url", get(api::url))
        .route("/api/key", get(api::key))
        .route("/api/watch", post(api::watch))
        .route("/api/enqueue", post(api::enqueue))
        .merge(proxy::routes())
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

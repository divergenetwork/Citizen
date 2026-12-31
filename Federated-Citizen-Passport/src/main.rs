//! Federated Citizen passport: the tool an agent is a Federated Citizen
//! of another civilization through.
//!
//! One passport is one agent's (its image's scope is `instance`). It
//! reaches the citizen's gateway on the other civilization by relay
//! ([`link`]), delivers to the agent the messages and structured
//! decisions the citizen is sent, tells the citizen when the agent's runs
//! begin and end ([`runs`]), and serves the agent the citizen's tools,
//! beside its own: `whoami` and the sends ([`mcp`]).
//!
//! `federated-citizen-passport` serves; `federated-citizen-passport
//! --schema` prints the JSON Schema of its arguments.

mod arguments;
mod civilization;
mod fault;
mod link;
mod mcp;
mod peers;
mod register;
mod remote;
mod runs;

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
                eprintln!("federated-citizen-passport: {error}");
                std::process::exit(1);
            }
        }
        ["--schema"] => match serde_json::to_string_pretty(&schemars::schema_for!(Arguments)) {
            Ok(schema) => println!("{schema}"),
            Err(error) => {
                eprintln!("federated-citizen-passport: {error}");
                std::process::exit(1);
            }
        },
        _ => {
            eprintln!("usage: federated-citizen-passport [--schema]");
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
    let served = StreamableHttpService::new(|| Ok(mcp::Passport), sessions(), unlimited());
    let app = axum::Router::new().route("/register", post(register::register)).nest_service("/mcp", served)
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

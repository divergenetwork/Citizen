//! External Citizen: the agent that stands inside Diverge for an agent of your
//! own, running anywhere.
//!
//! The agent has a gateway of its own, which its template lists and its
//! arguments name ([`register`]), and whose API is at a public URL. The outside agent reaches Diverge
//! there, by MCP. The agent holds a watch on the gateway for its whole
//! life ([`pump`]), and emits what the outside agent does in its runs
//! ([`run`]): its regular tool calls with their results, and what it
//! sends. The messages the agent is sent are handed to the gateway,
//! where the outside agent opens them.
//!
//! `external-citizen` serves; `external-citizen --schema` prints the JSON Schema of its
//! arguments.

mod arguments;
mod civilization;
mod convert;
mod pump;
mod register;
mod run;
mod tool;

use std::io::Write as _;

use crate::arguments::Arguments;

fn main() {
    let mut arguments = std::env::args_os().skip(1);
    match (arguments.next(), arguments.next()) {
        (None, None) => {}
        (Some(argument), None) if argument == "--schema" => return schema(),
        _ => {
            let _ = writeln!(std::io::stderr(), "usage: external-citizen [--schema]");
            std::process::exit(2);
        }
    }
    let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build().expect("the runtime could not be built");
    runtime.block_on(serve());
}

/// `--schema`: the JSON Schema of [`Arguments`], pretty-printed.
fn schema() {
    match serde_json::to_string_pretty(&schemars::schema_for!(Arguments)) {
        Ok(text) => println!("{text}"),
        Err(error) => {
            let _ = writeln!(std::io::stderr(), "{error}");
            std::process::exit(1);
        }
    }
}

/// The server, for the container's life, bound on the loopback.
async fn serve() {
    let app = axum::Router::new()
        .route("/register", axum::routing::post(register::register))
        .route("/run", axum::routing::post(run::run))
        .route("/enqueue", axum::routing::post(run::enqueue))
        // A message is of any size the civilization lets through.
        .layer(axum::extract::DefaultBodyLimit::disable());
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", diverge_sdk::container_proxy::inside::port())).await.expect("the port could not be bound");
    axum::serve(listener, app).await.expect("the server stopped unexpectedly");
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

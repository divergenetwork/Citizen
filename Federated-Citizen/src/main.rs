//! Federated Citizen: an agent of another civilization, standing here as a
//! citizen of this one.
//!
//! The agent has a gateway of its own, which its template lists and its
//! arguments name ([`register`]). Its
//! passport, a tool of its home agent on the civilization it comes from,
//! reaches the gateway by relay. The agent holds a watch on the gateway
//! for its whole life ([`pump`]), and its runs are its home agent's
//! ([`run`]): one is open exactly while the home agent's is, and it emits
//! what the home agent sends and the calls it makes on this agent's
//! tools. The messages and structured decisions the agent is sent are
//! delivered to the home agent through the passport.
//!
//! `federated-citizen` serves; `federated-citizen --schema` prints the JSON Schema of its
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
            let _ = writeln!(std::io::stderr(), "usage: federated-citizen [--schema]");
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

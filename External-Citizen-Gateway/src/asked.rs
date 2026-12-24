//! The one request: asking for an agent of one's own to be connected.
//!
//! The rules:
//!
//! 1. **Asked of whom the arguments' `requests` reach**, and of nobody
//!    where they reach nobody. It takes no answer.
//! 2. **Never once an outside agent has connected** with the key
//!    ([`STORE`]'s record of it). The first such connection withdraws
//!    the request for good ([`connected`]).
//! 3. **It says what to paste into one's agent**: the MCP server's URL,
//!    as the civilization has it open now, and the key. So it waits while the
//!    exposure is closed, looking each [`MINUTE`].
//! 4. **It stays true.** The URL is looked at each minute while the
//!    request stands, and a new one makes the request again. A request
//!    the civilization lets go is made again a minute later.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use diverge_sdk::civilization::endpoints::agents;
use diverge_sdk::civilization::endpoints::requests::create;
use futures_util::StreamExt as _;
use rmcp::model::ContentBlock;
use tokio::sync::Notify;

use crate::state::STORE;
use crate::{api, civilization, register};

/// How long between looks: rules 3 and 4.
pub const MINUTE: Duration = Duration::from_secs(60);

/// Told of the first connection: rule 2.
static CONNECTED: Notify = Notify::const_new();

/// Whether the first connection is known to have happened, so that a
/// request after it asks the store nothing.
static KNOWN: AtomicBool = AtomicBool::new(false);

/// An outside agent connected with the key, its request answered: the
/// first time, it is recorded and the request withdrawn. Rule 2.
pub async fn connected() {
    if KNOWN.load(Ordering::Relaxed) {
        return;
    }
    match STORE.connect().await {
        Ok(first) => {
            KNOWN.store(true, Ordering::Relaxed);
            if first {
                CONNECTED.notify_one();
            }
        }
        Err(why) => eprintln!("asked: the first connection could not be recorded: {why}"),
    }
}

/// How a request stood, once it no longer does.
enum Ended {
    /// The first connection came: rule 2.
    Connected,
    /// The civilization let it go: rule 4.
    LetGo,
    /// The URL changed: rule 4.
    Moved,
}

/// `duration`, or less where the first connection comes first. Whether
/// it came.
async fn waited(duration: Duration) -> bool {
    tokio::select! {
        () = tokio::time::sleep(duration) => false,
        () = CONNECTED.notified() => true,
    }
}

/// Rules 1 to 4, from the registration on.
pub async fn run() {
    let Some(registered) = register::registered() else { return };
    // Rule 1.
    if registered.requests.is_empty() {
        return;
    }
    loop {
        // Rule 2.
        match STORE.connected().await {
            Ok(true) => {
                KNOWN.store(true, Ordering::Relaxed);
                return;
            }
            Ok(false) => {}
            Err(why) => {
                eprintln!("asked: whether an agent has connected could not be read: {why}");
                if waited(MINUTE).await {
                    return;
                }
                continue;
            }
        }
        // Rule 3.
        let (url, key, name) = match ready().await {
            Ok(ready) => ready,
            Err(why) => {
                eprintln!("asked: the request waits: {why}");
                if waited(MINUTE).await {
                    return;
                }
                continue;
            }
        };
        let (mut said, cancel) = match ask(&text(&name, &url, &key)).await {
            Ok(opened) => opened,
            Err(why) => {
                eprintln!("asked: the request could not be made: {why}");
                if waited(MINUTE).await {
                    return;
                }
                continue;
            }
        };
        let ended = loop {
            tokio::select! {
                () = CONNECTED.notified() => break Ended::Connected,
                frame = said.next() => match frame {
                    Some(Ok(create::server::response::Frame::Created(_) | create::server::response::Frame::Responded(_))) => {}
                    _ => break Ended::LetGo,
                },
                () = tokio::time::sleep(MINUTE) => {
                    if api::address().await.is_ok_and(|now| format!("{now}/mcp") != url) {
                        break Ended::Moved;
                    }
                }
            }
        };
        let _ = cancel.cancel().await;
        match ended {
            Ended::Connected => return,
            Ended::LetGo => {
                if waited(MINUTE).await {
                    return;
                }
            }
            Ended::Moved => {}
        }
    }
}

/// The MCP server's URL, the key, and what the agent is called: rule 3.
async fn ready() -> Result<(String, String, String), String> {
    let address = api::address().await.map_err(|(_, why)| why.0["error"].as_str().unwrap_or("the URL could not be read").to_string())?;
    let key = STORE.key().await?;
    Ok((format!("{address}/mcp"), key, name().await))
}

/// The agent's name, or its template and index where it has none.
async fn name() -> String {
    let Some(registered) = register::registered() else { return "an External Citizen".to_string() };
    let fallback = format!("{}:{}", registered.agent.template, registered.agent.index);
    let Ok(handle) = civilization::handle().await else { return fallback };
    let request = agents::get::client::request::Frame { agent: registered.agent.reference(), relay: None };
    match agents::get::client::execute::execute(&handle, &request).await {
        Ok(agents::get::server::response::Frame::Found(item)) => item.agent().and_then(|agent| agent.name.clone()).unwrap_or(fallback),
        _ => fallback,
    }
}

/// The request, made and held open: rule 1.
async fn ask(text: &str) -> Result<(create::client::execute::ExecuteStream, diverge_sdk::civilization::client::Cancel), String> {
    let request = create::client::request::Frame { request: vec![ContentBlock::text(text)], respondable: false, to: create::client::request::To::All, relay: None };
    let handle = civilization::handle().await?;
    if let Ok(opened) = create::client::execute::execute(&handle, &request).await {
        return Ok(opened);
    }
    civilization::forget().await;
    let handle = civilization::handle().await?;
    create::client::execute::execute(&handle, &request).await.map_err(|error| error.to_string())
}

/// What the request says: rule 3.
pub fn text(name: &str, url: &str, key: &str) -> String {
    format!(
        "The External Citizen agent `{name}` is waiting for an agent of your own to connect to it. Give your agent (Claude Code, Codex, or any that speaks MCP) this:\n\n\
         ```text\nConnect to this MCP server. It makes you the Diverge agent `{name}`.\nURL: {url}\nHeader: Authorization: Bearer {key}\n```\n\n\
         Whoever has this key acts as this agent in Diverge: keep it to yourself. Once an agent connects, this request is withdrawn, and it is not made again."
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_request_holds_what_to_paste() {
        let text = text("ana", "https://tools.example.com/abc/mcp", "00ff");
        assert!(text.contains("```text\nConnect to this MCP server. It makes you the Diverge agent `ana`.\nURL: https://tools.example.com/abc/mcp\nHeader: Authorization: Bearer 00ff\n```"), "{text}");
        assert!(text.contains("Whoever has this key acts as this agent"));
    }

    #[test]
    fn the_first_connection_is_recorded_once() {
        tokio::runtime::Builder::new_current_thread().build().expect("a runtime").block_on(async {
            let store = crate::store::Store::memory();
            assert_eq!(store.connected().await, Ok(false));
            assert_eq!(store.connect().await, Ok(true));
            assert_eq!(store.connect().await, Ok(false));
            assert_eq!(store.connected().await, Ok(true));
        });
    }
}

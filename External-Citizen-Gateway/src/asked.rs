//! The one request: asking for an agent of one's own to be connected.
//!
//! The rules:
//!
//! 1. **Asked of whom the arguments' `requests` name**, and of nobody
//!    where they name nobody. It takes no answer.
//! 2. **Never once an outside agent has connected** with the key
//!    ([`STORE`]'s record of it). The first such connection withdraws
//!    the request for good ([`connected`]).
//! 3. **It says what to paste into one's agent**: the MCP server's URL,
//!    as the civilization has it open now, and the key. So it waits while the
//!    exposure is closed, looking each [`MINUTE`].
//! 4. **It stays true.** The URL is looked at each minute while the
//!    request stands, and a new one makes the request again. A request
//!    the civilization lets go is made again a minute later.
//! 5. **A refusal is respected.** Where the gateway's authorizer refuses
//!    the request, or refuses the gateway its own URL, nothing is asked
//!    again until the gateway next starts.
//! 6. **The key is in the request, and nowhere else**: the request's
//!    justification says that it holds one, and not what it is.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use diverge_sdk::civilization::client::Cancel;
use diverge_sdk::civilization::endpoints::requests::create;
use diverge_sdk::civilization::endpoints::requests::create::client::request::{Only, To};
use diverge_sdk::civilization::endpoints::requests::create::server::response::Frame;
use futures_util::StreamExt as _;
use rmcp::model::ContentBlock;
use tokio::sync::Notify;

use crate::fault::{Fault, said};
use crate::register::Registered;
use crate::state::STORE;
use crate::{civilization, own, register};

/// Why the request is made: rule 6.
const ASKING: &str = "To ask for an agent to be connected to this External Citizen. The request holds the key that lets whoever has it act as this agent.";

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
    /// The civilization let it go, or did not take it, and why: rule 4.
    LetGo(String),
    /// The authorizer refused it, and in what words: rule 5.
    Refused(String),
    /// The URL changed: rule 4.
    Moved,
}

/// What a frame of the request's answer ends it with; `None` where it
/// stands.
fn ended(frame: Frame) -> Option<Ended> {
    const DOING: &str = "ask for an agent to be connected";
    Some(match frame {
        Frame::Created(_) | Frame::Responded(_) => return None,
        Frame::Unauthorized => Ended::Refused(Fault::refused(DOING, None).to_string()),
        Frame::UnauthorizedWithMessage(message) => Ended::Refused(Fault::refused(DOING, Some(message)).to_string()),
        Frame::UnauthorizedWithError(error) => Ended::LetGo(Fault::undecided(DOING, &error).to_string()),
        Frame::NoRecipient => Ended::LetGo("nobody its `requests` name is there to ask".to_string()),
        Frame::Error(error) => Ended::LetGo(said(&error)),
    })
}

/// `duration`, or less where the first connection comes first. Whether
/// it came.
async fn waited(duration: Duration) -> bool {
    tokio::select! {
        () = tokio::time::sleep(duration) => false,
        () = CONNECTED.notified() => true,
    }
}

/// Rules 1 to 5, from the registration on.
pub async fn run() {
    let Some(registered) = register::registered() else { return };
    // Rule 1.
    let Some(only) = registered.requests.to() else { return };
    // Rule 5: whether the agent's name may be read, for all that is known.
    let mut nameable = true;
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
        let (url, key, name) = match ready(registered, &mut nameable).await {
            Ok(ready) => ready,
            Err(Fault::Refused(why)) => {
                eprintln!("asked: nobody is asked for an agent: {why}");
                return;
            }
            Err(why) => {
                eprintln!("asked: the request waits: {why}");
                if waited(MINUTE).await {
                    return;
                }
                continue;
            }
        };
        let (mut said, cancel) = match ask(&only, &text(&name, &url, &key)).await {
            Ok(opened) => opened,
            Err(why) => {
                eprintln!("asked: the request could not be made: {why}");
                if waited(MINUTE).await {
                    return;
                }
                continue;
            }
        };
        // Rule 5: the URL is looked at until that is refused.
        let mut looking = true;
        let ended = loop {
            tokio::select! {
                () = CONNECTED.notified() => break Ended::Connected,
                frame = said.next() => match frame {
                    Some(Ok(frame)) => if let Some(ended) = ended(frame) {
                        break ended;
                    },
                    Some(Err(error)) => break Ended::LetGo(error.to_string()),
                    None => break Ended::LetGo("the civilization let it go".to_string()),
                },
                () = tokio::time::sleep(MINUTE), if looking => match own::address(registered).await {
                    Ok(now) if format!("{now}/mcp") != url => break Ended::Moved,
                    Err(Fault::Refused(_)) => looking = false,
                    _ => {}
                },
            }
        };
        let _ = cancel.cancel().await;
        match ended {
            Ended::Connected => return,
            Ended::Refused(why) => {
                eprintln!("asked: nobody is asked for an agent: {why}");
                return;
            }
            Ended::LetGo(why) => {
                eprintln!("asked: the request no longer stands: {why}");
                if waited(MINUTE).await {
                    return;
                }
            }
            Ended::Moved => {}
        }
    }
}

/// The MCP server's URL, the key, and what the agent is called, by its
/// name, or by its template and index where it has none or it could not be
/// read: rule 3. `nameable` is `false` once reading it is refused.
async fn ready(registered: &Registered, nameable: &mut bool) -> Result<(String, String, String), Fault> {
    let address = own::address(registered).await?;
    let key = STORE.key().await.map_err(Fault::Failed)?;
    let mut name = None;
    if *nameable {
        match own::agent(registered).await {
            Ok(agent) => name = agent.name,
            Err(Fault::Refused(_)) => *nameable = false,
            Err(_) => {}
        }
    }
    Ok((format!("{address}/mcp"), key, name.unwrap_or_else(|| format!("{}:{}", registered.agent.template, registered.agent.index))))
}

/// The request of `only` that says `text`: rules 1 and 6.
fn request(only: &Only, text: &str) -> create::client::request::Frame {
    create::client::request::Frame { justification: Some(ASKING.to_string()), relay: None, request: vec![ContentBlock::text(text)], respondable: false, to: To::Only(only.clone()) }
}

/// The request, made and held open: rule 1.
async fn ask(only: &Only, text: &str) -> Result<(create::client::execute::ExecuteStream, Cancel), Fault> {
    let request = &request(only, text);
    civilization::open(|handle| async move { create::client::execute::execute(&handle, request).await }).await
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
    fn the_key_is_in_the_text_of_the_request_and_nowhere_else() {
        let only = Only { account_tags: vec!["oncall".into()], ..Only::default() };
        let mut request = serde_json::to_value(request(&only, &text("ana", "https://x/mcp", "00ff"))).unwrap();
        assert_eq!(request["to"], serde_json::json!({ "only": { "account_tags": ["oncall"] } }));
        assert!(request["request"].take().to_string().contains("00ff"));
        assert!(!request.to_string().contains("00ff"), "{request}");
    }

    #[test]
    fn only_a_clean_refusal_ends_it_for_good() {
        let error = || diverge_sdk::shared::error::Error(serde_json::json!("it did not start"));
        assert!(matches!(ended(Frame::Unauthorized), Some(Ended::Refused(_))));
        assert!(matches!(ended(Frame::UnauthorizedWithMessage("no".into())), Some(Ended::Refused(why)) if why.ends_with(": no")));
        for frame in [Frame::UnauthorizedWithError(error()), Frame::Error(error()), Frame::NoRecipient] {
            assert!(matches!(ended(frame), Some(Ended::LetGo(_))));
        }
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

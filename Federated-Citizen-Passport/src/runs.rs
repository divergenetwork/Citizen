//! The agent's runs, as its log shows them, told to the citizen so that
//! its runs are this agent's.
//!
//! The rules:
//!
//! 1. **The log is watched for as long as the passport lives**, from its
//!    last entries, and watched again after [`RETRY`] when the watch ends.
//! 2. **A run begins at `active`**, and is told once the next entry says
//!    what began it: a message this passport delivered, where that entry
//!    is a message's part whose sender is this passport; anything else,
//!    where it is not. An `active` with no entry before its `inactive` is
//!    no run: the agent was used, and did not run.
//! 3. **A run ends at `inactive`**, or at `undeployed`.
//! 4. **The citizen is told as it happens**, while the passport is
//!    connected; and on connecting, of how things stand ([`announce`]): a
//!    run open then is one the citizen did not begin.
//! 5. The entries read before the watch is live are its past: they say
//!    how things stand, and nothing is told for them.

use std::time::Duration;

use diverge_sdk::civilization::endpoints::logs;
use futures_util::StreamExt as _;
use serde_json::{Value, json};
use tokio::sync::Mutex;

use crate::{civilization, link, register};

/// How long after a watch ends another is opened (rule 1).
pub const RETRY: Duration = Duration::from_secs(5);

/// How many of the last entries are read first (rule 1).
const LAST: u64 = 64;

/// What the log says of the agent's runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct State {
    /// `active`, and nothing since to say what began it (rule 2).
    pending: bool,
    /// The run open: whether a delivery began it.
    pub running: Option<bool>,
}

/// What a change of state tells the citizen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Told {
    Begin { by_delivery: bool },
    End,
}

impl Told {
    /// The body the gateway takes, told by the link of the number.
    pub fn body(self, link: u64) -> Value {
        match self {
            Told::Begin { by_delivery } => json!({ "state": "begin", "link": link, "by_delivery": by_delivery }),
            Told::End => json!({ "state": "end", "link": link }),
        }
    }
}

/// The state, as last read.
static STATE: Mutex<State> = Mutex::const_new(State { pending: false, running: None });

/// One entry of the log, as its item: the object beside its kind.
fn item(entry: &Value) -> Option<&Value> {
    match entry.as_object() {
        Some(object) if object.len() == 1 => object.values().next().filter(|value| value.is_object()),
        _ => Some(entry),
    }
}

/// Rules 2 and 3: the state after one entry, and what it tells. `own`
/// is the passport's own tool template.
pub fn step(state: &mut State, entry: &Value, own: &str) -> Option<Told> {
    let kind = entry.get("type").and_then(Value::as_str).unwrap_or_default();
    match kind {
        "active" => {
            state.pending = true;
            None
        }
        "inactive" | "undeployed" => {
            state.pending = false;
            state.running.take().map(|_| Told::End)
        }
        "deployed" | "command" | "error" => None,
        _ if state.pending => {
            state.pending = false;
            let by_delivery = kind.starts_with("user_") && entry.get("sender").is_some_and(|sender| sender.get("type").and_then(Value::as_str) == Some("tool") && sender.get("template").and_then(Value::as_str) == Some(own));
            state.running = Some(by_delivery);
            Some(Told::Begin { by_delivery })
        }
        _ => None,
    }
}

/// Rule 4: how things stand, told on connecting.
pub async fn announce() -> Told {
    match STATE.lock().await.running {
        Some(_) => Told::Begin { by_delivery: false },
        None => Told::End,
    }
}

/// Rule 1: the watch on the agent's log, for as long as the passport
/// lives.
pub async fn run() {
    let Some(registered) = register::registered() else { return };
    loop {
        if let Err(why) = watched(registered).await {
            eprintln!("runs: the agent's log was not watched: {why}");
        }
        tokio::time::sleep(RETRY).await;
    }
}

/// One watch, until it ends.
async fn watched(registered: &register::Registered) -> Result<(), String> {
    let handle = civilization::handle().await?;
    let request: logs::client::request::Frame = serde_json::from_value(json!({
        "of": { "type": "agent", "template": registered.agent.template, "index": registered.agent.index },
        "last": LAST,
        "watch": true,
    }))
    .map_err(|error| error.to_string())?;
    let (mut entries, _cancel) = match logs::client::execute::execute(&handle, &request).await {
        Ok(opened) => opened,
        Err(error) => {
            civilization::forget().await;
            return Err(error.to_string());
        }
    };
    // Rule 5: the past says how things stand.
    *STATE.lock().await = State::default();
    let mut live = false;
    while let Some(frame) = entries.next().await {
        match frame.map_err(|error| error.to_string())? {
            logs::server::response::Frame::Item(entry) => {
                let entry = serde_json::to_value(&entry).map_err(|error| error.to_string())?;
                let Some(entry) = item(&entry) else { continue };
                let told = step(&mut *STATE.lock().await, entry, &registered.template);
                if live && let Some(told) = told {
                    link::tell(told).await;
                }
            }
            logs::server::response::Frame::Watch => {
                live = true;
                link::tell(announce().await).await;
            }
            logs::server::response::Frame::Forbidden => return Err("the passport may not read its agent's log".to_string()),
            logs::server::response::Frame::Error(error) => return Err(error.0.to_string()),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn walk(entries: &[Value]) -> (State, Vec<Told>) {
        let mut state = State::default();
        let told = entries.iter().filter_map(|entry| step(&mut state, entry, "passport")).collect();
        (state, told)
    }

    #[test]
    fn a_run_begun_by_a_delivery_is_told_so() {
        let (state, told) = walk(&[
            json!({ "type": "active" }),
            json!({ "type": "user_text_content", "sender": { "type": "tool", "template": "passport", "owner": { "agent": { "template": "x", "index": 0 } } } }),
            json!({ "type": "assistant_text_content" }),
        ]);
        assert_eq!(told, vec![Told::Begin { by_delivery: true }]);
        assert_eq!(state.running, Some(true));
    }

    #[test]
    fn any_other_run_is_not_the_citizens() {
        let (_, told) = walk(&[json!({ "type": "active" }), json!({ "type": "user_text_content", "sender": { "type": "client" } }), json!({ "type": "inactive" })]);
        assert_eq!(told, vec![Told::Begin { by_delivery: false }, Told::End]);
        let (_, told) = walk(&[json!({ "type": "active" }), json!({ "type": "assistant_text_content" })]);
        assert_eq!(told, vec![Told::Begin { by_delivery: false }]);
    }

    #[test]
    fn being_used_is_no_run() {
        let (state, told) = walk(&[json!({ "type": "active" }), json!({ "type": "inactive" })]);
        assert!(told.is_empty());
        assert_eq!(state.running, None);
    }

    #[test]
    fn an_entry_is_read_out_of_its_kind() {
        let wrapped = json!({ "agent": { "type": "active", "logs_index": 3 } });
        assert_eq!(item(&wrapped).and_then(|item| item.get("type")), Some(&json!("active")));
    }
}

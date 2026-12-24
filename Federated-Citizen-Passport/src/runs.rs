//! The agent's log, read: when its runs begin and end, and where each
//! message this passport delivered entered them.
//!
//! The rules:
//!
//! 1. **A run begins at `active`**, and is told once the next entry says
//!    what began it: a message this passport delivered, where that entry
//!    is a message's part whose sender is this passport; anything else,
//!    where it is not. An `active` with no entry before its `inactive` is
//!    no run: the agent was used, and did not run.
//! 2. **A run ends at `inactive`**, or at `undeployed`.
//! 3. **Each message this passport delivered is told once, by its key**,
//!    at its first part: as having begun the run, where its part is the
//!    entry that said what began it; as having joined it, where the run
//!    was begun already.
//! 4. The log is read in its order, and what it tells is told in that
//!    order ([`link`](crate::link)).

use serde_json::Value;

/// What the log says of the agent's runs.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct State {
    /// `active`, and nothing since to say what began it (rule 1).
    pending: bool,
    /// The run open: whether a delivery began it.
    pub running: Option<bool>,
    /// The key of the last message of this passport's told (rule 3).
    told: Option<String>,
}

/// What one entry tells.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Told {
    /// Rule 1.
    Begin,
    /// Rule 2.
    End,
    /// Rule 3: the message of the key entered the run, beginning it or
    /// not.
    Message { key: String, began: bool },
}

/// One entry of the log, as its item: the object beside its kind.
pub fn item(entry: &Value) -> Option<&Value> {
    match entry.as_object() {
        Some(object) if object.len() == 1 => object.values().next().filter(|value| value.is_object()),
        _ => Some(entry),
    }
}

/// Rules 1 to 3: the state after one entry, and what it tells. `own` is
/// the passport's own tool template.
pub fn step(state: &mut State, entry: &Value, own: &str) -> Vec<Told> {
    let kind = entry.get("type").and_then(Value::as_str).unwrap_or_default();
    let ours = kind.starts_with("user_") && entry.get("sender").is_some_and(|sender| sender.get("type").and_then(Value::as_str) == Some("tool") && sender.get("template").and_then(Value::as_str) == Some(own));
    let key = entry.get("key").and_then(Value::as_str).map(str::to_string);
    match kind {
        "active" => {
            state.pending = true;
            state.told = None;
            Vec::new()
        }
        "inactive" | "undeployed" => {
            state.pending = false;
            state.told = None;
            state.running.take().map(|_| Told::End).into_iter().collect()
        }
        "deployed" | "command" | "error" => Vec::new(),
        _ if state.pending => {
            state.pending = false;
            state.running = Some(ours);
            let mut told = vec![Told::Begin];
            if ours && let Some(key) = key {
                state.told = Some(key.clone());
                told.push(Told::Message { key, began: true });
            }
            told
        }
        _ if ours && state.running.is_some() => match key {
            Some(key) if state.told.as_ref() != Some(&key) => {
                state.told = Some(key.clone());
                vec![Told::Message { key, began: false }]
            }
            _ => Vec::new(),
        },
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ours(key: &str) -> Value {
        json!({ "type": "user_text_content", "key": key, "sender": { "type": "tool", "template": "passport", "owner": { "agent": { "template": "x", "index": 0 } } } })
    }

    fn walk(entries: &[Value]) -> (State, Vec<Told>) {
        let mut state = State::default();
        let told = entries.iter().flat_map(|entry| step(&mut state, entry, "passport")).collect();
        (state, told)
    }

    #[test]
    fn a_message_that_begins_a_run_is_told_after_it() {
        let (state, told) = walk(&[json!({ "type": "active" }), ours("k1"), ours("k1"), json!({ "type": "assistant_text_content" })]);
        assert_eq!(told, vec![Told::Begin, Told::Message { key: "k1".into(), began: true }]);
        assert_eq!(state.running, Some(true));
    }

    #[test]
    fn a_message_into_a_run_begun_joined_it() {
        let (_, told) = walk(&[json!({ "type": "active" }), json!({ "type": "user_text_content", "key": "c", "sender": { "type": "client" } }), ours("k2"), ours("k2"), ours("k3"), json!({ "type": "inactive" })]);
        assert_eq!(told, vec![Told::Begin, Told::Message { key: "k2".into(), began: false }, Told::Message { key: "k3".into(), began: false }, Told::End]);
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

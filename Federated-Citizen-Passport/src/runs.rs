//! The agent's log, read: when its runs begin and end, and where the
//! messages this passport sent landed.
//!
//! The rules:
//!
//! 1. **A run begins at `active`**, and is told, and numbered, at the next
//!    entry. An `active` with no entry before its `inactive` is no run: the
//!    agent was used, and did not run.
//! 2. **A run ends at `inactive`**, or at `undeployed`, which also says
//!    the agent's program is gone, with everything it had accepted.
//! 3. **A message this passport sent is told once, as it lands**: its
//!    echo. A chat's echo is the first of its user parts, a part whose
//!    `sender` is this passport's own tool template under a key not told
//!    before it; a structured decision's is its `user_structured_decisions`
//!    with this passport as its `sender`, told with the log's id for it.
//! 4. **An answer to a structured decision** is told with the log's id of
//!    the decision it answers.
//! 5. The log is read in its order, and what it tells is told in that
//!    order ([`link`](crate::link)).

use serde_json::Value;

/// What the log says of the agent's runs.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct State {
    /// `active`, and nothing since to say what began it (rule 1).
    pending: bool,
    /// Whether a run is open.
    pub running: bool,
    /// How many runs have begun: the number of the last (rule 1).
    pub runs: u64,
    /// The key of the last message part read (rule 3).
    last: Option<String>,
}

impl State {
    /// The number of the run going now, where one is.
    pub fn current(&self) -> Option<u64> {
        self.running.then_some(self.runs)
    }
}

/// What a message of this passport's landed as (rule 3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Echo {
    /// A chat.
    Chat,
    /// A structured decision, under the log's id for it.
    Decision(u64),
}

/// What one entry tells.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Told {
    /// Rule 1.
    Begin,
    /// Rule 2.
    End,
    /// Rule 2: the agent's program is gone.
    Gone,
    /// Rule 3: a message of this passport's landed, in the run of the
    /// number.
    Echo { echo: Echo, run: u64 },
    /// Rule 4: the answers to the decision of the log's id.
    Answer { id: u64, decisions: Option<Value> },
}

/// One entry of the log, as its item: the object beside its kind.
pub fn item(entry: &Value) -> Option<&Value> {
    match entry.as_object() {
        Some(object) if object.len() == 1 => object.values().next().filter(|value| value.is_object()),
        _ => Some(entry),
    }
}

/// Rule 3: whether the entry was sent by the passport of the template.
fn ours(entry: &Value, own: &str) -> bool {
    entry.get("sender").is_some_and(|sender| sender.get("type").and_then(Value::as_str) == Some("tool") && sender.get("template").and_then(Value::as_str) == Some(own))
}

/// Rules 1 to 4: the state after one entry, and what it tells. `own` is
/// the passport's own tool template.
pub fn step(state: &mut State, entry: &Value, own: &str) -> Vec<Told> {
    let kind = entry.get("type").and_then(Value::as_str).unwrap_or_default();
    let mut told = Vec::new();
    match kind {
        "active" => {
            state.pending = true;
            state.last = None;
            return told;
        }
        "inactive" | "undeployed" => {
            state.pending = false;
            state.last = None;
            if std::mem::take(&mut state.running) {
                told.push(Told::End);
            }
            if kind == "undeployed" {
                told.push(Told::Gone);
            }
            return told;
        }
        "deployed" | "command" | "error" => return told,
        _ => {}
    }
    if state.pending {
        state.pending = false;
        state.running = true;
        state.runs += 1;
        told.push(Told::Begin);
    }
    let id = entry.get("id").and_then(Value::as_u64);
    match kind {
        "user_structured_decisions" => {
            if ours(entry, own)
                && let Some(id) = id
            {
                told.push(Told::Echo { echo: Echo::Decision(id), run: state.runs });
            }
        }
        "structured_decisions_response" => {
            if let Some(id) = id {
                told.push(Told::Answer { id, decisions: entry.get("decisions").cloned() });
            }
        }
        _ if kind.starts_with("user_") => {
            let key = entry.get("key").and_then(Value::as_str).map(str::to_string);
            if key.is_some() && key != state.last {
                state.last = key;
                if ours(entry, own) {
                    told.push(Told::Echo { echo: Echo::Chat, run: state.runs });
                }
            }
        }
        _ => {}
    }
    told
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn part(key: &str, template: &str) -> Value {
        json!({ "type": "user_text_content", "key": key, "text": "x", "sender": { "type": "tool", "template": template, "owner": { "agent": { "template": "x", "index": 0 } } } })
    }

    fn walk(entries: &[Value]) -> (State, Vec<Told>) {
        let mut state = State::default();
        let told = entries.iter().flat_map(|entry| step(&mut state, entry, "passport")).collect();
        (state, told)
    }

    #[test]
    fn a_chat_of_ours_is_echoed_once_at_its_first_part() {
        let (state, told) = walk(&[json!({ "type": "active" }), part("k1", "passport"), part("k1", "passport"), part("k2", "someone"), part("k3", "passport")]);
        assert_eq!(told, vec![Told::Begin, Told::Echo { echo: Echo::Chat, run: 1 }, Told::Echo { echo: Echo::Chat, run: 1 }]);
        assert_eq!(state.current(), Some(1));
    }

    #[test]
    fn a_decision_of_ours_is_echoed_with_its_id_and_its_answer_told() {
        let decision = json!({ "type": "user_structured_decisions", "id": 4, "sender": { "type": "tool", "template": "passport", "owner": "template" } });
        let others = json!({ "type": "user_structured_decisions", "id": 5, "sender": { "type": "client" } });
        let answer = json!({ "type": "structured_decisions_response", "id": 4, "decisions": { "q": { "noul": "0.5" } } });
        let (_, told) = walk(&[json!({ "type": "active" }), decision, others, answer, json!({ "type": "inactive" })]);
        assert_eq!(
            told,
            vec![
                Told::Begin,
                Told::Echo { echo: Echo::Decision(4), run: 1 },
                Told::Answer { id: 4, decisions: Some(json!({ "q": { "noul": "0.5" } })) },
                Told::End,
            ]
        );
    }

    #[test]
    fn being_used_is_no_run_and_undeployed_is_gone() {
        let (state, told) = walk(&[json!({ "type": "active" }), json!({ "type": "inactive" })]);
        assert!(told.is_empty());
        assert!(!state.running);
        let (_, told) = walk(&[json!({ "type": "active" }), json!({ "type": "assistant_text_content" }), json!({ "type": "undeployed" })]);
        assert_eq!(told, vec![Told::Begin, Told::End, Told::Gone]);
    }

    #[test]
    fn an_entry_is_read_out_of_its_kind() {
        let wrapped = json!({ "agent": { "type": "active", "logs_index": 3 } });
        assert_eq!(item(&wrapped).and_then(|item| item.get("type")), Some(&json!("active")));
    }
}

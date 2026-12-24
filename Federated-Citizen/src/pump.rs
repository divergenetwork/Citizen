//! What the agent knows of its home agent, and the one run it may have
//! open: everything the gateway's watch says, and everything a run asks,
//! goes through here, one at a time.
//!
//! The rules:
//!
//! 1. **The agent's knowledge is the watch's.** It is `{connected,
//!    home}`: whether the passport is connected, and whether the home
//!    agent is in a run. A watch begins by saying it. Losing the watch,
//!    or `connected` turning false, resets it to `{false, false}`, and
//!    every delivery still waiting is not carried.
//! 2. **A run is open only while it is justified**: while connected, and
//!    the home agent is in a run; or while a chat run waits for its
//!    delivery's outcome; or while a decision run waits for its answers.
//!    A reset ends the open run, whatever it is, with a fatal
//!    notification. The home agent's run ending ends a chat run that was
//!    delivered, and a run of the agent's own; it does not end a decision
//!    run, nor a chat run still waiting.
//! 3. **A chat delivered `joined`** joined a run the home agent was in
//!    already: its run ends once its message is said, and the home
//!    agent's run is followed in a run of the agent's own.
//! 4. **A decision run ends with its answers**: each answer said; none,
//!    or an answer that is not one, ends it with a fatal notification.
//! 5. **A run of the agent's own is asked for only while connected, the
//!    home agent in a run, and none open**, and asked again after
//!    [`AGAIN`] until one opens or that stops being so. One that opens
//!    when it is no longer so ends at once.
//! 6. **What the home agent does goes to the open run.** With none open,
//!    and the home agent in a run, it is held, at most [`HELD`], for the
//!    run asked for; otherwise it is dropped.
//! 7. **An outcome may come before it is waited for**, and is kept until
//!    it is.

use std::collections::{HashMap, HashSet, VecDeque};
use std::time::Duration;

use diverge_sdk::civilization::endpoints::tools::api::server::response::Frame;
use diverge_sdk::provider::endpoints::containers::agents::run::server::response::AgenticLoopChunk;
use futures_util::StreamExt as _;
use serde_json::json;
use tokio::sync::{Mutex, mpsc, oneshot};

use crate::convert::{self, Converted, Delivery};
use crate::tool;

/// How long after a watch ends another is opened.
pub const EVERY: Duration = Duration::from_secs(3);

/// How long after a run of its own was refused one is asked for again
/// (rule 5).
pub const AGAIN: Duration = Duration::from_secs(3);

/// The most held for a run not yet begun (rule 6).
const HELD: usize = 256;

/// What a run is handed.
#[derive(Debug, PartialEq)]
pub enum Handed {
    /// Chunks to emit.
    Chunks(Vec<AgenticLoopChunk>),
    /// A chunk to emit, and the run ends.
    Fatal(AgenticLoopChunk),
    /// The run ends.
    Ended,
}

/// What kind of run is open.
#[derive(Debug, PartialEq)]
enum Kind {
    /// A chat run, waiting for its delivery's outcome or not.
    Chat { waiting: bool },
    /// A run of the agent's own.
    Own,
    /// A decision run, with the keys of the decisions it waits for.
    Decision { keys: HashSet<String> },
}

/// The run open.
#[derive(Debug)]
struct Open {
    /// Its number, the agent's own.
    number: u64,
    /// What it is.
    kind: Kind,
    /// Where it is handed what it emits.
    sender: mpsc::UnboundedSender<Handed>,
}

/// Why a run did not begin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// The passport is not connected (rule 2).
    NotConnected,
    /// A run is open.
    Busy,
}

/// Everything here.
#[derive(Debug, Default)]
pub struct Route {
    /// Rule 1.
    connected: bool,
    /// Rule 1.
    home: bool,
    /// The run open.
    open: Option<Open>,
    /// The last run's number.
    number: u64,
    /// Rule 6.
    held: VecDeque<Vec<AgenticLoopChunk>>,
    /// Rule 5: whether a run of the agent's own is being asked for.
    asking: bool,
    /// Rule 7: outcomes not yet waited for.
    outcomes: HashMap<u64, Delivery>,
    /// The deliveries waited for.
    waiters: HashMap<u64, oneshot::Sender<Delivery>>,
}

/// A run begun: its number, and what it is handed.
pub type Begun = (u64, mpsc::UnboundedReceiver<Handed>);

impl Route {
    /// Rule 2: the open run ended, with `last` its last word.
    fn end(&mut self, last: Handed) {
        if let Some(open) = self.open.take() {
            let _ = open.sender.send(last);
        }
    }

    /// Rule 1: everything known let go of; the open run ended fatally.
    pub fn reset(&mut self, why: &str) {
        self.connected = false;
        self.home = false;
        self.held.clear();
        self.asking = false;
        self.outcomes.clear();
        for (_, waiter) in self.waiters.drain() {
            let _ = waiter.send(Delivery::NotCarried);
        }
        self.end(Handed::Fatal(convert::notification(json!({ "kind": "disconnected", "error": why }), true)));
    }

    /// Rule 5: whether a run of the agent's own is wanted now, and none
    /// asked for; if so it is marked asked for.
    fn ask(&mut self) -> bool {
        if self.asking || !self.wanted() {
            return false;
        }
        self.asking = true;
        true
    }

    /// Rule 5: whether a run of the agent's own is wanted.
    fn wanted(&self) -> bool {
        self.open.is_none() && self.connected && self.home
    }

    /// One item of the watch; whether a run of the agent's own is to be
    /// asked for.
    pub fn hand(&mut self, converted: Converted) -> bool {
        match converted {
            Converted::State { connected: false, .. } => {
                self.reset("the citizen's passport disconnected: the connection to its home agent was lost");
                false
            }
            Converted::State { connected: true, home } => {
                let was = self.home;
                self.connected = true;
                self.home = home;
                if was && !home {
                    self.held.clear();
                    if matches!(self.open.as_ref().map(|open| &open.kind), Some(Kind::Own | Kind::Chat { waiting: false })) {
                        self.end(Handed::Ended);
                    }
                }
                self.ask()
            }
            Converted::Outcome { id, delivery } => {
                match self.waiters.remove(&id) {
                    Some(waiter) => {
                        let _ = waiter.send(delivery);
                    }
                    None => {
                        self.outcomes.insert(id, delivery);
                    }
                }
                false
            }
            Converted::Decided { key, answer } => {
                let Some(Open { kind: Kind::Decision { keys }, sender, .. }) = self.open.as_mut() else { return false };
                if !keys.remove(&key) {
                    return false;
                }
                let done = keys.is_empty();
                match answer {
                    Ok(chunk) => {
                        let _ = sender.send(Handed::Chunks(vec![chunk]));
                        if done {
                            self.end(Handed::Ended);
                        }
                    }
                    Err(chunk) => self.end(Handed::Fatal(chunk)),
                }
                self.ask()
            }
            Converted::Chunks(chunks) => {
                if let Some(open) = self.open.as_ref() {
                    let _ = open.sender.send(Handed::Chunks(chunks));
                    return false;
                }
                if !(self.connected && self.home) {
                    return false;
                }
                if self.held.len() >= HELD {
                    self.held.pop_front();
                }
                self.held.push_back(chunks);
                self.ask()
            }
        }
    }

    /// A run opened, of `kind`.
    fn opened(&mut self, kind: Kind) -> Begun {
        let (sender, handed) = mpsc::unbounded_channel();
        self.number += 1;
        self.open = Some(Open { number: self.number, kind, sender });
        (self.number, handed)
    }

    /// A chat run, waiting for its delivery's outcome (rule 2).
    pub fn chat(&mut self) -> Result<Begun, Refused> {
        if self.open.is_some() {
            return Err(Refused::Busy);
        }
        if !self.connected {
            return Err(Refused::NotConnected);
        }
        Ok(self.opened(Kind::Chat { waiting: true }))
    }

    /// A decision run, waiting for the answer of `key` (rule 4).
    pub fn decision(&mut self, key: String) -> Result<Begun, Refused> {
        if self.open.is_some() {
            return Err(Refused::Busy);
        }
        if !self.connected {
            return Err(Refused::NotConnected);
        }
        Ok(self.opened(Kind::Decision { keys: HashSet::from([key]) }))
    }

    /// A run of the agent's own (rule 5): with what was held; ended at
    /// once where it is no longer wanted.
    pub fn own(&mut self) -> Result<Begun, Refused> {
        if self.open.is_some() {
            return Err(Refused::Busy);
        }
        self.asking = false;
        let wanted = self.connected && self.home;
        let (number, handed) = self.opened(Kind::Own);
        let held: Vec<Vec<AgenticLoopChunk>> = self.held.drain(..).collect();
        for chunks in held {
            self.hand(Converted::Chunks(chunks));
        }
        if !wanted {
            self.end(Handed::Ended);
        }
        Ok((number, handed))
    }

    /// Rules 2 and 3: the chat run of the number's delivery came out so.
    /// Whether a run of the agent's own is to be asked for.
    pub fn delivered(&mut self, number: u64, delivery: Delivery) -> bool {
        if self.open.as_ref().is_some_and(|open| open.number == number) {
            if delivery == Delivery::Joined || !self.home {
                self.end(Handed::Ended);
            } else if let Some(open) = self.open.as_mut() {
                open.kind = Kind::Chat { waiting: false };
            }
        }
        self.ask()
    }

    /// Chunks put into the open run; whether one is open.
    pub fn push(&mut self, chunks: Vec<AgenticLoopChunk>) -> bool {
        match self.open.as_ref() {
            Some(open) if self.connected => open.sender.send(Handed::Chunks(chunks)).is_ok(),
            _ => false,
        }
    }

    /// A decision put into the open decision run; whether one is open.
    pub fn add_decision(&mut self, key: String, asked: AgenticLoopChunk) -> bool {
        match self.open.as_mut() {
            Some(Open { kind: Kind::Decision { keys }, sender, .. }) if self.connected => {
                keys.insert(key);
                sender.send(Handed::Chunks(vec![asked])).is_ok()
            }
            _ => false,
        }
    }

    /// A decision of the open decision run that was not delivered: it
    /// waits for no answer, and the run ends where it waits for none.
    pub fn drop_decision(&mut self, key: &str) -> bool {
        let done = match self.open.as_mut() {
            Some(Open { kind: Kind::Decision { keys }, .. }) => keys.remove(key) && keys.is_empty(),
            _ => false,
        };
        if done {
            self.end(Handed::Ended);
        }
        self.ask()
    }

    /// Rule 7: the outcome of the delivery of the id, if it came; else a
    /// waiter for it.
    pub fn outcome(&mut self, id: u64) -> Result<Delivery, oneshot::Receiver<Delivery>> {
        if let Some(delivery) = self.outcomes.remove(&id) {
            return Ok(delivery);
        }
        if !self.connected {
            return Ok(Delivery::NotCarried);
        }
        let (waiter, waiting) = oneshot::channel();
        self.waiters.insert(id, waiter);
        Err(waiting)
    }

    /// The run of the number let go of by its reader: it is no longer
    /// open. Whether a run of the agent's own is to be asked for.
    pub fn finished(&mut self, number: u64) -> bool {
        if self.open.as_ref().is_some_and(|open| open.number == number) {
            self.open = None;
        }
        self.ask()
    }
}

/// Everything here, shared.
static ROUTE: Mutex<Option<Route>> = Mutex::const_new(None);

/// Everything here, locked.
async fn route() -> tokio::sync::MappedMutexGuard<'static, Route> {
    tokio::sync::MutexGuard::map(ROUTE.lock().await, |route| route.get_or_insert_with(Route::default))
}

/// The data of one server-sent event: its `data` lines, joined by
/// newlines; `None` where it has none, as a comment has none.
fn data(event: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(event);
    let lines: Vec<&str> = text.lines().filter_map(|line| line.strip_prefix("data:")).map(|line| line.strip_prefix(' ').unwrap_or(line)).collect();
    (!lines.is_empty()).then(|| lines.join("\n"))
}

/// Rule 1: the watch, opened and read, for as long as the agent lives.
pub async fn pump() {
    loop {
        if let Ok(mut answers) = tool::watch().await {
            let mut buffer: Vec<u8> = Vec::new();
            while let Some(Ok(Frame::Body(bytes))) = answers.next().await {
                buffer.extend_from_slice(&bytes);
                while let Some(at) = buffer.windows(2).position(|pair| pair == b"\n\n") {
                    let event: Vec<u8> = buffer.drain(..at + 2).collect();
                    if let Some(data) = data(&event) {
                        let ask = route().await.hand(convert::convert(&data));
                        asked(ask);
                    }
                }
            }
        }
        route().await.reset("the citizen lost its gateway: the connection to it was lost");
        tokio::time::sleep(EVERY).await;
    }
}

/// Rule 5: a run of the agent's own asked for, where `ask` says so, and
/// again until one opens or none is wanted.
fn asked(ask: bool) {
    if !ask {
        return;
    }
    tokio::spawn(async {
        loop {
            if tool::client().autonomous().await.is_ok() {
                return;
            }
            tokio::time::sleep(AGAIN).await;
            let mut route = route().await;
            if !route.wanted() {
                route.asking = false;
                return;
            }
        }
    });
}

/// A run's reader: when it is let go of, the run is no longer open.
pub struct Taken {
    /// The run's number.
    number: u64,
    /// What it is handed.
    handed: mpsc::UnboundedReceiver<Handed>,
}

impl Taken {
    /// The run's number.
    pub fn number(&self) -> u64 {
        self.number
    }

    /// The next thing handed; `None` where nothing more can come.
    pub async fn next(&mut self) -> Option<Handed> {
        self.handed.recv().await
    }
}

impl Drop for Taken {
    fn drop(&mut self) {
        let number = self.number;
        tokio::spawn(async move {
            let ask = route().await.finished(number);
            asked(ask);
        });
    }
}

/// A run begun by `begin`, as its reader.
async fn begun(begin: impl FnOnce(&mut Route) -> Result<Begun, Refused>) -> Result<Taken, Refused> {
    let (number, handed) = begin(&mut *route().await)?;
    Ok(Taken { number, handed })
}

/// A chat run (rule 2).
pub async fn chat() -> Result<Taken, Refused> {
    begun(Route::chat).await
}

/// A decision run (rule 4).
pub async fn decision(key: String) -> Result<Taken, Refused> {
    begun(|route| route.decision(key)).await
}

/// A run of the agent's own (rule 5).
pub async fn own() -> Result<Taken, Refused> {
    begun(Route::own).await
}

/// Rule 7: the outcome of the delivery of the id, waited for.
pub async fn outcome(id: u64) -> Delivery {
    let waiting = match route().await.outcome(id) {
        Ok(delivery) => return delivery,
        Err(waiting) => waiting,
    };
    waiting.await.unwrap_or(Delivery::NotCarried)
}

/// Rules 2 and 3.
pub async fn delivered(number: u64, delivery: Delivery) {
    let ask = route().await.delivered(number, delivery);
    asked(ask);
}

/// Chunks put into the open run; whether one is open.
pub async fn push(chunks: Vec<AgenticLoopChunk>) -> bool {
    route().await.push(chunks)
}

/// A decision put into the open decision run; whether one is open.
pub async fn add_decision(key: String, asked: AgenticLoopChunk) -> bool {
    route().await.add_decision(key, asked)
}

/// A decision of the open decision run that was not delivered.
pub async fn drop_decision(key: &str) {
    let ask = route().await.drop_decision(key);
    asked(ask);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::convert::notification;

    fn state(connected: bool, home: bool) -> Converted {
        Converted::State { connected, home }
    }

    fn said(text: &str) -> Converted {
        Converted::Chunks(vec![notification(json!(text), false)])
    }

    fn drained(handed: &mut mpsc::UnboundedReceiver<Handed>) -> Vec<Handed> {
        let mut all = Vec::new();
        while let Ok(next) = handed.try_recv() {
            all.push(next);
        }
        all
    }

    fn fatal(handed: &[Handed]) -> bool {
        matches!(handed.last(), Some(Handed::Fatal(_)))
    }

    #[test]
    fn a_run_of_its_own_is_asked_for_once_while_the_home_agent_runs() {
        let mut route = Route::default();
        assert!(!route.hand(state(true, false)));
        assert!(route.hand(state(true, true)), "the home agent's run began");
        assert!(!route.hand(said("one")), "asked for already");
        let (_, mut handed) = route.own().unwrap();
        assert_eq!(drained(&mut handed).len(), 1, "it begins with what was held");
        assert!(!route.hand(state(true, false)));
        assert_eq!(drained(&mut handed), vec![Handed::Ended], "and ends with the home agent's run");
    }

    #[test]
    fn a_disconnect_ends_any_run_fatally_and_forgets_everything() {
        let mut route = Route::default();
        route.hand(state(true, true));
        let (_, mut handed) = route.own().unwrap();
        route.hand(state(false, false));
        assert!(fatal(&drained(&mut handed)));
        assert!(!route.connected && !route.home && route.open.is_none());
        // A reconnect with the home agent mid-run asks for a run at once.
        assert!(route.hand(state(true, true)));
    }

    #[test]
    fn a_run_of_its_own_no_longer_wanted_ends_at_once() {
        let mut route = Route::default();
        route.hand(state(true, true));
        route.hand(state(false, false));
        let (_, mut handed) = route.own().unwrap();
        assert_eq!(drained(&mut handed), vec![Handed::Ended]);
    }

    #[test]
    fn nothing_is_held_outside_the_home_agents_runs() {
        let mut route = Route::default();
        route.hand(state(true, false));
        assert!(!route.hand(said("stray")));
        assert!(route.held.is_empty());
    }

    #[test]
    fn a_chat_run_is_refused_unconnected_and_held_by_its_delivery() {
        let mut route = Route::default();
        assert_eq!(route.chat().unwrap_err(), Refused::NotConnected);
        route.hand(state(true, false));
        let (number, mut handed) = route.chat().unwrap();
        // The home agent's runs neither hold nor end a chat run waiting.
        route.hand(state(true, true));
        route.hand(state(true, false));
        assert!(drained(&mut handed).is_empty());
        route.hand(state(true, true));
        route.delivered(number, Delivery::Delivered);
        assert!(drained(&mut handed).is_empty(), "delivered, it is held by the home agent's run");
        route.hand(state(true, false));
        assert_eq!(drained(&mut handed), vec![Handed::Ended]);
    }

    #[test]
    fn a_chat_that_joined_ends_its_run_and_a_run_of_its_own_follows() {
        let mut route = Route::default();
        route.hand(state(true, false));
        let (number, mut handed) = route.chat().unwrap();
        route.hand(state(true, true));
        assert!(route.delivered(number, Delivery::Joined), "a run of its own follows the home agent's");
        assert_eq!(drained(&mut handed), vec![Handed::Ended]);
    }

    #[test]
    fn a_chat_delivered_after_the_home_run_ended_ends_at_once() {
        let mut route = Route::default();
        route.hand(state(true, false));
        let (number, mut handed) = route.chat().unwrap();
        route.delivered(number, Delivery::Delivered);
        assert_eq!(drained(&mut handed), vec![Handed::Ended]);
    }

    #[test]
    fn an_outcome_before_its_waiter_is_kept_and_a_disconnect_fails_the_rest() {
        let mut route = Route::default();
        route.hand(state(true, false));
        route.hand(Converted::Outcome { id: 1, delivery: Delivery::Delivered });
        assert_eq!(route.outcome(1).ok(), Some(Delivery::Delivered));
        let mut waiting = route.outcome(2).unwrap_err();
        route.hand(state(false, false));
        assert_eq!(waiting.try_recv(), Ok(Delivery::NotCarried));
        assert_eq!(route.outcome(3).ok(), Some(Delivery::NotCarried), "unconnected, nothing is waited for");
    }

    #[test]
    fn a_decision_run_ends_only_by_its_answers_or_a_disconnect() {
        let mut route = Route::default();
        route.hand(state(true, false));
        let (_, mut handed) = route.decision("k".into()).unwrap();
        route.hand(state(true, true));
        route.hand(state(true, false));
        assert!(drained(&mut handed).is_empty(), "the home agent's runs do not end it");
        route.hand(Converted::Decided { key: "other".into(), answer: Ok(notification(json!("x"), false)) });
        assert!(drained(&mut handed).is_empty());
        route.hand(Converted::Decided { key: "k".into(), answer: Ok(notification(json!("answer"), false)) });
        let all = drained(&mut handed);
        assert_eq!(all.len(), 2);
        assert_eq!(all[1], Handed::Ended);
        let (_, mut handed) = route.decision("j".into()).unwrap();
        route.hand(Converted::Decided { key: "j".into(), answer: Err(notification(json!("none"), true)) });
        assert!(fatal(&drained(&mut handed)));
        let (_, mut handed) = route.decision("i".into()).unwrap();
        route.hand(state(false, false));
        assert!(fatal(&drained(&mut handed)));
    }

    #[test]
    fn a_run_let_go_of_is_no_longer_open() {
        let mut route = Route::default();
        route.hand(state(true, true));
        let (number, _) = route.own().unwrap();
        assert!(route.open.is_some());
        assert!(route.finished(number), "the home agent is still in a run: another is asked for");
        assert!(route.open.is_none());
        assert!(!route.finished(number + 7));
    }
}

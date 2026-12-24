//! What the agent knows of its home agent, and the one run it may have
//! open: everything the gateway's watch says, and everything a run asks,
//! goes through here, one at a time.
//!
//! The rules:
//!
//! 1. **The agent's knowledge is the watch's.** It is `{connected,
//!    home}`, whether the passport is connected and whether the home
//!    agent is in a run, and the watch's number. A watch begins by saying
//!    it. Losing the watch, or `connected` turning false, resets it: the
//!    knowledge is `{false, false}`, the generation moves on, and every
//!    delivery still waited for is not carried.
//! 2. **A run is open only while it is justified**: while connected, and
//!    the home agent is in a run; or while a chat run waits for its
//!    delivery's outcome; or while a decision run waits for its answers.
//!    A reset ends the open run, whatever it is, with a fatal
//!    notification. The home agent's run ending ends a chat run that was
//!    delivered, and a run of the agent's own; it does not end a decision
//!    run, nor a chat run still waiting.
//! 3. **A chat run follows the home agent's run its message is in**,
//!    whether the message began that run or entered it begun already:
//!    `delivered` says that run is still going, and it ends when that run
//!    does. `finished` says it has ended already: the chat run ends once
//!    its message is said.
//! 4. **A decision run ends with its answers**: each answer said; none,
//!    or an answer that is not one, ends it with a fatal notification.
//! 5. **A run of the agent's own is asked for only while it is wanted**:
//!    connected, none open, and the home agent in a run or an emission
//!    waiting. It is asked again after [`AGAIN`] until one opens or it is
//!    no longer wanted. One that opens when it is no longer wanted ends at
//!    once. A run refused, or ended, leaves it to be asked again.
//! 6. **An emission is acknowledged only once it is emitted**: handed to
//!    the open run, which acknowledges it in the step that sends it on.
//!    With none open, while connected and the home agent in a run, it
//!    waits, the one emission waiting, for the next run, which sends it
//!    first. Otherwise, and where its run lets it go unsent, or the home
//!    agent's run ends while it waits, it is acknowledged as not emitted:
//!    it is never emitted later.
//! 7. **What else the watch says goes to the open run**, or nowhere.
//! 8. **Every wait belongs to its generation.** An outcome may come
//!    before it is waited for, and is kept until it is; a wait of a
//!    generation that is over is not carried, at once.
//! 9. **An acknowledgement that cannot be made ends the watch**, so the
//!    gateway fails the emission: nothing waits on it.

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;
use std::time::Duration;

use diverge_sdk::civilization::endpoints::tools::api::server::response::Frame;
use diverge_sdk::provider::endpoints::containers::agents::run::server::response::AgenticLoopChunk;
use futures_util::StreamExt as _;
use serde_json::{Value, json};
use tokio::sync::{Mutex, mpsc, oneshot, watch};

use crate::convert::{self, Converted, Delivery};
use crate::tool;

/// How long after a watch ends another is opened.
pub const EVERY: Duration = Duration::from_secs(3);

/// How long after a run of its own was refused one is asked for again
/// (rule 5).
pub const AGAIN: Duration = Duration::from_secs(3);

/// What a run is handed.
#[derive(Debug)]
pub enum Handed {
    /// Chunks to emit.
    Chunks(Vec<AgenticLoopChunk>),
    /// An emission: the chunk, and its acknowledgement, sent in the step
    /// that sends the chunk on (rule 6).
    Emit(AgenticLoopChunk, oneshot::Sender<()>),
    /// A chunk to emit, and the run ends.
    Fatal(AgenticLoopChunk),
    /// The run ends.
    Ended,
}

#[cfg(test)]
impl PartialEq for Handed {
    fn eq(&self, other: &Handed) -> bool {
        match (self, other) {
            (Handed::Chunks(one), Handed::Chunks(other)) => one == other,
            (Handed::Emit(one, _), Handed::Emit(other, _)) => one == other,
            (Handed::Fatal(one), Handed::Fatal(other)) => one == other,
            (Handed::Ended, Handed::Ended) => true,
            _ => false,
        }
    }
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

/// An acknowledgement to make (rule 6).
#[derive(Debug)]
pub enum Ack {
    /// Now: not emitted.
    Refused { watch: u64, id: u64 },
    /// Once the run sends it on, or lets it go.
    Later { watch: u64, id: u64, sent: oneshot::Receiver<()> },
}

/// What is to be done once the lock is let go.
#[derive(Debug, Default)]
pub struct After {
    /// Rule 5: a run of the agent's own to ask for.
    pub ask: bool,
    /// Rule 6.
    pub acks: Vec<Ack>,
}

/// Everything here.
#[derive(Debug, Default)]
pub struct Route {
    /// Rule 1.
    connected: bool,
    /// Rule 1.
    home: bool,
    /// Rule 1: the watch's number, as its `state` said.
    watch: Option<u64>,
    /// Rule 8.
    generation: u64,
    /// The run open.
    open: Option<Open>,
    /// The last run's number.
    number: u64,
    /// Rule 5: whether a run of the agent's own is being asked for.
    asking: bool,
    /// Rule 6: the emission waiting for a run.
    waiting: Option<(u64, AgenticLoopChunk)>,
    /// Rule 8: outcomes not yet waited for.
    outcomes: HashMap<u64, Delivery>,
    /// Rule 8: the deliveries waited for.
    waiters: HashMap<u64, oneshot::Sender<Delivery>>,
    /// What is to be done once the lock is let go.
    after: After,
}

/// A run begun: its number, its generation, the watch it began under, and
/// what it is handed.
pub type Begun = (u64, u64, u64, mpsc::UnboundedReceiver<Handed>);

impl Route {
    /// What is to be done once the lock is let go, taken.
    pub fn after(&mut self) -> After {
        std::mem::take(&mut self.after)
    }

    /// Rule 2: the open run ended, with `last` its last word.
    fn end(&mut self, last: Handed) {
        if let Some(open) = self.open.take() {
            let _ = open.sender.send(last);
        }
    }

    /// Rule 6: the emission waiting, acknowledged as not emitted.
    fn refuse_waiting(&mut self) {
        if let (Some((id, _)), Some(watch)) = (self.waiting.take(), self.watch) {
            self.after.acks.push(Ack::Refused { watch, id });
        }
    }

    /// Rule 6: an emission handed to the open run.
    fn send(&mut self, id: u64, chunk: AgenticLoopChunk) {
        let (Some(open), Some(watch)) = (self.open.as_ref(), self.watch) else { return };
        let (sent, acked) = oneshot::channel();
        // A run already let go drops it: acknowledged as not emitted.
        let _ = open.sender.send(Handed::Emit(chunk, sent));
        self.after.acks.push(Ack::Later { watch, id, sent: acked });
    }

    /// Rule 1: everything known let go of; the open run ended fatally.
    pub fn reset(&mut self, why: &str) {
        self.connected = false;
        self.home = false;
        // The gateway fails the emission waiting itself, with the watch or
        // the link that is gone.
        self.waiting = None;
        self.watch = None;
        self.generation += 1;
        self.asking = false;
        self.outcomes.clear();
        for (_, waiter) in self.waiters.drain() {
            let _ = waiter.send(Delivery::NotCarried);
        }
        self.end(Handed::Fatal(convert::notification(json!({ "kind": "disconnected", "error": why }), true)));
    }

    /// Rule 5: whether a run of the agent's own is wanted.
    fn wanted(&self) -> bool {
        self.open.is_none() && self.connected && (self.home || self.waiting.is_some())
    }

    /// Rule 5: a run of the agent's own asked for, where it is wanted and
    /// none is asked for.
    fn ask(&mut self) {
        if !self.asking && self.wanted() {
            self.asking = true;
            self.after.ask = true;
        }
    }

    /// One item of the watch.
    pub fn hand(&mut self, converted: Converted) {
        match converted {
            Converted::State { connected: false, .. } => self.reset("the citizen's passport disconnected: the connection to its home agent was lost"),
            Converted::State { connected: true, home, watch } => {
                let was = self.home;
                self.connected = true;
                self.home = home;
                self.watch = Some(watch);
                if was && !home {
                    self.refuse_waiting();
                    if matches!(self.open.as_ref().map(|open| &open.kind), Some(Kind::Own | Kind::Chat { waiting: false })) {
                        self.end(Handed::Ended);
                    }
                }
                self.ask();
            }
            Converted::Outcome { id, delivery } => match self.waiters.remove(&id) {
                Some(waiter) => {
                    let _ = waiter.send(delivery);
                }
                None => {
                    self.outcomes.insert(id, delivery);
                }
            },
            Converted::Decided { key, answer } => {
                let Some(Open { kind: Kind::Decision { keys }, sender, .. }) = self.open.as_mut() else { return };
                if !keys.remove(&key) {
                    return;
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
                self.ask();
            }
            Converted::Emit { id, chunk } => {
                let Some(watch) = self.watch else { return };
                if self.open.is_some() {
                    self.send(id, chunk);
                } else if self.connected && self.home {
                    self.refuse_waiting();
                    self.waiting = Some((id, chunk));
                    self.ask();
                } else {
                    self.after.acks.push(Ack::Refused { watch, id });
                }
            }
            Converted::Chunks(chunks) => {
                if let Some(open) = self.open.as_ref() {
                    let _ = open.sender.send(Handed::Chunks(chunks));
                }
            }
        }
    }

    /// A run opened, of `kind`: the emission waiting sent it first
    /// (rule 6).
    fn opened(&mut self, kind: Kind) -> Begun {
        let (sender, handed) = mpsc::unbounded_channel();
        self.number += 1;
        self.open = Some(Open { number: self.number, kind, sender });
        if let Some((id, chunk)) = self.waiting.take() {
            self.send(id, chunk);
        }
        (self.number, self.generation, self.watch.unwrap_or_default(), handed)
    }

    /// A chat run or a decision run of `kind`, where none is open and the
    /// passport is connected.
    fn asked(&mut self, kind: Kind) -> Result<Begun, Refused> {
        if self.open.is_some() {
            return Err(Refused::Busy);
        }
        if !self.connected || self.watch.is_none() {
            return Err(Refused::NotConnected);
        }
        Ok(self.opened(kind))
    }

    /// A chat run, waiting for its delivery's outcome (rule 2).
    pub fn chat(&mut self) -> Result<Begun, Refused> {
        self.asked(Kind::Chat { waiting: true })
    }

    /// A decision run, waiting for the answer of `key` (rule 4).
    pub fn decision(&mut self, key: String) -> Result<Begun, Refused> {
        self.asked(Kind::Decision { keys: HashSet::from([key]) })
    }

    /// A run of the agent's own (rule 5): ended at once where it is no
    /// longer wanted.
    pub fn own(&mut self) -> Result<Begun, Refused> {
        self.asking = false;
        if self.open.is_some() {
            return Err(Refused::Busy);
        }
        let wanted = self.wanted();
        let begun = self.opened(Kind::Own);
        if !wanted {
            self.end(Handed::Ended);
        }
        Ok(begun)
    }

    /// Rules 2 and 3: the chat run of the number's delivery came out so.
    pub fn delivered(&mut self, number: u64, delivery: Delivery) {
        if self.open.as_ref().is_some_and(|open| open.number == number) {
            if delivery == Delivery::Finished || !self.home {
                self.end(Handed::Ended);
            } else if let Some(open) = self.open.as_mut() {
                open.kind = Kind::Chat { waiting: false };
            }
        }
        self.ask();
    }

    /// Chunks put into the open run: its generation and watch, where one
    /// is open.
    pub fn push(&mut self, chunks: Vec<AgenticLoopChunk>) -> Option<(u64, u64)> {
        let open = self.open.as_ref().filter(|_| self.connected)?;
        let watch = self.watch?;
        open.sender.send(Handed::Chunks(chunks)).ok()?;
        Some((self.generation, watch))
    }

    /// A decision put into the open decision run: its generation and
    /// watch, where one is open.
    pub fn add_decision(&mut self, key: String, asked: AgenticLoopChunk) -> Option<(u64, u64)> {
        let watch = self.watch.filter(|_| self.connected)?;
        let Some(Open { kind: Kind::Decision { keys }, sender, .. }) = self.open.as_mut() else { return None };
        keys.insert(key);
        sender.send(Handed::Chunks(vec![asked])).ok()?;
        Some((self.generation, watch))
    }

    /// A decision of the open decision run that was not delivered: it
    /// waits for no answer, and the run ends where it waits for none.
    pub fn drop_decision(&mut self, key: &str) {
        let done = match self.open.as_mut() {
            Some(Open { kind: Kind::Decision { keys }, .. }) => keys.remove(key) && keys.is_empty(),
            _ => false,
        };
        if done {
            self.end(Handed::Ended);
        }
        self.ask();
    }

    /// Rule 8: the outcome of the delivery of the id, made in the
    /// generation, if it came; else a waiter for it.
    pub fn outcome(&mut self, id: u64, generation: u64) -> Result<Delivery, oneshot::Receiver<Delivery>> {
        if generation != self.generation || !self.connected {
            return Ok(Delivery::NotCarried);
        }
        if let Some(delivery) = self.outcomes.remove(&id) {
            return Ok(delivery);
        }
        let (waiter, waiting) = oneshot::channel();
        self.waiters.insert(id, waiter);
        Err(waiting)
    }

    /// The run of the number let go of by its reader: it is no longer
    /// open.
    pub fn finished(&mut self, number: u64) {
        if self.open.as_ref().is_some_and(|open| open.number == number) {
            self.open = None;
        }
        self.ask();
    }

    /// Rule 9: an acknowledgement by the watch of the number could not be
    /// made. Whether that watch is the one held, which is then reset.
    pub fn unacknowledged(&mut self, watch: u64) -> bool {
        if self.watch != Some(watch) {
            return false;
        }
        self.reset("the citizen could not tell its gateway what it emitted");
        true
    }
}

/// Everything here, shared.
static ROUTE: Mutex<Option<Route>> = Mutex::const_new(None);

/// Rule 9: the watch to end, by its number.
static ENDED: LazyLock<watch::Sender<Option<u64>>> = LazyLock::new(|| watch::Sender::new(None));

/// `work` done on everything here, and what is then to be done, done.
async fn with<T>(work: impl FnOnce(&mut Route) -> T) -> T {
    let (done, after) = {
        let mut route = ROUTE.lock().await;
        let route = route.get_or_insert_with(Route::default);
        let done = work(route);
        (done, route.after())
    };
    settle(after);
    done
}

/// Rules 5, 6 and 9: what is to be done once the lock is let go.
fn settle(after: After) {
    if after.ask {
        tokio::spawn(asked());
    }
    for ack in after.acks {
        tokio::spawn(acknowledge(ack));
    }
}

/// Rules 6 and 9: one acknowledgement made.
async fn acknowledge(ack: Ack) {
    let (watch, id, emitted) = match ack {
        Ack::Refused { watch, id } => (watch, id, false),
        Ack::Later { watch, id, sent } => (watch, id, sent.await.is_ok()),
    };
    match tool::emitted(watch, id, emitted).await {
        Ok(()) => {}
        // The watch is gone already: the gateway has failed the emission.
        Err(tool::Refused::Answered(_, reason)) if reason.get("kind").and_then(Value::as_str) == Some("stale_watch") => {}
        Err(_) => {
            if with(|route| route.unacknowledged(watch)).await {
                ENDED.send_replace(Some(watch));
            }
        }
    }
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
    let mut ended = ENDED.subscribe();
    loop {
        if let Ok(mut answers) = tool::watch().await {
            let mut buffer: Vec<u8> = Vec::new();
            let mut mine: Option<u64> = None;
            loop {
                let frame = tokio::select! {
                    frame = answers.next() => frame,
                    // Rule 9.
                    _ = ended.wait_for(|ended| ended.is_some() && *ended == mine) => break,
                };
                let Some(Ok(Frame::Body(bytes))) = frame else { break };
                buffer.extend_from_slice(&bytes);
                while let Some(at) = buffer.windows(2).position(|pair| pair == b"\n\n") {
                    let event: Vec<u8> = buffer.drain(..at + 2).collect();
                    if let Some(data) = data(&event) {
                        let converted = convert::convert(&data);
                        if let Converted::State { watch, .. } = converted {
                            mine = Some(watch);
                        }
                        with(|route| route.hand(converted)).await;
                    }
                }
            }
        }
        with(|route| route.reset("the citizen lost its gateway: the connection to it was lost")).await;
        tokio::time::sleep(EVERY).await;
    }
}

/// Rule 5: a run of the agent's own asked for, and again until one opens
/// or none is wanted.
async fn asked() {
    loop {
        if tool::client().autonomous().await.is_ok() {
            return;
        }
        tokio::time::sleep(AGAIN).await;
        let wanted = with(|route| {
            let wanted = route.wanted();
            if !wanted {
                route.asking = false;
            }
            wanted
        })
        .await;
        if !wanted {
            return;
        }
    }
}

/// A run's reader: when it is let go of, the run is no longer open.
pub struct Taken {
    /// The run's number.
    number: u64,
    /// The generation it began in (rule 8).
    generation: u64,
    /// The watch it began under.
    watch: u64,
    /// What it is handed.
    handed: mpsc::UnboundedReceiver<Handed>,
}

impl Taken {
    /// The run's number.
    pub fn number(&self) -> u64 {
        self.number
    }

    /// The generation it began in.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// The watch it began under.
    pub fn watch(&self) -> u64 {
        self.watch
    }

    /// The next thing handed; `None` where nothing more can come.
    pub async fn next(&mut self) -> Option<Handed> {
        self.handed.recv().await
    }
}

impl Drop for Taken {
    fn drop(&mut self) {
        let number = self.number;
        tokio::spawn(with(move |route| route.finished(number)));
    }
}

/// A run begun by `begin`, as its reader.
async fn begun(begin: impl FnOnce(&mut Route) -> Result<Begun, Refused>) -> Result<Taken, Refused> {
    let (number, generation, watch, handed) = with(begin).await?;
    Ok(Taken { number, generation, watch, handed })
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

/// Rule 8: the outcome of the delivery of the id, made in the generation,
/// waited for.
pub async fn outcome(id: u64, generation: u64) -> Delivery {
    let waiting = match with(|route| route.outcome(id, generation)).await {
        Ok(delivery) => return delivery,
        Err(waiting) => waiting,
    };
    waiting.await.unwrap_or(Delivery::NotCarried)
}

/// Rules 2 and 3.
pub async fn delivered(number: u64, delivery: Delivery) {
    with(|route| route.delivered(number, delivery)).await;
}

/// Chunks put into the open run: its generation and watch, where one is
/// open.
pub async fn push(chunks: Vec<AgenticLoopChunk>) -> Option<(u64, u64)> {
    with(|route| route.push(chunks)).await
}

/// A decision put into the open decision run: its generation and watch,
/// where one is open.
pub async fn add_decision(key: String, asked: AgenticLoopChunk) -> Option<(u64, u64)> {
    with(|route| route.add_decision(key, asked)).await
}

/// A decision of the open decision run that was not delivered.
pub async fn drop_decision(key: &str) {
    with(|route| route.drop_decision(key)).await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::convert::notification;

    fn state(connected: bool, home: bool) -> Converted {
        Converted::State { connected, home, watch: 1 }
    }

    fn said(text: &str) -> AgenticLoopChunk {
        notification(json!(text), false)
    }

    fn emit(id: u64) -> Converted {
        Converted::Emit { id, chunk: said("emitted") }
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

    /// The acknowledgements to make: each its id, and whether it is to be
    /// made later.
    fn acks(route: &mut Route) -> Vec<(u64, bool)> {
        route
            .after()
            .acks
            .into_iter()
            .map(|ack| match ack {
                Ack::Refused { id, .. } => (id, false),
                Ack::Later { id, .. } => (id, true),
            })
            .collect()
    }

    #[test]
    fn a_run_of_its_own_is_asked_for_once_while_the_home_agent_runs() {
        let mut route = Route::default();
        route.hand(state(true, false));
        assert!(!route.after().ask);
        route.hand(state(true, true));
        assert!(route.after().ask, "the home agent's run began");
        route.hand(emit(1));
        assert!(!route.after().ask, "asked for already");
        let (_, _, _, mut handed) = route.own().unwrap();
        assert_eq!(drained(&mut handed), vec![Handed::Emit(said("emitted"), oneshot::channel().0)], "it begins with the emission waiting");
        route.hand(state(true, false));
        assert_eq!(drained(&mut handed), vec![Handed::Ended], "and ends with the home agent's run");
    }

    #[test]
    fn an_emission_into_an_open_run_is_acknowledged_once_it_is_sent_on() {
        let mut route = Route::default();
        route.hand(state(true, true));
        let (_, _, _, mut handed) = route.own().unwrap();
        route.after();
        route.hand(emit(4));
        let Some(Ack::Later { id: 4, sent, .. }) = route.after().acks.pop() else { panic!("an acknowledgement later") };
        let Some(Handed::Emit(_, ack)) = handed.try_recv().ok() else { panic!("the emission") };
        ack.send(()).unwrap();
        assert_eq!(sent.blocking_recv(), Ok(()));
    }

    #[test]
    fn an_emission_its_run_lets_go_unsent_is_not_emitted() {
        let mut route = Route::default();
        route.hand(state(true, true));
        let (_, _, _, handed) = route.own().unwrap();
        route.after();
        route.hand(emit(5));
        let Some(Ack::Later { sent, .. }) = route.after().acks.pop() else { panic!("an acknowledgement later") };
        drop(handed);
        assert!(sent.blocking_recv().is_err(), "acknowledged as not emitted");
    }

    #[test]
    fn an_emission_outside_the_home_agents_runs_is_refused() {
        let mut route = Route::default();
        route.hand(emit(1));
        assert!(acks(&mut route).is_empty(), "no watch, no acknowledgement: the gateway fails it");
        route.hand(state(true, false));
        route.hand(emit(2));
        assert_eq!(acks(&mut route), vec![(2, false)]);
    }

    #[test]
    fn an_emission_waiting_is_refused_when_the_home_agents_run_ends() {
        let mut route = Route::default();
        route.hand(state(true, true));
        route.hand(emit(3));
        route.hand(state(true, false));
        assert_eq!(acks(&mut route), vec![(3, false)]);
        assert!(route.waiting.is_none());
    }

    #[test]
    fn an_emission_waiting_goes_first_into_whatever_run_opens() {
        let mut route = Route::default();
        route.hand(state(true, true));
        route.hand(emit(6));
        let (_, _, _, mut handed) = route.chat().unwrap();
        assert!(matches!(drained(&mut handed).first(), Some(Handed::Emit(..))));
        assert_eq!(acks(&mut route), vec![(6, true)]);
    }

    #[test]
    fn a_disconnect_ends_any_run_fatally_and_forgets_everything() {
        let mut route = Route::default();
        route.hand(state(true, true));
        let (_, _, _, mut handed) = route.own().unwrap();
        route.hand(state(false, false));
        assert!(fatal(&drained(&mut handed)));
        assert!(!route.connected && !route.home && route.open.is_none() && route.watch.is_none());
        route.after();
        // A reconnect with the home agent mid-run asks for a run at once.
        route.hand(state(true, true));
        assert!(route.after().ask);
    }

    #[test]
    fn a_run_of_its_own_no_longer_wanted_ends_at_once() {
        let mut route = Route::default();
        route.hand(state(true, true));
        route.hand(state(false, false));
        let (_, _, _, mut handed) = route.own().unwrap();
        assert_eq!(drained(&mut handed), vec![Handed::Ended]);
    }

    #[test]
    fn a_run_refused_as_busy_leaves_one_to_be_asked_for_again() {
        let mut route = Route::default();
        route.hand(state(true, false));
        let (number, _, _, _handed) = route.chat().unwrap();
        route.hand(state(true, true));
        route.after();
        route.asking = true;
        assert_eq!(route.own().unwrap_err(), Refused::Busy);
        assert!(!route.asking);
        route.finished(number);
        assert!(route.after().ask, "its end asks again");
    }

    #[test]
    fn a_chat_run_is_refused_unconnected_and_held_by_its_delivery() {
        let mut route = Route::default();
        assert_eq!(route.chat().unwrap_err(), Refused::NotConnected);
        route.hand(state(true, false));
        let (number, _, _, mut handed) = route.chat().unwrap();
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
    fn a_chat_that_entered_a_run_begun_already_follows_it() {
        let mut route = Route::default();
        route.hand(state(true, false));
        let (number, _, _, mut handed) = route.chat().unwrap();
        route.hand(state(true, true));
        route.after();
        route.delivered(number, Delivery::Delivered);
        assert!(!route.after().ask, "no run of its own: the chat run is the home agent's");
        assert!(drained(&mut handed).is_empty());
        route.hand(state(true, false));
        assert_eq!(drained(&mut handed), vec![Handed::Ended]);
    }

    #[test]
    fn a_chat_in_a_run_ended_already_ends_at_once() {
        let mut route = Route::default();
        route.hand(state(true, true));
        let (number, _, _, mut handed) = route.chat().unwrap();
        route.after();
        route.delivered(number, Delivery::Finished);
        assert_eq!(drained(&mut handed), vec![Handed::Ended]);
        assert!(route.asking, "the home agent is in a later run still: the run of its own asked for when it began follows it");
    }

    #[test]
    fn an_emission_into_a_chat_run_still_waiting_is_handed_to_it() {
        let mut route = Route::default();
        route.hand(state(true, true));
        let (number, _, _, mut handed) = route.chat().unwrap();
        route.after();
        route.hand(emit(9));
        assert_eq!(acks(&mut route), vec![(9, true)], "acknowledged once the run sends it on, not refused");
        route.delivered(number, Delivery::Delivered);
        assert!(matches!(drained(&mut handed).first(), Some(Handed::Emit(..))));
    }

    #[test]
    fn a_chat_delivered_after_the_home_run_ended_ends_at_once() {
        let mut route = Route::default();
        route.hand(state(true, false));
        let (number, _, _, mut handed) = route.chat().unwrap();
        route.delivered(number, Delivery::Delivered);
        assert_eq!(drained(&mut handed), vec![Handed::Ended]);
    }

    #[test]
    fn every_wait_belongs_to_its_generation() {
        let mut route = Route::default();
        route.hand(state(true, false));
        let generation = route.generation;
        route.hand(Converted::Outcome { id: 1, delivery: Delivery::Delivered });
        assert_eq!(route.outcome(1, generation).ok(), Some(Delivery::Delivered));
        let mut waiting = route.outcome(2, generation).unwrap_err();
        route.hand(state(false, false));
        assert_eq!(waiting.try_recv(), Ok(Delivery::NotCarried));
        // Reconnected before an old wait began: it is not carried, at once.
        route.hand(state(true, false));
        assert_eq!(route.outcome(3, generation).ok(), Some(Delivery::NotCarried));
        assert!(route.outcome(3, route.generation).is_err(), "a wait of this generation waits");
    }

    #[test]
    fn a_decision_run_ends_only_by_its_answers_or_a_disconnect() {
        let mut route = Route::default();
        route.hand(state(true, false));
        let (_, _, _, mut handed) = route.decision("k".into()).unwrap();
        route.hand(state(true, true));
        route.hand(state(true, false));
        assert!(drained(&mut handed).is_empty(), "the home agent's runs do not end it");
        route.hand(Converted::Decided { key: "other".into(), answer: Ok(said("x")) });
        assert!(drained(&mut handed).is_empty());
        route.hand(Converted::Decided { key: "k".into(), answer: Ok(said("answer")) });
        let all = drained(&mut handed);
        assert_eq!(all.len(), 2);
        assert_eq!(all[1], Handed::Ended);
        let (_, _, _, mut handed) = route.decision("j".into()).unwrap();
        route.hand(Converted::Decided { key: "j".into(), answer: Err(notification(json!("none"), true)) });
        assert!(fatal(&drained(&mut handed)));
        let (_, _, _, mut handed) = route.decision("i".into()).unwrap();
        route.hand(state(false, false));
        assert!(fatal(&drained(&mut handed)));
    }

    #[test]
    fn an_acknowledgement_not_made_resets_only_its_own_watch() {
        let mut route = Route::default();
        route.hand(state(true, true));
        assert!(!route.unacknowledged(2));
        assert!(route.unacknowledged(1));
        assert!(!route.connected);
    }
}

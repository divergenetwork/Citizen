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
//!    the home agent is in a run; or while a chat run's message is still
//!    to be accepted or placed; or while a decision run's decision is still
//!    to be accepted, or its answers still to come; or while an enqueue
//!    waits for acceptance. A reset ends the open run, whatever it is, with
//!    a fatal notification. The home agent's run ending ends a chat run
//!    that follows it, and a run of the agent's own, once no enqueue waits
//!    on it; nothing else.
//! 3. **A chat run follows the home agent's run that took its message.**
//!    It is accepting until its delivery is `accepted`, then placing until
//!    it is `echoed`: `going` makes it follow the home agent's run, ended
//!    when that run ends; otherwise it ends at once, as it does where its
//!    delivery is `dropped`. While it is open, no run of the agent's own is
//!    asked for.
//! 4. **A decision run ends with its answers**, once its decision is
//!    accepted: each answer said; none, or an answer that is not one, ends
//!    it with a fatal notification.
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
//! 10. **An enqueue is answered on acceptance**, and the run does not end
//!     while it waits for it. A decision enqueued is waited for from its
//!     acceptance.
//! 11. **While the open run's own delivery is not yet accepted, every
//!     emission is refused**: the home agent may be in a run of the other
//!     kind, which its message waits behind, and which must not wait on
//!     this run.
//! 12. **What a delivery shows is held until it is echoed**: a chat's
//!     parts, or a decision itself, go into the run only when the home
//!     agent's log shows the message landed (`echoed`), at that point in
//!     the run. `dropped`, or the run ending, lets it go unshown. Where the
//!     landing comes before the run knows the delivery's id, it is kept,
//!     one, until it does.
//! 13. **A watch the agent's authorizer refuses is not opened again by
//!     itself.** It is opened again once the agent is next sent something,
//!     whose run fails with the refusal ([`refusal`]).

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use diverge_sdk::civilization::endpoints::tools::api::server::response::Frame;
use diverge_sdk::provider::endpoints::containers::agents::run::server::response::AgenticLoopChunk;
use futures_util::StreamExt as _;
use serde_json::{Value, json};
use tokio::sync::{Mutex, Notify, OnceCell, mpsc, oneshot, watch};

use crate::convert::{self, Converted, Delivery};
use crate::civilization;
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
    /// A chat run, at its stage (rule 3).
    Chat(Stage),
    /// A run of the agent's own.
    Own,
    /// A decision run: whether its decision is still to be accepted, and
    /// the keys of the decisions it waits for.
    Decision { accepting: bool, keys: HashSet<String> },
}

/// Where a chat run stands (rule 3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    /// Its delivery is not yet accepted.
    Accepting,
    /// Accepted, and not yet placed.
    Placing,
    /// Placed in the home agent's run, which it follows.
    Following,
}

/// What became of an accepted delivery in the home agent's log (rule 12).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Landing {
    /// It landed: whether the run it landed in is still going.
    Echoed(bool),
    /// It never will.
    Dropped,
}

/// What an enqueue shows in the run once it is echoed (rule 12).
#[derive(Debug)]
pub enum Shown {
    /// A chat's user parts.
    Chat(Vec<AgenticLoopChunk>),
    /// A decision, by its key, and the decision itself.
    Decision(String, AgenticLoopChunk),
}

/// An enqueue waiting for its delivery's acceptance (rule 10).
#[derive(Debug)]
struct Enqueuing {
    /// Its delivery's id, once made.
    delivery: Option<u64>,
    /// What it shows once accepted.
    shown: Shown,
}

/// The run open.
#[derive(Debug)]
struct Open {
    /// Its number, the agent's own.
    number: u64,
    /// What it is.
    kind: Kind,
    /// The delivery it was begun on, once made.
    delivery: Option<u64>,
    /// Rule 10: the enqueue waiting for acceptance.
    enqueuing: Option<Enqueuing>,
    /// Rule 10: whether it is to end once the enqueue is answered.
    ending: bool,
    /// Rule 12: what each of its deliveries shows, by id, until echoed.
    held: HashMap<u64, Vec<AgenticLoopChunk>>,
    /// Where it is handed what it emits.
    sender: mpsc::UnboundedSender<Handed>,
}

impl Open {
    /// Rule 11: whether its own delivery is not yet accepted.
    fn accepting(&self) -> bool {
        matches!(self.kind, Kind::Chat(Stage::Accepting) | Kind::Decision { accepting: true, .. })
    }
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
    /// Rule 12: a landing come before its run knew its delivery's id.
    landing: Option<(u64, Landing)>,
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

    /// Rules 2 and 10: the open run ended, once no enqueue waits on it.
    fn end_soon(&mut self) {
        match self.open.as_mut() {
            Some(open) if open.enqueuing.is_some() => open.ending = true,
            Some(_) => self.end(Handed::Ended),
            None => {}
        }
    }

    /// Rule 6: the emission waiting, acknowledged as not emitted.
    fn refuse_waiting(&mut self) {
        if let (Some((id, _)), Some(watch)) = (self.waiting.take(), self.watch) {
            self.after.acks.push(Ack::Refused { watch, id });
        }
    }

    /// Rules 6 and 11: an emission handed to the open run; refused where
    /// the run's own delivery is not yet accepted.
    fn send(&mut self, id: u64, chunk: AgenticLoopChunk) {
        let (Some(open), Some(watch)) = (self.open.as_ref(), self.watch) else { return };
        if open.accepting() {
            self.after.acks.push(Ack::Refused { watch, id });
            return;
        }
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
        self.landing = None;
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

    /// Rules 3 and 4: the open run's own delivery accepted.
    fn accepted(&mut self) {
        let Some(open) = self.open.as_mut() else { return };
        match &mut open.kind {
            Kind::Chat(stage @ Stage::Accepting) => *stage = Stage::Placing,
            Kind::Decision { accepting, .. } => *accepting = false,
            _ => return,
        }
    }

    /// Rule 12: whether the open run knows a delivery of the id.
    fn knows(&self, id: u64) -> bool {
        self.open.as_ref().is_some_and(|open| open.delivery == Some(id) || open.held.contains_key(&id))
    }

    /// Rule 12: whether the open run waits to learn a delivery's id.
    fn learning(&self) -> bool {
        self.open.as_ref().is_some_and(|open| (open.delivery.is_none() && open.kind != Kind::Own) || open.enqueuing.as_ref().is_some_and(|enqueuing| enqueuing.delivery.is_none()))
    }

    /// Rules 3 and 12: the delivery of the id landed, or never will.
    fn landed(&mut self, id: u64, landing: Landing) {
        let Some(open) = self.open.as_mut() else { return };
        let held = open.held.remove(&id);
        let own = open.delivery == Some(id);
        match landing {
            Landing::Echoed(going) => {
                if let Some(chunks) = held {
                    let _ = open.sender.send(Handed::Chunks(chunks));
                }
                if own {
                    self.placed(going);
                }
            }
            Landing::Dropped => {
                if own {
                    self.placed(false);
                }
            }
        }
    }

    /// Rule 12: the landing kept, applied where its delivery is now known.
    fn landed_early(&mut self) {
        if let Some((id, landing)) = self.landing
            && self.knows(id)
        {
            self.landing = None;
            self.landed(id, landing);
        }
    }

    /// Rule 3: the open chat run's message placed.
    fn placed(&mut self, going: bool) {
        let Some(open) = self.open.as_mut() else { return };
        if open.kind != Kind::Chat(Stage::Placing) {
            return;
        }
        if going && self.home {
            open.kind = Kind::Chat(Stage::Following);
        } else {
            self.end_soon();
        }
        self.ask();
    }

    /// Rule 10: the open run's enqueue answered: what it shows shown, where
    /// it was accepted; and the run ended where it was to end.
    fn enqueued(&mut self, accepted: bool) {
        let Some(open) = self.open.as_mut() else { return };
        let Some(enqueuing) = open.enqueuing.take() else { return };
        if accepted && let Some(id) = enqueuing.delivery {
            let shown = match enqueuing.shown {
                Shown::Chat(parts) => parts,
                Shown::Decision(key, asked) => {
                    if let Kind::Decision { keys, .. } = &mut open.kind {
                        keys.insert(key);
                    }
                    vec![asked]
                }
            };
            open.held.insert(id, shown);
        }
        // A decision run ends when it waits for no answer, whatever else
        // would have ended it meanwhile; any other, where it was to end.
        let done = match &open.kind {
            Kind::Decision { keys, .. } => keys.is_empty(),
            _ => open.ending,
        };
        if done {
            self.end(Handed::Ended);
        }
        self.ask();
    }

    /// Rules 3, 4 and 10: what became of the delivery of the id, applied
    /// to the run whose it is.
    fn settle_delivery(&mut self, id: u64, delivery: Delivery) {
        let Some(open) = self.open.as_ref() else { return };
        let accepted = delivery == Delivery::Accepted;
        if open.delivery == Some(id) {
            if accepted {
                self.accepted();
            }
        } else if open.enqueuing.as_ref().is_some_and(|enqueuing| enqueuing.delivery == Some(id)) {
            self.enqueued(accepted);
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
                    if matches!(self.open.as_ref().map(|open| &open.kind), Some(Kind::Own | Kind::Chat(Stage::Following))) {
                        self.end_soon();
                    }
                }
                self.ask();
            }
            Converted::Outcome { id, delivery } => {
                self.settle_delivery(id, delivery);
                match self.waiters.remove(&id) {
                    Some(waiter) => {
                        let _ = waiter.send(delivery);
                    }
                    None => {
                        self.outcomes.insert(id, delivery);
                    }
                }
            }
            Converted::Echoed { id, going } => self.land(id, Landing::Echoed(going)),
            Converted::Dropped { id } => self.land(id, Landing::Dropped),
            Converted::Decided { key, answer } => {
                let Some(Open { kind: Kind::Decision { keys, .. }, sender, .. }) = self.open.as_mut() else { return };
                if !keys.remove(&key) {
                    return;
                }
                let done = keys.is_empty();
                match answer {
                    Ok(chunk) => {
                        let _ = sender.send(Handed::Chunks(vec![chunk]));
                        if done {
                            self.end_soon();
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

    /// Rule 12: a landing, applied, or kept where its run is still to learn
    /// its delivery's id.
    fn land(&mut self, id: u64, landing: Landing) {
        if self.knows(id) {
            self.landed(id, landing);
        } else if self.learning() {
            self.landing = Some((id, landing));
        }
        self.ask();
    }

    /// A run opened, of `kind`: the emission waiting sent it first, or
    /// refused where the run's own delivery is not yet accepted (rules 6
    /// and 11).
    fn opened(&mut self, kind: Kind) -> Begun {
        let (sender, handed) = mpsc::unbounded_channel();
        self.number += 1;
        self.open = Some(Open { number: self.number, kind, delivery: None, enqueuing: None, ending: false, held: HashMap::new(), sender });
        self.landing = None;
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

    /// A chat run, its delivery to be accepted (rule 3).
    pub fn chat(&mut self) -> Result<Begun, Refused> {
        self.asked(Kind::Chat(Stage::Accepting))
    }

    /// A decision run, its delivery to be accepted, then waiting for the
    /// answer of `key` (rule 4).
    pub fn decision(&mut self, key: String) -> Result<Begun, Refused> {
        self.asked(Kind::Decision { accepting: true, keys: HashSet::from([key]) })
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

    /// Rules 3, 4 and 12: the run of the number was begun on the delivery
    /// of the id, which shows `shown` once echoed; what became of it
    /// already, applied.
    pub fn delivering(&mut self, number: u64, id: u64, shown: Vec<AgenticLoopChunk>) {
        let Some(open) = self.open.as_mut().filter(|open| open.number == number) else { return };
        open.delivery = Some(id);
        open.held.insert(id, shown);
        if let Some(delivery) = self.outcomes.get(&id).copied() {
            self.settle_delivery(id, delivery);
        }
        self.landed_early();
    }

    /// Rule 10: an enqueue into the open run, to show `shown` once
    /// accepted: the run's generation and watch, where one is open that
    /// takes it.
    pub fn enqueue(&mut self, shown: Shown) -> Option<(u64, u64)> {
        let watch = self.watch.filter(|_| self.connected)?;
        let open = self.open.as_mut()?;
        let takes = match (&shown, &open.kind) {
            (Shown::Decision(..), Kind::Decision { accepting: false, .. }) => true,
            (Shown::Chat(_), Kind::Own | Kind::Chat(Stage::Placing | Stage::Following)) => true,
            _ => false,
        };
        if !takes || open.enqueuing.is_some() || open.ending {
            return None;
        }
        open.enqueuing = Some(Enqueuing { delivery: None, shown });
        Some((self.generation, watch))
    }

    /// Rule 10: the open run's enqueue was delivered under the id; what
    /// became of it already, applied.
    pub fn enqueue_delivering(&mut self, id: u64) {
        let Some(enqueuing) = self.open.as_mut().and_then(|open| open.enqueuing.as_mut()) else { return };
        enqueuing.delivery = Some(id);
        if let Some(delivery) = self.outcomes.get(&id).copied() {
            self.settle_delivery(id, delivery);
        }
        self.landed_early();
    }

    /// Rule 10: the open run's enqueue was not delivered at all.
    pub fn enqueue_failed(&mut self) {
        if self.open.as_ref().is_some_and(|open| open.enqueuing.as_ref().is_some_and(|enqueuing| enqueuing.delivery.is_none())) {
            self.enqueued(false);
        }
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
async fn ended() -> &'static watch::Sender<Option<u64>> {
    static ENDED: OnceCell<watch::Sender<Option<u64>>> = OnceCell::const_new();
    ENDED.get_or_init(|| async { watch::Sender::new(None) }).await
}

/// Rule 13: the refusal of the watch, in the authorizer's words, until a
/// message is sent to the agent.
static REFUSAL: Mutex<Option<String>> = Mutex::const_new(None);

/// Rule 13: told as [`REFUSAL`] is taken.
static SENT: Notify = Notify::const_new();

/// Rule 13: the refusal of the watch, where that is why the agent is not
/// connected: taken by what the agent was sent, which has the watch opened
/// again.
pub async fn refusal() -> Option<String> {
    let refusal = REFUSAL.lock().await.take();
    if refusal.is_some() {
        SENT.notify_one();
    }
    refusal
}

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
                ended().await.send_replace(Some(watch));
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

/// A stream of server-sent events, as its bytes come.
#[derive(Debug, Default)]
struct Events {
    /// What has come and is not yet a whole event.
    buffer: Vec<u8>,
    /// How far into it is known to hold no event's end, so that a large
    /// event is looked through once.
    looked: usize,
}

impl Events {
    /// The data of each event that `bytes` completes.
    fn take(&mut self, bytes: &[u8]) -> Vec<String> {
        self.buffer.extend_from_slice(bytes);
        let mut found = Vec::new();
        while let Some(at) = self.buffer[self.looked..].windows(2).position(|pair| pair == b"\n\n") {
            let event: Vec<u8> = self.buffer.drain(..self.looked + at + 2).collect();
            self.looked = 0;
            found.extend(data(&event));
        }
        self.looked = self.buffer.len().saturating_sub(1);
        found
    }
}

/// Rule 1: the watch, opened and read, for as long as the agent lives.
pub async fn pump() {
    let mut ended = ended().await.subscribe();
    loop {
        let watched = tool::watch().await;
        // Rule 13.
        if let Err(tool::Refused::Unauthorized(why)) = watched {
            eprintln!("watch: {why}");
            with(|route| route.reset(&why)).await;
            *REFUSAL.lock().await = Some(why);
            SENT.notified().await;
            continue;
        }
        if let Ok(mut answers) = watched {
            let mut events = Events::default();
            let mut mine: Option<u64> = None;
            loop {
                let frame = tokio::select! {
                    frame = answers.next() => frame,
                    // Rule 9.
                    _ = ended.wait_for(|ended| ended.is_some() && *ended == mine) => break,
                };
                let Some(Ok(Frame::Body(bytes))) = frame else { break };
                for data in events.take(&bytes) {
                    let converted = convert::convert(&data);
                    if let Converted::State { watch, .. } = converted {
                        mine = Some(watch);
                    }
                    with(|route| route.hand(converted)).await;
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
        if civilization::client().await.autonomous().await.is_ok() {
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

/// Rules 3 and 4: the run of the number was begun on the delivery of
/// the id.
pub async fn delivering(number: u64, id: u64, shown: Vec<AgenticLoopChunk>) {
    with(|route| route.delivering(number, id, shown)).await;
}

/// Rule 10: an enqueue into the open run, to show `shown` once accepted:
/// the run's generation and watch, where one is open that takes it.
pub async fn enqueue(shown: Shown) -> Option<(u64, u64)> {
    with(|route| route.enqueue(shown)).await
}

/// Rule 10: the open run's enqueue was delivered under the id.
pub async fn enqueue_delivering(id: u64) {
    with(|route| route.enqueue_delivering(id)).await;
}

/// Rule 10: the open run's enqueue was not delivered at all.
pub async fn enqueue_failed() {
    with(Route::enqueue_failed).await;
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

    fn accepted(id: u64) -> Converted {
        Converted::Outcome { id, delivery: Delivery::Accepted }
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

    /// A chat run, begun on the delivery of the id, its message shown as
    /// `message`, and accepted.
    fn chatting(route: &mut Route, id: u64) -> (u64, mpsc::UnboundedReceiver<Handed>) {
        let (number, _, _, handed) = route.chat().unwrap();
        route.delivering(number, id, vec![said("message")]);
        route.hand(accepted(id));
        (number, handed)
    }

    fn message() -> Handed {
        Handed::Chunks(vec![said("message")])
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
    fn every_emission_is_refused_while_the_runs_own_delivery_is_not_accepted() {
        let mut route = Route::default();
        route.hand(state(true, true));
        route.hand(emit(6));
        route.after();
        // The run that opens is still accepting: the emission waiting is refused.
        let (number, _, _, mut handed) = route.chat().unwrap();
        assert_eq!(acks(&mut route), vec![(6, false)]);
        route.hand(emit(7));
        assert_eq!(acks(&mut route), vec![(7, false)]);
        route.delivering(number, 1, vec![said("message")]);
        route.hand(accepted(1));
        route.hand(emit(8));
        assert_eq!(acks(&mut route), vec![(8, true)], "accepted, it emits");
        assert!(matches!(drained(&mut handed).as_slice(), [Handed::Emit(..)]), "its message not shown before it is echoed");
    }

    #[test]
    fn a_chat_run_follows_the_home_agents_run_its_message_was_placed_in() {
        let mut route = Route::default();
        route.hand(state(true, false));
        let (_, mut handed) = chatting(&mut route, 1);
        // Placing: the home agent's runs neither hold nor end it, and no
        // run of its own is asked for.
        route.hand(state(true, true));
        route.hand(state(true, false));
        route.hand(state(true, true));
        assert!(drained(&mut handed).is_empty(), "nothing shown before the echo");
        assert!(!route.after().ask);
        route.hand(Converted::Echoed { id: 1, going: true });
        assert_eq!(drained(&mut handed), vec![message()], "shown at the echo, and it follows the home agent's run");
        route.hand(state(true, false));
        assert_eq!(drained(&mut handed), vec![Handed::Ended]);
    }

    #[test]
    fn a_chat_placed_in_a_run_ended_already_ends_at_once() {
        let mut route = Route::default();
        route.hand(state(true, true));
        let (_, mut handed) = chatting(&mut route, 2);
        route.hand(Converted::Echoed { id: 2, going: false });
        assert_eq!(drained(&mut handed), vec![message(), Handed::Ended]);
    }

    #[test]
    fn an_outcome_or_a_landing_before_the_run_knows_its_delivery_is_kept() {
        let mut route = Route::default();
        route.hand(state(true, true));
        let (number, _, _, mut handed) = route.chat().unwrap();
        route.hand(accepted(3));
        route.hand(Converted::Echoed { id: 3, going: true });
        route.delivering(number, 3, vec![said("message")]);
        assert_eq!(drained(&mut handed), vec![message()]);
        assert_eq!(route.open.as_ref().map(|open| &open.kind), Some(&Kind::Chat(Stage::Following)));
        assert_eq!(route.outcome(3, route.generation).ok(), Some(Delivery::Accepted), "and its waiter still has it");
        route.hand(state(true, false));
        assert_eq!(drained(&mut handed), vec![Handed::Ended]);
    }

    #[test]
    fn a_decision_run_is_answered_on_acceptance_and_ended_by_its_answer() {
        let mut route = Route::default();
        route.hand(state(true, false));
        let (number, _, _, mut handed) = route.decision("k".into()).unwrap();
        route.hand(emit(1));
        assert_eq!(acks(&mut route), vec![(1, false)], "refused while accepting");
        route.delivering(number, 9, vec![said("decision")]);
        route.hand(accepted(9));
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
    fn an_enqueue_shows_its_message_only_once_echoed() {
        let mut route = Route::default();
        route.hand(state(true, true));
        let (_, _, _, mut handed) = route.own().unwrap();
        assert!(route.enqueue(Shown::Chat(vec![said("part")])).is_some());
        assert!(route.enqueue(Shown::Chat(vec![said("another")])).is_none(), "one at a time");
        route.enqueue_delivering(5);
        route.hand(accepted(5));
        assert!(drained(&mut handed).is_empty(), "nothing shown at acceptance");
        route.hand(emit(1));
        route.hand(Converted::Echoed { id: 5, going: true });
        let all = drained(&mut handed);
        assert_eq!(all.len(), 2);
        assert_eq!(all[1], Handed::Chunks(vec![said("part")]), "shown at the echo, in the run's order");
    }

    #[test]
    fn a_run_waits_for_its_enqueue_and_drops_what_never_landed() {
        let mut route = Route::default();
        route.hand(state(true, true));
        let (_, _, _, mut handed) = route.own().unwrap();
        route.enqueue(Shown::Chat(vec![said("part")])).unwrap();
        route.enqueue_delivering(5);
        // The home agent's run ends: the run waits for the enqueue's answer.
        route.hand(state(true, false));
        assert!(drained(&mut handed).is_empty());
        route.hand(accepted(5));
        assert_eq!(drained(&mut handed), vec![Handed::Ended]);
        // It never landed while the run lasted: never shown.
        route.hand(Converted::Echoed { id: 5, going: false });
        assert!(drained(&mut handed).is_empty());
        assert!(route.landing.is_none());
    }

    #[test]
    fn a_dropped_delivery_is_never_shown_and_ends_its_chat_run() {
        let mut route = Route::default();
        route.hand(state(true, true));
        let (_, mut handed) = chatting(&mut route, 6);
        route.hand(Converted::Dropped { id: 6 });
        assert_eq!(drained(&mut handed), vec![Handed::Ended]);
    }

    #[test]
    fn an_enqueue_not_accepted_shows_nothing() {
        let mut route = Route::default();
        route.hand(state(true, true));
        let (_, _, _, mut handed) = route.own().unwrap();
        route.enqueue(Shown::Chat(vec![said("part")])).unwrap();
        route.enqueue_delivering(6);
        route.hand(Converted::Outcome { id: 6, delivery: Delivery::NotDelivered });
        assert!(drained(&mut handed).is_empty());
        route.enqueue(Shown::Chat(vec![said("again")])).unwrap();
        route.enqueue_failed();
        assert!(drained(&mut handed).is_empty());
        assert!(route.open.as_ref().is_some_and(|open| open.enqueuing.is_none()));
    }

    #[test]
    fn a_decision_enqueued_is_waited_for_once_accepted() {
        let mut route = Route::default();
        route.hand(state(true, false));
        let (number, _, _, mut handed) = route.decision("k".into()).unwrap();
        assert!(route.enqueue(Shown::Decision("j".into(), said("asked"))).is_none(), "not while its own is accepting");
        route.delivering(number, 1, vec![said("k")]);
        route.hand(accepted(1));
        assert!(route.enqueue(Shown::Chat(vec![said("chat")])).is_none(), "a decision run takes no chat");
        route.enqueue(Shown::Decision("j".into(), said("asked"))).unwrap();
        route.enqueue_delivering(2);
        route.hand(accepted(2));
        route.hand(Converted::Decided { key: "k".into(), answer: Ok(said("k answered")) });
        assert!(!drained(&mut handed).contains(&Handed::Ended), "it waits for j too");
        route.hand(Converted::Decided { key: "j".into(), answer: Ok(said("j answered")) });
        assert_eq!(drained(&mut handed).last(), Some(&Handed::Ended));
    }

    #[test]
    fn a_decision_answered_while_another_is_enqueued_waits_for_that_one() {
        let mut route = Route::default();
        route.hand(state(true, false));
        let (number, _, _, mut handed) = route.decision("k".into()).unwrap();
        route.delivering(number, 1, vec![said("k")]);
        route.hand(accepted(1));
        route.enqueue(Shown::Decision("j".into(), said("asked"))).unwrap();
        route.enqueue_delivering(2);
        route.hand(Converted::Decided { key: "k".into(), answer: Ok(said("k answered")) });
        route.hand(accepted(2));
        assert!(!drained(&mut handed).contains(&Handed::Ended), "j was accepted: its answer is waited for");
        route.hand(Converted::Decided { key: "j".into(), answer: Ok(said("j answered")) });
        assert_eq!(drained(&mut handed).last(), Some(&Handed::Ended));
        // Had j not been accepted, the run would have ended with k's answer.
        let (number, _, _, mut handed) = route.decision("i".into()).unwrap();
        route.delivering(number, 3, vec![said("i")]);
        route.hand(accepted(3));
        route.enqueue(Shown::Decision("h".into(), said("asked"))).unwrap();
        route.enqueue_delivering(4);
        route.hand(Converted::Decided { key: "i".into(), answer: Ok(said("i answered")) });
        route.hand(Converted::Outcome { id: 4, delivery: Delivery::NotDelivered });
        assert_eq!(drained(&mut handed).last(), Some(&Handed::Ended));
    }

    #[test]
    fn a_disconnect_ends_any_run_fatally_and_forgets_everything() {
        let mut route = Route::default();
        route.hand(state(true, true));
        let (_, _, _, mut handed) = route.own().unwrap();
        route.enqueue(Shown::Chat(vec![said("part")])).unwrap();
        route.hand(state(false, false));
        assert!(fatal(&drained(&mut handed)), "even with an enqueue waiting");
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
    fn a_chat_run_is_refused_unconnected() {
        let mut route = Route::default();
        assert_eq!(route.chat().unwrap_err(), Refused::NotConnected);
    }

    #[test]
    fn every_wait_belongs_to_its_generation() {
        let mut route = Route::default();
        route.hand(state(true, false));
        let generation = route.generation;
        route.hand(accepted(1));
        assert_eq!(route.outcome(1, generation).ok(), Some(Delivery::Accepted));
        let mut waiting = route.outcome(2, generation).unwrap_err();
        route.hand(state(false, false));
        assert_eq!(waiting.try_recv(), Ok(Delivery::NotCarried));
        // Reconnected before an old wait began: it is not carried, at once.
        route.hand(state(true, false));
        assert_eq!(route.outcome(3, generation).ok(), Some(Delivery::NotCarried));
        assert!(route.outcome(3, route.generation).is_err(), "a wait of this generation waits");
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

//! The passport's link, and everything the gateway knows of the home
//! agent through it.
//!
//! The rules:
//!
//! 1. **One link at a time.** The passport opens a stream of deliveries
//!    (`POST /api/passport/messages`); a new one replaces the one before.
//!    While one is open, the passport is connected.
//! 2. **Each link is numbered, and says so first** (`hello`). Everything
//!    the passport reports carries the number of the link it reports by,
//!    and a report by any link but the open one is ignored.
//! 3. **What is known of the home agent is the open link's alone**:
//!    `{connected, home}`, the deliveries waiting for their outcome, the
//!    deliveries accepted and waiting to land, the structured decisions
//!    waiting for their answer, and the emission waiting for the agent. A link that ends, or is replaced, takes all
//!    of it with it: the state is `{false, false}`, each delivery still
//!    waiting is `not_carried`, each decision waiting is forgotten, and
//!    the emission fails.
//! 4. **Every change is told to the agent, in order** ([`watch`](crate::watch)),
//!    while this link's lock is held, so no two changes are told out of
//!    the order they were made in. A replaced link is told as a link that
//!    ended, then a link that opened.
//! 5. **A delivery is made at once, or refused at once**: with no link,
//!    `not_connected`; asked by a watch that is no longer the open one,
//!    `stale_watch`; otherwise it is numbered, sent, and its outcome is
//!    told on the watch when the passport reports it, or when the link
//!    ends (`not_carried`).
//! 6. **An emission is in lockstep with the agent.** What the home agent
//!    does is handed to the open watch at once, numbered, and its id
//!    answered; its result is waited for apart ([`Link::emission`]), and
//!    is known only once the agent acknowledges it: emitted, or not. It
//!    fails at once where no watch takes it, and fails when the watch it
//!    was handed to ends or is replaced, or the link ends. At most one is
//!    outstanding; another meanwhile is refused.

use std::collections::HashSet;

use diverge_sdk::container_proxy::inside::agent::run::request::Message;
use diverge_sdk::shared::containers::structured_decisions::Decision;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::{Mutex, mpsc, oneshot};

use crate::watch::{Content, Item, Watch};

/// What is delivered to the passport.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Delivery {
    /// The link's number, first on it (rule 2).
    Hello { link: u64 },
    /// Chat messages, for the home agent.
    Chat { id: u64, messages: Vec<Message> },
    /// A structured decision, for the home agent to answer.
    Decision { id: u64, decision: Decision },
}

/// What the passport reports became of a delivery.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    /// The home agent's program accepted it.
    Accepted,
    /// The home agent could not be messaged.
    NotDelivered,
}

impl Outcome {
    fn result(self) -> &'static str {
        match self {
            Outcome::Accepted => "accepted",
            Outcome::NotDelivered => "not_delivered",
        }
    }
}

/// Why the agent's request was refused (rule 5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stale {
    /// No link is open.
    NotConnected,
    /// The request came by a watch that is no longer the open one.
    Watch,
}

/// Why an emission was refused at once (rule 6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotEmitted {
    /// The link of the number is not the open one.
    NotConnected,
    /// Another emission is outstanding.
    Busy,
    /// No watch took it.
    Unwatched,
    /// No emission of the id is known.
    Unknown,
}

/// The emission outstanding (rule 6).
#[derive(Debug)]
struct Emitting {
    /// Its id.
    id: u64,
    /// The watch it was handed to.
    watch: u64,
    /// Where its answer goes.
    answer: oneshot::Sender<bool>,
}

/// An emission's answer, for the one who waits for it (rule 6).
#[derive(Debug)]
struct Answer {
    /// The emission's id.
    id: u64,
    /// Its answer, once there is one.
    answered: oneshot::Receiver<bool>,
}

/// What the link holds.
#[derive(Debug, Default)]
struct Inner {
    /// The open link: its number, and where its deliveries go.
    open: Option<(u64, mpsc::UnboundedSender<Delivery>)>,
    /// The last link's number.
    number: u64,
    /// The last delivery's id.
    last: u64,
    /// The last emission's id.
    emissions: u64,
    /// Rule 3: whether the home agent is in a run, as the open link says.
    home: bool,
    /// Rule 3: the deliveries waiting for their outcome.
    waiting: HashSet<u64>,
    /// Rule 3: the deliveries accepted and waiting to land.
    echoing: HashSet<u64>,
    /// Rule 3: the structured decisions waiting for their answer, by key.
    deciding: HashSet<String>,
    /// Rule 6.
    emitting: Option<Emitting>,
    /// Rule 6: the last emission's answer, not yet waited for.
    answer: Option<Answer>,
}

impl Inner {
    fn state(&self, watch: u64) -> Item {
        Item::State { connected: self.open.is_some(), home: self.home, watch }
    }

    /// Rule 6: the emission outstanding, failed where `failed` says so.
    fn fail_emission(&mut self, failed: impl FnOnce(&Emitting) -> bool) {
        if self.emitting.as_ref().is_some_and(failed)
            && let Some(emitting) = self.emitting.take()
        {
            let _ = emitting.answer.send(false);
        }
    }
}

/// The link.
#[derive(Debug, Default)]
pub struct Link {
    inner: Mutex<Inner>,
}

/// Rule 4: the state told on the open watch, as it stands.
async fn told(inner: &Inner, watch: &Watch) {
    if let Some(number) = watch.current().await {
        watch.emit(inner.state(number)).await;
    }
}

/// Rule 3: the open link's knowledge let go of, and told.
async fn forgotten(inner: &mut Inner, watch: &Watch) {
    inner.open = None;
    inner.home = false;
    inner.deciding.clear();
    inner.echoing.clear();
    inner.fail_emission(|_| true);
    let mut waiting: Vec<u64> = inner.waiting.drain().collect();
    waiting.sort_unstable();
    for id in waiting {
        watch.emit(Item::Outcome { id, result: "not_carried".to_string() }).await;
    }
    told(inner, watch).await;
}

/// Rule 2: whether `link` is the open link's number.
fn is_open(inner: &Inner, link: u64) -> bool {
    inner.open.as_ref().is_some_and(|(open, _)| *open == link)
}

impl Link {
    /// A link opens (rule 1): its number, and its deliveries, its number
    /// first (rule 2). One open before it ends (rules 3 and 4).
    pub async fn open(&self, watch: &Watch) -> (u64, mpsc::UnboundedReceiver<Delivery>) {
        let (sender, receiver) = mpsc::unbounded_channel();
        let mut inner = self.inner.lock().await;
        if inner.open.is_some() {
            forgotten(&mut inner, watch).await;
        }
        inner.number += 1;
        let number = inner.number;
        let _ = sender.send(Delivery::Hello { link: number });
        inner.open = Some((number, sender));
        told(&inner, watch).await;
        (number, receiver)
    }

    /// The link of the number has ended (rule 3), where it is the open one.
    pub async fn close(&self, number: u64, watch: &Watch) {
        let mut inner = self.inner.lock().await;
        if is_open(&inner, number) {
            forgotten(&mut inner, watch).await;
        }
    }

    /// Rule 3 of the watch: a watch begun with how things stand now, under
    /// this lock, so no change falls between the two. The emission handed
    /// to the watch before fails (rule 6).
    pub async fn watch(&self, watch: &Watch) -> (u64, mpsc::UnboundedReceiver<Item>) {
        let mut inner = self.inner.lock().await;
        let (number, items) = watch.begin(|number| inner.state(number)).await;
        inner.fail_emission(|emitting| emitting.watch != number);
        (number, items)
    }

    /// The watch of the number has ended: so has the emission handed to it
    /// (rule 6).
    pub async fn unwatch(&self, number: u64, watch: &Watch) {
        let mut inner = self.inner.lock().await;
        watch.end(number).await;
        inner.fail_emission(|emitting| emitting.watch == number);
    }

    /// Rule 5: a delivery, asked for by the watch of the number, made by
    /// `make` from its id, sent; its id. A decision's key is kept, for
    /// its answer.
    pub async fn deliver(&self, by: u64, watch: &Watch, make: impl FnOnce(u64) -> Delivery) -> Result<u64, Stale> {
        let mut inner = self.inner.lock().await;
        if watch.current().await != Some(by) {
            return Err(Stale::Watch);
        }
        let Some((_, sender)) = inner.open.clone() else { return Err(Stale::NotConnected) };
        inner.last += 1;
        let id = inner.last;
        let delivery = make(id);
        let key = match &delivery {
            Delivery::Decision { decision, .. } => Some(decision.key.clone()),
            _ => None,
        };
        if sender.send(delivery).is_err() {
            return Err(Stale::NotConnected);
        }
        inner.waiting.insert(id);
        if let Some(key) = key {
            inner.deciding.insert(key);
        }
        Ok(id)
    }

    /// Rule 6: what the home agent does, by the link of the number, handed
    /// to the open watch; its id.
    pub async fn emit(&self, link: u64, content: Content, watch: &Watch) -> Result<u64, NotEmitted> {
        let mut inner = self.inner.lock().await;
        if !is_open(&inner, link) {
            return Err(NotEmitted::NotConnected);
        }
        if inner.emitting.is_some() {
            return Err(NotEmitted::Busy);
        }
        inner.emissions += 1;
        let id = inner.emissions;
        let Some(number) = watch.emit(content.item(id)).await else { return Err(NotEmitted::Unwatched) };
        let (answer, answered) = oneshot::channel();
        inner.emitting = Some(Emitting { id, watch: number, answer });
        inner.answer = Some(Answer { id, answered });
        Ok(id)
    }

    /// Rule 6: the answer of the emission of the id, made by the link of
    /// the number, to wait for; once.
    pub async fn emission(&self, link: u64, id: u64) -> Result<oneshot::Receiver<bool>, NotEmitted> {
        let mut inner = self.inner.lock().await;
        if inner.answer.as_ref().is_some_and(|answer| answer.id == id)
            && let Some(answer) = inner.answer.take()
        {
            return Ok(answer.answered);
        }
        if !is_open(&inner, link) {
            return Err(NotEmitted::NotConnected);
        }
        Err(NotEmitted::Unknown)
    }

    /// Rule 6: the agent's acknowledgement, by the watch of the number, of
    /// the emission of the id.
    pub async fn emitted(&self, by: u64, id: u64, emitted: bool, watch: &Watch) -> Result<(), Stale> {
        let mut inner = self.inner.lock().await;
        if watch.current().await != Some(by) {
            return Err(Stale::Watch);
        }
        if inner.emitting.as_ref().is_some_and(|emitting| emitting.id == id && emitting.watch == by)
            && let Some(emitting) = inner.emitting.take()
        {
            let _ = emitting.answer.send(emitted);
        }
        Ok(())
    }

    /// Rules 2 and 4: the passport's report of a delivery's outcome.
    pub async fn outcome(&self, link: u64, id: u64, outcome: Outcome, watch: &Watch) {
        let mut inner = self.inner.lock().await;
        if !is_open(&inner, link) {
            return;
        }
        if !inner.waiting.remove(&id) {
            return;
        }
        if outcome == Outcome::Accepted {
            inner.echoing.insert(id);
        }
        watch.emit(Item::Outcome { id, result: outcome.result().to_string() }).await;
    }

    /// Rules 2 and 4: the passport's report that an accepted delivery
    /// landed in the home agent's log, and whether the run it landed in is
    /// still going.
    pub async fn echoed(&self, link: u64, id: u64, going: bool, watch: &Watch) {
        let mut inner = self.inner.lock().await;
        if is_open(&inner, link) && inner.echoing.remove(&id) {
            watch.emit(Item::Echoed { id, going }).await;
        }
    }

    /// Rules 2 and 4: the passport's report that an accepted delivery will
    /// never land: the home agent's program is gone with it.
    pub async fn dropped(&self, link: u64, id: u64, watch: &Watch) {
        let mut inner = self.inner.lock().await;
        if is_open(&inner, link) && inner.echoing.remove(&id) {
            watch.emit(Item::Dropped { id }).await;
        }
    }

    /// Rules 2 and 4: the passport's report of an answer to a decision.
    pub async fn decided(&self, link: u64, key: String, decisions: Option<Value>, watch: &Watch) {
        let mut inner = self.inner.lock().await;
        if is_open(&inner, link) && inner.deciding.remove(&key) {
            watch.emit(Item::Decided { key, decisions }).await;
        }
    }

    /// Rules 2 to 4: the passport's report of the home agent's run.
    pub async fn ran(&self, link: u64, running: bool, watch: &Watch) {
        let mut inner = self.inner.lock().await;
        if is_open(&inner, link) && inner.home != running {
            inner.home = running;
            told(&inner, watch).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chat(id: u64) -> Delivery {
        Delivery::Chat { id, messages: Vec::new() }
    }

    fn text() -> Content {
        Content::Text { text: "hi".into() }
    }

    fn told(items: &mut mpsc::UnboundedReceiver<Item>) -> Vec<Item> {
        let mut told = Vec::new();
        while let Ok(item) = items.try_recv() {
            told.push(item);
        }
        told
    }

    fn state(connected: bool, home: bool, watch: u64) -> Item {
        Item::State { connected, home, watch }
    }

    #[tokio::test]
    async fn no_link_or_an_old_watch_is_refused_at_once() {
        let (link, watch) = (Link::default(), Watch::default());
        let (number, _items) = link.watch(&watch).await;
        assert_eq!(link.deliver(number, &watch, chat).await, Err(Stale::NotConnected));
        let (_, _deliveries) = link.open(&watch).await;
        assert_eq!(link.deliver(number + 1, &watch, chat).await, Err(Stale::Watch));
        assert!(link.deliver(number, &watch, chat).await.is_ok());
    }

    #[tokio::test]
    async fn an_outcome_is_told_once_and_only_by_the_open_link() {
        let (link, watch) = (Link::default(), Watch::default());
        let (by, mut items) = link.watch(&watch).await;
        let (number, mut deliveries) = link.open(&watch).await;
        assert_eq!(deliveries.recv().await, Some(Delivery::Hello { link: number }));
        let id = link.deliver(by, &watch, chat).await.unwrap();
        link.outcome(number + 1, id, Outcome::Accepted, &watch).await;
        link.echoed(number, id, true, &watch).await;
        link.outcome(number, id, Outcome::Accepted, &watch).await;
        link.outcome(number, id, Outcome::NotDelivered, &watch).await;
        link.echoed(number + 1, id, true, &watch).await;
        link.echoed(number, id, false, &watch).await;
        link.echoed(number, id, true, &watch).await;
        link.dropped(number, id, &watch).await;
        assert_eq!(
            told(&mut items),
            vec![state(false, false, by), state(true, false, by), Item::Outcome { id, result: "accepted".into() }, Item::Echoed { id, going: false }],
            "landed only once accepted, once, and by the open link"
        );
        let decision = Decision { key: "k".into(), content: Vec::new(), questions: Vec::new() };
        let id = link.deliver(by, &watch, |id| Delivery::Decision { id, decision }).await.unwrap();
        link.outcome(number, id, Outcome::Accepted, &watch).await;
        link.dropped(number, id, &watch).await;
        assert_eq!(told(&mut items), vec![Item::Outcome { id, result: "accepted".into() }, Item::Dropped { id }], "a decision lands, or is dropped, as a chat does");
    }

    #[tokio::test]
    async fn a_link_replaced_ends_first_and_takes_everything_with_it() {
        let (link, watch) = (Link::default(), Watch::default());
        let (by, mut items) = link.watch(&watch).await;
        let (first, _first) = link.open(&watch).await;
        link.ran(first, true, &watch).await;
        let id = link.deliver(by, &watch, chat).await.unwrap();
        let emitted = link.emit(first, text(), &watch).await.unwrap();
        let (second, _second) = link.open(&watch).await;
        assert_eq!(link.emission(first, emitted).await.unwrap().await, Ok(false), "the emission fails with its link");
        // A late report, and a late end, of the link gone change nothing.
        link.ran(first, false, &watch).await;
        link.close(first, &watch).await;
        assert_eq!(
            told(&mut items),
            vec![
                state(false, false, by),
                state(true, false, by),
                state(true, true, by),
                Content::Text { text: "hi".into() }.item(1),
                Item::Outcome { id, result: "not_carried".into() },
                state(false, false, by),
                state(true, false, by),
            ]
        );
        link.close(second, &watch).await;
        assert_eq!(told(&mut items), vec![state(false, false, by)]);
    }

    #[tokio::test]
    async fn only_a_decision_waited_for_is_answered() {
        let (link, watch) = (Link::default(), Watch::default());
        let (by, mut items) = link.watch(&watch).await;
        let (number, _deliveries) = link.open(&watch).await;
        let decision = Decision { key: "k".into(), content: Vec::new(), questions: Vec::new() };
        link.deliver(by, &watch, |id| Delivery::Decision { id, decision }).await.unwrap();
        link.decided(number, "other".into(), None, &watch).await;
        link.decided(number, "k".into(), None, &watch).await;
        link.decided(number, "k".into(), None, &watch).await;
        let decided: Vec<Item> = told(&mut items).into_iter().filter(|item| matches!(item, Item::Decided { .. })).collect();
        assert_eq!(decided, vec![Item::Decided { key: "k".into(), decisions: None }]);
    }

    #[tokio::test]
    async fn an_emission_is_answered_by_the_agent_alone() {
        let (link, watch) = (Link::default(), Watch::default());
        let (number, _deliveries) = link.open(&watch).await;
        assert_eq!(link.emit(number, text(), &watch).await.unwrap_err(), NotEmitted::Unwatched, "no watch takes it");
        let (by, _items) = link.watch(&watch).await;
        assert_eq!(link.emit(number + 1, text(), &watch).await.unwrap_err(), NotEmitted::NotConnected);
        let id = link.emit(number, text(), &watch).await.unwrap();
        assert_eq!(link.emit(number, text(), &watch).await.unwrap_err(), NotEmitted::Busy, "one at a time");
        assert_eq!(link.emitted(by + 1, id, true, &watch).await, Err(Stale::Watch));
        link.emitted(by, 7, true, &watch).await.unwrap();
        link.emitted(by, id, true, &watch).await.unwrap();
        // Answered before it is waited for, it is kept for its waiter.
        assert_eq!(link.emission(number, id + 1).await.unwrap_err(), NotEmitted::Unknown);
        assert_eq!(link.emission(number, id).await.unwrap().await, Ok(true));
        assert_eq!(link.emission(number, id).await.unwrap_err(), NotEmitted::Unknown, "once");
        assert!(link.emit(number, text(), &watch).await.is_ok(), "the next may go");
    }

    #[tokio::test]
    async fn an_emission_fails_with_its_watch() {
        let (link, watch) = (Link::default(), Watch::default());
        let (number, _deliveries) = link.open(&watch).await;
        let (by, _items) = link.watch(&watch).await;
        let id = link.emit(number, text(), &watch).await.unwrap();
        let answered = link.emission(number, id).await.unwrap();
        let (_, _newer) = link.watch(&watch).await;
        assert_eq!(answered.await, Ok(false), "a new watch fails it");
        let (by_again, _items) = link.watch(&watch).await;
        assert_ne!(by, by_again);
        let id = link.emit(number, text(), &watch).await.unwrap();
        link.unwatch(by_again, &watch).await;
        assert_eq!(link.emission(number, id).await.unwrap().await, Ok(false), "its watch ending fails it");
    }
}

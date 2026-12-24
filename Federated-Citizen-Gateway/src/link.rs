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
//!    `{connected, home}`, the deliveries waiting for their outcome, and
//!    the structured decisions waiting for their answer. A link that ends,
//!    or is replaced, takes all of it with it: the state is `{false,
//!    false}`, each delivery still waiting is `not_carried`, and each
//!    decision waiting is forgotten. Nothing the home agent said by it
//!    counts any longer.
//! 4. **Every change is told to the agent, in order** ([`watch`](crate::watch)),
//!    while this link's lock is held, so no two changes are told out of
//!    the order they were made in. A replaced link is told as a link that
//!    ended, then a link that opened.
//! 5. **A delivery is made at once, or refused at once**: with no link,
//!    `not_connected`; otherwise it is numbered, sent, and its outcome is
//!    told on the watch when the passport reports it, or when the link
//!    ends (`not_carried`).

use std::collections::HashSet;

use diverge_sdk::container_proxy::inside::agent::run::request::Message;
use diverge_sdk::shared::containers::structured_decisions::Decision;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::{Mutex, mpsc};

use crate::watch::{Item, Watch};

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
    /// It reached the home agent, beginning its run; or, for a decision,
    /// the home agent has it.
    Delivered,
    /// It reached the home agent, in a run it was in already.
    Joined,
    /// The home agent could not be messaged.
    NotDelivered,
}

impl Outcome {
    fn result(self) -> &'static str {
        match self {
            Outcome::Delivered => "delivered",
            Outcome::Joined => "joined",
            Outcome::NotDelivered => "not_delivered",
        }
    }
}

/// A delivery refused at once (rule 5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NotConnected;

/// What the link holds.
#[derive(Debug, Default)]
struct Inner {
    /// The open link: its number, and where its deliveries go.
    open: Option<(u64, mpsc::UnboundedSender<Delivery>)>,
    /// The last link's number.
    number: u64,
    /// The last delivery's id.
    last: u64,
    /// Rule 3: whether the home agent is in a run, as the open link says.
    home: bool,
    /// Rule 3: the deliveries waiting for their outcome.
    waiting: HashSet<u64>,
    /// Rule 3: the structured decisions waiting for their answer, by key.
    deciding: HashSet<String>,
}

impl Inner {
    fn state(&self) -> Item {
        Item::State { connected: self.open.is_some(), home: self.home }
    }
}

/// The link.
#[derive(Debug, Default)]
pub struct Link {
    inner: Mutex<Inner>,
}

/// Rule 3: the open link's knowledge let go of, and told.
async fn forgotten(inner: &mut Inner, watch: &Watch) {
    inner.open = None;
    inner.home = false;
    inner.deciding.clear();
    let mut waiting: Vec<u64> = inner.waiting.drain().collect();
    waiting.sort_unstable();
    for id in waiting {
        watch.emit(Item::Outcome { id, result: "not_carried".to_string() }).await;
    }
    watch.emit(inner.state()).await;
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
        watch.emit(inner.state()).await;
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
    /// this lock, so no change falls between the two.
    pub async fn watch(&self, watch: &Watch) -> (u64, mpsc::UnboundedReceiver<Item>) {
        let inner = self.inner.lock().await;
        watch.begin(inner.state()).await
    }

    /// Rule 5: a delivery, made by `make` from its id, sent; its id. A
    /// decision's key is kept, for its answer.
    pub async fn deliver(&self, make: impl FnOnce(u64) -> Delivery) -> Result<u64, NotConnected> {
        let mut inner = self.inner.lock().await;
        let Some((_, sender)) = inner.open.clone() else { return Err(NotConnected) };
        inner.last += 1;
        let id = inner.last;
        let delivery = make(id);
        let key = match &delivery {
            Delivery::Decision { decision, .. } => Some(decision.key.clone()),
            _ => None,
        };
        if sender.send(delivery).is_err() {
            return Err(NotConnected);
        }
        inner.waiting.insert(id);
        if let Some(key) = key {
            inner.deciding.insert(key);
        }
        Ok(id)
    }

    /// Rules 2 and 4: the passport's report of a delivery's outcome.
    pub async fn outcome(&self, link: u64, id: u64, outcome: Outcome, watch: &Watch) {
        let mut inner = self.inner.lock().await;
        if is_open(&inner, link) && inner.waiting.remove(&id) {
            watch.emit(Item::Outcome { id, result: outcome.result().to_string() }).await;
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
            watch.emit(inner.state()).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chat(id: u64) -> Delivery {
        Delivery::Chat { id, messages: Vec::new() }
    }

    fn told(items: &mut mpsc::UnboundedReceiver<Item>) -> Vec<Item> {
        let mut told = Vec::new();
        while let Ok(item) = items.try_recv() {
            told.push(item);
        }
        told
    }

    #[tokio::test]
    async fn no_link_is_refused_at_once() {
        let link = Link::default();
        assert_eq!(link.deliver(chat).await, Err(NotConnected));
    }

    #[tokio::test]
    async fn an_outcome_is_told_once_and_only_by_the_open_link() {
        let (link, watch) = (Link::default(), Watch::default());
        let (_, mut items) = link.watch(&watch).await;
        let (number, mut deliveries) = link.open(&watch).await;
        assert_eq!(deliveries.recv().await, Some(Delivery::Hello { link: number }));
        let id = link.deliver(chat).await.unwrap();
        link.outcome(number + 1, id, Outcome::Delivered, &watch).await;
        link.outcome(number, id, Outcome::Joined, &watch).await;
        link.outcome(number, id, Outcome::Delivered, &watch).await;
        assert_eq!(
            told(&mut items),
            vec![Item::State { connected: false, home: false }, Item::State { connected: true, home: false }, Item::Outcome { id, result: "joined".into() }]
        );
    }

    #[tokio::test]
    async fn a_link_replaced_ends_first_and_takes_everything_with_it() {
        let (link, watch) = (Link::default(), Watch::default());
        let (_, mut items) = link.watch(&watch).await;
        let (first, _first) = link.open(&watch).await;
        link.ran(first, true, &watch).await;
        let id = link.deliver(chat).await.unwrap();
        let (second, _second) = link.open(&watch).await;
        // A late report, and a late end, of the link gone change nothing.
        link.ran(first, false, &watch).await;
        link.close(first, &watch).await;
        assert_eq!(
            told(&mut items),
            vec![
                Item::State { connected: false, home: false },
                Item::State { connected: true, home: false },
                Item::State { connected: true, home: true },
                Item::Outcome { id, result: "not_carried".into() },
                Item::State { connected: false, home: false },
                Item::State { connected: true, home: false },
            ]
        );
        link.close(second, &watch).await;
        assert_eq!(told(&mut items), vec![Item::State { connected: false, home: false }]);
    }

    #[tokio::test]
    async fn only_a_decision_waited_for_is_answered() {
        let (link, watch) = (Link::default(), Watch::default());
        let (_, mut items) = link.watch(&watch).await;
        let (number, _deliveries) = link.open(&watch).await;
        let decision = Decision { key: "k".into(), content: Vec::new(), questions: Vec::new() };
        link.deliver(|id| Delivery::Decision { id, decision }).await.unwrap();
        link.decided(number, "other".into(), None, &watch).await;
        link.decided(number, "k".into(), None, &watch).await;
        link.decided(number, "k".into(), None, &watch).await;
        let decided: Vec<Item> = told(&mut items).into_iter().filter(|item| matches!(item, Item::Decided { .. })).collect();
        assert_eq!(decided, vec![Item::Decided { key: "k".into(), decisions: None }]);
    }
}

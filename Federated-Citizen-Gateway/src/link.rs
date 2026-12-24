//! The passport's link: the stream of deliveries it holds open, and what
//! became of each one sent on it.
//!
//! The rules:
//!
//! 1. **One stream at a time.** The passport opens a stream of
//!    deliveries (`POST /api/passport/messages`); a new one replaces the
//!    one before. While one is open, the passport is connected.
//! 2. **A delivery is answered by the passport.** Each delivery is
//!    numbered, sent on the open stream, and waited for until the
//!    passport says what became of it (`POST /api/passport/outcome`).
//! 3. **Three failures, and no more said of them:**
//!    - [`Failure::NotConnected`]: no stream is open;
//!    - [`Failure::NotCarried`]: the stream it was sent on ended, or was
//!      replaced, before the passport answered it;
//!    - [`Failure::NotDelivered`]: the passport could not message its
//!      agent.
//! 4. **No time limit.** A delivery waits for the passport's answer, or
//!    its stream's end, however long that is.
//! 5. **Each stream is numbered, and says so first** (`hello`). What the
//!    passport reports of its agent's runs and answers carries the number
//!    of the stream it is connected by, and a number not the open
//!    stream's is ignored: a late report of a link gone changes nothing.
//! 6. **The home agent's runs, as the open stream last reported them**,
//!    are remembered ([`Link::home`]); a stream that ends leaves the home
//!    agent not known to be in one.

use std::collections::HashMap;

use diverge_sdk::container_proxy::inside::agent::run::request::Message;
use diverge_sdk::shared::containers::structured_decisions::Decision;
use serde::{Deserialize, Serialize};
use tokio::sync::{Mutex, mpsc, oneshot};

/// What is delivered to the passport.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Delivery {
    /// The stream's number, first on it (rule 5).
    Hello { link: u64 },
    /// Chat messages, for the home agent.
    Chat { id: u64, messages: Vec<Message> },
    /// A structured decision, for the home agent to answer.
    Decision { id: u64, decision: Decision },
}

/// What the passport says became of a delivery (rule 2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    /// The home agent was messaged.
    Delivered,
    /// The home agent could not be messaged.
    NotDelivered,
}

/// Why a delivery failed (rule 3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    NotConnected,
    NotCarried,
    NotDelivered,
}

impl Failure {
    /// The failure's kind, as an answer names it.
    pub fn kind(self) -> &'static str {
        match self {
            Failure::NotConnected => "not_connected",
            Failure::NotCarried => "not_carried",
            Failure::NotDelivered => "not_delivered",
        }
    }

    /// What is said of it.
    pub fn said(self) -> &'static str {
        match self {
            Failure::NotConnected => "the citizen's passport is not connected",
            Failure::NotCarried => "the message did not reach the citizen's passport",
            Failure::NotDelivered => "the citizen's passport could not deliver the message",
        }
    }
}

/// What the link holds.
#[derive(Debug, Default)]
struct Inner {
    /// The open stream: its number, and where its deliveries go.
    open: Option<(u64, mpsc::UnboundedSender<Delivery>)>,
    /// The last stream's number.
    number: u64,
    /// The last delivery's id.
    last: u64,
    /// The deliveries not yet answered: the stream each was sent on, and
    /// where its answer goes.
    waiting: HashMap<u64, (u64, oneshot::Sender<Outcome>)>,
    /// Rule 6: whether the home agent is in a run.
    home: bool,
}

/// The link.
#[derive(Debug, Default)]
pub struct Link {
    inner: Mutex<Inner>,
}

impl Link {
    /// A stream opens (rule 1): its number, and its deliveries. What was
    /// waiting on the stream before is not carried (rule 3).
    pub async fn open(&self) -> (u64, mpsc::UnboundedReceiver<Delivery>) {
        let (sender, receiver) = mpsc::unbounded_channel();
        let mut inner = self.inner.lock().await;
        inner.number += 1;
        let number = inner.number;
        // Rule 5.
        let _ = sender.send(Delivery::Hello { link: number });
        inner.open = Some((number, sender));
        inner.waiting.retain(|_, (stream, _)| *stream == number);
        inner.home = false;
        (number, receiver)
    }

    /// The stream of the number has ended: what waited on it is not
    /// carried (rule 3), and the home agent is not known to be in a run
    /// (rule 6). Whether it was the open stream.
    pub async fn close(&self, number: u64) -> bool {
        let mut inner = self.inner.lock().await;
        inner.waiting.retain(|_, (stream, _)| *stream != number);
        if inner.open.as_ref().is_some_and(|(open, _)| *open == number) {
            inner.open = None;
            inner.home = false;
            return true;
        }
        false
    }

    /// Rule 5: whether `link` is the open stream's number.
    pub async fn current(&self, link: u64) -> bool {
        self.inner.lock().await.open.as_ref().is_some_and(|(open, _)| *open == link)
    }

    /// Rules 5 and 6: the home agent's run began or ended, as the stream
    /// `link` reports it. Whether it is the open stream's report.
    pub async fn ran(&self, link: u64, running: bool) -> bool {
        let mut inner = self.inner.lock().await;
        if !inner.open.as_ref().is_some_and(|(open, _)| *open == link) {
            return false;
        }
        inner.home = running;
        true
    }

    /// Rule 6: whether the home agent is in a run, as last reported.
    pub async fn home(&self) -> bool {
        self.inner.lock().await.home
    }

    /// Whether a stream is open (rule 1).
    #[cfg(test)]
    pub async fn connected(&self) -> bool {
        self.inner.lock().await.open.is_some()
    }

    /// Rules 2 to 4: a delivery, made by `make` from its id, sent, and
    /// waited for.
    pub async fn deliver(&self, make: impl FnOnce(u64) -> Delivery) -> Result<(), Failure> {
        let answer = {
            let mut inner = self.inner.lock().await;
            let Some((stream, sender)) = inner.open.clone() else { return Err(Failure::NotConnected) };
            inner.last += 1;
            let id = inner.last;
            if sender.send(make(id)).is_err() {
                return Err(Failure::NotCarried);
            }
            let (answer, answered) = oneshot::channel();
            inner.waiting.insert(id, (stream, answer));
            answered
        };
        match answer.await {
            Ok(Outcome::Delivered) => Ok(()),
            Ok(Outcome::NotDelivered) => Err(Failure::NotDelivered),
            Err(_) => Err(Failure::NotCarried),
        }
    }

    /// The passport's answer to the delivery of the id (rule 2): whether
    /// one waited for it.
    pub async fn answer(&self, id: u64, outcome: Outcome) -> bool {
        match self.inner.lock().await.waiting.remove(&id) {
            Some((_, answer)) => answer.send(outcome).is_ok(),
            None => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn chat(id: u64) -> Delivery {
        Delivery::Chat { id, messages: Vec::new() }
    }

    #[tokio::test]
    async fn no_stream_is_not_connected() {
        let link = Link::default();
        assert_eq!(link.deliver(chat).await, Err(Failure::NotConnected));
        assert!(!link.connected().await);
    }

    #[tokio::test]
    async fn the_passports_answer_decides() {
        let link = Arc::new(Link::default());
        let (_, mut deliveries) = link.open().await;
        assert_eq!(deliveries.recv().await, Some(Delivery::Hello { link: 1 }));
        let waiting = tokio::spawn({
            let link = Arc::clone(&link);
            async move { link.deliver(chat).await }
        });
        let Some(Delivery::Chat { id, .. }) = deliveries.recv().await else { panic!("a delivery") };
        assert!(link.answer(id, Outcome::Delivered).await);
        assert_eq!(waiting.await.unwrap(), Ok(()));
        let waiting = tokio::spawn({
            let link = Arc::clone(&link);
            async move { link.deliver(chat).await }
        });
        let Some(Delivery::Chat { id, .. }) = deliveries.recv().await else { panic!("a delivery") };
        assert!(link.answer(id, Outcome::NotDelivered).await);
        assert_eq!(waiting.await.unwrap(), Err(Failure::NotDelivered));
    }

    #[tokio::test]
    async fn a_stream_ended_or_replaced_did_not_carry_it() {
        let link = Arc::new(Link::default());
        let (first, mut deliveries) = link.open().await;
        let waiting = tokio::spawn({
            let link = Arc::clone(&link);
            async move { link.deliver(chat).await }
        });
        assert!(deliveries.recv().await.is_some(), "hello");
        assert!(deliveries.recv().await.is_some(), "the delivery");
        let (second, _newer) = link.open().await;
        assert_eq!(waiting.await.unwrap(), Err(Failure::NotCarried));
        // The first stream's end does not close the second.
        assert!(!link.close(first).await);
        assert!(link.connected().await);
        assert!(link.close(second).await);
        assert!(!link.connected().await);
    }

    #[tokio::test]
    async fn only_the_open_streams_reports_count() {
        let link = Link::default();
        let (first, _) = link.open().await;
        assert!(link.ran(first, true).await);
        assert!(link.home().await);
        let (second, _) = link.open().await;
        assert!(!link.home().await, "a new stream knows nothing yet");
        assert!(!link.ran(first, true).await, "a late report of the stream gone");
        assert!(!link.home().await);
        assert!(link.ran(second, true).await);
        assert!(link.close(second).await);
        assert!(!link.home().await, "a stream that ends leaves the home agent not known to be in a run");
    }
}

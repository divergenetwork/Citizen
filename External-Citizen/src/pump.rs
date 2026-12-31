//! The watch on the gateway, held for as long as the agent lives, and
//! what it says, handed to the agent's run.
//!
//! The rules:
//!
//! 1. The watch ([`tool::begin`]) is opened at registration and read
//!    for as long as it lasts. When it ends, or could not be opened, it is
//!    opened again after [`EVERY`]. Where the agent's authorizer refuses
//!    it, it is not opened again until the agent is next sent a message
//!    ([`messaged`]).
//! 2. What the watch says goes to the agent's run where one is open.
//!    With none open, an `idle` with nothing held is dropped; anything
//!    else is held, at most [`HELD`] of it, the oldest let go, and a run
//!    of the agent's own is asked for ([`Client::autonomous`]), once
//!    until a run begins.
//! 3. A run that begins takes everything held. A run of the agent's own
//!    that finds nothing held, and a run whose watch ends or is refused,
//!    are told so, and end ([`run`](crate::run)).
//! 4. What a run was handed and did not read, when it ends however it
//!    ends, is held again, first, but for an `idle` with nothing before
//!    it; and where anything is held again, a run is asked for, as in
//!    rule 2 ([`Taken`]).
//! 5. **An `idle` from before the latest messages is no end.** Each
//!    enqueue answers the number of the gateway's last happening; an
//!    `idle` of a lower number was sent before those messages arrived,
//!    and a run skips it ([`fresh`]).
//! 6. The user parts of a message enqueued while a run is open are put
//!    into that run ([`push`]), so they are logged in the run that took
//!    the message.
//!
//! [`Client::autonomous`]: diverge_sdk::container_proxy::inside::Client::autonomous

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use diverge_sdk::civilization::endpoints::tools::api::server::response::Frame;
use diverge_sdk::provider::endpoints::containers::agents::run::server::response::AgenticLoopChunk;
use futures_util::StreamExt as _;
use tokio::sync::{Mutex, Notify, mpsc};

use crate::convert::{self, Converted};
use crate::tool::{self, Refused};
use crate::civilization;

/// How long after a watch ends another is opened (rule 1).
pub const EVERY: Duration = Duration::from_secs(3);

/// The most held for a run not yet begun (rule 2).
const HELD: usize = 256;

/// What the agent's run is handed.
pub enum Handed {
    /// One item of the watch's.
    Item(Converted),
    /// The watch ended (rule 3).
    Ended,
    /// The watch was refused by the agent's authorizer, in these words
    /// (rule 3).
    Unauthorized(String),
}

/// Where what the watch says goes.
struct Route {
    /// The agent's run, where one is open.
    current: Option<mpsc::UnboundedSender<Handed>>,
    /// Rule 2: what is held for a run not yet begun.
    held: VecDeque<Converted>,
    /// Rule 2: whether a run of the agent's own was asked for.
    asked: bool,
}

static ROUTE: Mutex<Route> = Mutex::const_new(Route { current: None, held: VecDeque::new(), asked: false });

/// Rule 5: the number the latest enqueue answered.
static FLOOR: AtomicU64 = AtomicU64::new(0);

/// Rule 1: how many times the agent was sent something.
static MESSAGED: AtomicU64 = AtomicU64::new(0);

/// Rule 1: told that the agent was sent something.
static SENT: Notify = Notify::const_new();

/// Rule 1: the agent was sent something, so a watch refused before is
/// opened again.
pub fn messaged() {
    MESSAGED.fetch_add(1, Ordering::SeqCst);
    SENT.notify_waiters();
}

/// Rule 1: until the agent has been sent something more than `before`
/// times.
async fn until_messaged(before: u64) {
    loop {
        // Listening before looking, so that none is missed between.
        let sent = SENT.notified();
        tokio::pin!(sent);
        sent.as_mut().enable();
        if MESSAGED.load(Ordering::SeqCst) != before {
            return;
        }
        sent.await;
    }
}

/// Rule 5: an enqueue answered `epoch`.
pub fn enqueued(epoch: u64) {
    FLOOR.fetch_max(epoch, Ordering::SeqCst);
}

/// Rule 5: whether an `idle` of `epoch` ends a run.
pub fn fresh(epoch: u64) -> bool {
    epoch >= FLOOR.load(Ordering::SeqCst)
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
    loop {
        // Before the asking, so that a message that comes while it is
        // refused is one to ask again for.
        let before = MESSAGED.load(Ordering::SeqCst);
        match tool::begin().await {
            Ok(mut answers) => {
                let mut events = Events::default();
                while let Some(Ok(Frame::Body(bytes))) = answers.next().await {
                    for data in events.take(&bytes) {
                        hand(convert::convert(&data)).await;
                    }
                }
            }
            Err(Refused::Unauthorized(why)) => {
                eprintln!("watch: {why}");
                ended(Handed::Unauthorized(why)).await;
                until_messaged(before).await;
                continue;
            }
            Err(_) => {}
        }
        ended(Handed::Ended).await;
        tokio::time::sleep(EVERY).await;
    }
}

/// Rule 2: one item, to the agent's run, or held.
async fn hand(converted: Converted) {
    let mut route = ROUTE.lock().await;
    if let Some(current) = route.current.as_ref().filter(|current| !current.is_closed()) {
        let _ = current.send(Handed::Item(converted));
        return;
    }
    if matches!(converted, Converted::Idle(_)) && route.held.is_empty() {
        return;
    }
    if route.held.len() >= HELD {
        route.held.pop_front();
    }
    route.held.push_back(converted);
    ask(route).await;
}

/// Rule 6: chunks put into the open run; whether one was open.
pub async fn push(chunks: Vec<AgenticLoopChunk>) -> bool {
    let route = ROUTE.lock().await;
    match route.current.as_ref() {
        Some(current) => current.send(Handed::Item(Converted::Chunks(chunks))).is_ok(),
        None => false,
    }
}

/// Rule 2: a run of the agent's own, asked for where none was.
async fn ask(mut route: tokio::sync::MutexGuard<'_, Route>) {
    if route.asked {
        return;
    }
    route.asked = true;
    drop(route);
    if civilization::client().await.autonomous().await.is_err() {
        ROUTE.lock().await.asked = false;
    }
}

/// Rule 3: the watch ended, or was refused, as `last` says.
async fn ended(last: Handed) {
    let mut route = ROUTE.lock().await;
    route.held.clear();
    if let Some(current) = route.current.take() {
        let _ = current.send(last);
    }
}

/// Rule 3: a run of the agent's, begun, of its own where `autonomous`:
/// where it is handed what the watch says. None where one is open.
pub async fn begin(autonomous: bool) -> Option<Taken> {
    let mut route = ROUTE.lock().await;
    if route.current.as_ref().is_some_and(|current| !current.is_closed()) {
        return None;
    }
    let (current, handed) = mpsc::unbounded_channel();
    if autonomous && route.held.is_empty() {
        let _ = current.send(Handed::Ended);
    }
    for held in route.held.drain(..) {
        let _ = current.send(Handed::Item(held));
    }
    route.asked = false;
    route.current = Some(current);
    Some(Taken { handed: Some(handed) })
}

/// What a run is handed (rule 3), and, when it ends, what it did not
/// read, held again (rule 4).
pub struct Taken {
    /// Where it is handed what the watch says.
    handed: Option<mpsc::UnboundedReceiver<Handed>>,
}

impl Taken {
    /// The next thing handed. None where nothing more can come.
    pub async fn next(&mut self) -> Option<Handed> {
        self.handed.as_mut()?.recv().await
    }
}

impl Drop for Taken {
    /// Rule 4.
    fn drop(&mut self) {
        let Some(mut handed) = self.handed.take() else { return };
        handed.close();
        let mut unread: Vec<Converted> = Vec::new();
        while let Ok(handed) = handed.try_recv() {
            match handed {
                Handed::Item(converted) => unread.push(converted),
                // Nothing held outlives the watch it came from.
                Handed::Ended | Handed::Unauthorized(_) => {
                    unread.clear();
                    break;
                }
            }
        }
        while matches!(unread.first(), Some(Converted::Idle(_))) {
            unread.remove(0);
        }
        if unread.is_empty() {
            return;
        }
        tokio::spawn(async move {
            let mut route = ROUTE.lock().await;
            for converted in unread.into_iter().rev() {
                route.held.push_front(converted);
            }
            route.held.truncate(HELD);
            ask(route).await;
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_watch_refused_waits_for_a_message_and_misses_none() {
        let before = MESSAGED.load(Ordering::SeqCst);
        let waiting = tokio::spawn(until_messaged(before));
        for _ in 0..20 {
            tokio::task::yield_now().await;
        }
        assert!(!waiting.is_finished(), "nothing was sent");
        messaged();
        waiting.await.expect("woken");
        // One that came while the watch was being refused.
        until_messaged(before).await;
    }
}

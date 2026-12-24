//! The watch on the gateway, held for as long as the agent lives, and
//! what it says, handed to the agent's run: the runs kept in step with
//! the home agent's.
//!
//! The rules:
//!
//! 1. The watch ([`tool::watch`]) is opened at registration and read
//!    for as long as it lasts. When it ends, or is refused, it is opened
//!    again after [`EVERY`]. Each watch begins with how the home agent's
//!    runs stand.
//! 2. **A run is open exactly while the home agent's is.** When the home
//!    agent's run begins, the run open here, if any, is its mirror;
//!    otherwise a run of the agent's own is asked for
//!    ([`Client::autonomous`]), once until a run begins. When the home
//!    agent's run ends, the run open here ends.
//! 3. What the watch says goes to the run open here. With none open, and
//!    the home agent in a run, it is held, at most [`HELD`] of it, the
//!    oldest let go, for the run asked for as in rule 2. **With the home
//!    agent in no run, it is dropped**: nothing happens here outside the
//!    home agent's runs. A decision's answer with no run open is dropped:
//!    the run that waited for it is gone.
//! 4. A run of the agent's own begins with what is held. Where the home
//!    agent is not in a run, it ends at once.
//! 5. What a run was handed and did not read, when it ends however it
//!    ends, is held again, first, while the home agent is in a run; and
//!    where anything is held again, a run is asked for ([`Taken`]).
//! 6. The user parts of a message enqueued while a run is open are put
//!    into that run ([`push`]), so they are logged in the run that took
//!    the message.
//! 7. **A link lost ends the run open, with an error**: the passport's
//!    (`disconnected`), and the agent's own watch on its gateway. Either
//!    way the home agent is not known to be in a run, and nothing held
//!    is kept, until the watch says how its runs stand.
//!
//! [`Client::autonomous`]: diverge_sdk::container_proxy::inside::Client::autonomous

use std::collections::VecDeque;
use std::time::Duration;

use diverge_sdk::civilization::endpoints::tools::api::server::response::Frame;
use diverge_sdk::provider::endpoints::containers::agents::run::server::response::AgenticLoopChunk;
use futures_util::StreamExt as _;
use serde_json::json;
use tokio::sync::{Mutex, MutexGuard, mpsc};

use crate::convert::{self, Converted};
use crate::tool;

/// How long after a watch ends another is opened (rule 1).
pub const EVERY: Duration = Duration::from_secs(3);

/// The most held for a run not yet begun (rule 3).
const HELD: usize = 256;

/// What the agent's run is handed.
pub enum Handed {
    /// Chunks to emit.
    Chunks(Vec<AgenticLoopChunk>),
    /// A chunk to emit, and the run ends.
    Fatal(AgenticLoopChunk),
    /// The run ends: the home agent's did, or the watch did.
    Ended,
}

/// Where what the watch says goes.
struct Route {
    /// The agent's run, where one is open.
    current: Option<mpsc::UnboundedSender<Handed>>,
    /// Rule 3: what is held for a run not yet begun.
    held: VecDeque<Handed>,
    /// Rule 2: whether a run of the agent's own was asked for.
    asked: bool,
    /// Rule 2: whether the home agent is in a run.
    home: bool,
}

static ROUTE: Mutex<Route> = Mutex::const_new(Route { current: None, held: VecDeque::new(), asked: false, home: false });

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
            // What has come down and is not yet a whole event.
            let mut buffer: Vec<u8> = Vec::new();
            while let Some(Ok(Frame::Body(bytes))) = answers.next().await {
                buffer.extend_from_slice(&bytes);
                while let Some(at) = buffer.windows(2).position(|pair| pair == b"\n\n") {
                    let event: Vec<u8> = buffer.drain(..at + 2).collect();
                    if let Some(data) = data(&event) {
                        hand(convert::convert(&data)).await;
                    }
                }
            }
        }
        ended().await;
        tokio::time::sleep(EVERY).await;
    }
}

/// The run open, where one is.
fn open(route: &Route) -> Option<&mpsc::UnboundedSender<Handed>> {
    route.current.as_ref().filter(|current| !current.is_closed())
}

/// Rules 2 and 3: one item, to the agent's run, or held.
async fn hand(converted: Converted) {
    let mut route = ROUTE.lock().await;
    let handed = match converted {
        Converted::Begin { .. } => {
            route.home = true;
            if open(&route).is_none() {
                ask(route).await;
            }
            return;
        }
        Converted::End => {
            route.home = false;
            route.held.clear();
            if let Some(current) = route.current.take() {
                let _ = current.send(Handed::Ended);
            }
            return;
        }
        // Rule 7.
        Converted::Disconnected => {
            lost(&mut route, "the citizen's passport disconnected: the connection to its home agent was lost");
            return;
        }
        Converted::Chunks(chunks) => Handed::Chunks(chunks),
        Converted::Fatal(chunk) => Handed::Fatal(chunk),
    };
    if let Some(current) = open(&route) {
        let _ = current.send(handed);
        return;
    }
    // Rule 3: nothing outside the home agent's runs, and a decision's
    // answer outlives no run.
    if !route.home || matches!(handed, Handed::Fatal(_)) || is_answer(&handed) {
        return;
    }
    if route.held.len() >= HELD {
        route.held.pop_front();
    }
    route.held.push_back(handed);
    ask(route).await;
}

/// Whether what is handed is a decision's answer (rule 3).
fn is_answer(handed: &Handed) -> bool {
    matches!(handed, Handed::Chunks(chunks) if chunks.iter().any(|chunk| matches!(chunk, AgenticLoopChunk::StructuredDecisionsResponse(_))))
}

/// Rule 6: chunks put into the open run; whether one was open.
pub async fn push(chunks: Vec<AgenticLoopChunk>) -> bool {
    let route = ROUTE.lock().await;
    match open(&route) {
        Some(current) => current.send(Handed::Chunks(chunks)).is_ok(),
        None => false,
    }
}

/// Rule 2: a run of the agent's own, asked for where none was and the
/// home agent is in one.
async fn ask(mut route: MutexGuard<'_, Route>) {
    if route.asked || !route.home {
        return;
    }
    route.asked = true;
    drop(route);
    if tool::client().autonomous().await.is_err() {
        ROUTE.lock().await.asked = false;
    }
}

/// Rule 7: a link lost. The run open ends with an error; nothing held
/// outlives it, and the home agent is not known to be in a run.
fn lost(route: &mut Route, why: &str) {
    route.held.clear();
    route.home = false;
    if let Some(current) = route.current.take() {
        let _ = current.send(Handed::Fatal(convert::notification(json!({ "kind": "disconnected", "error": why }), true)));
    }
}

/// Rules 1 and 7: the watch ended.
async fn ended() {
    lost(&mut *ROUTE.lock().await, "the citizen lost its gateway: the connection to it was lost");
}

/// A run of the agent's, begun, of its own where `autonomous`: where it
/// is handed what the watch says. `None` where one is open.
pub async fn begin(autonomous: bool) -> Option<Taken> {
    let mut route = ROUTE.lock().await;
    if open(&route).is_some() {
        return None;
    }
    let (current, handed) = mpsc::unbounded_channel();
    let quiet = !route.home;
    for held in route.held.drain(..) {
        let _ = current.send(held);
    }
    // Rule 4.
    if autonomous && quiet {
        let _ = current.send(Handed::Ended);
    }
    route.asked = false;
    route.current = Some(current);
    Some(Taken { handed: Some(handed) })
}

/// What a run is handed, and, when it ends, what it did not read, held
/// again (rule 5).
pub struct Taken {
    /// Where it is handed what the watch says.
    handed: Option<mpsc::UnboundedReceiver<Handed>>,
}

impl Taken {
    /// The next thing handed. `None` where nothing more can come.
    pub async fn next(&mut self) -> Option<Handed> {
        self.handed.as_mut()?.recv().await
    }
}

impl Drop for Taken {
    /// Rule 5.
    fn drop(&mut self) {
        let Some(mut handed) = self.handed.take() else { return };
        handed.close();
        let mut unread: Vec<Handed> = Vec::new();
        while let Ok(handed) = handed.try_recv() {
            match handed {
                Handed::Chunks(_) if !is_answer(&handed) => unread.push(handed),
                // Nothing held outlives the end it came before.
                Handed::Ended => break,
                _ => {}
            }
        }
        if unread.is_empty() {
            return;
        }
        tokio::spawn(async move {
            let mut route = ROUTE.lock().await;
            // Rule 3: nothing is kept outside the home agent's runs.
            if !route.home {
                return;
            }
            for handed in unread.into_iter().rev() {
                route.held.push_front(handed);
            }
            route.held.truncate(HELD);
            ask(route).await;
        });
    }
}

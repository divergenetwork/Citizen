//! The link to the citizen: held open for as long as the passport lives,
//! and everything carried over it.
//!
//! The rules:
//!
//! 1. **One link is one session**, made, and made again after [`RETRY`],
//!    for as long as the passport lives. A session is five things, and
//!    ends when any of them does: the citizen's gateway
//!    ([`remote::gateway`]); its deliveries and its notifications, two
//!    streams opened on it; the agent's log, watched; and its queue of
//!    steps. While a session lasts, the passport is connected
//!    ([`connected`]); its failing never fails the agent.
//! 2. **Each link has its number**, which the gateway says first on the
//!    deliveries. Everything the session tells the gateway carries it, and
//!    goes as one step of its queue, one at a time, each taken before the
//!    next, in the order it was observed. An emission is taken when the
//!    gateway has handed it on; its answer is waited for apart, and only
//!    the next emission waits for it, so no report is ever held behind
//!    one. A step the gateway does not take, or an answer not had, ends
//!    the session: nothing is ever skipped.
//! 3. **The agent's log is the only word on its runs** ([`runs`]). It is
//!    read from the last time a run began or ended, then followed: the
//!    citizen is told how the agent's runs stand, then what the log read
//!    before it was followed says of the messages sent, then each begin,
//!    end and landing, in the log's order.
//! 4. **Every delivery is one message to the agent, unwatched, one at a
//!    time** ([`Book`]): a chat, each of its messages between
//!    `<Citizen-{id}>` and `</Citizen-{id}>`, `{id}` the civilization's; a
//!    structured decision as it came, or `not_delivered` where the
//!    passport's `structured_decisions` is `false`. It is `accepted` once
//!    the agent's program has it, and `not_delivered` otherwise.
//! 5. **Where it landed is read in the log**, by its echo, the messages
//!    this passport sent landing in the order they were accepted. Each is
//!    then `echoed`, with whether the agent's run it landed in is still
//!    going, or `dropped` where the agent's program is gone with it. A
//!    decision's answer is the agent's, or none where its run ended
//!    without one ([`answered`]); it is not kept in step with the runs.
//!    Nothing of a delivery is told before its acceptance, and the citizen
//!    is told nothing of the agent's but its own deliveries' ids.
//! 6. **What the agent does as the citizen is emitted in lockstep**
//!    ([`emit`]): once the log has been read as far as it stood when the
//!    agent did it, so its run's beginning, and the landing of what it
//!    answers, are told first, and no landing waits for its acceptance's
//!    answer, it is one step of the queue, answered only once the
//!    citizen's run has emitted it, or has not.
//! 7. **On connecting**, the citizen's tools and resources are listed, and
//!    the agent is told the lists changed; on disconnecting, it is told
//!    again: the citizen's tools are gone from them. The citizen's own
//!    notifications go to the agent, a list changed listed again first.
//! 8. **A request made over a link ends with it** ([`guarded`]).
//! 9. **A refusal is respected.** Where an authorizer refuses what a session
//!    needs, no other is made until the agent next uses a tool of the
//!    passport's, which is answered with the refusal ([`not_connected`]).
//!    A message to the agent refused is one not delivered, and nothing
//!    more.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use diverge_sdk::civilization::endpoints::agents::message;
use diverge_sdk::civilization::endpoints::logs::{Entry, list as logs};
use diverge_sdk::civilization::endpoints::tools::api::server::response::Frame;
use diverge_sdk::civilization::reference;
use diverge_sdk::container_proxy::inside::agent::run::request::Message;
use diverge_sdk::shared::containers::structured_decisions::Decision;
use futures_util::StreamExt as _;
use rmcp::model::{ContentBlock, Resource, ResourceListChangedNotification, ServerNotification, Tool, ToolListChangedNotification};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::{Mutex, Notify, OnceCell, mpsc, oneshot, watch};

use crate::fault::{Fault, once_more};
use crate::peers::PEERS;
use crate::remote;
use crate::runs::{self, Echo, Told};
use crate::register::Registered;
use crate::{civilization, register};

/// How long after a session ends another is made (rule 1).
pub const RETRY: Duration = Duration::from_secs(5);

/// What is said when the passport is not connected.
pub const NOT_CONNECTED: &str = "not connected: the passport is not connected to the citizen right now";

/// What is said when the link is lost during a request (rule 8).
pub const LOST: &str = "not connected: the connection to the citizen was lost";

/// What is said when the citizen's run did not emit what was sent (rule 6).
pub const NOT_EMITTED: &str = "not emitted: the citizen is not in a run that could show it";

/// How far the session's reader of the log has read (rules 3 and 6).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Read {
    /// Whether it reads the log as it is written.
    pub live: bool,
    /// The index of the last entry it read.
    pub index: Option<u64>,
}

impl Read {
    /// Whether it has read as far as the entry of the index.
    fn reached(&self, latest: Option<u64>) -> bool {
        self.live && latest.is_none_or(|latest| self.index.is_some_and(|index| index >= latest))
    }
}

/// One link: its number (rule 2), the citizen's gateway, its queue, and
/// how far its reader has read.
#[derive(Debug, Clone)]
pub struct Connection {
    /// The link's number, as the gateway gave it.
    pub link: u64,
    /// The citizen's gateway.
    pub gateway: reference::Tool,
    /// The session's queue.
    steps: mpsc::UnboundedSender<Step>,
    /// How far the session's reader has read.
    read: watch::Receiver<Read>,
}

/// The link, while the passport is connected (rule 1).
async fn link() -> &'static watch::Sender<Option<Connection>> {
    static CONNECTED: OnceCell<watch::Sender<Option<Connection>>> = OnceCell::const_new();
    CONNECTED.get_or_init(|| async { watch::Sender::new(None) }).await
}

/// Rule 9: the refusal that keeps the passport from connecting, until the
/// agent uses a tool of the passport's.
static REFUSAL: Mutex<Option<String>> = Mutex::const_new(None);

/// Rule 9: told as [`REFUSAL`] is taken.
static USED: Notify = Notify::const_new();

/// The citizen's tools and resources, as last listed (rule 7).
pub static TOOLS: Mutex<Vec<Tool>> = Mutex::const_new(Vec::new());
pub static RESOURCES: Mutex<Vec<Resource>> = Mutex::const_new(Vec::new());

/// The link, where the passport is connected (rule 1).
pub async fn connected() -> Option<Connection> {
    link().await.borrow().clone()
}

/// What a tool used while the passport is not connected is answered. Rule
/// 9: a refusal that keeps it so is taken, and another session is made.
pub async fn not_connected() -> String {
    match REFUSAL.lock().await.take() {
        Some(why) => {
            USED.notify_one();
            why
        }
        None => NOT_CONNECTED.to_string(),
    }
}

/// What a request whose link was lost is answered: the refusal that ended
/// the link, or that it was lost.
pub async fn lost() -> String {
    REFUSAL.lock().await.clone().unwrap_or_else(|| LOST.to_string())
}

/// Rule 8: `work`, done over the link of the number; `None` where the
/// link is lost first.
pub async fn guarded<T>(link: u64, work: impl Future<Output = T>) -> Option<T> {
    let mut changes = self::link().await.subscribe();
    // The link first: a request over a link already lost is answered so,
    // whatever its work would have done.
    tokio::select! {
        biased;
        _ = changes.wait_for(|now| now.as_ref().map(|connection| connection.link) != Some(link)) => None,
        done = work => Some(done),
    }
}

/// What the gateway delivers.
#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Delivery {
    Hello { link: u64 },
    Chat { id: u64, messages: Vec<Message> },
    Decision { id: u64, decision: Decision },
}

/// What a session reports to the citizen (rule 2).
#[derive(Debug, Clone, PartialEq)]
pub enum Report {
    /// Whether the agent is in a run.
    Run(bool),
    /// What became of a delivery.
    Outcome { id: u64, outcome: &'static str },
    /// An accepted delivery landed: whether the agent's run it landed in
    /// is still going.
    Echoed { id: u64, going: bool },
    /// An accepted delivery will never land.
    Dropped { id: u64 },
    /// The agent's answer to a decision, or none.
    Decided { key: String, decisions: Option<Value> },
}

impl Report {
    /// Where it goes, and what it says, by the link of the number.
    fn written(&self, link: u64) -> (&'static str, Value) {
        match self {
            Report::Run(running) => ("/api/passport/run", json!({ "link": link, "running": running })),
            Report::Outcome { id, outcome } => ("/api/passport/outcome", json!({ "link": link, "id": id, "outcome": outcome })),
            Report::Echoed { id, going } => ("/api/passport/echoed", json!({ "link": link, "id": id, "going": going })),
            Report::Dropped { id } => ("/api/passport/dropped", json!({ "link": link, "id": id })),
            Report::Decided { key, decisions } => ("/api/passport/decided", json!({ "link": link, "key": key, "decisions": decisions })),
        }
    }
}

/// One step of a session's queue (rule 2).
#[derive(Debug)]
enum Step {
    /// A report.
    Report(Report),
    /// What the agent does, to emit (rule 6), and where its answer goes.
    Emit(Value, oneshot::Sender<Result<(), String>>),
}

/// What a delivery was, for its echo (rule 5).
#[derive(Debug, Clone, PartialEq, Eq)]
enum Kind {
    /// A chat.
    Chat,
    /// A structured decision, under the citizen's key for it.
    Decision(String),
}

/// A delivery, of the session of the number (rule 5).
#[derive(Debug, Clone, PartialEq, Eq)]
struct Sent {
    /// The session's link number.
    session: u64,
    /// The delivery's id.
    id: u64,
    /// What it was.
    kind: Kind,
}

/// An echo read before its delivery's acceptance was known: the run it
/// landed in, and, a decision's, its answer, once known.
#[derive(Debug, Clone, PartialEq)]
struct Early {
    echo: Echo,
    run: u64,
    answer: Option<Option<Value>>,
}

/// Rules 4 and 5: the messages sent, what became of them, and where they
/// landed, for as long as the passport lives. Everything in it is told
/// under its lock, so nothing of a delivery is told before its acceptance,
/// and a placement between its run's beginning and its end.
#[derive(Debug, Default)]
pub struct Book {
    /// The session open: its link number, and its queue.
    session: Option<(u64, mpsc::UnboundedSender<Step>)>,
    /// The delivery sent, its acceptance not yet known.
    sent: Option<Sent>,
    /// The deliveries accepted, not yet landed, in the order accepted.
    accepted: VecDeque<Sent>,
    /// An echo read while the delivery sent was not yet answered.
    early: Option<Early>,
    /// The decisions landed, waiting for their answers, by the log's id.
    deciding: HashMap<u64, Sent>,
    /// The agent's run going now, as the log is read.
    current: Option<u64>,
    /// The last log entry read for what it says of the messages sent.
    through: Option<u64>,
    /// Rule 6: whether a landing waits for its acceptance's answer.
    waiting: watch::Sender<bool>,
}

impl Book {
    /// A report, told by the session of the number, where it is the open
    /// one.
    fn report(&self, session: u64, report: Report) {
        if let Some((open, steps)) = self.session.as_ref()
            && *open == session
        {
            let _ = steps.send(Step::Report(report));
        }
    }

    /// Rule 6: whether a landing waits for its acceptance's answer, told.
    fn publish(&self) {
        self.waiting.send_replace(self.early.is_some());
    }

    /// The delivery `sent` is on its way.
    fn sending(&mut self, sent: Sent) {
        self.sent = Some(sent);
        self.early = None;
        self.publish();
    }

    /// The delivery on its way was accepted, or not.
    fn answered(&mut self, accepted: bool) {
        let Some(sent) = self.sent.take() else { return };
        self.report(sent.session, Report::Outcome { id: sent.id, outcome: if accepted { "accepted" } else { "not_delivered" } });
        let early = self.early.take();
        self.publish();
        if !accepted {
            return;
        }
        match early {
            Some(early) => self.landed(sent, early),
            None => self.accepted.push_back(sent),
        }
    }

    /// A message of this passport's landed, in the run of the number.
    fn echoed(&mut self, echo: Echo, run: u64) {
        let early = Early { echo, run, answer: None };
        if let Some(sent) = self.accepted.pop_front() {
            self.landed(sent, early);
        } else if self.sent.is_some() && self.early.is_none() {
            self.early = Some(early);
            self.publish();
        }
    }

    /// The delivery `sent` landed as `early` says.
    fn landed(&mut self, sent: Sent, early: Early) {
        let echoed = Report::Echoed { id: sent.id, going: self.current == Some(early.run) };
        match (&sent.kind, early.echo) {
            (Kind::Chat, Echo::Chat) => self.report(sent.session, echoed),
            (Kind::Decision(key), Echo::Decision(id)) => match early.answer {
                Some(decisions) => {
                    self.report(sent.session, echoed);
                    self.report(sent.session, Report::Decided { key: key.clone(), decisions: decisions.as_ref().map(answered) });
                }
                None => {
                    self.report(sent.session, echoed);
                    self.deciding.insert(id, sent);
                }
            },
            // Not the delivery's: it waits for its own.
            _ => self.accepted.push_front(sent),
        }
    }

    /// The answers to the decision of the log's id.
    fn answer(&mut self, id: u64, decisions: Option<Value>) {
        if let Some(sent) = self.deciding.remove(&id) {
            if let Kind::Decision(key) = sent.kind {
                self.report(sent.session, Report::Decided { key, decisions: decisions.as_ref().map(answered) });
            }
        } else if let Some(early) = self.early.as_mut()
            && early.echo == Echo::Decision(id)
        {
            early.answer = Some(decisions);
        }
    }

    /// The agent's run ended: a decision landed and not answered never
    /// will be.
    fn ended(&mut self) {
        for (_, sent) in std::mem::take(&mut self.deciding) {
            if let Kind::Decision(key) = sent.kind {
                self.report(sent.session, Report::Decided { key, decisions: None });
            }
        }
        if let Some(early) = self.early.as_mut()
            && matches!(early.echo, Echo::Decision(_))
            && early.answer.is_none()
        {
            early.answer = Some(None);
        }
    }

    /// The agent's program is gone, with everything it had accepted.
    fn gone(&mut self) {
        self.ended();
        for sent in std::mem::take(&mut self.accepted) {
            self.report(sent.session, Report::Dropped { id: sent.id });
            if let Kind::Decision(key) = sent.kind {
                self.report(sent.session, Report::Decided { key, decisions: None });
            }
        }
    }

    /// What one entry of the log says of the messages sent, where it was
    /// not read for it before.
    fn read(&mut self, index: Option<u64>, told: &[Told]) {
        if let Some(index) = index {
            if self.through.is_some_and(|through| index <= through) {
                return;
            }
            self.through = Some(index);
        }
        for told in told {
            match told {
                Told::Echo { echo, run } => self.echoed(echo.clone(), *run),
                Told::Answer { id, decisions } => self.answer(*id, decisions.clone()),
                Told::End => self.ended(),
                Told::Gone => self.gone(),
                Told::Begin => {}
            }
        }
    }
}

/// Rule 4: the book.
static BOOK: Mutex<Option<Book>> = Mutex::const_new(None);

/// Rule 4: one delivery on its way at a time, whatever session it is of.
static SENDING: Mutex<()> = Mutex::const_new(());

/// The book, locked.
async fn book() -> tokio::sync::MappedMutexGuard<'static, Book> {
    tokio::sync::MutexGuard::map(BOOK.lock().await, |book| book.get_or_insert_with(Book::default))
}

/// One session's own (rules 1 and 2).
#[derive(Clone)]
struct Session {
    /// Its queue.
    steps: mpsc::UnboundedSender<Step>,
    /// Its deliveries, to send one at a time.
    deliveries: mpsc::UnboundedSender<Delivery>,
}

impl Session {
    fn report(&self, report: Report) {
        let _ = self.steps.send(Step::Report(report));
    }
}

/// Rule 1: the link, for as long as the passport lives.
pub async fn run() {
    loop {
        let ended = linked().await;
        if let Err(why) = &ended {
            eprintln!("link: {why}");
        }
        // Rule 9.
        if let Err(Fault::Refused(why)) = ended {
            *REFUSAL.lock().await = Some(why);
            disconnected().await;
            USED.notified().await;
            continue;
        }
        disconnected().await;
        tokio::time::sleep(RETRY).await;
    }
}

/// Rule 7: the agent told its lists changed.
async fn lists_changed() {
    PEERS.broadcast(ServerNotification::ToolListChangedNotification(ToolListChangedNotification::default())).await;
    PEERS.broadcast(ServerNotification::ResourceListChangedNotification(ResourceListChangedNotification::default())).await;
}

/// Rule 7: disconnected.
async fn disconnected() {
    if self::link().await.send_replace(None).is_some() {
        TOOLS.lock().await.clear();
        RESOURCES.lock().await.clear();
        lists_changed().await;
    }
}

/// Rule 7: the citizen's tools listed again.
async fn refresh_tools(gateway: &reference::Tool) {
    if let Ok(answer) = remote::ask(gateway, "/api/passport/tools/list", &json!({})).await
        && let Some(tools) = answer.pointer("/result/tools").and_then(|tools| serde_json::from_value::<Vec<Tool>>(tools.clone()).ok())
    {
        *TOOLS.lock().await = tools;
    }
}

/// Rule 7: the citizen's resources listed again.
async fn refresh_resources(gateway: &reference::Tool) {
    if let Ok(answer) = remote::ask(gateway, "/api/passport/resources/list", &json!({})).await
        && let Some(resources) = answer.pointer("/result/resources").and_then(|resources| serde_json::from_value::<Vec<Resource>>(resources.clone()).ok())
    {
        *RESOURCES.lock().await = resources;
    }
}

/// Rule 2: whether the gateway's refusal is of `kind`.
fn refused_as(refused: &remote::Refused, kind: &str) -> bool {
    matches!(refused, remote::Refused::Answered(_, reason) if reason.get("kind").and_then(Value::as_str) == Some(kind))
}

/// What ends the session where `step` was refused: rule 9 where an
/// authorizer refused it.
fn broken(step: &str, refused: remote::Refused) -> Fault {
    match refused {
        remote::Refused::Unauthorized(why) => Fault::Refused(why),
        refused => Fault::Failed(format!("{step}: {refused}")),
    }
}

/// What the agent is told where what it does was refused so.
fn untaken(refused: &remote::Refused) -> String {
    match refused {
        remote::Refused::Unauthorized(why) => why.clone(),
        _ => LOST.to_string(),
    }
}

/// Rule 2: the session's queue, its steps taken one at a time, in order,
/// each sent by `send`, until one is not taken or an emission's answer is
/// not had; then why.
async fn queue<S, F>(link: u64, send: S, mut steps: mpsc::UnboundedReceiver<Step>) -> Fault
where
    S: Fn(&'static str, Value) -> F + Clone + Send + 'static,
    F: Future<Output = Result<Value, remote::Refused>> + Send + 'static,
{
    // The emission whose answer is waited for: `Err` where it was not had.
    let mut emitting: Option<tokio::task::JoinHandle<Result<(), Fault>>> = None;
    loop {
        let step = tokio::select! {
            waited = async { emitting.as_mut().expect("waited for only while there is one").await }, if emitting.is_some() => {
                emitting = None;
                match waited {
                    Ok(Ok(())) => continue,
                    Ok(Err(why)) => return why,
                    Err(error) => return Fault::Failed(error.to_string()),
                }
            }
            step = steps.recv() => step,
        };
        let Some(step) = step else { return Fault::Failed("the session's queue ended".to_string()) };
        match step {
            Step::Report(report) => {
                let (path, body) = report.written(link);
                if let Err(why) = send(path, body).await {
                    return broken("a report was not taken", why);
                }
            }
            Step::Emit(item, answer) => {
                // One emission at a time: the one before is answered first.
                if let Some(before) = emitting.take() {
                    match before.await {
                        Ok(Ok(())) => {}
                        Ok(Err(why)) => {
                            let _ = answer.send(Err(LOST.to_string()));
                            return why;
                        }
                        Err(error) => {
                            let _ = answer.send(Err(LOST.to_string()));
                            return Fault::Failed(error.to_string());
                        }
                    }
                }
                let id = match send("/api/passport/emit", json!({ "link": link, "item": item })).await {
                    Ok(handed) => handed.get("id").and_then(Value::as_u64),
                    // No watch took it: the link is as it was.
                    Err(why) if refused_as(&why, "not_emitted") => {
                        let _ = answer.send(Err(NOT_EMITTED.to_string()));
                        continue;
                    }
                    // Refused as malformed: the link is as it was.
                    Err(why) if refused_as(&why, "content") => {
                        let _ = answer.send(Err(why.to_string()));
                        continue;
                    }
                    Err(why) => {
                        let _ = answer.send(Err(untaken(&why)));
                        return broken("an emission was not taken", why);
                    }
                };
                let Some(id) = id else {
                    let _ = answer.send(Err(LOST.to_string()));
                    return Fault::Failed("an emission was taken with no id".to_string());
                };
                let send = send.clone();
                emitting = Some(tokio::spawn(async move {
                    match send("/api/passport/emission", json!({ "link": link, "id": id })).await {
                        Ok(_) => {
                            let _ = answer.send(Ok(()));
                            Ok(())
                        }
                        Err(why) if refused_as(&why, "not_emitted") => {
                            let _ = answer.send(Err(NOT_EMITTED.to_string()));
                            Ok(())
                        }
                        Err(why) => {
                            let _ = answer.send(Err(untaken(&why)));
                            Err(broken("an emission's answer was not had", why))
                        }
                    }
                }));
            }
        }
    }
}

/// Why the agent's log is read.
const READING: &str = "To know when this agent's runs begin and end, and when it takes up a message.";

/// A read of the agent's log, of what `of` says beside whose it is.
fn reading(registered: &Registered, of: Value) -> Result<logs::client::request::Frame, Fault> {
    let mut request = json!({ "justification": READING, "of": { "type": "agent", "template": registered.agent.template, "index": registered.agent.index } });
    if let (Some(request), Value::Object(of)) = (request.as_object_mut(), of) {
        request.extend(of);
    }
    serde_json::from_value(request).map_err(|error| Fault::Failed(error.to_string()))
}

/// What a read of the log says beside entries: `None` where it is the word
/// that the log is followed from here.
fn unread(frame: logs::server::response::Frame) -> Result<Option<Entry>, Fault> {
    use logs::server::response::Frame;
    const DOING: &str = "read this agent's log";
    match frame {
        Frame::Item(entry) => Ok(Some(entry)),
        Frame::Watch => Ok(None),
        Frame::Unauthorized => Err(Fault::refused(DOING, None)),
        Frame::UnauthorizedWithMessage(message) => Err(Fault::refused(DOING, Some(message))),
        Frame::UnauthorizedWithError(error) => Err(Fault::undecided(DOING, &error)),
        Frame::Error(error) => Err(Fault::failed(DOING, &error)),
    }
}

/// Rules 3 and 6: the index of the agent's last log entry, of the kinds
/// `include` names, or of every kind; `None` where there is none.
async fn latest(include: Option<Value>) -> Result<Option<u64>, Fault> {
    let registered = register::registered().ok_or_else(|| Fault::Failed("the passport is not registered".to_string()))?;
    let mut of = json!({ "last": 1 });
    if let Some(include) = include {
        of["include"] = include;
    }
    let request = &reading(registered, of)?;
    once_more(|| async move {
        let (mut entries, _cancel) = civilization::open(|handle| async move { logs::client::execute::execute(&handle, request).await }).await?;
        let mut last = None;
        while let Some(frame) = entries.next().await {
            if let Some(entry) = unread(frame.map_err(|error| format!("the agent's log failed: {error}"))?)? {
                let entry = serde_json::to_value(&entry).map_err(|error| error.to_string())?;
                last = runs::item(&entry).and_then(index).or(last);
            }
        }
        Ok(last)
    })
    .await
}

/// An entry's index.
fn index(item: &Value) -> Option<u64> {
    item.get("logs_index").and_then(Value::as_u64)
}

/// Rule 3: the kinds a run begins and ends at.
fn boundaries() -> Value {
    json!(["active", "inactive", "undeployed"])
}

/// Rule 1: one session, until it ends.
async fn linked() -> Result<(), Fault> {
    let registered = register::registered().ok_or_else(|| Fault::Failed("the passport is not registered".to_string()))?;
    let gateway = remote::gateway(registered);
    let opened = |path: &'static str| {
        let gateway = gateway.clone();
        async move { remote::post(&gateway, path, &json!({})).await }
    };
    let mut deliveries = opened("/api/passport/messages").await?;
    let mut notifications = opened("/api/passport/notifications").await?;
    let (mut delivered, mut noticed): (Vec<u8>, Vec<u8>) = (Vec::new(), Vec::new());
    // Rule 2: the link's number, first.
    let mut first: Vec<String> = Vec::new();
    while first.is_empty() {
        let Some(Ok(Frame::Body(bytes))) = deliveries.next().await else { return Err(Fault::Failed("the citizen's deliveries ended before they began".to_string())) };
        delivered.extend_from_slice(&bytes);
        first = remote::events(&mut delivered);
    }
    let Ok(Delivery::Hello { link }) = serde_json::from_str::<Delivery>(&first.remove(0)) else {
        return Err(Fault::Failed("the citizen's gateway did not say the link's number first".to_string()));
    };
    // Rule 3: the agent's log, from the last time a run began or ended.
    let from = latest(Some(boundaries())).await?.unwrap_or(0);
    let request = &reading(registered, json!({ "logs_index_from": from, "watch": true }))?;
    let (mut entries, _cancel) = civilization::open(|handle| async move { logs::client::execute::execute(&handle, request).await }).await?;
    // Connected (rule 1).
    let (steps, queued) = mpsc::unbounded_channel();
    let to = gateway.clone();
    let send = move |path: &'static str, body: Value| {
        let to = to.clone();
        async move { remote::ask(&to, path, &body).await }
    };
    let mut stopped = tokio::spawn(queue(link, send, queued));
    let (reading, read) = watch::channel(Read::default());
    let (to_send, sendable) = mpsc::unbounded_channel();
    tokio::spawn(deliverer(link, sendable));
    let session = Session { steps: steps.clone(), deliveries: to_send };
    book().await.session = Some((link, steps.clone()));
    self::link().await.send_replace(Some(Connection { link, gateway: gateway.clone(), steps, read }));
    tokio::join!(refresh_tools(&gateway), refresh_resources(&gateway));
    lists_changed().await;
    for data in first {
        handed(&session, &data);
    }
    let mut state = runs::State::default();
    // Rule 3: what the log read before it was followed says of the messages
    // sent, told once how the agent's runs stand is.
    let mut early: Vec<(Option<u64>, Vec<Told>)> = Vec::new();
    loop {
        tokio::select! {
            stopped = &mut stopped => return Err(stopped.unwrap_or_else(|error| Fault::Failed(error.to_string()))),
            frame = deliveries.next() => {
                let Some(Ok(Frame::Body(bytes))) = frame else { return Err(Fault::Failed("the citizen's deliveries ended".to_string())) };
                delivered.extend_from_slice(&bytes);
                for data in remote::events(&mut delivered) {
                    handed(&session, &data);
                }
            }
            frame = notifications.next() => {
                let Some(Ok(Frame::Body(bytes))) = frame else { return Err(Fault::Failed("the citizen's notifications ended".to_string())) };
                noticed.extend_from_slice(&bytes);
                for data in remote::events(&mut noticed) {
                    notified(&gateway, &data).await;
                }
            }
            frame = entries.next() => {
                let frame = frame.ok_or_else(|| "the agent's log ended".to_string())?.map_err(|error| format!("the agent's log failed: {error}"))?;
                match unread(frame)? {
                    Some(entry) => {
                        let entry = serde_json::to_value(&entry).map_err(|error| error.to_string())?;
                        let Some(entry) = runs::item(&entry) else { continue };
                        let live = reading.borrow().live;
                        // Rule 5: read, and told, under the book's lock.
                        let mut book = book().await;
                        let told = runs::step(&mut state, entry, &registered.template);
                        if live {
                            for told in &told {
                                match told {
                                    Told::Begin => session.report(Report::Run(true)),
                                    Told::End => session.report(Report::Run(false)),
                                    _ => {}
                                }
                            }
                            book.current = state.current();
                            book.read(index(entry), &told);
                        } else {
                            early.push((index(entry), told));
                        }
                        drop(book);
                        // Rule 6: read this far, once what it tells is queued.
                        if let Some(index) = index(entry) {
                            reading.send_modify(|read| read.index = Some(read.index.map_or(index, |last| last.max(index))));
                        }
                    }
                    // Rule 3: where the agent's runs stand, then followed.
                    None => {
                        let mut book = book().await;
                        session.report(Report::Run(state.running));
                        book.current = state.current();
                        for (index, told) in early.drain(..) {
                            book.read(index, &told);
                        }
                        drop(book);
                        reading.send_modify(|read| read.live = true);
                    }
                }
            }
        }
    }
}

/// Rule 6: what the agent does as the citizen, emitted: once the log has
/// been read as far as it stood when it was done, one step of the queue,
/// answered once the citizen's run has emitted it, or has not.
pub async fn emit(item: Value) -> Result<(), String> {
    let Some(connection) = connected().await else { return Err(not_connected().await) };
    let work = async {
        let latest = latest(None).await.map_err(|fault| fault.to_string())?;
        let mut read = connection.read.clone();
        read.wait_for(|read| read.reached(latest)).await.map_err(|_| LOST.to_string())?;
        // A landing read before its acceptance's answer is told once that
        // answer comes, which the agent has already given: waited for, so
        // what answers the message comes after it.
        let mut waiting = book().await.waiting.subscribe();
        let _ = waiting.wait_for(|waiting| !*waiting).await;
        let (answer, answered) = oneshot::channel();
        connection.steps.send(Step::Emit(item, answer)).map_err(|_| LOST.to_string())?;
        answered.await.map_err(|_| LOST.to_string())?
    };
    match guarded(connection.link, work).await {
        Some(done) => done,
        None => Err(lost().await),
    }
}

/// The id of a call the agent makes on one of the citizen's tools, as its
/// emission and its result's carry it.
pub fn call_id() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    format!("call{}", NEXT.fetch_add(1, Ordering::Relaxed))
}

/// One delivery, to its session's deliverer.
fn handed(session: &Session, data: &str) {
    match serde_json::from_str::<Delivery>(data) {
        Ok(Delivery::Hello { .. }) => {}
        Ok(delivery) => {
            let _ = session.deliveries.send(delivery);
        }
        Err(error) => eprintln!("link: a delivery was not one: {error}"),
    }
}

/// Rule 7: one of the citizen's notifications.
async fn notified(gateway: &reference::Tool, data: &str) {
    let Ok(notification) = serde_json::from_str::<ServerNotification>(data) else { return };
    match notification {
        ServerNotification::ToolListChangedNotification(_) => refresh_tools(gateway).await,
        ServerNotification::ResourceListChangedNotification(_) => refresh_resources(gateway).await,
        _ => {}
    }
    PEERS.broadcast(notification).await;
}

/// The agent, as a message names it.
fn agent() -> Result<reference::Agent, String> {
    let registered = register::registered().ok_or("the passport is not registered")?;
    Ok(registered.agent.reference())
}

/// Rule 4: one message, between the civilization's tags.
pub fn wrapped(civilization: &str, content: &[ContentBlock]) -> Vec<ContentBlock> {
    let mut wrapped = vec![ContentBlock::text(format!("<Citizen-{civilization}>"))];
    wrapped.extend(content.iter().cloned());
    wrapped.push(ContentBlock::text(format!("</Citizen-{civilization}>")));
    wrapped
}

/// Rule 4: the session's deliveries, each sent once the one before is
/// answered. A delivery sent goes on to its answer of its own, should the
/// session end meanwhile, so the book always learns it.
async fn deliverer(session: u64, mut deliveries: mpsc::UnboundedReceiver<Delivery>) {
    while let Some(delivery) = deliveries.recv().await {
        let _ = tokio::spawn(deliver(session, delivery)).await;
    }
}

/// Rule 4: one delivery, sent to the agent unwatched, and its answer.
async fn deliver(session: u64, delivery: Delivery) {
    let Some(registered) = register::registered() else { return };
    let (id, kind, message) = match delivery {
        Delivery::Hello { .. } => return,
        Delivery::Chat { id, messages } => {
            let civilization = registered.arguments.civilization.to_string();
            let content = messages.iter().flat_map(|sent| wrapped(&civilization, &sent.content)).collect();
            (id, Kind::Chat, message::client::request::Message::Chat { content })
        }
        Delivery::Decision { id, decision } => {
            if !registered.arguments.structured_decisions {
                book().await.report(session, Report::Outcome { id, outcome: "not_delivered" });
                return;
            }
            (id, Kind::Decision(decision.key), message::client::request::Message::StructuredDecisions { content: decision.content, questions: decision.questions })
        }
    };
    let _one = SENDING.lock().await;
    book().await.sending(Sent { session, id, kind });
    let sent = sent(message).await;
    if let Err(why) = &sent {
        eprintln!("link: a delivery was not given to the agent: {why}");
    }
    book().await.answered(sent.is_ok());
}

/// Why the agent is messaged.
const GIVING: &str = "To give this agent what its citizen was sent.";

/// Rule 4: one message to the agent, unwatched: whether its program has it.
async fn sent(message: message::client::request::Message) -> Result<(), Fault> {
    use message::server::response::Frame;
    const DOING: &str = "message this agent";
    let agent = agent()?;
    let request = &message::client::request::Frame { justification: Some(GIVING.to_string()), agent, message, watch: None, relay: None };
    once_more(|| async move {
        match civilization::ask(|handle| async move { message::client::execute::execute(&handle, request).await }).await? {
            Frame::Delivered => Ok(()),
            Frame::Unauthorized => Err(Fault::refused(DOING, None)),
            Frame::UnauthorizedWithMessage(message) => Err(Fault::refused(DOING, Some(message))),
            Frame::UnauthorizedWithError(error) => Err(Fault::undecided(DOING, &error)),
            Frame::Error(error) => Err(Fault::failed(DOING, &error)),
            other => Err(Fault::Failed(format!("the civilization answered {}", serde_json::to_string(&other).unwrap_or_default()))),
        }
    })
    .await
}

/// Rule 5: the agent's answers, as a run's response says them: each
/// without the choice or the score the civilization worked out from it.
pub fn answered(decisions: &Value) -> Value {
    let Some(decisions) = decisions.as_object() else { return decisions.clone() };
    Value::Object(
        decisions
            .iter()
            .map(|(question, answer)| {
                let mut answer = answer.clone();
                if let Some(answer) = answer.as_object_mut() {
                    answer.remove("choice");
                    answer.remove("score");
                }
                (question.clone(), answer)
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn a_message_is_between_the_civilizations_tags() {
        let wrapped = wrapped("4fT9qZ", &[ContentBlock::text("hello")]);
        assert_eq!(wrapped, vec![ContentBlock::text("<Citizen-4fT9qZ>"), ContentBlock::text("hello"), ContentBlock::text("</Citizen-4fT9qZ>")]);
    }

    #[test]
    fn answers_lose_what_was_worked_out() {
        let decisions = json!({ "q1": { "choice": "a", "probabilities": { "a": "0.7", "b": "0.3" } }, "q2": { "score": "0.5", "probabilities": ["0.5", "0.5"] }, "q3": { "noul": "0.2" } });
        assert_eq!(answered(&decisions), json!({ "q1": { "probabilities": { "a": "0.7", "b": "0.3" } }, "q2": { "probabilities": ["0.5", "0.5"] }, "q3": { "noul": "0.2" } }));
    }

    /// A book with a session of link 1, and what it reports.
    fn booked() -> (Book, mpsc::UnboundedReceiver<Step>) {
        let (steps, reported) = mpsc::unbounded_channel();
        (Book { session: Some((1, steps)), ..Book::default() }, reported)
    }

    fn reported(steps: &mut mpsc::UnboundedReceiver<Step>) -> Vec<Report> {
        let mut all = Vec::new();
        while let Ok(Step::Report(report)) = steps.try_recv() {
            all.push(report);
        }
        all
    }

    fn chat(id: u64) -> Sent {
        Sent { session: 1, id, kind: Kind::Chat }
    }

    fn landed(echo: Echo, run: u64) -> Vec<Told> {
        vec![Told::Echo { echo, run }]
    }

    #[test]
    fn a_chat_is_accepted_then_placed_where_it_landed() {
        let (mut book, mut steps) = booked();
        book.current = Some(3);
        book.sending(chat(1));
        book.answered(true);
        book.read(Some(10), &landed(Echo::Chat, 3));
        assert_eq!(reported(&mut steps), vec![Report::Outcome { id: 1, outcome: "accepted" }, Report::Echoed { id: 1, going: true }]);
    }

    #[test]
    fn an_echo_before_its_acceptance_is_told_after_it() {
        let (mut book, mut steps) = booked();
        book.current = Some(2);
        book.sending(chat(4));
        book.read(Some(10), &landed(Echo::Chat, 2));
        assert!(reported(&mut steps).is_empty(), "nothing before the acceptance");
        // The run it landed in ends before the acceptance is known.
        book.current = None;
        book.answered(true);
        assert_eq!(reported(&mut steps), vec![Report::Outcome { id: 4, outcome: "accepted" }, Report::Echoed { id: 4, going: false }]);
    }

    #[test]
    fn messages_land_in_the_order_accepted_and_a_stray_echo_is_nobodys() {
        let (mut book, mut steps) = booked();
        book.current = Some(1);
        book.read(Some(5), &landed(Echo::Chat, 1));
        for id in [1, 2] {
            book.sending(chat(id));
            book.answered(true);
        }
        reported(&mut steps);
        book.read(Some(6), &landed(Echo::Chat, 1));
        book.read(Some(6), &landed(Echo::Chat, 1));
        assert_eq!(reported(&mut steps), vec![Report::Echoed { id: 1, going: true }], "an entry is read once");
        book.read(Some(7), &landed(Echo::Chat, 1));
        assert_eq!(reported(&mut steps), vec![Report::Echoed { id: 2, going: true }]);
    }

    #[test]
    fn a_decision_is_answered_by_its_id_or_with_none_when_its_run_ends() {
        let (mut book, mut steps) = booked();
        book.sending(Sent { session: 1, id: 1, kind: Kind::Decision("k".into()) });
        book.answered(true);
        book.read(Some(1), &landed(Echo::Decision(7), 1));
        book.read(Some(2), &[Told::Answer { id: 8, decisions: None }]);
        book.read(Some(3), &[Told::Answer { id: 7, decisions: Some(json!({ "q": { "choice": "a", "probabilities": { "a": "1" } } })) }]);
        assert_eq!(
            reported(&mut steps),
            vec![
                Report::Outcome { id: 1, outcome: "accepted" },
                Report::Echoed { id: 1, going: false },
                Report::Decided { key: "k".into(), decisions: Some(json!({ "q": { "probabilities": { "a": "1" } } })) }
            ],
            "echoed before it is answered"
        );
        book.sending(Sent { session: 1, id: 2, kind: Kind::Decision("j".into()) });
        // Landed, and its run ended, before its acceptance was known.
        book.read(Some(4), &landed(Echo::Decision(9), 2));
        book.read(Some(5), &[Told::End]);
        book.answered(true);
        assert_eq!(reported(&mut steps), vec![Report::Outcome { id: 2, outcome: "accepted" }, Report::Echoed { id: 2, going: false }, Report::Decided { key: "j".into(), decisions: None }]);
    }

    #[tokio::test]
    async fn a_landing_waiting_for_its_acceptance_holds_emissions_until_answered() {
        let (mut book, _steps) = booked();
        book.sending(chat(1));
        book.read(Some(1), &landed(Echo::Chat, 1));
        assert!(*book.waiting.borrow(), "an emission waits");
        book.answered(true);
        assert!(!*book.waiting.borrow(), "and goes once it is answered");
    }

    #[test]
    fn what_the_agents_program_had_is_gone_with_it() {
        let (mut book, mut steps) = booked();
        book.sending(chat(1));
        book.answered(true);
        book.sending(Sent { session: 1, id: 2, kind: Kind::Decision("k".into()) });
        book.answered(true);
        reported(&mut steps);
        book.read(Some(1), &[Told::End, Told::Gone]);
        assert_eq!(reported(&mut steps), vec![Report::Dropped { id: 1 }, Report::Dropped { id: 2 }, Report::Decided { key: "k".into(), decisions: None }]);
    }

    #[test]
    fn what_was_sent_by_an_earlier_session_lands_and_is_told_to_nobody() {
        let (mut book, mut steps) = booked();
        book.sending(Sent { session: 0, id: 9, kind: Kind::Chat });
        book.answered(true);
        book.sending(chat(1));
        book.answered(true);
        reported(&mut steps);
        book.read(Some(1), &landed(Echo::Chat, 1));
        assert!(reported(&mut steps).is_empty(), "the earlier session's message landed first");
        book.read(Some(2), &landed(Echo::Chat, 1));
        assert_eq!(reported(&mut steps).len(), 1);
    }

    #[test]
    fn a_delivery_not_accepted_lands_nowhere() {
        let (mut book, mut steps) = booked();
        book.sending(chat(1));
        book.answered(false);
        book.read(Some(1), &landed(Echo::Chat, 1));
        assert_eq!(reported(&mut steps), vec![Report::Outcome { id: 1, outcome: "not_delivered" }]);
        assert!(book.accepted.is_empty() && book.early.is_none());
    }

    #[test]
    fn reports_carry_their_link() {
        assert_eq!(Report::Run(true).written(4), ("/api/passport/run", json!({ "link": 4, "running": true })));
        assert_eq!(Report::Outcome { id: 2, outcome: "accepted" }.written(4).1, json!({ "link": 4, "id": 2, "outcome": "accepted" }));
        assert_eq!(Report::Echoed { id: 2, going: true }.written(4), ("/api/passport/echoed", json!({ "link": 4, "id": 2, "going": true })));
        assert_eq!(Report::Dropped { id: 2 }.written(4), ("/api/passport/dropped", json!({ "link": 4, "id": 2 })));
    }

    #[test]
    fn an_emission_waits_until_the_log_is_read_live_as_far_as_it_stood() {
        let read = |live, index| Read { live, index };
        assert!(!read(false, Some(9)).reached(Some(5)), "not yet live");
        assert!(!read(true, Some(4)).reached(Some(5)));
        assert!(read(true, Some(5)).reached(Some(5)));
        assert!(read(true, None).reached(None), "an empty log");
        assert!(!read(true, None).reached(Some(0)));
    }

    #[test]
    fn the_log_is_read_from_where_a_run_last_began_or_ended() {
        let request: logs::client::request::Frame = serde_json::from_value(json!({ "of": { "type": "agent", "template": "t", "index": 0 }, "last": 1, "include": boundaries() })).unwrap();
        assert_eq!(serde_json::to_value(&request).unwrap()["include"], boundaries());
    }

    /// A gateway that answers each request at once, but an emission's
    /// answer only once `release` lets it; what it is sent, in order.
    fn gateway(release: Arc<tokio::sync::Notify>, sent: Arc<Mutex<Vec<String>>>) -> impl Fn(&'static str, Value) -> std::pin::Pin<Box<dyn Future<Output = Result<Value, remote::Refused>> + Send>> + Clone + Send + 'static {
        move |path, body| {
            let (release, sent) = (release.clone(), sent.clone());
            Box::pin(async move {
                sent.lock().await.push(path.to_string());
                match path {
                    "/api/passport/emit" => Ok(json!({ "id": 1 })),
                    "/api/passport/emission" => {
                        release.notified().await;
                        Ok(json!({}))
                    }
                    "/api/passport/decided" => Err(remote::Refused::Unreached(body.to_string())),
                    _ => Ok(json!({})),
                }
            })
        }
    }

    #[tokio::test]
    async fn no_report_waits_behind_an_emission_and_emissions_go_one_at_a_time() {
        let (release, sent) = (Arc::new(tokio::sync::Notify::new()), Arc::new(Mutex::new(Vec::new())));
        let (steps, queued) = mpsc::unbounded_channel();
        tokio::spawn(queue(1, gateway(release.clone(), sent.clone()), queued));
        let (first, first_answered) = oneshot::channel();
        let (second, second_answered) = oneshot::channel();
        steps.send(Step::Emit(json!({ "type": "text", "text": "one" }), first)).unwrap();
        steps.send(Step::Report(Report::Outcome { id: 1, outcome: "accepted" })).unwrap();
        steps.send(Step::Emit(json!({ "type": "text", "text": "two" }), second)).unwrap();
        tokio::task::yield_now().await;
        while sent.lock().await.len() < 3 {
            tokio::task::yield_now().await;
        }
        let mut so_far = sent.lock().await.clone();
        so_far.sort();
        // The emission's answer is waited for alongside: the two after it go
        // in either order.
        assert_eq!(so_far, ["/api/passport/emission", "/api/passport/emit", "/api/passport/outcome"], "the report went while the emission waited, and the next emission did not");
        release.notify_one();
        assert_eq!(first_answered.await, Ok(Ok(())));
        release.notify_one();
        assert_eq!(second_answered.await, Ok(Ok(())));
        assert_eq!(sent.lock().await[3..], ["/api/passport/emit", "/api/passport/emission"]);
    }

    #[tokio::test]
    async fn a_session_ends_at_the_first_step_not_taken() {
        let (release, sent) = (Arc::new(tokio::sync::Notify::new()), Arc::new(Mutex::new(Vec::new())));
        let (steps, queued) = mpsc::unbounded_channel();
        steps.send(Step::Report(Report::Decided { key: "k".into(), decisions: None })).unwrap();
        steps.send(Step::Report(Report::Run(false))).unwrap();
        let why = queue(1, gateway(release, sent.clone()), queued).await;
        assert!(why.to_string().starts_with("a report was not taken"), "{why}");
        assert_eq!(sent.lock().await.len(), 1, "nothing after it is sent");
    }

    #[tokio::test]
    async fn a_request_ends_with_its_link() {
        let gateway = reference::Tool { template: "g".into(), owner: reference::Owner::Template };
        let (steps, _queued) = mpsc::unbounded_channel();
        let (_reading, read) = watch::channel(Read::default());
        self::link().await.send_replace(Some(Connection { link: 7, gateway, steps, read }));
        let waiting = tokio::spawn(guarded(7, std::future::pending::<()>()));
        tokio::task::yield_now().await;
        self::link().await.send_replace(None);
        assert_eq!(waiting.await.unwrap(), None, "the link lost answers at once");
        assert_eq!(guarded(7, async { 1 }).await, None, "a link already gone");
    }

    #[test]
    fn deliveries_are_read() {
        let chat: Delivery = serde_json::from_value(json!({ "type": "chat", "id": 1, "messages": [{ "key": "k", "content": [{ "type": "text", "text": "hi" }] }] })).unwrap();
        assert!(matches!(chat, Delivery::Chat { id: 1, .. }));
        let hello: Delivery = serde_json::from_value(json!({ "type": "hello", "link": 3 })).unwrap();
        assert!(matches!(hello, Delivery::Hello { link: 3 }));
    }
}

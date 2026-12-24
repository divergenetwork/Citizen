//! The link to the citizen: held open for as long as the passport lives,
//! and everything carried over it.
//!
//! The rules:
//!
//! 1. **One link is one session**, made, and made again after [`RETRY`],
//!    for as long as the passport lives. A session is five things, and
//!    ends when any of them does: the citizen's gateway found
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
//!    citizen is told how the agent's runs stand, then the messages read
//!    before it was followed, then each begin, end and message, in the
//!    log's order.
//! 4. **A chat delivery** is each of its messages, sent to the agent
//!    between `<Citizen-{id}>` and `</Citizen-{id}>`, `{id}` the
//!    civilization's, each watched only to learn the key the civilization
//!    gave it. Once the log shows each in a run, it is `delivered` where
//!    the run of the last is still going, `finished` where it has ended;
//!    `not_delivered` at the first that could not be sent. Which it is is
//!    worked out, and told, under the same lock the log is read under, so
//!    it is told between that run's beginning and its end.
//! 5. **A structured decision** is `not_delivered` where the passport's
//!    `structured_decisions` is `false`. Otherwise it is sent as it came,
//!    watched: `delivered` once the agent has it, then the agent's answer,
//!    or none where its run ended without one ([`answered`]). It is not
//!    kept in step with the runs.
//! 6. **What the agent does as the citizen is emitted in lockstep**
//!    ([`emit`]): once the log has been read as far as it stood when the
//!    agent did it, so its run's beginning is told first, it is one step
//!    of the queue, answered only once the citizen's run has emitted it,
//!    or has not.
//! 7. **On connecting**, the citizen's tools and resources are listed, and
//!    the agent is told the lists changed; on disconnecting, it is told
//!    again: the citizen's tools are gone from them. The citizen's own
//!    notifications go to the agent, a list changed listed again first.
//! 8. **A request made over a link ends with it** ([`guarded`]).

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use diverge_sdk::civilization::endpoints::agents::message;
use diverge_sdk::civilization::endpoints::logs;
use diverge_sdk::civilization::endpoints::tools::api::server::response::Frame;
use diverge_sdk::civilization::reference;
use diverge_sdk::container_proxy::inside::agent::run::request::Message;
use diverge_sdk::shared::containers::structured_decisions::Decision;
use futures_util::StreamExt as _;
use rmcp::model::{ContentBlock, Resource, ResourceListChangedNotification, ServerNotification, Tool, ToolListChangedNotification};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::{Mutex, mpsc, oneshot, watch};

use crate::peers::PEERS;
use crate::remote;
use crate::runs::{self, Told};
use crate::{civilization, register};

/// How long after a session ends another is made (rule 1).
pub const RETRY: Duration = Duration::from_secs(5);

/// How many keys seen in the log before their delivery learned them are
/// kept (rule 4).
const SEEN: usize = 256;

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
static CONNECTED: LazyLock<watch::Sender<Option<Connection>>> = LazyLock::new(|| watch::Sender::new(None));

/// The citizen's tools and resources, as last listed (rule 7).
pub static TOOLS: Mutex<Vec<Tool>> = Mutex::const_new(Vec::new());
pub static RESOURCES: Mutex<Vec<Resource>> = Mutex::const_new(Vec::new());

/// The link, where the passport is connected (rule 1).
pub fn connected() -> Option<Connection> {
    CONNECTED.borrow().clone()
}

/// Rule 8: `work`, done over the link of the number; `None` where the
/// link is lost first.
pub async fn guarded<T>(link: u64, work: impl Future<Output = T>) -> Option<T> {
    let mut changes = CONNECTED.subscribe();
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
    /// The agent's answer to a decision, or none.
    Decided { key: String, decisions: Option<Value> },
}

impl Report {
    /// Where it goes, and what it says, by the link of the number.
    fn written(&self, link: u64) -> (&'static str, Value) {
        match self {
            Report::Run(running) => ("/api/passport/run", json!({ "link": link, "running": running })),
            Report::Outcome { id, outcome } => ("/api/passport/outcome", json!({ "link": link, "id": id, "outcome": outcome })),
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

/// A chat delivery not yet seen whole in the log (rule 4).
#[derive(Debug)]
struct Chat {
    /// How many messages it is.
    needed: usize,
    /// How many the log has shown.
    shown: usize,
    /// The number of the latest run one was shown in.
    run: u64,
}

/// The chat deliveries a session waits to see in the log (rule 4).
#[derive(Debug, Default)]
pub struct Pending {
    /// By delivery id.
    chats: HashMap<u64, Chat>,
    /// The delivery each learned key is of.
    keys: HashMap<String, u64>,
    /// Keys the log showed before their delivery learned them, and the
    /// run each is in, oldest first.
    seen: VecDeque<(String, u64)>,
    /// The number of the run going now, as far as the log is read.
    current: Option<u64>,
}

impl Pending {
    /// A chat delivery of `needed` messages, waited for.
    pub fn expect(&mut self, id: u64, needed: usize) {
        self.chats.insert(id, Chat { needed, shown: 0, run: 0 });
    }

    /// One message of the delivery shown in the log; its outcome, once
    /// every one is.
    fn shown(&mut self, id: u64, run: u64) -> Option<Report> {
        let chat = self.chats.get_mut(&id)?;
        chat.shown += 1;
        chat.run = chat.run.max(run);
        if chat.shown < chat.needed {
            return None;
        }
        let run = chat.run;
        self.chats.remove(&id);
        Some(Report::Outcome { id, outcome: if self.current == Some(run) { "delivered" } else { "finished" } })
    }

    /// The run going now, as far as the log is read.
    pub fn going(&mut self, current: Option<u64>) {
        self.current = current;
    }

    /// The key of one of the delivery's messages, learned.
    pub fn learned(&mut self, id: u64, key: String) -> Option<Report> {
        if let Some(at) = self.seen.iter().position(|(seen, _)| *seen == key) {
            let (_, run) = self.seen.remove(at)?;
            return self.shown(id, run);
        }
        self.keys.insert(key, id);
        None
    }

    /// The log shows the message of the key.
    pub fn logged(&mut self, key: String, run: u64) -> Option<Report> {
        if let Some(id) = self.keys.remove(&key) {
            return self.shown(id, run);
        }
        if self.seen.len() >= SEEN {
            self.seen.pop_front();
        }
        self.seen.push_back((key, run));
        None
    }

    /// The delivery could not be sent: its outcome, where it was still
    /// waited for.
    pub fn failed(&mut self, id: u64) -> Option<Report> {
        self.keys.retain(|_, of| *of != id);
        self.chats.remove(&id).map(|_| Report::Outcome { id, outcome: "not_delivered" })
    }
}

/// One session's own (rules 1 and 2).
#[derive(Clone)]
struct Session {
    /// Its queue.
    steps: mpsc::UnboundedSender<Step>,
    /// Its chat deliveries waited for.
    pending: Arc<Mutex<Pending>>,
}

impl Session {
    fn report(&self, report: Option<Report>) {
        if let Some(report) = report {
            let _ = self.steps.send(Step::Report(report));
        }
    }
}

/// Rule 1: the link, for as long as the passport lives.
pub async fn run() {
    loop {
        if let Err(why) = linked().await {
            eprintln!("link: {why}");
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
    if CONNECTED.send_replace(None).is_some() {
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

/// Rule 2: the session's queue, its steps taken one at a time, in order,
/// each sent by `send`, until one is not taken or an emission's answer is
/// not had; then why.
async fn queue<S, F>(link: u64, send: S, mut steps: mpsc::UnboundedReceiver<Step>) -> String
where
    S: Fn(&'static str, Value) -> F + Clone + Send + 'static,
    F: Future<Output = Result<Value, remote::Refused>> + Send + 'static,
{
    // The emission whose answer is waited for: `Err` where it was not had.
    let mut emitting: Option<tokio::task::JoinHandle<Result<(), String>>> = None;
    loop {
        let step = tokio::select! {
            waited = async { emitting.as_mut().expect("waited for only while there is one").await }, if emitting.is_some() => {
                emitting = None;
                match waited {
                    Ok(Ok(())) => continue,
                    Ok(Err(why)) => return why,
                    Err(error) => return error.to_string(),
                }
            }
            step = steps.recv() => step,
        };
        let Some(step) = step else { return "the session's queue ended".to_string() };
        match step {
            Step::Report(report) => {
                let (path, body) = report.written(link);
                if let Err(why) = send(path, body).await {
                    return format!("a report was not taken: {why}");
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
                            return error.to_string();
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
                        let _ = answer.send(Err(LOST.to_string()));
                        return format!("an emission was not taken: {why}");
                    }
                };
                let Some(id) = id else {
                    let _ = answer.send(Err(LOST.to_string()));
                    return "an emission was taken with no id".to_string();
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
                            let _ = answer.send(Err(LOST.to_string()));
                            Err(format!("an emission's answer was not had: {why}"))
                        }
                    }
                }));
            }
        }
    }
}

/// Rules 3 and 6: the index of the agent's last log entry, of the kinds
/// `include` names, or of every kind; `None` where there is none.
async fn latest(include: Option<Value>) -> Result<Option<u64>, String> {
    let registered = register::registered().ok_or("the passport is not registered")?;
    let mut request = json!({ "of": { "type": "agent", "template": registered.agent.template, "index": registered.agent.index }, "last": 1 });
    if let Some(include) = include {
        request["include"] = include;
    }
    let request: logs::client::request::Frame = serde_json::from_value(request).map_err(|error| error.to_string())?;
    let handle = civilization::handle().await?;
    let (mut entries, _cancel) = match logs::client::execute::execute(&handle, &request).await {
        Ok(opened) => opened,
        Err(error) => {
            civilization::forget().await;
            return Err(format!("the agent's log was not read: {error}"));
        }
    };
    let mut last = None;
    while let Some(frame) = entries.next().await {
        match frame.map_err(|error| format!("the agent's log failed: {error}"))? {
            logs::server::response::Frame::Item(entry) => {
                let entry = serde_json::to_value(&entry).map_err(|error| error.to_string())?;
                last = runs::item(&entry).and_then(index).or(last);
            }
            logs::server::response::Frame::Watch => {}
            logs::server::response::Frame::Forbidden => return Err("the passport may not read its agent's log".to_string()),
            logs::server::response::Frame::Error(error) => return Err(error.0.to_string()),
        }
    }
    Ok(last)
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
async fn linked() -> Result<(), String> {
    let registered = register::registered().ok_or("the passport is not registered")?;
    let gateway = remote::gateway().await?;
    let opened = |path: &'static str| {
        let gateway = gateway.clone();
        async move { remote::post(&gateway, path, &json!({})).await.map_err(|refused| refused.to_string()) }
    };
    let mut deliveries = opened("/api/passport/messages").await?;
    let mut notifications = opened("/api/passport/notifications").await?;
    let (mut delivered, mut noticed): (Vec<u8>, Vec<u8>) = (Vec::new(), Vec::new());
    // Rule 2: the link's number, first.
    let mut first: Vec<String> = Vec::new();
    while first.is_empty() {
        let Some(Ok(Frame::Body(bytes))) = deliveries.next().await else { return Err("the citizen's deliveries ended before they began".to_string()) };
        delivered.extend_from_slice(&bytes);
        first = remote::events(&mut delivered);
    }
    let Ok(Delivery::Hello { link }) = serde_json::from_str::<Delivery>(&first.remove(0)) else {
        return Err("the citizen's gateway did not say the link's number first".to_string());
    };
    // Rule 3: the agent's log, from the last time a run began or ended.
    let from = latest(Some(boundaries())).await?.unwrap_or(0);
    let handle = civilization::handle().await?;
    let request: logs::client::request::Frame = serde_json::from_value(json!({
        "of": { "type": "agent", "template": registered.agent.template, "index": registered.agent.index },
        "logs_index_from": from,
        "watch": true,
    }))
    .map_err(|error| error.to_string())?;
    let (mut entries, _cancel) = match logs::client::execute::execute(&handle, &request).await {
        Ok(opened) => opened,
        Err(error) => {
            civilization::forget().await;
            return Err(format!("the agent's log was not watched: {error}"));
        }
    };
    // Connected (rule 1).
    let (steps, queued) = mpsc::unbounded_channel();
    let to = gateway.clone();
    let send = move |path: &'static str, body: Value| {
        let to = to.clone();
        async move { remote::ask(&to, path, &body).await }
    };
    let mut stopped = tokio::spawn(queue(link, send, queued));
    let (reading, read) = watch::channel(Read::default());
    let session = Session { steps: steps.clone(), pending: Arc::new(Mutex::new(Pending::default())) };
    CONNECTED.send_replace(Some(Connection { link, gateway: gateway.clone(), steps, read }));
    tokio::join!(refresh_tools(&gateway), refresh_resources(&gateway));
    lists_changed().await;
    for data in first {
        handed(&session, &data);
    }
    let mut state = runs::State::default();
    // Rule 3: the messages the log showed before it was read live, told
    // once how the agent's runs stand is.
    let mut early: Vec<(String, u64)> = Vec::new();
    loop {
        tokio::select! {
            stopped = &mut stopped => return Err(stopped.unwrap_or_else(|error| error.to_string())),
            frame = deliveries.next() => {
                let Some(Ok(Frame::Body(bytes))) = frame else { return Err("the citizen's deliveries ended".to_string()) };
                delivered.extend_from_slice(&bytes);
                for data in remote::events(&mut delivered) {
                    handed(&session, &data);
                }
            }
            frame = notifications.next() => {
                let Some(Ok(Frame::Body(bytes))) = frame else { return Err("the citizen's notifications ended".to_string()) };
                noticed.extend_from_slice(&bytes);
                for data in remote::events(&mut noticed) {
                    notified(&gateway, &data).await;
                }
            }
            frame = entries.next() => {
                let frame = frame.ok_or("the agent's log ended")?.map_err(|error| format!("the agent's log failed: {error}"))?;
                match frame {
                    logs::server::response::Frame::Item(entry) => {
                        let entry = serde_json::to_value(&entry).map_err(|error| error.to_string())?;
                        let Some(entry) = runs::item(&entry) else { continue };
                        let live = reading.borrow().live;
                        // Rule 4: read, and told, under the lock outcomes are
                        // worked out under.
                        let mut pending = session.pending.lock().await;
                        let told = runs::step(&mut state, entry);
                        pending.going(state.running.then_some(state.runs));
                        for told in told {
                            match told {
                                Told::Begin if live => session.report(Some(Report::Run(true))),
                                Told::End if live => session.report(Some(Report::Run(false))),
                                Told::Begin | Told::End => {}
                                Told::Message { key, run } if live => session.report(pending.logged(key, run)),
                                Told::Message { key, run } => early.push((key, run)),
                            }
                        }
                        drop(pending);
                        // Rule 6: read this far, once what it tells is queued.
                        if let Some(index) = index(entry) {
                            reading.send_modify(|read| read.index = Some(read.index.map_or(index, |last| last.max(index))));
                        }
                    }
                    // Rule 3: where the agent's runs stand, then followed.
                    logs::server::response::Frame::Watch => {
                        session.report(Some(Report::Run(state.running)));
                        let mut pending = session.pending.lock().await;
                        for (key, run) in early.drain(..) {
                            session.report(pending.logged(key, run));
                        }
                        drop(pending);
                        reading.send_modify(|read| read.live = true);
                    }
                    logs::server::response::Frame::Forbidden => return Err("the passport may not read its agent's log".to_string()),
                    logs::server::response::Frame::Error(error) => return Err(error.0.to_string()),
                }
            }
        }
    }
}

/// Rule 6: what the agent does as the citizen, emitted: once the log has
/// been read as far as it stood when it was done, one step of the queue,
/// answered once the citizen's run has emitted it, or has not.
pub async fn emit(item: Value) -> Result<(), String> {
    let connection = connected().ok_or(NOT_CONNECTED)?;
    let work = async {
        let latest = latest(None).await?;
        let mut read = connection.read.clone();
        read.wait_for(|read| read.reached(latest)).await.map_err(|_| LOST.to_string())?;
        let (answer, answered) = oneshot::channel();
        connection.steps.send(Step::Emit(item, answer)).map_err(|_| LOST.to_string())?;
        answered.await.map_err(|_| LOST.to_string())?
    };
    guarded(connection.link, work).await.unwrap_or_else(|| Err(LOST.to_string()))
}

/// The id of a call the agent makes on one of the citizen's tools, as its
/// emission and its result's carry it.
pub fn call_id() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    format!("call{}", NEXT.fetch_add(1, Ordering::Relaxed))
}

/// One delivery, handed to its own task.
fn handed(session: &Session, data: &str) {
    match serde_json::from_str::<Delivery>(data) {
        Ok(Delivery::Hello { .. }) => {}
        Ok(delivery) => {
            tokio::spawn(deliver(session.clone(), delivery));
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
fn agent() -> Result<message::client::request::Recipient, String> {
    let registered = register::registered().ok_or("the passport is not registered")?;
    Ok(message::client::request::Recipient::Here(registered.agent.reference()))
}

/// Rule 4: one message, between the civilization's tags.
pub fn wrapped(civilization: &str, content: &[ContentBlock]) -> Vec<ContentBlock> {
    let mut wrapped = vec![ContentBlock::text(format!("<Citizen-{civilization}>"))];
    wrapped.extend(content.iter().cloned());
    wrapped.push(ContentBlock::text(format!("</Citizen-{civilization}>")));
    wrapped
}

/// One message to the agent, watched: its stream, and what keeps it open.
async fn watched(message: message::client::request::Message) -> Option<(message::client::execute::ExecuteStream, impl Send + 'static)> {
    let handle = civilization::handle().await.ok()?;
    let request = message::client::request::Frame { agent: agent().ok()?, account: None, message, watch: Some(true), relay: None };
    match message::client::execute::watch(&handle, &request).await {
        Ok(opened) => Some(opened),
        Err(_) => {
            civilization::forget().await;
            None
        }
    }
}

/// One frame of a watched message: `Ok(None)` for its delivery, the item
/// of an entry, or `Err` where the watch has ended.
fn entry_item(frame: message::server::response::Frame) -> Result<Option<Value>, ()> {
    match frame {
        message::server::response::Frame::Delivered => Ok(None),
        message::server::response::Frame::Item(entry) => {
            let entry = serde_json::to_value(&entry).map_err(|_| ())?;
            Ok(runs::item(&entry).cloned())
        }
        _ => Err(()),
    }
}

/// Rules 4 and 5: one delivery.
async fn deliver(session: Session, delivery: Delivery) {
    match delivery {
        Delivery::Hello { .. } => {}
        Delivery::Chat { id, messages } => chat(&session, id, messages).await,
        Delivery::Decision { id, decision } => {
            let taken = register::registered().is_some_and(|registered| registered.arguments.structured_decisions);
            if !taken {
                session.report(Some(Report::Outcome { id, outcome: "not_delivered" }));
                return;
            }
            decide(&session, id, decision).await;
        }
    }
}

/// Rule 4: each message sent, its key learned, and the rest of its watch
/// read to its end.
async fn chat(session: &Session, id: u64, messages: Vec<Message>) {
    let civilization = register::registered().map(|registered| registered.arguments.civilization.to_string());
    let (Some(civilization), false) = (civilization, messages.is_empty()) else {
        session.report(Some(Report::Outcome { id, outcome: "not_delivered" }));
        return;
    };
    session.pending.lock().await.expect(id, messages.len());
    for sent in messages {
        let message = message::client::request::Message::Chat { content: wrapped(&civilization, &sent.content) };
        let Some((mut frames, keep)) = watched(message).await else {
            let report = session.pending.lock().await.failed(id);
            session.report(report);
            return;
        };
        let mut key = None;
        while let Some(Ok(frame)) = frames.next().await {
            match entry_item(frame) {
                Ok(Some(item)) => {
                    if let Some(found) = item.get("key").and_then(Value::as_str) {
                        key = Some(found.to_string());
                        break;
                    }
                }
                Ok(None) => {}
                Err(()) => break,
            }
        }
        let Some(key) = key else {
            let report = session.pending.lock().await.failed(id);
            session.report(report);
            return;
        };
        // Told under the lock it was worked out under (rule 4).
        let mut pending = session.pending.lock().await;
        session.report(pending.learned(id, key));
        drop(pending);
        tokio::spawn(async move {
            let _keep = keep;
            while frames.next().await.is_some() {}
        });
    }
}

/// Rule 5: a decision sent, watched, and its answer reported.
async fn decide(session: &Session, id: u64, decision: Decision) {
    let message = message::client::request::Message::StructuredDecisions { content: decision.content.clone(), questions: decision.questions.clone() };
    let Some((mut frames, _keep)) = watched(message).await else {
        session.report(Some(Report::Outcome { id, outcome: "not_delivered" }));
        return;
    };
    let mut told = false;
    let mut asked: Option<Value> = None;
    let mut decisions: Option<Value> = None;
    while let Some(Ok(frame)) = frames.next().await {
        let Ok(item) = entry_item(frame) else { break };
        if !told {
            told = true;
            session.report(Some(Report::Outcome { id, outcome: "delivered" }));
        }
        let Some(item) = item else { continue };
        match item.get("type").and_then(Value::as_str) {
            Some("user_structured_decisions") if asked.is_none() => asked = item.get("id").cloned(),
            Some("structured_decisions_response") if asked.is_some() && item.get("id") == asked.as_ref() => {
                decisions = item.get("decisions").map(answered);
                break;
            }
            _ => {}
        }
    }
    if !told {
        session.report(Some(Report::Outcome { id, outcome: "not_delivered" }));
        return;
    }
    session.report(Some(Report::Decided { key: decision.key, decisions }));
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

    #[test]
    fn a_delivery_is_whole_once_the_log_shows_every_message() {
        let mut pending = Pending::default();
        pending.going(Some(1));
        pending.expect(1, 2);
        assert_eq!(pending.learned(1, "a".into()), None);
        assert_eq!(pending.logged("a".into(), 1), None, "one of two");
        // The second is in the log before its key is learned.
        assert_eq!(pending.logged("b".into(), 1), None);
        assert_eq!(pending.learned(1, "b".into()), Some(Report::Outcome { id: 1, outcome: "delivered" }), "its run is going");
    }

    #[test]
    fn a_delivery_whose_run_has_ended_is_finished() {
        let mut pending = Pending::default();
        pending.going(Some(1));
        pending.expect(2, 1);
        assert_eq!(pending.logged("c".into(), 1), None);
        // Its run ends, and another begins, before its key is learned.
        pending.going(None);
        pending.going(Some(2));
        assert_eq!(pending.learned(2, "c".into()), Some(Report::Outcome { id: 2, outcome: "finished" }), "not the run going now");
    }

    #[test]
    fn a_delivery_over_two_runs_is_of_the_last() {
        let mut pending = Pending::default();
        pending.going(Some(4));
        pending.expect(3, 2);
        pending.learned(3, "e".into());
        pending.learned(3, "f".into());
        pending.logged("e".into(), 3);
        assert_eq!(pending.logged("f".into(), 4), Some(Report::Outcome { id: 3, outcome: "delivered" }));
    }

    #[test]
    fn a_delivery_not_sent_is_not_delivered_once() {
        let mut pending = Pending::default();
        pending.expect(3, 2);
        pending.learned(3, "d".into());
        assert_eq!(pending.failed(3), Some(Report::Outcome { id: 3, outcome: "not_delivered" }));
        assert_eq!(pending.failed(3), None);
        assert_eq!(pending.logged("d".into(), 1), None, "a key of a failed delivery is nobody's");
    }

    #[test]
    fn reports_carry_their_link() {
        assert_eq!(Report::Run(true).written(4), ("/api/passport/run", json!({ "link": 4, "running": true })));
        assert_eq!(Report::Outcome { id: 2, outcome: "joined" }.written(4).1, json!({ "link": 4, "id": 2, "outcome": "joined" }));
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
        steps.send(Step::Report(Report::Outcome { id: 1, outcome: "delivered" })).unwrap();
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
        assert!(why.starts_with("a report was not taken"), "{why}");
        assert_eq!(sent.lock().await.len(), 1, "nothing after it is sent");
    }

    #[tokio::test]
    async fn a_request_ends_with_its_link() {
        let gateway = reference::Tool { template: "g".into(), owner: reference::Owner::Template };
        let (steps, _queued) = mpsc::unbounded_channel();
        let (_reading, read) = watch::channel(Read::default());
        CONNECTED.send_replace(Some(Connection { link: 7, gateway, steps, read }));
        let waiting = tokio::spawn(guarded(7, std::future::pending::<()>()));
        tokio::task::yield_now().await;
        CONNECTED.send_replace(None);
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

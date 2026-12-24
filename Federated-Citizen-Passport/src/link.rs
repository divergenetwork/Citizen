//! The link to the citizen: held open for as long as the passport lives,
//! and everything carried over it.
//!
//! The rules:
//!
//! 1. **One link is one session**, made, and made again after [`RETRY`],
//!    for as long as the passport lives. A session is four things, and
//!    ends when any of them does: the citizen's gateway found
//!    ([`remote::gateway`]); its deliveries and its notifications, two
//!    streams opened on it; and the agent's log, watched. While a session
//!    lasts, the passport is connected ([`connected`]); its failing never
//!    fails the agent.
//! 2. **Each link has its number**, which the gateway says first on the
//!    deliveries. Everything the session reports carries it, and goes one
//!    at a time, in the order it was observed ([`Report`]).
//! 3. **The agent's log is the only word on its runs** ([`runs`]). Read to
//!    where it stands, then followed: the citizen is told how the agent's
//!    runs stand, then each begin and end, in the log's order.
//! 4. **A chat delivery** is each of its messages, sent to the agent
//!    between `<Citizen-{id}>` and `</Citizen-{id}>`, `{id}` the
//!    civilization's, each watched only to learn the key the civilization
//!    gave it. It is `delivered` once the log shows each in a run, the
//!    first having begun the run; `joined` where the first entered a run
//!    begun already; `not_delivered` at the first that could not be sent.
//! 5. **A structured decision** is `not_delivered` where the passport's
//!    `structured_decisions` is `false`. Otherwise it is sent as it came,
//!    watched: `delivered` once the agent has it, then the agent's answer,
//!    or none where its run ended without one ([`answered`]). It is not
//!    kept in step with the runs.
//! 6. **On connecting**, the citizen's tools and resources are listed, and
//!    the agent is told the lists changed; on disconnecting, it is told
//!    again: the citizen's tools are gone from them. The citizen's own
//!    notifications go to the agent, a list changed listed again first.
//! 7. **A request made over a link ends with it** ([`guarded`]).

use std::collections::{HashMap, VecDeque};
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
use tokio::sync::{Mutex, mpsc, watch};

use crate::peers::PEERS;
use crate::remote;
use crate::runs::{self, Told};
use crate::{civilization, register};

/// How long after a session ends another is made (rule 1).
pub const RETRY: Duration = Duration::from_secs(5);

/// How many of the log's last entries are read first (rule 3).
const LAST: u64 = 64;

/// How many keys seen in the log before their delivery learned them are
/// kept (rule 4).
const SEEN: usize = 256;

/// One link: its number (rule 2), and the citizen's gateway.
#[derive(Debug, Clone)]
pub struct Connection {
    /// The link's number, as the gateway gave it.
    pub link: u64,
    /// The citizen's gateway.
    pub gateway: reference::Tool,
}

/// The link, while the passport is connected (rule 1).
static CONNECTED: LazyLock<watch::Sender<Option<Connection>>> = LazyLock::new(|| watch::Sender::new(None));

/// The citizen's tools and resources, as last listed (rule 6).
pub static TOOLS: Mutex<Vec<Tool>> = Mutex::const_new(Vec::new());
pub static RESOURCES: Mutex<Vec<Resource>> = Mutex::const_new(Vec::new());

/// The link, where the passport is connected (rule 1).
pub fn connected() -> Option<Connection> {
    CONNECTED.borrow().clone()
}

/// Rule 7: `work`, done over the link of the number; `None` where the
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

/// A chat delivery not yet seen whole in the log (rule 4).
#[derive(Debug)]
struct Chat {
    /// How many messages it is.
    needed: usize,
    /// How many the log has shown.
    shown: usize,
    /// Whether the first shown began the run.
    began: Option<bool>,
}

/// The chat deliveries a session waits to see in the log (rule 4).
#[derive(Debug, Default)]
pub struct Pending {
    /// By delivery id.
    chats: HashMap<u64, Chat>,
    /// The delivery each learned key is of.
    keys: HashMap<String, u64>,
    /// Keys the log showed before their delivery learned them, and whether
    /// each began the run, oldest first.
    seen: VecDeque<(String, bool)>,
}

impl Pending {
    /// A chat delivery of `needed` messages, waited for.
    pub fn expect(&mut self, id: u64, needed: usize) {
        self.chats.insert(id, Chat { needed, shown: 0, began: None });
    }

    /// One message of the delivery shown in the log; its outcome, once
    /// every one is.
    fn shown(&mut self, id: u64, began: bool) -> Option<Report> {
        let chat = self.chats.get_mut(&id)?;
        chat.shown += 1;
        let first = *chat.began.get_or_insert(began);
        if chat.shown < chat.needed {
            return None;
        }
        self.chats.remove(&id);
        Some(Report::Outcome { id, outcome: if first { "delivered" } else { "joined" } })
    }

    /// The key of one of the delivery's messages, learned.
    pub fn learned(&mut self, id: u64, key: String) -> Option<Report> {
        if let Some(at) = self.seen.iter().position(|(seen, _)| *seen == key) {
            let (_, began) = self.seen.remove(at)?;
            return self.shown(id, began);
        }
        self.keys.insert(key, id);
        None
    }

    /// The log shows the message of the key.
    pub fn logged(&mut self, key: String, began: bool) -> Option<Report> {
        if let Some(id) = self.keys.remove(&key) {
            return self.shown(id, began);
        }
        if self.seen.len() >= SEEN {
            self.seen.pop_front();
        }
        self.seen.push_back((key, began));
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
    /// Where its reports go, to be sent in order.
    reports: mpsc::UnboundedSender<Report>,
    /// Its chat deliveries waited for.
    pending: Arc<Mutex<Pending>>,
}

impl Session {
    fn report(&self, report: Option<Report>) {
        if let Some(report) = report {
            let _ = self.reports.send(report);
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

/// Rule 6: the agent told its lists changed.
async fn lists_changed() {
    PEERS.broadcast(ServerNotification::ToolListChangedNotification(ToolListChangedNotification::default())).await;
    PEERS.broadcast(ServerNotification::ResourceListChangedNotification(ResourceListChangedNotification::default())).await;
}

/// Rule 6: disconnected.
async fn disconnected() {
    if CONNECTED.send_replace(None).is_some() {
        TOOLS.lock().await.clear();
        RESOURCES.lock().await.clear();
        lists_changed().await;
    }
}

/// Rule 6: the citizen's tools listed again.
async fn refresh_tools(gateway: &reference::Tool) {
    if let Ok(answer) = remote::ask(gateway, "/api/passport/tools/list", &json!({})).await
        && let Some(tools) = answer.pointer("/result/tools").and_then(|tools| serde_json::from_value::<Vec<Tool>>(tools.clone()).ok())
    {
        *TOOLS.lock().await = tools;
    }
}

/// Rule 6: the citizen's resources listed again.
async fn refresh_resources(gateway: &reference::Tool) {
    if let Ok(answer) = remote::ask(gateway, "/api/passport/resources/list", &json!({})).await
        && let Some(resources) = answer.pointer("/result/resources").and_then(|resources| serde_json::from_value::<Vec<Resource>>(resources.clone()).ok())
    {
        *RESOURCES.lock().await = resources;
    }
}

/// Rule 2: the session's reports, sent one at a time, in order, for as
/// long as anything of the session can report.
async fn reporting(connection: Connection, mut reports: mpsc::UnboundedReceiver<Report>) {
    while let Some(report) = reports.recv().await {
        let (path, body) = report.written(connection.link);
        if let Err(why) = remote::ask(&connection.gateway, path, &body).await {
            eprintln!("link: a report was not made: {why}");
        }
    }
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
    // Rule 3: the agent's log.
    let handle = civilization::handle().await?;
    let request: logs::client::request::Frame = serde_json::from_value(json!({
        "of": { "type": "agent", "template": registered.agent.template, "index": registered.agent.index },
        "last": LAST,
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
    let connection = Connection { link, gateway: gateway.clone() };
    let (reports, queued) = mpsc::unbounded_channel();
    tokio::spawn(reporting(connection.clone(), queued));
    let session = Session { reports, pending: Arc::new(Mutex::new(Pending::default())) };
    CONNECTED.send_replace(Some(connection));
    tokio::join!(refresh_tools(&gateway), refresh_resources(&gateway));
    lists_changed().await;
    for data in first {
        handed(&session, &data);
    }
    let mut state = runs::State::default();
    let mut live = false;
    loop {
        tokio::select! {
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
                        for told in runs::step(&mut state, entry, &registered.template) {
                            if !live {
                                continue;
                            }
                            match told {
                                Told::Begin => session.report(Some(Report::Run(true))),
                                Told::End => session.report(Some(Report::Run(false))),
                                Told::Message { key, began } => {
                                    let report = session.pending.lock().await.logged(key, began);
                                    session.report(report);
                                }
                            }
                        }
                    }
                    // Rule 3: where the agent's runs stand, then followed.
                    logs::server::response::Frame::Watch => {
                        live = true;
                        session.report(Some(Report::Run(state.running.is_some())));
                    }
                    logs::server::response::Frame::Forbidden => return Err("the passport may not read its agent's log".to_string()),
                    logs::server::response::Frame::Error(error) => return Err(error.0.to_string()),
                }
            }
        }
    }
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

/// Rule 6: one of the citizen's notifications.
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
        let report = session.pending.lock().await.learned(id, key);
        session.report(report);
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
        pending.expect(1, 2);
        assert_eq!(pending.learned(1, "a".into()), None);
        assert_eq!(pending.logged("a".into(), true), None, "one of two");
        // The second is in the log before its key is learned.
        assert_eq!(pending.logged("b".into(), false), None);
        assert_eq!(pending.learned(1, "b".into()), Some(Report::Outcome { id: 1, outcome: "delivered" }), "the first began the run");
        pending.expect(2, 1);
        pending.learned(2, "c".into());
        assert_eq!(pending.logged("c".into(), false), Some(Report::Outcome { id: 2, outcome: "joined" }));
    }

    #[test]
    fn a_delivery_not_sent_is_not_delivered_once() {
        let mut pending = Pending::default();
        pending.expect(3, 2);
        pending.learned(3, "d".into());
        assert_eq!(pending.failed(3), Some(Report::Outcome { id: 3, outcome: "not_delivered" }));
        assert_eq!(pending.failed(3), None);
        assert_eq!(pending.logged("d".into(), true), None, "a key of a failed delivery is nobody's");
    }

    #[test]
    fn reports_carry_their_link() {
        assert_eq!(Report::Run(true).written(4), ("/api/passport/run", json!({ "link": 4, "running": true })));
        assert_eq!(Report::Outcome { id: 2, outcome: "joined" }.written(4).1, json!({ "link": 4, "id": 2, "outcome": "joined" }));
    }

    #[tokio::test]
    async fn a_request_ends_with_its_link() {
        let gateway = reference::Tool { template: "g".into(), owner: reference::Owner::Template };
        CONNECTED.send_replace(Some(Connection { link: 7, gateway }));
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

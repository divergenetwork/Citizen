//! The link to the citizen: held open for as long as the passport lives,
//! and what comes down it, delivered to the agent.
//!
//! The rules:
//!
//! 1. **The link is made, and made again, for ever.** The citizen's
//!    gateway is found ([`remote::gateway`]), and two streams opened on it:
//!    the deliveries, and the citizen's tools' notifications. While both
//!    are open the passport is connected ([`connected`]). When either
//!    ends, or neither can be opened, it is not, and the link is made
//!    again after [`RETRY`]. Its failing never fails the agent.
//! 2. **On connecting**, the citizen's tools and resources are listed,
//!    the agent is told the lists changed, and the citizen is told how the
//!    agent's runs stand ([`runs::announce`]). On disconnecting, the agent
//!    is told the lists changed: the citizen's tools are gone from them.
//! 3. **A chat delivery** is each of its messages, sent to the agent
//!    between `<Citizen-{id}>` and `</Citizen-{id}>`, `{id}` the
//!    civilization's. It is `delivered` once each is, and `not_delivered`
//!    at the first that is not.
//! 4. **A structured decision** is `not_delivered` where the passport's
//!    `structured_decisions` is `false`. Otherwise it is sent to the agent
//!    as it came, watched: `delivered` once the agent has it, then its
//!    answer, the agent's own, or none where the agent's run ended
//!    without one ([`answered`]).
//! 5. **The citizen's notifications** go to the agent: a list changed is
//!    listed again first, and then said.
//! 6. **Each link has its number**, which the gateway says first on the
//!    deliveries. What the passport tells the citizen of the agent's runs,
//!    and an answer to a structured decision, carries the number of the
//!    link it is told by; the gateway ignores a link's that is gone.
//! 7. **A request made over a link ends with it** ([`guarded`]): a call,
//!    a read, a send waiting when the link is lost is answered at once
//!    that it was lost.

use std::sync::LazyLock;
use std::time::Duration;

use diverge_sdk::civilization::endpoints::agents::message;
use diverge_sdk::civilization::reference;
use diverge_sdk::container_proxy::inside::agent::run::request::Message;
use diverge_sdk::shared::containers::structured_decisions::Decision;
use futures_util::StreamExt as _;
use rmcp::model::{ContentBlock, Resource, ResourceListChangedNotification, ServerNotification, Tool, ToolListChangedNotification};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::{Mutex, watch};

use diverge_sdk::civilization::endpoints::tools::api::server::response::Frame;

use crate::peers::PEERS;
use crate::remote;
use crate::runs::{self, Told};
use crate::{civilization, register};

/// How long after the link is lost it is made again (rule 1).
pub const RETRY: Duration = Duration::from_secs(5);

/// One link: its number (rule 6), and the citizen's gateway.
#[derive(Debug, Clone)]
pub struct Connection {
    /// The link's number, as the gateway gave it.
    pub link: u64,
    /// The citizen's gateway.
    pub gateway: reference::Tool,
}

/// The link, while the passport is connected (rule 1).
static CONNECTED: LazyLock<watch::Sender<Option<Connection>>> = LazyLock::new(|| watch::Sender::new(None));

/// The citizen's tools and resources, as last listed (rule 2).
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

/// Rule 2: the agent told its lists changed.
async fn lists_changed() {
    PEERS.broadcast(ServerNotification::ToolListChangedNotification(ToolListChangedNotification::default())).await;
    PEERS.broadcast(ServerNotification::ResourceListChangedNotification(ResourceListChangedNotification::default())).await;
}

/// Rule 2: disconnected.
async fn disconnected() {
    if CONNECTED.send_replace(None).is_some() {
        TOOLS.lock().await.clear();
        RESOURCES.lock().await.clear();
        lists_changed().await;
    }
}

/// Rule 2: the citizen's tools listed again.
async fn refresh_tools(gateway: &reference::Tool) {
    if let Ok(answer) = remote::ask(gateway, "/api/passport/tools/list", &json!({})).await
        && let Some(tools) = answer.pointer("/result/tools").and_then(|tools| serde_json::from_value::<Vec<Tool>>(tools.clone()).ok())
    {
        *TOOLS.lock().await = tools;
    }
}

/// Rule 2: the citizen's resources listed again.
async fn refresh_resources(gateway: &reference::Tool) {
    if let Ok(answer) = remote::ask(gateway, "/api/passport/resources/list", &json!({})).await
        && let Some(resources) = answer.pointer("/result/resources").and_then(|resources| serde_json::from_value::<Vec<Resource>>(resources.clone()).ok())
    {
        *RESOURCES.lock().await = resources;
    }
}

/// Rule 4 of [`runs`]: the citizen told of the agent's runs, while
/// connected.
pub async fn tell(told: Told) {
    if let Some(connection) = connected()
        && let Err(why) = remote::ask(&connection.gateway, "/api/passport/run", &told.body(connection.link)).await
    {
        eprintln!("link: the citizen was not told of the agent's run: {why}");
    }
}

/// Rule 1: one link, until it is lost.
async fn linked() -> Result<(), String> {
    let gateway = remote::gateway().await?;
    let opened = |path: &'static str| {
        let gateway = gateway.clone();
        async move { remote::post(&gateway, path, &json!({})).await.map_err(|refused| refused.to_string()) }
    };
    let mut deliveries = opened("/api/passport/messages").await?;
    let mut notifications = opened("/api/passport/notifications").await?;
    let (mut delivered, mut noticed): (Vec<u8>, Vec<u8>) = (Vec::new(), Vec::new());
    // Rule 6: the link's number, first.
    let mut first: Vec<String> = Vec::new();
    while first.is_empty() {
        let Some(Ok(Frame::Body(bytes))) = deliveries.next().await else { return Err("the citizen's deliveries ended before they began".to_string()) };
        delivered.extend_from_slice(&bytes);
        first = remote::events(&mut delivered);
    }
    let Ok(Delivery::Hello { link }) = serde_json::from_str::<Delivery>(&first.remove(0)) else {
        return Err("the citizen's gateway did not say the link's number first".to_string());
    };
    let connection = Connection { link, gateway: gateway.clone() };
    // Rule 2.
    CONNECTED.send_replace(Some(connection.clone()));
    tokio::join!(refresh_tools(&gateway), refresh_resources(&gateway));
    lists_changed().await;
    tell(runs::announce().await).await;
    for data in first {
        if let Ok(delivery) = serde_json::from_str::<Delivery>(&data) {
            tokio::spawn(deliver(connection.clone(), delivery));
        }
    }
    loop {
        tokio::select! {
            frame = deliveries.next() => {
                let Some(Ok(Frame::Body(bytes))) = frame else { return Err("the citizen's deliveries ended".to_string()) };
                delivered.extend_from_slice(&bytes);
                for data in remote::events(&mut delivered) {
                    match serde_json::from_str::<Delivery>(&data) {
                        Ok(delivery) => {
                            tokio::spawn(deliver(connection.clone(), delivery));
                        }
                        Err(error) => eprintln!("link: a delivery was not one: {error}"),
                    }
                }
            }
            frame = notifications.next() => {
                let Some(Ok(Frame::Body(bytes))) = frame else { return Err("the citizen's notifications ended".to_string()) };
                noticed.extend_from_slice(&bytes);
                for data in remote::events(&mut noticed) {
                    notified(&gateway, &data).await;
                }
            }
        }
    }
}

/// Rule 5.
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

/// Rule 3: one message, between the civilization's tags.
pub fn wrapped(civilization: &str, content: &[ContentBlock]) -> Vec<ContentBlock> {
    let mut wrapped = vec![ContentBlock::text(format!("<Citizen-{civilization}>"))];
    wrapped.extend(content.iter().cloned());
    wrapped.push(ContentBlock::text(format!("</Citizen-{civilization}>")));
    wrapped
}

/// Rules 3 and 4: one delivery, and what became of it told back.
async fn deliver(connection: Connection, delivery: Delivery) {
    let gateway = connection.gateway;
    let outcome = |id: u64, delivered: bool| json!({ "id": id, "outcome": if delivered { "delivered" } else { "not_delivered" } });
    match delivery {
        Delivery::Chat { id, messages } => {
            let delivered = chat(&messages).await;
            let _ = remote::ask(&gateway, "/api/passport/outcome", &outcome(id, delivered)).await;
        }
        Delivery::Decision { id, decision } => {
            let taken = register::registered().is_some_and(|registered| registered.arguments.structured_decisions);
            if !taken {
                let _ = remote::ask(&gateway, "/api/passport/outcome", &outcome(id, false)).await;
                return;
            }
            decide(&gateway, connection.link, id, decision, outcome).await;
        }
        Delivery::Hello { .. } => {}
    }
}

/// Rule 3: each message sent; whether each was delivered.
async fn chat(messages: &[Message]) -> bool {
    let Some(registered) = register::registered() else { return false };
    let civilization = registered.arguments.civilization.to_string();
    let Ok(agent) = agent() else { return false };
    let Ok(handle) = civilization::handle().await else { return false };
    for sent in messages {
        let request = message::client::request::Frame { agent: agent.clone(), account: None, message: message::client::request::Message::Chat { content: wrapped(&civilization, &sent.content) }, watch: None, relay: None };
        match message::client::execute::execute(&handle, &request).await {
            Ok(message::server::response::Frame::Delivered) => {}
            Ok(_) => return false,
            Err(_) => {
                civilization::forget().await;
                return false;
            }
        }
    }
    true
}

/// Rule 4: a structured decision sent, watched, and its answer told.
async fn decide(gateway: &reference::Tool, link: u64, id: u64, decision: Decision, outcome: impl Fn(u64, bool) -> Value) {
    let not_delivered = || async { remote::ask(gateway, "/api/passport/outcome", &outcome(id, false)).await };
    let (Ok(agent), Ok(handle)) = (agent(), civilization::handle().await) else {
        let _ = not_delivered().await;
        return;
    };
    let request = message::client::request::Frame {
        agent,
        account: None,
        message: message::client::request::Message::StructuredDecisions { content: decision.content.clone(), questions: decision.questions.clone() },
        watch: Some(true),
        relay: None,
    };
    let Ok((mut frames, _cancel)) = message::client::execute::watch(&handle, &request).await else {
        civilization::forget().await;
        let _ = not_delivered().await;
        return;
    };
    let mut told = false;
    let mut asked: Option<Value> = None;
    let mut decisions: Option<Value> = None;
    while let Some(Ok(frame)) = frames.next().await {
        let entry = match frame {
            message::server::response::Frame::Delivered => None,
            message::server::response::Frame::Item(entry) => serde_json::to_value(&entry).ok(),
            message::server::response::Frame::Dropped => break,
            _ if !told => {
                let _ = not_delivered().await;
                return;
            }
            _ => break,
        };
        if !told {
            told = true;
            let _ = remote::ask(gateway, "/api/passport/outcome", &outcome(id, true)).await;
        }
        let Some(entry) = entry else { continue };
        let item = entry.as_object().filter(|object| object.len() == 1).and_then(|object| object.values().next()).cloned().unwrap_or(entry);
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
        let _ = not_delivered().await;
        return;
    }
    let _ = remote::ask(gateway, "/api/passport/decided", &json!({ "link": link, "key": decision.key, "decisions": decisions })).await;
}

/// Rule 4: the agent's answers, as a run's response says them: each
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

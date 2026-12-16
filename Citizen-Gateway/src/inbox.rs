//! The messages the gateway's agent is sent, as the outside agent opens
//! them, and the notice a regular tool's result carries of the ones
//! that came in while it ran.
//!
//! Everything here is done under one lock, so the order in which
//! messages arrive, are handed to a wait, are opened and are announced
//! is one order.
//!
//! The rules:
//!
//! 1. **A message that arrives while a wait is open** goes to the wait
//!    that has waited longest, and is never listed. Several messages
//!    arriving at once go one to each wait, and the rest are kept.
//! 2. **Any other message is kept** until it is opened.
//! 3. **Opening takes it**: it is deleted as it is read, and a second
//!    open of the same id finds nothing.
//! 4. **A wait** takes the oldest message kept, if there is one, at
//!    once. Otherwise it waits, up to its timeout, for one to arrive.
//! 5. **The notice.** A regular tool call notes, when it begins, the
//!    newest message so far. When it ends, it counts the messages that
//!    arrived after that, while no wait was open, that are still kept
//!    and that no call has announced, and announces them: each message
//!    is announced by one call at most, however many run at once.
//!    Messages kept before the gateway started are announced by none.

use std::collections::{BTreeMap, VecDeque};
use std::time::Duration;

use rmcp::model::{ContentBlock, ResourceContents};
use serde_json::{Value, json};
use tokio::sync::{Mutex, oneshot};

use crate::store::{Listed, Store, Stored};

/// One message kept since the gateway started, for rule 5.
#[derive(Debug, Clone, Copy)]
struct Arrival {
    /// It arrived while no wait was open.
    announceable: bool,
    /// A call has announced it.
    announced: bool,
}

/// What the lock holds.
#[derive(Debug, Default)]
struct Inner {
    /// The open waits, longest first.
    waiters: VecDeque<(u64, oneshot::Sender<Stored>)>,
    /// The next wait's number.
    next_waiter: u64,
    /// The id of the newest message kept since the gateway started.
    newest: i64,
    /// The messages kept since the gateway started and not opened.
    arrivals: BTreeMap<i64, Arrival>,
}

impl Inner {
    /// Whether a wait is open: rule 1's test.
    fn waiting(&mut self) -> bool {
        self.waiters.retain(|(_, waiter)| !waiter.is_closed());
        !self.waiters.is_empty()
    }
}

/// The inbox, over the store it keeps its messages in.
#[derive(Debug)]
pub struct Inbox {
    store: &'static Store,
    inner: Mutex<Inner>,
}

/// One message's parts, summed up for a list: each part's type, and its
/// size or what it names.
pub fn parts(content: &[ContentBlock]) -> Value {
    let decoded = |data: &str| data.trim_end_matches('=').len() * 3 / 4;
    Value::Array(
        content
            .iter()
            .map(|block| match block {
                ContentBlock::Text(text) => json!({ "type": "text", "characters": text.text.chars().count() }),
                ContentBlock::Image(image) => json!({ "type": "image", "mime_type": image.mime_type, "bytes": decoded(&image.data) }),
                ContentBlock::Audio(audio) => json!({ "type": "audio", "mime_type": audio.mime_type, "bytes": decoded(&audio.data) }),
                ContentBlock::Resource(embedded) => match &embedded.resource {
                    ResourceContents::TextResourceContents { uri, mime_type, text, .. } => json!({ "type": "resource", "uri": uri, "mime_type": mime_type, "characters": text.chars().count() }),
                    ResourceContents::BlobResourceContents { uri, mime_type, blob, .. } => json!({ "type": "resource", "uri": uri, "mime_type": mime_type, "bytes": decoded(blob) }),
                    _ => json!({ "type": "resource" }),
                },
                ContentBlock::ResourceLink(link) => json!({ "type": "resource_link", "uri": link.uri, "name": link.name }),
                _ => json!({ "type": "other" }),
            })
            .collect(),
    )
}

/// Rule 5's notice of `count` messages, as the first block of a result.
pub fn notice(count: usize) -> String {
    let messages = if count == 1 { "message" } else { "messages" };
    format!("<Citizen>\nYou have {count} new {messages}.\n</Citizen>\n\n")
}

impl Inbox {
    /// An inbox over `store`, with nothing waiting.
    pub fn new(store: &'static Store) -> Self {
        Inbox { store, inner: Mutex::new(Inner::default()) }
    }

    /// The store, for the key.
    pub fn store(&self) -> &'static Store {
        self.store
    }

    /// Rules 1 and 2: messages arrived, each its key and its content.
    pub async fn enqueue(&self, messages: Vec<(String, Vec<ContentBlock>)>) -> Result<(), String> {
        let mut inner = self.inner.lock().await;
        let announceable = !inner.waiting();
        for (key, content) in messages {
            let mut message = self.store.insert(&key, &content, &parts(&content)).await?;
            inner.newest = inner.newest.max(message.id);
            // Rule 1: to the wait that has waited longest, and taken
            // from the store as it is handed over. Kept, where no wait
            // takes it.
            let mut kept = true;
            while let Some((_, waiter)) = inner.waiters.pop_front() {
                if waiter.is_closed() {
                    continue;
                }
                let Some(taken) = self.store.take(message.id).await? else {
                    kept = false;
                    break;
                };
                match waiter.send(taken) {
                    Ok(()) => {
                        kept = false;
                        break;
                    }
                    // The wait was let go of at that very moment: kept
                    // again, for the next wait or for good.
                    Err(taken) => {
                        message = self.store.insert(&taken.key, &taken.content, &parts(&taken.content)).await?;
                        inner.newest = inner.newest.max(message.id);
                    }
                }
            }
            if kept {
                inner.arrivals.insert(message.id, Arrival { announceable, announced: false });
            }
        }
        Ok(())
    }

    /// Every message kept, oldest first.
    pub async fn list(&self) -> Result<Vec<Listed>, String> {
        let _inner = self.inner.lock().await;
        self.store.list().await
    }

    /// Rule 3: the message of the id, opened.
    pub async fn open(&self, id: i64) -> Result<Option<Stored>, String> {
        let mut inner = self.inner.lock().await;
        let taken = self.store.take(id).await?;
        inner.arrivals.remove(&id);
        Ok(taken)
    }

    /// Rule 4: the oldest message kept, or the next to arrive within
    /// `timeout`, opened; none at the timeout.
    pub async fn wait(&self, timeout: Duration) -> Result<Option<Stored>, String> {
        let (number, mut given) = {
            let mut inner = self.inner.lock().await;
            if let Some(oldest) = self.store.take_oldest().await? {
                inner.arrivals.remove(&oldest.id);
                return Ok(Some(oldest));
            }
            let (waiter, given) = oneshot::channel();
            let number = inner.next_waiter;
            inner.next_waiter += 1;
            inner.waiters.push_back((number, waiter));
            (number, given)
        };
        if let Ok(Ok(message)) = tokio::time::timeout(timeout, &mut given).await {
            return Ok(Some(message));
        }
        // The timeout: no longer waiting, unless a message was handed
        // over at that very moment.
        let mut inner = self.inner.lock().await;
        inner.waiters.retain(|(waiting, _)| *waiting != number);
        Ok(given.try_recv().ok())
    }

    /// Rule 5, as a regular call begins: the newest message so far.
    pub async fn begin(&self) -> i64 {
        self.inner.lock().await.newest
    }

    /// Rule 5, as a regular call that began at `begun` ends: how many
    /// messages it announces.
    pub async fn announce(&self, begun: i64) -> usize {
        let mut inner = self.inner.lock().await;
        let mut count = 0;
        for (_, arrival) in inner.arrivals.range_mut(begun + 1..) {
            if arrival.announceable && !arrival.announced {
                arrival.announced = true;
                count += 1;
            }
        }
        count
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn inbox() -> Arc<Inbox> {
        Arc::new(Inbox::new(Box::leak(Box::new(Store::memory()))))
    }

    fn text(text: &str) -> (String, Vec<ContentBlock>) {
        (format!("key-{text}"), vec![ContentBlock::text(text)])
    }

    async fn arrive(inbox: &Inbox, count: usize) {
        for _ in 0..count {
            inbox.enqueue(vec![text("m")]).await.unwrap();
        }
    }

    #[tokio::test]
    async fn the_trace_announces_each_message_once() {
        let inbox = inbox();
        arrive(&inbox, 4).await;
        let a = inbox.begin().await;
        arrive(&inbox, 1).await;
        let b = inbox.begin().await;
        arrive(&inbox, 2).await;
        assert_eq!(inbox.announce(a).await, 3);
        assert_eq!(inbox.announce(b).await, 0);
    }

    #[tokio::test]
    async fn an_earlier_call_announces_what_a_later_one_did_not() {
        let inbox = inbox();
        let c = inbox.begin().await;
        arrive(&inbox, 2).await;
        let a = inbox.begin().await;
        arrive(&inbox, 3).await;
        assert_eq!(inbox.announce(a).await, 3);
        assert_eq!(inbox.announce(c).await, 2);
    }

    #[tokio::test]
    async fn an_opened_message_is_not_announced() {
        let inbox = inbox();
        let begun = inbox.begin().await;
        arrive(&inbox, 2).await;
        let first = inbox.list().await.unwrap()[0].id;
        assert!(inbox.open(first).await.unwrap().is_some());
        assert_eq!(inbox.announce(begun).await, 1);
    }

    #[tokio::test]
    async fn open_deletes_it() {
        let inbox = inbox();
        arrive(&inbox, 1).await;
        let id = inbox.list().await.unwrap()[0].id;
        let opened = inbox.open(id).await.unwrap().unwrap();
        assert_eq!(opened.content, vec![ContentBlock::text("m")]);
        assert_eq!(inbox.open(id).await.unwrap(), None);
        assert!(inbox.list().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_wait_takes_the_oldest_first() {
        let inbox = inbox();
        inbox.enqueue(vec![text("one"), text("two")]).await.unwrap();
        let taken = inbox.wait(Duration::from_secs(1)).await.unwrap().unwrap();
        assert_eq!(taken.content, vec![ContentBlock::text("one")]);
        assert_eq!(inbox.list().await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn a_wait_is_handed_what_arrives_and_it_is_never_listed_or_announced() {
        let inbox = inbox();
        let begun = inbox.begin().await;
        let waiting = {
            let inbox = Arc::clone(&inbox);
            tokio::spawn(async move { inbox.wait(Duration::from_secs(30)).await })
        };
        while inbox.inner.lock().await.waiters.is_empty() {
            tokio::task::yield_now().await;
        }
        inbox.enqueue(vec![text("one"), text("two")]).await.unwrap();
        let handed = waiting.await.unwrap().unwrap().unwrap();
        assert_eq!(handed.content, vec![ContentBlock::text("one")]);
        // The second arrived while the wait was open: kept, and never
        // announced.
        assert_eq!(inbox.list().await.unwrap().len(), 1);
        assert_eq!(inbox.announce(begun).await, 0);
    }

    #[tokio::test(start_paused = true)]
    async fn a_wait_with_nothing_ends_at_its_timeout() {
        let inbox = inbox();
        assert_eq!(inbox.wait(Duration::from_secs(5)).await.unwrap(), None);
        assert!(inbox.inner.lock().await.waiters.is_empty());
        // A message after the wait is kept, and announceable.
        let begun = inbox.begin().await;
        arrive(&inbox, 1).await;
        assert_eq!(inbox.announce(begun).await, 1);
    }

    #[test]
    fn the_notice_reads_so() {
        assert_eq!(notice(1), "<Citizen>\nYou have 1 new message.\n</Citizen>\n\n");
        assert_eq!(notice(3), "<Citizen>\nYou have 3 new messages.\n</Citizen>\n\n");
    }

    #[test]
    fn parts_are_summed_up() {
        let content = vec![ContentBlock::text("héllo"), ContentBlock::image("aGVsbG8=", "image/png")];
        assert_eq!(parts(&content), json!([{ "type": "text", "characters": 5 }, { "type": "image", "mime_type": "image/png", "bytes": 5 }]));
    }
}

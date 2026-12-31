//! Whom the agent's tools' notifications go to: the outside agent's
//! MCP sessions and listen streams, and its calls in flight.
//!
//! The rules:
//!
//! 1. **A session of a version with `initialize`** (2025-11-25 and
//!    before) enters when it initializes, as a peer.
//! 2. **A client of 2026-07-28**, which has no session, enters by
//!    opening a `subscriptions/listen` stream, as that stream's sink,
//!    and leaves when the stream ends.
//! 3. **Every registration first drops each peer whose transport has
//!    closed**, so what is held is the live sessions.
//! 4. **A notification goes to every open peer and every sink, once.**
//!    A peer whose send failed is dropped after the round, and so is a
//!    sink whose stream has closed. A sink that refuses a notification
//!    it never accepted (anything but the list changes) is kept.
//! 5. **Progress goes to the call it is about.** A call or a read in
//!    flight that carried a `progressToken` is registered under it, by
//!    its request's own peer, which writes to that request's own
//!    response whichever version the client speaks. Progress with no
//!    registered token goes to everyone, as everything else does.
//!
//! Ported from the container proxy's inside server, which does the same
//! for the program in its container.

use std::collections::HashMap;

use rmcp::RoleServer;
use rmcp::model::{ProgressToken, ServerNotification};
use rmcp::service::{Peer, SubscriptionSendError, SubscriptionSink};
use rmcp::transport::streamable_http_server::session::SessionId;
use tokio::sync::{MappedMutexGuard, Mutex, MutexGuard};

/// Every session, listen stream and call in flight of the gateway's
/// MCP server.
pub static PEERS: Peers = Peers { inner: Mutex::const_new(None) };

/// The registry, each entry by an id minted when it entered.
pub struct Peers {
    /// None until it is first used.
    inner: Mutex<Option<Registry>>,
}

#[derive(Default)]
struct Registry {
    /// Each session's peer, with the session's id, to close it by.
    peers: HashMap<u64, (Peer<RoleServer>, Option<SessionId>)>,
    sinks: HashMap<u64, SubscriptionSink>,
    calls: HashMap<ProgressToken, Peer<RoleServer>>,
    next: u64,
}

impl Registry {
    fn mint(&mut self) -> u64 {
        let id = self.next;
        self.next += 1;
        id
    }
}

impl Peers {
    /// The registry, locked.
    async fn registry(&self) -> MappedMutexGuard<'_, Registry> {
        MutexGuard::map(self.inner.lock().await, |registry| registry.get_or_insert_with(Registry::default))
    }

    /// A session's peer, once it has initialized, with the session's id:
    /// rules 1 and 3.
    pub async fn insert(&self, peer: Peer<RoleServer>, session: Option<SessionId>) {
        let mut registry = self.registry().await;
        registry.peers.retain(|_, (held, _)| !held.is_transport_closed());
        let id = registry.mint();
        registry.peers.insert(id, (peer, session));
    }

    /// Whether anyone listens: a session whose transport is open, or a
    /// listen stream. Sessions closed are dropped.
    pub async fn listened(&self) -> bool {
        let mut registry = self.registry().await;
        registry.peers.retain(|_, (held, _)| !held.is_transport_closed());
        !registry.peers.is_empty() || !registry.sinks.is_empty()
    }

    /// Every session let go of, for its notifications ended: their ids, to
    /// close them by, so that their clients connect again.
    pub async fn drop_sessions(&self) -> Vec<SessionId> {
        self.registry().await.peers.drain().filter_map(|(_, (_, session))| session).collect()
    }

    /// A listen stream's sink: its id, to let it go by when the stream
    /// ends. Rule 2.
    pub async fn listen(&self, sink: SubscriptionSink) -> u64 {
        let mut registry = self.registry().await;
        let id = registry.mint();
        registry.sinks.insert(id, sink);
        id
    }

    /// A listen stream ended: rule 2.
    pub async fn unlisten(&self, id: u64) {
        self.registry().await.sinks.remove(&id);
    }

    /// A call or read in flight, its progress sent to its own request
    /// until it ends: rule 5. Nothing is registered without a token.
    pub async fn call(&self, token: Option<ProgressToken>, peer: Peer<RoleServer>) -> Option<ProgressToken> {
        let token = token?;
        self.registry().await.calls.insert(token.clone(), peer);
        Some(token)
    }

    /// The call of `token` ended: rule 5.
    pub async fn called(&self, token: Option<ProgressToken>) {
        if let Some(token) = token {
            self.registry().await.calls.remove(&token);
        }
    }

    /// One notification, to everyone registered, or progress, to the
    /// call it is about: rules 4 and 5.
    pub async fn broadcast(&self, notification: ServerNotification) {
        let (peers, sinks) = {
            let mut registry = self.registry().await;
            if let ServerNotification::ProgressNotification(progress) = &notification
                && let Some(peer) = registry.calls.get(&progress.params.progress_token).cloned()
            {
                drop(registry);
                let _ = peer.send_notification(notification).await;
                return;
            }
            registry.peers.retain(|_, (held, _)| !held.is_transport_closed());
            let peers: Vec<(u64, Peer<RoleServer>)> = registry.peers.iter().map(|(id, (peer, _))| (*id, peer.clone())).collect();
            let sinks: Vec<(u64, SubscriptionSink)> = registry.sinks.iter().map(|(id, sink)| (*id, sink.clone())).collect();
            (peers, sinks)
        };
        let to_peers = peers.into_iter().map(|(id, peer)| {
            let notification = notification.clone();
            async move { peer.send_notification(notification).await.is_err().then_some(id) }
        });
        let to_sinks = sinks.into_iter().map(|(id, sink)| {
            let notification = notification.clone();
            async move { closed(sink.send(notification).await).then_some(id) }
        });
        let (failed, gone) = futures_util::future::join(futures_util::future::join_all(to_peers), futures_util::future::join_all(to_sinks)).await;
        let (failed, gone): (Vec<u64>, Vec<u64>) = (failed.into_iter().flatten().collect(), gone.into_iter().flatten().collect());
        if !failed.is_empty() || !gone.is_empty() {
            let mut registry = self.registry().await;
            for id in failed {
                registry.peers.remove(&id);
            }
            for id in gone {
                registry.sinks.remove(&id);
            }
        }
    }
}

/// Whether a sink's send says its stream is gone: rule 4. A refusal of
/// a notification the stream does not carry is not that.
fn closed(sent: Result<(), SubscriptionSendError>) -> bool {
    match sent {
        Ok(()) => false,
        Err(SubscriptionSendError::UnsupportedNotification(_) | SubscriptionSendError::NotificationNotAccepted(_)) => false,
        Err(_) => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_closed_stream_lets_a_sink_go() {
        assert!(!closed(Ok(())));
        assert!(!closed(Err(SubscriptionSendError::UnsupportedNotification("notifications/progress"))));
        assert!(!closed(Err(SubscriptionSendError::NotificationNotAccepted("notifications/resources/updated"))));
        assert!(closed(Err(SubscriptionSendError::SubscriptionClosed)));
    }
}

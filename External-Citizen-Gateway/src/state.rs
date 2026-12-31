//! What the doors share.

use tokio::sync::OnceCell;

use crate::inbox::Inbox;
use crate::store::Store;
use crate::watch::Watch;

/// Where the gateway keeps its key and its messages: its own database.
pub static STORE: Store = Store::Postgres;

/// The messages the gateway's agent is sent.
pub static INBOX: Inbox = Inbox::new(&STORE);

/// What the gateway's agent is told, for its runs.
pub async fn watch() -> &'static Watch {
    static WATCH: OnceCell<Watch> = OnceCell::const_new();
    WATCH.get_or_init(|| async { Watch::default() }).await
}

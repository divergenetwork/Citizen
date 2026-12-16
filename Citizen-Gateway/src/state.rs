//! What the doors share.

use std::sync::LazyLock;

use crate::inbox::Inbox;
use crate::store::Store;

/// Where the gateway keeps its key and its messages: its own database.
pub static STORE: Store = Store::Postgres;

/// The messages the gateway's agent is sent.
pub static INBOX: LazyLock<Inbox> = LazyLock::new(|| Inbox::new(&STORE));

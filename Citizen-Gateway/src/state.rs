//! What the doors share.

use crate::store::Store;

/// Where the gateway keeps its key and its messages: its own database.
pub static STORE: Store = Store::Postgres;

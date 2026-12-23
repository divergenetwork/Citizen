//! The proxy beside the program, and the one connection to the civilization
//! through it, kept and made again after a failure.

use std::sync::OnceLock;

use diverge_sdk::container_proxy::inside::Client;
use diverge_sdk::wire::client::handle::Handle;

/// The proxy beside the program, which the database and the civilization are
/// reached through.
pub fn client() -> &'static Client {
    static CLIENT: OnceLock<Client> = OnceLock::new();
    CLIENT.get_or_init(Client::new)
}

/// The connection, while it is held.
static HANDLE: tokio::sync::Mutex<Option<Handle>> = tokio::sync::Mutex::const_new(None);

/// The connection to the civilization: the one held, or a new one.
pub async fn handle() -> Result<Handle, String> {
    let mut held = HANDLE.lock().await;
    if let Some(handle) = held.as_ref() {
        return Ok(handle.clone());
    }
    let handle = client().civilization().await.map_err(|error| error.to_string())?;
    *held = Some(handle.clone());
    Ok(handle)
}

/// The connection let go of, after a request on it failed: the next
/// request dials again.
pub async fn forget() {
    *HANDLE.lock().await = None;
}

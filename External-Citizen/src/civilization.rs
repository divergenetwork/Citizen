//! The proxy beside the program, and the one connection to the civilization
//! through it: dialled on first use, kept, and dialled again when a request
//! finds it gone.

use std::fmt::Display;
use std::future::Future;

use diverge_sdk::civilization::client::stream::OpenError;
use diverge_sdk::container_proxy::inside::Client;
use diverge_sdk::wire::client::handle::Handle;
use tokio::sync::{Mutex, OnceCell};

/// The proxy beside the program, which the civilization is dialled through.
pub async fn client() -> &'static Client {
    static CLIENT: OnceCell<Client> = OnceCell::const_new();
    CLIENT.get_or_init(|| async { Client::new() }).await
}

/// The connection, while it is held.
static HANDLE: Mutex<Option<Handle>> = Mutex::const_new(None);

/// The connection held, or a new one dialled.
async fn handle() -> Result<Handle, String> {
    let mut held = HANDLE.lock().await;
    if let Some(handle) = held.as_ref() {
        return Ok(handle.clone());
    }
    let handle = client().await.civilization().await.map_err(|error| format!("the civilization could not be reached: {error}"))?;
    *held = Some(handle.clone());
    Ok(handle)
}

/// A request opened: `open`, handed the connection. One that could not be
/// sent has reached nobody, so its connection is let go of, and it is sent
/// once more on a new one.
pub async fn open<T, Q: Display, O>(open: impl Fn(Handle) -> O) -> Result<T, String>
where
    O: Future<Output = Result<T, OpenError<Q>>>,
{
    let mut opened = open(handle().await?).await;
    if let Err(OpenError::Send(_)) = opened {
        *HANDLE.lock().await = None;
        opened = open(handle().await?).await;
    }
    opened.map_err(|error| format!("the civilization could not be asked: {error}"))
}

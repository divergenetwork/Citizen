//! The proxy beside the program, and the one connection to the civilization
//! through it: dialled on first use, kept, and dialled again when a request
//! finds it gone.

use std::fmt::Display;
use std::future::Future;

use diverge_sdk::civilization::client::one_shot::Error;
use diverge_sdk::civilization::client::stream::OpenError;
use diverge_sdk::container_proxy::inside::Client;
use diverge_sdk::wire::client::handle::Handle;
use tokio::sync::{Mutex, OnceCell};

use crate::fault::Fault;

/// The proxy beside the program, which the database and the civilization are
/// reached through.
pub async fn client() -> &'static Client {
    static CLIENT: OnceCell<Client> = OnceCell::const_new();
    CLIENT.get_or_init(|| async { Client::new() }).await
}

/// The connection, while it is held.
static HANDLE: Mutex<Option<Handle>> = Mutex::const_new(None);

/// The connection to the civilization: the one held, or a new one.
async fn handle() -> Result<Handle, Fault> {
    let mut held = HANDLE.lock().await;
    if let Some(handle) = held.as_ref() {
        return Ok(handle.clone());
    }
    let handle = client().await.civilization().await.map_err(|error| Fault::Failed(format!("the civilization could not be reached: {error}")))?;
    *held = Some(handle.clone());
    Ok(handle)
}

/// A request sent by `send`, handed the connection, and its outcome. One
/// that `unsent` says could not be sent has reached nobody, so its
/// connection is let go of, and it is sent once more on a new one.
pub async fn sent<T, E, O: Future<Output = Result<T, E>>>(send: impl Fn(Handle) -> O, unsent: impl Fn(&E) -> bool) -> Result<Result<T, E>, Fault> {
    let first = send(handle().await?).await;
    if !first.as_ref().is_err_and(unsent) {
        return Ok(first);
    }
    *HANDLE.lock().await = None;
    Ok(send(handle().await?).await)
}

/// One request with one answer, `ask`. One sent and not answered may have
/// been done, and is never sent again.
pub async fn ask<T, Q: Display, A: Display, O: Future<Output = Result<T, Error<Q, A>>>>(ask: impl Fn(Handle) -> O) -> Result<T, Fault> {
    sent(ask, |error| matches!(error, Error::Send(_))).await?.map_err(|error| match error {
        Error::Send(_) => Fault::Failed(format!("the civilization could not be reached: {error}")),
        error => Fault::Lost(format!("the civilization did not answer: {error}")),
    })
}

/// One request answered as a stream, `open`.
pub async fn open<T, Q: Display, O: Future<Output = Result<T, OpenError<Q>>>>(open: impl Fn(Handle) -> O) -> Result<T, Fault> {
    sent(open, |error| matches!(error, OpenError::Send(_))).await?.map_err(|error| Fault::Failed(format!("the civilization could not be asked: {error}")))
}

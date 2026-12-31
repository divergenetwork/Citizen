//! A request to the civilization that did not do what it was made for.

use std::future::Future;

use diverge_sdk::shared::error::Error;

/// Why a request came to nothing, in words its agent is told.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fault {
    /// The authorizer could not decide, and nothing was done.
    Undecided(String),
    /// The authorizer refused it. It is never made again by itself.
    Refused(String),
    /// The civilization answered otherwise, or was not reached: it was not
    /// done.
    Failed(String),
    /// The civilization took it and did not answer: it may have been done.
    Lost(String),
}

impl Fault {
    /// The authorizer refused to let the consulate do `doing`, with the
    /// message it gave, if any.
    pub fn refused(doing: &str, message: Option<String>) -> Fault {
        Fault::Refused(match message {
            Some(message) => format!("this consulate is not authorized to {doing}: {message}"),
            None => format!("this consulate is not authorized to {doing}"),
        })
    }

    /// The authorizer could not decide whether the consulate may do `doing`.
    pub fn undecided(doing: &str, error: &Error) -> Fault {
        Fault::Undecided(format!("whether this consulate may {doing} could not be decided by its authorizer: {}", said(error)))
    }

    /// The civilization failed to do `doing`.
    pub fn failed(doing: &str, error: &Error) -> Fault {
        Fault::Failed(format!("the civilization could not {doing}: {}", said(error)))
    }
}

impl std::fmt::Display for Fault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (Fault::Undecided(why) | Fault::Refused(why) | Fault::Failed(why) | Fault::Lost(why)) = self;
        f.write_str(why)
    }
}

/// An error in the words of whoever gave it.
pub fn said(error: &Error) -> String {
    error.0.as_str().map_or_else(|| error.0.to_string(), str::to_string)
}

/// A request made, and made once more where the authorizer could not
/// decide on it. Nothing else is made again: a refusal is respected.
pub async fn once_more<T, F: Future<Output = Result<T, Fault>>>(request: impl Fn() -> F) -> Result<T, Fault> {
    match request().await {
        Err(Fault::Undecided(_)) => request().await,
        done => done,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[tokio::test]
    async fn only_an_undecided_request_is_made_again_and_once() {
        let refused = Fault::refused("use the agent's tools", Some("ask Ronald first".into()));
        assert_eq!(refused.to_string(), "this consulate is not authorized to use the agent's tools: ask Ronald first");
        let undecided = Fault::undecided("use the agent's tools", &Error(serde_json::json!("it did not start")));
        for (answers, made, last) in [
            (vec![Ok(1)], 1, Ok(1)),
            (vec![Err(refused.clone())], 1, Err(refused.clone())),
            (vec![Err(Fault::Lost("lost".into()))], 1, Err(Fault::Lost("lost".into()))),
            (vec![Err(undecided.clone()), Ok(1)], 2, Ok(1)),
            (vec![Err(undecided.clone()), Err(refused.clone())], 2, Err(refused.clone())),
            (vec![Err(undecided.clone()), Err(undecided.clone())], 2, Err(undecided.clone())),
        ] {
            let count = AtomicUsize::new(0);
            let got = once_more(|| {
                let answer = answers[count.fetch_add(1, Ordering::Relaxed)].clone();
                async move { answer }
            })
            .await;
            assert_eq!((got, count.into_inner()), (last, made));
        }
    }
}

//! What the gateway reads of the civilization about itself: which agent it
//! is of, and the public URL its API has.

use diverge_sdk::civilization::endpoints::agents::get as agent;
use diverge_sdk::civilization::endpoints::agents::list::server::response::Agent;
use diverge_sdk::civilization::endpoints::tools::get as tool;
use diverge_sdk::civilization::expose::Door;

use crate::civilization;
use crate::fault::{Fault, once_more};
use crate::register::Registered;

/// Why the agent's record is read.
const WHO: &str = "To say which agent this is.";

/// Why the gateway's own record is read.
const URL: &str = "To read the public URL of this gateway.";

/// The agent the gateway is of, as the civilization has it now.
pub async fn agent(registered: &Registered) -> Result<Agent, Fault> {
    const DOING: &str = "read which agent this is";
    let request = &agent::client::request::Frame { justification: Some(WHO.to_string()), relay: None, agent: registered.agent.reference() };
    once_more(|| async move {
        use agent::server::response::Frame;
        match civilization::ask(|handle| async move { agent::client::execute::execute(&handle, request).await }).await? {
            Frame::Found(agent) => Ok(agent),
            Frame::NotFound => Err(Fault::Failed("the civilization has no such agent any more".to_string())),
            Frame::Unauthorized => Err(Fault::refused(DOING, None)),
            Frame::UnauthorizedWithMessage(message) => Err(Fault::refused(DOING, Some(message))),
            Frame::UnauthorizedWithError(error) => Err(Fault::undecided(DOING, &error)),
            Frame::Error(error) => Err(Fault::failed(DOING, &error)),
        }
    })
    .await
}

/// The API's public URL as the civilization has it open now, with no `/` at
/// its end; or why there is none.
pub async fn address(registered: &Registered) -> Result<String, Fault> {
    const DOING: &str = "read its own public URL";
    let request = &tool::client::request::Frame { justification: Some(URL.to_string()), relay: None, tool: registered.own.clone(), arguments: false };
    let found = once_more(|| async move {
        use tool::server::response::Frame;
        match civilization::ask(|handle| async move { tool::client::execute::execute(&handle, request).await }).await? {
            Frame::Found(found) => Ok(found),
            Frame::NotFound => Err(Fault::Failed("the civilization has no such gateway any more".to_string())),
            Frame::Unauthorized => Err(Fault::refused(DOING, None)),
            Frame::UnauthorizedWithMessage(message) => Err(Fault::refused(DOING, Some(message))),
            Frame::UnauthorizedWithError(error) => Err(Fault::undecided(DOING, &error)),
            Frame::Error(error) => Err(Fault::failed(DOING, &error)),
        }
    })
    .await?;
    let Some(exposure) = found.exposures.into_iter().find(|exposure| exposure.door == Door::Api) else {
        return Err(Fault::Failed("the gateway has no public URL: its template's `expose` names no `api`".to_string()));
    };
    match exposure.url {
        Some(url) => Ok(url.trim_end_matches('/').to_string()),
        None => Err(Fault::Failed(format!("the gateway's public URL is closed: {}", exposure.closed.as_deref().unwrap_or("the civilization does not say why")))),
    }
}

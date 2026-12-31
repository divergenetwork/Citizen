//! What the gateway reads of the civilization about itself: which agent it
//! is of.

use diverge_sdk::civilization::endpoints::agents::get as agent;
use diverge_sdk::civilization::endpoints::agents::list::server::response::Agent;

use crate::civilization;
use crate::fault::{Fault, once_more};
use crate::register::Registered;

/// Why the agent's record is read.
const WHO: &str = "To say which agent this is.";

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

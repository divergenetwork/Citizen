//! The MCP server the civilization reaches, at `/mcp`. It names itself
//! `diverge` and serves no tools: everything the gateway does is for its
//! passport, on its API.

use rmcp::ServerHandler;
use rmcp::model::{Implementation, ServerCapabilities, ServerConfig};

/// The name the server gives itself.
pub const NAME: &str = "diverge";

/// The server: nothing to hold, nothing to serve.
#[derive(Debug, Clone, Default)]
pub struct Server;

impl ServerHandler for Server {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new(NAME, env!("CARGO_PKG_VERSION")))
            .with_instructions("The gateway a Federated Citizen's passport reaches it through. It serves the agent nothing here.")
    }
}

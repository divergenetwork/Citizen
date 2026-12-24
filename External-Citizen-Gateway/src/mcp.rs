//! The MCP server the civilization reaches, at `/mcp`. It names itself
//! `diverge` and serves no tools: everything the gateway does is for the
//! outside agent, at [`proxy`](crate::proxy).

use rmcp::model::{Implementation, ServerCapabilities, ServerConfig};
use rmcp::ServerHandler;

/// The name the server gives itself.
pub const NAME: &str = "diverge";

/// The server: nothing to hold, nothing to serve.
#[derive(Debug, Clone, Default)]
pub struct Server;

impl ServerHandler for Server {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new(NAME, env!("CARGO_PKG_VERSION")))
            .with_instructions("The gateway an agent of your own reaches Diverge through, as an External Citizen. It serves the agent nothing here.")
    }
}

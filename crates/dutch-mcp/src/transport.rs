use async_trait::async_trait;
use dutch_protocol::{JsonRpcRequest, JsonRpcResponse};

use crate::McpError;

/// A bidirectional MCP transport.
///
/// Transports frame JSON-RPC messages but leave protocol semantics
/// (initialization, tool discovery) to [`crate::McpClient`].
#[async_trait]
pub trait McpTransport: Send + Sync {
    /// Sends a request and waits for the response with the matching id.
    ///
    /// # Errors
    ///
    /// Returns a transport, protocol or timeout error.
    async fn send(&self, request: &JsonRpcRequest) -> Result<JsonRpcResponse, McpError>;

    /// Sends a notification; no response is expected.
    ///
    /// # Errors
    ///
    /// Returns a transport error when the notification cannot be delivered.
    async fn notify(&self, notification: &JsonRpcRequest) -> Result<(), McpError>;

    /// Closes the transport and releases server-side resources.
    ///
    /// # Errors
    ///
    /// Returns a transport error when the shutdown handshake fails.
    async fn close(&self) -> Result<(), McpError>;
}

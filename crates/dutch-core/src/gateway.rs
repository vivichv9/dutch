//! Streaming chat abstraction used by the turn engine.

use async_trait::async_trait;
use dutch_gateway::{ChatRequest, ChatStream, GatewayError, LlmGatewayClient};

/// Streaming chat gateway.
#[async_trait]
pub trait ChatGateway: Send + Sync {
    /// Starts a streaming chat completion.
    ///
    /// # Errors
    ///
    /// Returns a gateway error when the request cannot be started.
    async fn stream_chat(&self, request: ChatRequest) -> Result<ChatStream, GatewayError>;
}

#[async_trait]
impl ChatGateway for LlmGatewayClient {
    async fn stream_chat(&self, request: ChatRequest) -> Result<ChatStream, GatewayError> {
        LlmGatewayClient::stream_chat(self, request).await
    }
}

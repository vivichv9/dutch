//! Unified LLM Gateway client for Dutch.
//!
//! The crate centralizes every model request, header resolution and retry
//! policy. Custom headers are merged in three layers (gateway, provider,
//! model), `env:` values are resolved before any HTTP request is sent, and
//! sensitive header values are redacted from `Debug`/`Display` output.

#![cfg_attr(test, allow(clippy::todo))]

mod chat;
mod client;
mod error;
mod headers;
mod model;

pub use chat::{
    AssistantMessage, ChatChoice, ChatMessage, ChatRequest, ChatResponse, ChatStream,
    ChatStreamEvent, CompactRequest, CompactResponse, EmbedRequest, EmbedResponse, Embedding,
    FunctionCall, FunctionChoice, FunctionDefinition, ToolCall, ToolChoice, ToolDefinition, Usage,
};
pub use client::LlmGatewayClient;
pub use dutch_config::ModelCatalogEntry;
pub use error::GatewayError;
pub use headers::{EnvLookupError, HeaderResolver, ResolvedHeaders};
pub use model::ModelCatalog;

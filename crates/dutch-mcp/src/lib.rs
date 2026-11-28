//! MCP client for Dutch: stdio, Streamable HTTP and SSE transports plus a
//! Trusted MCP Registry.
//!
//! The crate validates every server declaration against
//! `~/.config/dutch/mcp.toml` + `.dutch/mcp.toml` (local servers only after
//! Project Trust) before spawning processes or opening network connections.

#![cfg_attr(test, allow(clippy::todo))]

mod client;
mod command;
mod error;
mod registry;
mod rpc;
mod sse;
mod stdio;
mod streamable_http;
mod transport;

pub use client::{
    CLIENT_NAME, CallToolResult, InitializeResult, McpClient, McpTool, McpToolAnnotations,
    PROTOCOL_VERSION,
};
pub use error::McpError;
pub use registry::{
    McpHub, McpRegistry, McpServer, McpSource, McpToolBinding, RegistryEntry, TrustedMcpPolicy,
    mcp_tool_name,
};
pub use sse::SseTransport;
pub use stdio::StdioTransport;
pub use streamable_http::StreamableHttpTransport;
pub use transport::McpTransport;

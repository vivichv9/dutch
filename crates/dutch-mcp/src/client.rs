//! High-level MCP client: initialization, tool discovery and tool calls.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use dutch_protocol::{JsonRpcId, JsonRpcRequest, JsonRpcResponse};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::McpError;
use crate::transport::McpTransport;

/// MCP protocol version implemented by the client.
pub const PROTOCOL_VERSION: &str = "2025-11-25";

/// Client implementation name advertised during initialization.
pub const CLIENT_NAME: &str = "dutch";

/// Result of the `initialize` handshake.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InitializeResult {
    /// Protocol version selected by the server.
    #[serde(rename = "protocolVersion")]
    pub protocol_version: String,
    /// Server implementation name.
    pub server_name: String,
    /// Server implementation version.
    pub server_version: Option<String>,
    /// Server capabilities.
    pub capabilities: Value,
}

/// Tool annotations advertised by the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct McpToolAnnotations {
    /// Whether the tool only reads data.
    #[serde(default, rename = "readOnlyHint")]
    pub read_only_hint: Option<bool>,
}

/// One tool exposed by an MCP server.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct McpTool {
    /// Tool name on the server.
    pub name: String,
    /// Human-readable description.
    #[serde(default)]
    pub description: Option<String>,
    /// JSON schema of the arguments.
    #[serde(rename = "inputSchema")]
    pub input_schema: Value,
    /// Optional annotations.
    #[serde(default)]
    pub annotations: Option<McpToolAnnotations>,
}

impl McpTool {
    /// Whether the tool is annotated as read-only.
    #[must_use]
    pub fn is_read_only(&self) -> bool {
        self.annotations
            .is_some_and(|annotations| annotations.read_only_hint.unwrap_or(false))
    }
}

/// Result of `tools/call`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CallToolResult {
    /// Content blocks returned by the tool.
    pub content: Vec<Value>,
    /// Whether the tool reported an error.
    #[serde(default, rename = "isError")]
    pub is_error: bool,
    /// Optional structured result.
    #[serde(default, rename = "structuredContent")]
    pub structured_content: Option<Value>,
}

/// One connected MCP server.
pub struct McpClient {
    server_id: String,
    transport: Arc<dyn McpTransport>,
    next_id: AtomicU64,
    allowed_tools: Vec<String>,
    denied_tools: Vec<String>,
    initialized: AtomicBool,
}

impl std::fmt::Debug for McpClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("McpClient")
            .field("server_id", &self.server_id)
            .field("initialized", &self.initialized.load(Ordering::SeqCst))
            .finish_non_exhaustive()
    }
}

impl McpClient {
    /// Creates a client over the given transport.
    #[must_use]
    pub fn new(
        server_id: impl Into<String>,
        transport: Arc<dyn McpTransport>,
        allowed_tools: Vec<String>,
        denied_tools: Vec<String>,
    ) -> Self {
        Self {
            server_id: server_id.into(),
            transport,
            next_id: AtomicU64::new(1),
            allowed_tools,
            denied_tools,
            initialized: AtomicBool::new(false),
        }
    }

    /// Server identifier.
    #[must_use]
    pub fn server_id(&self) -> &str {
        &self.server_id
    }

    /// Performs the `initialize` handshake.
    ///
    /// # Errors
    ///
    /// Returns a protocol or transport error when the server rejects the
    /// handshake or the response is malformed.
    pub async fn initialize(&self) -> Result<InitializeResult, McpError> {
        let request = JsonRpcRequest::request(
            JsonRpcId::Number(self.next_id()),
            "initialize",
            Some(json!({
                "protocolVersion": PROTOCOL_VERSION,
                "capabilities": {},
                "clientInfo": {
                    "name": CLIENT_NAME,
                    "version": env!("CARGO_PKG_VERSION"),
                },
            })),
        );
        let response = self.request(request).await?;
        let raw: InitializeResultRaw =
            serde_json::from_value(response.result.ok_or_else(|| McpError::Protocol {
                server_id: self.server_id.clone(),
                message: "initialize response has no result".to_string(),
            })?)
            .map_err(|error| McpError::Protocol {
                server_id: self.server_id.clone(),
                message: format!("invalid initialize result: {error}"),
            })?;

        let notification = JsonRpcRequest::notification("notifications/initialized", None);
        self.transport.notify(&notification).await?;
        self.initialized.store(true, Ordering::SeqCst);

        Ok(InitializeResult {
            protocol_version: raw.protocol_version,
            server_name: raw.server_info.name,
            server_version: raw.server_info.version,
            capabilities: raw.capabilities,
        })
    }

    /// Lists all tools, following pagination cursors.
    ///
    /// # Errors
    ///
    /// Returns a protocol or transport error when discovery fails.
    pub async fn list_tools(&self) -> Result<Vec<McpTool>, McpError> {
        let mut tools = Vec::new();
        let mut cursor: Option<String> = None;
        loop {
            let params = cursor.as_ref().map(|value| json!({ "cursor": value }));
            let request =
                JsonRpcRequest::request(JsonRpcId::Number(self.next_id()), "tools/list", params);
            let response = self.request(request).await?;
            let page: ToolsListResult =
                serde_json::from_value(response.result.ok_or_else(|| McpError::Protocol {
                    server_id: self.server_id.clone(),
                    message: "tools/list response has no result".to_string(),
                })?)
                .map_err(|error| McpError::Protocol {
                    server_id: self.server_id.clone(),
                    message: format!("invalid tools/list result: {error}"),
                })?;

            let has_more = page
                .next_cursor
                .as_deref()
                .is_some_and(|value| !value.is_empty());
            tools.extend(page.tools);
            if has_more {
                cursor = page.next_cursor;
            } else {
                break;
            }
        }
        Ok(tools)
    }

    /// Calls a tool and returns its content.
    ///
    /// # Errors
    ///
    /// Returns [`McpError::ToolDenied`] when the tool is filtered out, or a
    /// protocol/transport error when the call fails. One transparent
    /// re-initialization is attempted when the server reports an expired
    /// session.
    pub async fn call_tool(
        &self,
        name: &str,
        arguments: Value,
    ) -> Result<CallToolResult, McpError> {
        self.check_tool_allowed(name)?;
        let request = JsonRpcRequest::request(
            JsonRpcId::Number(self.next_id()),
            "tools/call",
            Some(json!({ "name": name, "arguments": arguments })),
        );
        match self.request(request).await {
            Ok(response) => self.decode_call_result(response),
            Err(McpError::SessionExpired { .. }) => {
                self.initialize().await?;
                let retry = JsonRpcRequest::request(
                    JsonRpcId::Number(self.next_id()),
                    "tools/call",
                    Some(json!({ "name": name, "arguments": arguments })),
                );
                let response = self.request(retry).await?;
                self.decode_call_result(response)
            }
            Err(error) => Err(error),
        }
    }

    /// Whether the tool passes the server's allow/deny filters.
    ///
    /// # Errors
    ///
    /// Returns [`McpError::ToolDenied`] when the tool is filtered out.
    pub fn check_tool_allowed(&self, name: &str) -> Result<(), McpError> {
        let denied = self.denied_tools.iter().any(|tool| tool == name);
        let not_allowed =
            !self.allowed_tools.is_empty() && !self.allowed_tools.iter().any(|tool| tool == name);
        if denied || not_allowed {
            return Err(McpError::ToolDenied {
                tool: format!("mcp__{}__{name}", self.server_id),
            });
        }
        Ok(())
    }

    /// Closes the underlying transport.
    ///
    /// # Errors
    ///
    /// Returns a transport error when the shutdown handshake fails.
    pub async fn close(&self) -> Result<(), McpError> {
        self.transport.close().await
    }

    fn decode_call_result(&self, response: JsonRpcResponse) -> Result<CallToolResult, McpError> {
        let result = response.result.ok_or_else(|| McpError::Protocol {
            server_id: self.server_id.clone(),
            message: "tools/call response has no result".to_string(),
        })?;
        serde_json::from_value(result).map_err(|error| McpError::Protocol {
            server_id: self.server_id.clone(),
            message: format!("invalid tools/call result: {error}"),
        })
    }

    async fn request(&self, request: JsonRpcRequest) -> Result<JsonRpcResponse, McpError> {
        let response = self.transport.send(&request).await?;
        response.validate().map_err(|error| McpError::Protocol {
            server_id: self.server_id.clone(),
            message: error.to_string(),
        })?;
        if let Some(error) = response.error {
            if request.method == "tools/call" && error.code == -32602 {
                return Err(McpError::InvalidToolParams {
                    message: error.message,
                });
            }
            return Err(McpError::Protocol {
                server_id: self.server_id.clone(),
                message: format!("{} (code {})", error.message, error.code),
            });
        }
        Ok(response)
    }

    fn next_id(&self) -> i64 {
        let value = self.next_id.fetch_add(1, Ordering::SeqCst);
        i64::try_from(value).unwrap_or(i64::MAX)
    }
}

#[derive(Deserialize)]
struct InitializeResultRaw {
    #[serde(rename = "protocolVersion")]
    protocol_version: String,
    #[serde(default)]
    capabilities: Value,
    #[serde(rename = "serverInfo")]
    server_info: ServerInfo,
}

#[derive(Deserialize)]
struct ServerInfo {
    name: String,
    #[serde(default)]
    version: Option<String>,
}

#[derive(Deserialize)]
struct ToolsListResult {
    #[serde(default)]
    tools: Vec<McpTool>,
    #[serde(default, rename = "nextCursor")]
    next_cursor: Option<String>,
}

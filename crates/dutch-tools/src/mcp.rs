//! Adapter that exposes MCP tools through the unified `Tool` trait.

use async_trait::async_trait;
use dutch_mcp::McpToolBinding;
use dutch_policy::{ToolDescriptor, ToolKind};
use serde_json::Value;

use crate::{Tool, ToolContext, ToolError, ToolOutput, ToolSource};

/// An MCP tool bound to a connected server.
#[derive(Debug, Clone)]
pub struct McpToolAdapter {
    binding: McpToolBinding,
}

impl McpToolAdapter {
    /// Creates an adapter for a discovered tool.
    #[must_use]
    pub fn new(binding: McpToolBinding) -> Self {
        Self { binding }
    }

    /// Server id the tool belongs to.
    #[must_use]
    pub fn server_id(&self) -> &str {
        &self.binding.server_id
    }

    /// Underlying MCP tool metadata.
    #[must_use]
    pub fn tool(&self) -> &dutch_mcp::McpTool {
        &self.binding.tool
    }
}

#[async_trait]
impl Tool for McpToolAdapter {
    fn descriptor(&self) -> ToolDescriptor {
        let kind = if self.binding.tool.is_read_only() {
            ToolKind::Read
        } else {
            ToolKind::Execute
        };
        ToolDescriptor {
            name: self.binding.qualified_name(),
            kind,
            description: self.binding.tool.description.clone().unwrap_or_else(|| {
                format!(
                    "MCP tool `{}` on server `{}`",
                    self.binding.tool.name, self.binding.server_id
                )
            }),
            parameters: self.binding.tool.input_schema.clone(),
        }
    }

    fn source(&self) -> ToolSource {
        ToolSource::Mcp
    }

    async fn execute(
        &self,
        arguments: Value,
        _context: &ToolContext<'_>,
    ) -> Result<ToolOutput, ToolError> {
        let result = self
            .binding
            .client
            .call_tool(&self.binding.tool.name, arguments)
            .await
            .map_err(|error| match error {
                dutch_mcp::McpError::InvalidToolParams { message } => ToolError::InvalidArguments {
                    tool: self.binding.qualified_name(),
                    message,
                },
                other => ToolError::Mcp(other.to_string()),
            })?;
        let content = serde_json::to_value(&result.content).map_err(|error| {
            ToolError::Execution(format!("failed to encode MCP content: {error}"))
        })?;
        Ok(ToolOutput {
            content,
            is_error: result.is_error,
        })
    }
}

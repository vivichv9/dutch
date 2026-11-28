use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

use async_trait::async_trait;
use dutch_mcp::McpToolBinding;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use dutch_policy::ToolDescriptor;

use crate::tools::{
    ApplyPatchTool, GrepSearchTool, ListDirTool, LoadSkillTool, ReadFileTool, ShellExecTool,
};
use crate::{ToolContext, ToolError};

/// Result of a tool execution.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolOutput {
    /// JSON content returned to the model.
    pub content: Value,
    /// Whether the tool reported an error.
    pub is_error: bool,
}

/// Where a tool implementation comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolSource {
    /// Built-in filesystem or shell tool.
    Builtin,
    /// Tool exposed by a trusted MCP server.
    Mcp,
}

impl ToolSource {
    /// Stable label used in hooks and audit records.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Builtin => "builtin",
            Self::Mcp => "mcp",
        }
    }
}

/// A built-in or MCP tool.
#[async_trait]
pub trait Tool: Send + Sync {
    /// Tool metadata and JSON schema.
    fn descriptor(&self) -> ToolDescriptor;
    /// Where the tool comes from; MCP adapters override this.
    fn source(&self) -> ToolSource {
        ToolSource::Builtin
    }
    /// Executes the tool.
    ///
    /// # Errors
    ///
    /// Returns a structured error when arguments, sandbox policy or execution fail.
    async fn execute(
        &self,
        arguments: Value,
        context: &ToolContext<'_>,
    ) -> Result<ToolOutput, ToolError>;
}

/// Registry of available tools.
#[derive(Clone, Default)]
pub struct ToolRegistry {
    tools: BTreeMap<String, Arc<dyn Tool>>,
}

impl ToolRegistry {
    /// Creates an empty registry.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Creates a registry with all built-in tools.
    ///
    /// # Errors
    ///
    /// Returns an error if a built-in tool name is duplicated (a programming error).
    pub fn builtin() -> Result<Self, ToolError> {
        let mut registry = Self::new();
        registry.register(Arc::new(ReadFileTool))?;
        registry.register(Arc::new(ListDirTool))?;
        registry.register(Arc::new(GrepSearchTool))?;
        registry.register(Arc::new(ApplyPatchTool))?;
        registry.register(Arc::new(ShellExecTool))?;
        registry.register(Arc::new(LoadSkillTool))?;
        Ok(registry)
    }

    /// Registers a tool.
    ///
    /// # Errors
    ///
    /// Returns [`ToolError::DuplicateTool`] when the name is already taken.
    pub fn register(&mut self, tool: Arc<dyn Tool>) -> Result<(), ToolError> {
        let descriptor = tool.descriptor();
        if self.tools.contains_key(&descriptor.name) {
            return Err(ToolError::DuplicateTool(descriptor.name));
        }
        self.tools.insert(descriptor.name, tool);
        Ok(())
    }

    /// Registers tools discovered from trusted MCP servers.
    ///
    /// Names are prefixed with `mcp__<server_id>__<tool_name>`, so MCP tools
    /// share the permission, hook, guard and audit pipeline with built-ins.
    ///
    /// # Errors
    ///
    /// Returns [`ToolError::DuplicateTool`] when a qualified name is taken.
    pub fn register_mcp_tools(&mut self, bindings: Vec<McpToolBinding>) -> Result<(), ToolError> {
        for binding in bindings {
            self.register(Arc::new(crate::mcp::McpToolAdapter::new(binding)))?;
        }
        Ok(())
    }

    /// Returns a tool by name.
    #[must_use]
    pub fn get(&self, name: &str) -> Option<Arc<dyn Tool>> {
        self.tools.get(name).cloned()
    }

    /// All tool descriptors in deterministic order.
    #[must_use]
    pub fn descriptors(&self) -> Vec<ToolDescriptor> {
        self.tools.values().map(|tool| tool.descriptor()).collect()
    }

    /// Number of registered tools.
    #[must_use]
    pub fn len(&self) -> usize {
        self.tools.len()
    }

    /// Whether the registry is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.tools.is_empty()
    }
}

impl fmt::Debug for ToolRegistry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ToolRegistry")
            .field("tools", &self.tools.keys().collect::<Vec<_>>())
            .finish()
    }
}

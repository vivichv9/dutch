use std::path::PathBuf;

use dutch_audit::AuditError;
use dutch_policy::PolicyError;
use dutch_prompt_guard::GuardError;
use dutch_sandbox::SandboxError;
use thiserror::Error;

/// Errors produced by tools and the dispatcher.
#[derive(Debug, Error)]
pub enum ToolError {
    /// The requested tool is not registered.
    #[error("unknown tool: {0}")]
    UnknownTool(String),

    /// A tool with the same name is already registered.
    #[error("duplicate tool name: {0}")]
    DuplicateTool(String),

    /// Tool arguments are invalid.
    #[error("invalid arguments for {tool}: {message}")]
    InvalidArguments {
        /// Tool name.
        tool: String,
        /// Human-readable explanation.
        message: String,
    },

    /// A path is outside the workspace.
    #[error("path {path} is outside workspace root {workspace_root}")]
    PathOutsideWorkspace {
        /// Offending path.
        path: PathBuf,
        /// Canonical workspace root.
        workspace_root: PathBuf,
    },

    /// A path is protected by sandbox policy.
    #[error("path {path} is protected")]
    ProtectedPath {
        /// Offending path.
        path: PathBuf,
    },

    /// Sandbox backend error.
    #[error("sandbox error: {0}")]
    Sandbox(#[from] SandboxError),

    /// Policy/hook error.
    #[error("policy error: {0}")]
    Policy(#[from] PolicyError),

    /// Audit logger error.
    #[error("audit error: {0}")]
    Audit(#[from] AuditError),

    /// Prompt guard error.
    #[error("prompt guard error: {0}")]
    PromptGuard(#[from] GuardError),

    /// Prompt guard blocked the tool output.
    #[error("prompt guard blocked tool output: {reason}")]
    PromptGuardBlocked {
        /// Guard reason.
        reason: String,
    },

    /// MCP transport or protocol failure.
    #[error("MCP error: {0}")]
    Mcp(String),

    /// `PostToolUse` hook denied the call.
    #[error("post-tool hook denied the call: {reason} (rule {rule_id})")]
    PostHookDenied {
        /// Hook reason.
        reason: String,
        /// Hook rule.
        rule_id: String,
    },

    /// Tool execution failed.
    #[error("tool execution failed: {0}")]
    Execution(String),

    /// Filesystem error.
    #[error("I/O error at {path}: {source}")]
    Io {
        /// Path that caused the failure.
        path: PathBuf,
        /// Underlying I/O error.
        #[source]
        source: std::io::Error,
    },

    /// The operation exceeded its timeout.
    #[error("operation timed out after {timeout_ms} ms")]
    Timeout {
        /// Timeout in milliseconds.
        timeout_ms: u64,
    },

    /// The operation was cancelled.
    #[error("operation cancelled")]
    Cancelled,
}

impl ToolError {
    /// Whether another call with different arguments can address this error.
    #[must_use]
    pub fn is_correctable(&self) -> bool {
        use std::io::ErrorKind::{
            AlreadyExists, InvalidInput, IsADirectory, NotADirectory, NotFound, PermissionDenied,
        };
        match self {
            Self::Io { source, .. } | Self::Sandbox(SandboxError::Io { source, .. }) => matches!(
                source.kind(),
                AlreadyExists
                    | InvalidInput
                    | IsADirectory
                    | NotADirectory
                    | NotFound
                    | PermissionDenied
            ),
            Self::UnknownTool(_)
            | Self::InvalidArguments { .. }
            | Self::Execution(_)
            | Self::Timeout { .. }
            | Self::PathOutsideWorkspace { .. }
            | Self::ProtectedPath { .. }
            | Self::Sandbox(
                SandboxError::PathOutsideWorkspace { .. }
                | SandboxError::ProtectedPath { .. }
                | SandboxError::ReadOnly { .. },
            ) => true,
            _ => false,
        }
    }
}

//! Built-in tools and the unified `ToolDispatcher` for Dutch.
//!
//! Every built-in tool goes through the same permission matrix, `PreToolUse` hook
//! pipeline, sandbox backend, prompt guard and JSONL audit logger.

#![cfg_attr(test, allow(clippy::todo))]

mod context;
mod dispatcher;
mod error;
mod patch;
mod path;
mod registry;
mod tools;

pub use context::ToolContext;
pub use dispatcher::{DispatchOutcome, DispatcherConfig, ToolCallRequest, ToolDispatcher};
pub use dutch_policy::{ToolDescriptor, ToolKind};
pub use error::ToolError;
pub use registry::{Tool, ToolOutput, ToolRegistry};
pub use tools::{
    ApplyPatchTool, GrepSearchTool, ListDirTool, LoadSkillTool, ReadFileTool, ShellExecTool,
};

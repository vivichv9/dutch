//! Permission matrix and PreToolUse/PostToolUse hook pipeline for Dutch.
//!
//! The policy crate is intentionally independent of the tools themselves: it
//! only needs a tool descriptor (name, read/write/exec kind) and a hook context.

#![cfg_attr(test, allow(clippy::todo))]

mod error;
mod hooks;
mod policy;

pub use error::PolicyError;
pub use hooks::{CompiledHook, HookAction, HookContext, HookPipeline, HookVerdict, Matcher};
pub use policy::{PermissionDecision, PermissionPolicy, ToolDescriptor, ToolKind};

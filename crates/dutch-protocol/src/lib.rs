//! Strictly typed SQ/EQ protocol contracts and JSON-RPC 2.0 DTOs for Dutch.
//!
//! This crate intentionally has no filesystem, network or async-runtime
//! dependencies. It defines the data exchanged between the TUI/CLI frontends and
//! the core engine.

#![cfg_attr(test, allow(clippy::todo))]

mod error;
mod event;
mod ids;
mod jsonrpc;
mod runtime;
mod submission;

pub use error::ProtocolError;
pub use event::AgentEvent;
pub use ids::{AgentId, CallId, SessionId};
pub use jsonrpc::{JsonRpcError, JsonRpcId, JsonRpcRequest, JsonRpcResponse, JsonRpcVersion};
pub use runtime::{AgentRuntimeKind, ExecutionMode};
pub use submission::Submission;

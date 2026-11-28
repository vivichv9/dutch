//! Append-only JSONL audit logging with mandatory secret redaction.
//!
//! Every tool call is written to
//! `~/.local/share/dutch/audit/<date>_<session_id>.jsonl`. The logger applies a
//! [`RedactionFilter`] to `args_redacted` before writing, so callers cannot
//! accidentally persist API keys, bearer tokens or sensitive headers.

#![cfg_attr(test, allow(clippy::todo))]

mod clock;
mod error;
mod logger;
mod redaction;

pub use error::AuditError;
pub use logger::{AuditEvent, AuditLogger};
pub use redaction::RedactionFilter;

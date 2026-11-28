//! Interactive terminal UI for the Dutch coding agent.
//!
//! The state machine and renderer are pure and tested with ratatui's
//! `TestBackend`; terminal I/O is isolated in [`TuiTerminal`].

#![cfg_attr(test, allow(clippy::todo))]

mod app;
mod commands;
mod error;
mod markdown;
mod model;
mod terminal;
mod tool_output;

pub use app::TuiApp;
pub use commands::{SLASH_COMMANDS, SlashCommand, complete_slash_commands};
pub use error::TuiError;
pub use markdown::{render_diff, render_markdown};
pub use model::{
    ApprovalRequest, ChatLine, Completion, CompletionKind, DiffView, LineKind, MemoryStatus,
    ModelOption, SessionStatus, SubagentNode, TuiAction, TuiEvent,
};
pub use terminal::{TuiTerminal, install_panic_hook, poll_event};

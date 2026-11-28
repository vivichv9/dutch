//! Command-line surface of Dutch.

use clap::{Parser, Subcommand, ValueEnum};
use dutch_protocol::{AgentRuntimeKind, ExecutionMode};

/// Runtime selector.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum CliRuntime {
    /// One agent and one model.
    Single,
    /// Task DAG orchestrator.
    Orchestrator,
}

impl From<CliRuntime> for AgentRuntimeKind {
    fn from(value: CliRuntime) -> Self {
        match value {
            CliRuntime::Single => Self::Single,
            CliRuntime::Orchestrator => Self::Orchestrator,
        }
    }
}

/// Permission mode selector.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum CliMode {
    /// Reads automatic, writes/exec require approval.
    Normal,
    /// Read-only planning.
    Plan,
    /// Auto-approve inside the sandbox.
    Auto,
}

impl From<CliMode> for ExecutionMode {
    fn from(value: CliMode) -> Self {
        match value {
            CliMode::Normal => Self::Normal,
            CliMode::Plan => Self::Plan,
            CliMode::Auto => Self::Auto,
        }
    }
}

/// Dutch CLI.
#[derive(Debug, Parser)]
#[command(name = "dutch", version, about = "Terminal coding agent")]
pub struct Cli {
    /// Select the execution runtime.
    #[arg(long, value_enum, conflicts_with = "orchestrator")]
    pub runtime: Option<CliRuntime>,

    /// Alias for `--runtime orchestrator`.
    #[arg(long, conflicts_with = "runtime")]
    pub orchestrator: bool,

    /// Select the permission mode.
    #[arg(long, value_enum, conflicts_with = "dangerously_skip_permissions")]
    pub mode: Option<CliMode>,

    /// Enable Skip Permission mode (cannot be set from project config).
    #[arg(long, conflicts_with = "mode")]
    pub dangerously_skip_permissions: bool,

    /// Override the model id from the gateway catalog.
    #[arg(long)]
    pub model: Option<String>,

    /// Trust the current project before starting.
    #[arg(long)]
    pub trust: bool,

    /// Optional subcommand.
    #[command(subcommand)]
    pub command: Option<Command>,
}

impl Cli {
    /// Runtime explicitly selected on the command line.
    #[must_use]
    pub fn runtime(&self) -> Option<AgentRuntimeKind> {
        if self.orchestrator {
            Some(AgentRuntimeKind::Orchestrator)
        } else {
            self.runtime.map(Into::into)
        }
    }

    /// Permission mode explicitly selected on the command line.
    #[must_use]
    pub fn mode(&self) -> Option<ExecutionMode> {
        if self.dangerously_skip_permissions {
            Some(ExecutionMode::SkipPermission)
        } else {
            self.mode.map(Into::into)
        }
    }
}

/// Dutch subcommands.
#[derive(Debug, Subcommand)]
pub enum Command {
    /// Run one prompt headlessly and print the result.
    Exec {
        /// Print a JSON document instead of plain text.
        #[arg(long)]
        json: bool,

        /// Prompt for the agent.
        prompt: String,
    },
}

use serde::{Deserialize, Serialize};

/// Runtime selected at process start.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentRuntimeKind {
    /// One agent and one model, similar to Codex CLI.
    #[default]
    Single,
    /// A task DAG planner that delegates to subagents.
    Orchestrator,
}

impl AgentRuntimeKind {
    /// Returns the canonical lowercase name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Single => "single",
            Self::Orchestrator => "orchestrator",
        }
    }
}

/// Permission mode of a session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionMode {
    /// Reads are automatic, writes and shell require approval.
    #[default]
    Normal,
    /// Read-only planning mode: writes and exec are hard-denied.
    Plan,
    /// Auto-approve inside the workspace sandbox.
    Auto,
    /// Explicit opt-in mode without approvals.
    SkipPermission,
}

impl ExecutionMode {
    /// Returns the canonical lowercase name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::Plan => "plan",
            Self::Auto => "auto",
            Self::SkipPermission => "skip_permission",
        }
    }

    /// Whether this mode is read-only.
    #[must_use]
    pub const fn is_read_only(self) -> bool {
        matches!(self, Self::Plan)
    }

    /// Whether this mode requires an explicit CLI/TUI opt-in.
    #[must_use]
    pub const fn requires_explicit_opt_in(self) -> bool {
        matches!(self, Self::SkipPermission)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runtime_serializes_in_snake_case() {
        assert_eq!(
            serde_json::to_string(&AgentRuntimeKind::Orchestrator).expect("serialize"),
            "\"orchestrator\""
        );
    }

    #[test]
    fn execution_mode_serializes_in_snake_case() {
        assert_eq!(
            serde_json::to_string(&ExecutionMode::SkipPermission).expect("serialize"),
            "\"skip_permission\""
        );
    }

    #[test]
    fn plan_is_read_only() {
        assert!(ExecutionMode::Plan.is_read_only());
        assert!(!ExecutionMode::Auto.is_read_only());
    }
}

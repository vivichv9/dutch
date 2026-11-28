use dutch_protocol::ExecutionMode;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Side effect class of a tool.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolKind {
    /// Read-only tool.
    Read,
    /// Tool that modifies files.
    Write,
    /// Tool that executes commands or external processes.
    Execute,
}

/// Minimal tool metadata needed by the permission matrix.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolDescriptor {
    /// Tool name.
    pub name: String,
    /// Side effect class.
    pub kind: ToolKind,
    /// Human-readable description.
    pub description: String,
    /// JSON schema of the arguments.
    pub parameters: Value,
}

/// Decision of the permission matrix.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PermissionDecision {
    /// The call may proceed.
    Allow,
    /// The call is denied.
    Deny {
        /// Human-readable reason.
        reason: String,
    },
    /// The user must approve the call.
    Ask {
        /// Warning shown to the user.
        prompt_warning: String,
    },
}

/// Permission matrix for the four execution modes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PermissionPolicy {
    mode: ExecutionMode,
}

impl PermissionPolicy {
    /// Creates a policy for an execution mode.
    #[must_use]
    pub const fn new(mode: ExecutionMode) -> Self {
        Self { mode }
    }

    /// Configured mode.
    #[must_use]
    pub const fn mode(&self) -> ExecutionMode {
        self.mode
    }

    /// Applies the permission matrix to a tool descriptor.
    #[must_use]
    pub fn decide(&self, tool: &ToolDescriptor) -> PermissionDecision {
        match self.mode {
            ExecutionMode::Normal => match tool.kind {
                ToolKind::Read => PermissionDecision::Allow,
                ToolKind::Write => PermissionDecision::Ask {
                    prompt_warning: format!("Tool `{}` wants to modify the workspace.", tool.name),
                },
                ToolKind::Execute => PermissionDecision::Ask {
                    prompt_warning: format!("Tool `{}` wants to execute a command.", tool.name),
                },
            },
            ExecutionMode::Plan => match tool.kind {
                ToolKind::Read => PermissionDecision::Allow,
                ToolKind::Write | ToolKind::Execute => PermissionDecision::Deny {
                    reason: format!("Tool `{}` is not allowed in plan mode.", tool.name),
                },
            },
            ExecutionMode::Auto | ExecutionMode::SkipPermission => PermissionDecision::Allow,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn tool(kind: ToolKind) -> ToolDescriptor {
        ToolDescriptor {
            name: "test_tool".to_string(),
            kind,
            description: "test".to_string(),
            parameters: json!({}),
        }
    }

    #[test]
    fn normal_mode_allows_reads_and_asks_for_side_effects() {
        let policy = PermissionPolicy::new(ExecutionMode::Normal);
        assert_eq!(
            policy.decide(&tool(ToolKind::Read)),
            PermissionDecision::Allow
        );
        assert!(matches!(
            policy.decide(&tool(ToolKind::Write)),
            PermissionDecision::Ask { .. }
        ));
        assert!(matches!(
            policy.decide(&tool(ToolKind::Execute)),
            PermissionDecision::Ask { .. }
        ));
    }

    #[test]
    fn plan_mode_denies_all_side_effects() {
        let policy = PermissionPolicy::new(ExecutionMode::Plan);
        assert_eq!(
            policy.decide(&tool(ToolKind::Read)),
            PermissionDecision::Allow
        );
        assert!(matches!(
            policy.decide(&tool(ToolKind::Write)),
            PermissionDecision::Deny { .. }
        ));
        assert!(matches!(
            policy.decide(&tool(ToolKind::Execute)),
            PermissionDecision::Deny { .. }
        ));
    }

    #[test]
    fn auto_and_skip_modes_allow_everything() {
        for mode in [ExecutionMode::Auto, ExecutionMode::SkipPermission] {
            let policy = PermissionPolicy::new(mode);
            for kind in [ToolKind::Read, ToolKind::Write, ToolKind::Execute] {
                assert_eq!(policy.decide(&tool(kind)), PermissionDecision::Allow);
            }
        }
    }
}

use std::path::Path;

use dutch_protocol::{AgentId, CallId, ExecutionMode};
use dutch_sandbox::{SandboxBackend, SandboxProfile};
use dutch_skills::SkillLoader;

/// Per-call tool execution context.
pub struct ToolContext<'a> {
    /// Canonical workspace root.
    pub workspace_root: &'a Path,
    /// Permission mode.
    pub mode: ExecutionMode,
    /// Agent that requested the call.
    pub agent_id: Option<AgentId>,
    /// Tool call identifier.
    pub call_id: CallId,
    /// Sandbox profile for writes/exec.
    pub sandbox_profile: SandboxProfile,
    /// Sandbox backend.
    pub sandbox: &'a dyn SandboxBackend,
    /// Optional skill loader for `load_skill`.
    pub skills: Option<&'a SkillLoader>,
}

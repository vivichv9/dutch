//! UI state model: status, transcript, approvals, diffs and actions.

use crossterm::event::{KeyEvent, MouseEvent};
use dutch_protocol::{AgentEvent, AgentRuntimeKind, CallId, ExecutionMode};
use serde_json::Value;

/// Vector memory status shown in the status bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemoryStatus {
    /// Vector memory disabled.
    Off,
    /// Local `LanceDB` adapter.
    LanceDb,
    /// Remote Qdrant adapter.
    Qdrant,
}

impl MemoryStatus {
    /// Short label for the status bar.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::LanceDb => "LanceDB",
            Self::Qdrant => "Qdrant",
        }
    }
}

/// Session status rendered in the bottom bar.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionStatus {
    /// Active runtime.
    pub runtime: AgentRuntimeKind,
    /// Selected model.
    pub model: String,
    /// Permission mode.
    pub mode: ExecutionMode,
    /// Tokens currently used.
    pub context_used_tokens: usize,
    /// Context window of the model.
    pub context_window_tokens: usize,
    /// Vector memory status.
    pub memory: MemoryStatus,
}

impl SessionStatus {
    /// Context fill percentage, clamped to `0..=100`.
    #[must_use]
    pub fn context_percent(&self) -> u16 {
        if self.context_window_tokens == 0 {
            return 0;
        }
        let percent = self.context_used_tokens.saturating_mul(100) / self.context_window_tokens;
        u16::try_from(percent).unwrap_or(100).min(100)
    }

    /// Human-readable runtime label.
    #[must_use]
    pub const fn runtime_label(&self) -> &'static str {
        match self.runtime {
            AgentRuntimeKind::Single => "Single",
            AgentRuntimeKind::Orchestrator => "Orchestrator",
        }
    }

    /// Human-readable mode label.
    #[must_use]
    pub const fn mode_label(&self) -> &'static str {
        match self.mode {
            ExecutionMode::Normal => "Normal",
            ExecutionMode::Plan => "Plan",
            ExecutionMode::Auto => "Auto",
            ExecutionMode::SkipPermission => "Skip",
        }
    }
}

/// One node of the subagent tree.
#[derive(Debug, Clone, PartialEq)]
pub struct SubagentNode {
    /// Stable node id.
    pub id: String,
    /// Model assigned by the router.
    pub model: String,
    /// Status label (`queued`, `running`, `done`, `error`).
    pub status: String,
    /// Nested children.
    pub children: Vec<SubagentNode>,
}

/// Unified diff rendered inline before approval.
#[derive(Debug, Clone, PartialEq)]
pub struct DiffView {
    /// File path.
    pub path: String,
    /// Diff lines (including `@@` hunks).
    pub hunks: Vec<String>,
}

impl DiffView {
    /// Extracts a diff from an `apply_patch` payload.
    #[must_use]
    pub fn from_patch(patch_text: &str) -> Self {
        let mut path = String::new();
        let mut hunks = Vec::new();
        for line in patch_text.lines() {
            if let Some(rest) = line.strip_prefix("*** Update File: ") {
                path = rest.trim().to_string();
                hunks.clear();
            } else if let Some(rest) = line.strip_prefix("*** Add File: ") {
                path = rest.trim().to_string();
                hunks.clear();
            } else if let Some(rest) = line.strip_prefix("*** Delete File: ") {
                path = rest.trim().to_string();
                hunks.clear();
            } else if line.starts_with("@@")
                || line.starts_with('+')
                || line.starts_with('-')
                || line.starts_with(' ')
            {
                hunks.push(line.to_string());
            }
        }
        if path.is_empty() {
            path = "(patch)".to_string();
        }
        Self { path, hunks }
    }
}

/// Pending tool approval.
#[derive(Debug, Clone, PartialEq)]
pub struct ApprovalRequest {
    /// Tool call identifier.
    pub call_id: CallId,
    /// Tool name.
    pub tool: String,
    /// Tool arguments.
    pub arguments: Value,
    /// Warning shown to the user.
    pub prompt_warning: String,
    /// Optional inline diff.
    pub diff: Option<DiffView>,
}

/// One transcript entry.
#[derive(Debug, Clone, PartialEq)]
pub struct ChatLine {
    /// Text content.
    pub text: String,
    /// Entry kind.
    pub kind: LineKind,
}

/// Transcript entry kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineKind {
    /// User prompt.
    User,
    /// Assistant response (rendered as Markdown).
    Assistant,
    /// Tool activity.
    Tool,
    /// Tool output sub-block line.
    ToolOutput,
    /// Tool output truncation notice.
    ToolSummary,
    /// System notice.
    System,
    /// Error message.
    Error,
}

/// One model exposed for the `/model` command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelOption {
    /// Stable model id, e.g. `gateway/coder-pro`.
    pub id: String,
    /// Short description shown in the completion list.
    pub description: String,
}

impl ModelOption {
    /// Whether `prefix` matches the id or any `/`-separated segment of it.
    #[must_use]
    pub fn matches_prefix(&self, prefix: &str) -> bool {
        if prefix.is_empty() {
            return true;
        }
        let prefix = prefix.to_ascii_lowercase();
        let id = self.id.to_ascii_lowercase();
        id.starts_with(&prefix) || id.split('/').any(|segment| segment.starts_with(&prefix))
    }
}

/// Origin of a completion item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompletionKind {
    /// Slash command name.
    Command,
    /// `/model` argument.
    Model,
}

/// One item in the completion list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Completion {
    /// Full input after accepting the completion.
    pub replacement: String,
    /// Primary label (command name or model id).
    pub label: String,
    /// Secondary hint (command argument signature).
    pub hint: String,
    /// Description shown after the label.
    pub description: String,
    /// Completion origin.
    pub kind: CompletionKind,
    /// Whether `Enter` submits immediately after accepting.
    pub submit_on_enter: bool,
}

/// Events fed into the TUI.
#[derive(Debug, Clone, PartialEq)]
pub enum TuiEvent {
    /// A key press.
    Key(KeyEvent),
    /// Terminal mouse input, including trackpad scroll gestures.
    Mouse(MouseEvent),
    /// Pasted text.
    Paste(String),
    /// Event from the agent core.
    Core(AgentEvent),
    /// Status bar update.
    Status(SessionStatus),
    /// Approval request.
    Approval(ApprovalRequest),
    /// Subagent tree update.
    Subagents(Vec<SubagentNode>),
    /// Estimated token count of the active engine context.
    ContextUsage(usize),
    /// Manual compaction completed with estimated context sizes.
    CompactionFinished {
        /// Estimated tokens before compaction.
        before: usize,
        /// Estimated tokens after compaction.
        after: usize,
    },
    /// Informational notice.
    Notice(String),
    /// Inline diff update.
    Diff(DiffView),
}

/// Actions requested by the TUI.
#[derive(Debug, Clone, PartialEq)]
pub enum TuiAction {
    /// Submit a user prompt.
    Submit(String),
    /// Answer an approval overlay.
    Approve {
        /// Tool call identifier.
        call_id: CallId,
        /// Whether the call is approved.
        approved: bool,
    },
    /// Show current context and cumulative session usage.
    ShowUsage,
    /// Force context compaction.
    Compact,
    /// Change permission mode.
    SetMode(ExecutionMode),
    /// Change model.
    SetModel(String),
    /// Show the task DAG.
    ShowDag,
    /// Show MCP servers.
    ShowMcp,
    /// Show skills.
    ShowSkills,
    /// Show AGENTS.md layers.
    ShowAgentsMd,
    /// Show audit log path.
    ShowAudit,
    /// Quit the TUI.
    Quit,
}

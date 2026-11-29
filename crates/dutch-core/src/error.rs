use dutch_gateway::GatewayError;
use dutch_memory::MemoryError;
use dutch_tools::ToolError;
use thiserror::Error;

/// Errors produced by the turn engine and subagent pool.
#[derive(Debug, Error)]
pub enum CoreError {
    /// LLM gateway failure.
    #[error("gateway error: {0}")]
    Gateway(#[from] GatewayError),

    /// Context compaction failure.
    #[error("memory error: {0}")]
    Memory(#[from] MemoryError),

    /// Tool dispatch failure.
    #[error("tool error: {0}")]
    Tool(#[from] ToolError),

    /// The operation was cancelled through a `CancellationToken`.
    #[error("operation cancelled")]
    Cancelled,

    /// The agent exceeded its turn limit.
    #[error("maximum number of turns ({max_turns}) exceeded")]
    MaxTurnsExceeded {
        /// Configured limit.
        max_turns: usize,
    },

    /// Repeated tool requests and results indicate a stalled conversation.
    #[error(
        "stopped after the same sequence of tool calls and results repeated three times (cycle length: {period} model turns)"
    )]
    NoProgress {
        /// Number of model turns in the repeating sequence.
        period: usize,
    },

    /// The agent exceeded its token budget.
    #[error("token budget ({token_budget}) exceeded")]
    TokenBudgetExceeded {
        /// Configured budget.
        token_budget: usize,
    },

    /// The subagent nesting limit was reached.
    #[error("maximum recursion depth ({max_recursion_depth}) exceeded")]
    RecursionDepthExceeded {
        /// Configured limit.
        max_recursion_depth: usize,
    },

    /// A subagent tried to raise its permission mode above the parent.
    #[error("permission escalation: parent mode {parent}, requested {requested}")]
    PermissionEscalation {
        /// Parent permission mode.
        parent: String,
        /// Requested permission mode.
        requested: String,
    },

    /// A tool call needs interactive approval.
    #[error("tool call `{tool}` ({call_id}) requires user approval")]
    ApprovalRequired {
        /// Tool name.
        tool: String,
        /// Tool call identifier.
        call_id: String,
    },

    /// The model returned an invalid response.
    #[error("invalid model response: {0}")]
    InvalidModelResponse(String),

    /// Tool arguments were not valid JSON.
    #[error("invalid tool arguments for `{tool}`: {message}")]
    InvalidToolArguments {
        /// Tool name.
        tool: String,
        /// Parser explanation.
        message: String,
    },
}

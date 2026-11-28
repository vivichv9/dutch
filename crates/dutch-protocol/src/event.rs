use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{AgentId, AgentRuntimeKind, CallId, ExecutionMode, SessionId};

/// Event emitted by the agent core through the event queue.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AgentEvent {
    /// The session has started.
    SessionStarted {
        /// Session identifier.
        session_id: SessionId,
        /// Selected runtime.
        runtime: AgentRuntimeKind,
        /// Selected permission mode.
        mode: ExecutionMode,
    },
    /// A delta of the assistant message.
    AgentMessageDelta {
        /// Agent that produced the delta.
        agent_id: AgentId,
        /// Text delta.
        delta: String,
    },
    /// A tool call has started.
    ToolCallStarted {
        /// Agent that requested the call.
        agent_id: AgentId,
        /// Call identifier.
        call_id: CallId,
        /// Tool name.
        tool: String,
        /// Tool arguments.
        arguments: Value,
    },
    /// A tool call has finished.
    ToolCallFinished {
        /// Agent that requested the call.
        agent_id: AgentId,
        /// Call identifier.
        call_id: CallId,
        /// Tool output.
        output: Value,
    },
    /// A tool call needs interactive approval.
    ApprovalRequested {
        /// Agent that requested the call.
        agent_id: AgentId,
        /// Call identifier.
        call_id: CallId,
        /// Tool name.
        tool: String,
        /// Tool arguments.
        arguments: Value,
        /// Warning shown to the user.
        prompt_warning: String,
    },
    /// The agent finished its turn.
    TurnCompleted {
        /// Agent that finished.
        agent_id: AgentId,
    },
    /// An error occurred.
    Error {
        /// Agent that produced the error, if known.
        agent_id: Option<AgentId>,
        /// Human-readable error message.
        message: String,
    },
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn tool_call_started_roundtrips() {
        let event = AgentEvent::ToolCallStarted {
            agent_id: AgentId::new(),
            call_id: CallId::parse("call_42").expect("valid id"),
            tool: "read_file".to_string(),
            arguments: json!({"path": "README.md"}),
        };
        let json = serde_json::to_string(&event).expect("serialize");
        let decoded: AgentEvent = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(decoded, event);
    }

    #[test]
    fn error_event_allows_unknown_agent() {
        let event = AgentEvent::Error {
            agent_id: None,
            message: "boom".to_string(),
        };
        let json = serde_json::to_string(&event).expect("serialize");
        assert!(json.contains("\"agent_id\":null"));
    }
}

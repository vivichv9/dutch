use serde::{Deserialize, Serialize};

use crate::CallId;

/// Item sent from the frontend to the agent core through the submission queue.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Submission {
    /// A new user message.
    UserTurn {
        /// User text.
        text: String,
    },
    /// Interrupt the current turn.
    Interrupt,
    /// Stop the session.
    Shutdown,
    /// Approve or reject a pending tool call.
    Approval {
        /// Identifier of the pending call.
        call_id: CallId,
        /// Whether the call is approved.
        approved: bool,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_turn_serializes_with_type_tag() {
        let submission = Submission::UserTurn {
            text: "hello".to_string(),
        };
        let json = serde_json::to_string(&submission).expect("serialize");
        assert_eq!(json, r#"{"type":"user_turn","text":"hello"}"#);
    }

    #[test]
    fn approval_roundtrips() {
        let submission = Submission::Approval {
            call_id: CallId::parse("call_1").expect("valid id"),
            approved: true,
        };
        let json = serde_json::to_string(&submission).expect("serialize");
        let decoded: Submission = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(decoded, submission);
    }
}

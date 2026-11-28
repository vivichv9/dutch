//! Prompt-injection guard middleware for Dutch.
//!
//! The MVP implementation is intentionally a pass-through: it is wired into the
//! tool dispatcher today so a real detector can be added later without changing
//! the core engine.

#![cfg_attr(test, allow(clippy::todo))]

use async_trait::async_trait;
use thiserror::Error;

/// Origin of untrusted content inspected by the guard.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrustOrigin {
    /// Output produced by a built-in or MCP tool.
    ToolOutput {
        /// Tool name.
        tool_name: String,
        /// `builtin` or `mcp`.
        tool_source: String,
    },
    /// Direct user input.
    UserInput,
    /// System/instruction content.
    System,
}

/// Context passed before prompt assembly.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptGuardContext {
    /// Session identifier.
    pub session_id: String,
    /// Agent identifier.
    pub agent_id: String,
    /// Prompt text that will be sent to the model.
    pub prompt: String,
}

/// Verdict returned by the guard.
#[derive(Debug, Clone, PartialEq)]
pub enum GuardVerdict {
    /// Pass the content unchanged.
    Pass,
    /// Attach a risk annotation.
    AnnotateRisk {
        /// Risk score.
        score: f32,
        /// Human-readable reason.
        reason: String,
    },
    /// Replace the content with a sanitized version.
    Quarantine {
        /// Sanitized payload.
        sanitized: String,
    },
    /// Block the call and escalate.
    BlockAndEscalate {
        /// Human-readable reason.
        reason: String,
    },
}

/// Errors produced by a guard implementation.
#[derive(Debug, Error)]
pub enum GuardError {
    /// Inspection failed.
    #[error("prompt guard inspection failed: {message}")]
    Inspection {
        /// Human-readable explanation.
        message: String,
    },
}

/// Prompt guard middleware.
#[async_trait]
pub trait PromptGuardMiddleware: Send + Sync {
    /// Stable guard identifier.
    fn id(&self) -> &'static str;

    /// Inspects tool output before it is added to the model context.
    ///
    /// # Errors
    ///
    /// Implementations may return [`GuardError::Inspection`] on internal failure.
    async fn inspect_tool_output(
        &self,
        origin: &TrustOrigin,
        payload: &str,
    ) -> Result<GuardVerdict, GuardError>;

    /// Inspects the assembled prompt before it is sent to the model.
    ///
    /// # Errors
    ///
    /// Implementations may return [`GuardError::Inspection`] on internal failure.
    async fn inspect_pre_prompt(
        &self,
        context: &PromptGuardContext,
    ) -> Result<GuardVerdict, GuardError>;
}

/// MVP pass-through guard: always returns [`GuardVerdict::Pass`].
#[derive(Debug, Clone, Copy, Default)]
pub struct PassThroughGuard;

impl PassThroughGuard {
    /// Creates a pass-through guard.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

#[async_trait]
impl PromptGuardMiddleware for PassThroughGuard {
    fn id(&self) -> &'static str {
        "pass_through_mvp"
    }

    async fn inspect_tool_output(
        &self,
        _origin: &TrustOrigin,
        _payload: &str,
    ) -> Result<GuardVerdict, GuardError> {
        Ok(GuardVerdict::Pass)
    }

    async fn inspect_pre_prompt(
        &self,
        _context: &PromptGuardContext,
    ) -> Result<GuardVerdict, GuardError> {
        Ok(GuardVerdict::Pass)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn pass_through_guard_always_passes() {
        let guard = PassThroughGuard::new();
        assert_eq!(guard.id(), "pass_through_mvp");

        let origin = TrustOrigin::ToolOutput {
            tool_name: "read_file".to_string(),
            tool_source: "builtin".to_string(),
        };
        assert_eq!(
            guard
                .inspect_tool_output(&origin, "untrusted text")
                .await
                .expect("inspect tool output"),
            GuardVerdict::Pass
        );

        let context = PromptGuardContext {
            session_id: "ses_1".to_string(),
            agent_id: "agt_1".to_string(),
            prompt: "untrusted prompt".to_string(),
        };
        assert_eq!(
            guard
                .inspect_pre_prompt(&context)
                .await
                .expect("inspect prompt"),
            GuardVerdict::Pass
        );
    }
}

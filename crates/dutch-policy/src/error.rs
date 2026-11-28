use thiserror::Error;

/// Errors produced while compiling or running policy hooks.
#[derive(Debug, Error)]
pub enum PolicyError {
    /// A hook matcher could not be compiled.
    #[error("invalid matcher for hook {rule_id:?}: {message}")]
    InvalidMatcher {
        /// Rule that owns the matcher.
        rule_id: String,
        /// Human-readable explanation.
        message: String,
    },

    /// A hook context could not be serialized to JSON.
    #[error("failed to serialize hook context for {rule_id:?}: {source}")]
    Encode {
        /// Rule that owns the hook.
        rule_id: String,
        /// Serde JSON error.
        #[source]
        source: serde_json::Error,
    },
}

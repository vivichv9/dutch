use thiserror::Error;

/// Errors produced while validating protocol values.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ProtocolError {
    /// A call id must be 1..=128 ASCII graphic characters.
    #[error("invalid call id {0:?}: expected 1..=128 ASCII graphic characters")]
    InvalidCallId(String),

    /// A JSON-RPC response must contain exactly one of `result` or `error`.
    #[error("invalid JSON-RPC response: exactly one of `result` or `error` must be set")]
    InvalidResponse,
}

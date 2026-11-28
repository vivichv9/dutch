use std::path::PathBuf;

use dutch_gateway::GatewayError;
use thiserror::Error;

/// Errors produced by context compaction and vector memory adapters.
#[derive(Debug, Error)]
pub enum MemoryError {
    /// Invalid configuration.
    #[error("invalid memory configuration: {0}")]
    Config(String),

    /// LLM gateway failure.
    #[error("gateway error: {0}")]
    Gateway(#[from] GatewayError),

    /// Filesystem failure.
    #[error("I/O error at {path}: {source}")]
    Io {
        /// Path that caused the failure.
        path: PathBuf,
        /// Underlying error.
        #[source]
        source: std::io::Error,
    },

    /// JSON serialization failure.
    #[error("serialization error: {0}")]
    Serialize(#[from] serde_json::Error),

    /// Invalid request input.
    #[error("invalid memory input: {0}")]
    InvalidInput(String),

    /// Vector backend failure.
    #[error("vector backend error: {0}")]
    Backend(String),

    /// Vector memory is disabled.
    #[error("vector memory is disabled")]
    Disabled,

    /// Embedding gateway was not provided.
    #[error("embedding gateway is not configured")]
    EmbeddingsUnavailable,

    /// Embedding dimension changed between records.
    #[error("embedding dimension mismatch: expected {expected}, got {actual}")]
    EmbeddingDimension {
        /// Expected dimension.
        expected: usize,
        /// Actual dimension.
        actual: usize,
    },

    /// Environment variable referenced by configuration is missing.
    #[error("environment variable `{name}` is not set")]
    EnvVarMissing {
        /// Variable name.
        name: String,
    },
}

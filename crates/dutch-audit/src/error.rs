use std::path::PathBuf;

use thiserror::Error;

/// Errors produced by the audit logger and redaction filter.
#[derive(Debug, Error)]
pub enum AuditError {
    /// The user home directory could not be determined.
    #[error("home directory not found")]
    HomeDirNotFound,

    /// The audit directory could not be created.
    #[error("failed to create audit directory {path}: {source}")]
    CreateDir {
        /// Audit directory.
        path: PathBuf,
        /// Underlying I/O error.
        #[source]
        source: std::io::Error,
    },

    /// The audit file could not be opened.
    #[error("failed to open audit log {path}: {source}")]
    Open {
        /// Audit file.
        path: PathBuf,
        /// Underlying I/O error.
        #[source]
        source: std::io::Error,
    },

    /// The audit file could not be written.
    #[error("failed to write audit log {path}: {source}")]
    Write {
        /// Audit file.
        path: PathBuf,
        /// Underlying I/O error.
        #[source]
        source: std::io::Error,
    },

    /// An audit event could not be serialized.
    #[error("failed to serialize audit event: {source}")]
    Serialize {
        /// Serde JSON error.
        #[source]
        source: serde_json::Error,
    },

    /// A custom redaction pattern is invalid.
    #[error("invalid redaction pattern {pattern:?}: {message}")]
    InvalidPattern {
        /// Pattern text.
        pattern: String,
        /// Regex error.
        message: String,
    },
}

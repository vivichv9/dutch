use std::path::PathBuf;

use thiserror::Error;

/// Errors produced by sandbox backends.
#[derive(Debug, Error)]
pub enum SandboxError {
    /// The current platform has no sandbox backend yet.
    #[error("sandbox backend is not supported on {platform}")]
    UnsupportedPlatform {
        /// Platform name.
        platform: String,
    },

    /// A path is outside the workspace root.
    #[error("path {path} is outside workspace root {workspace_root}")]
    PathOutsideWorkspace {
        /// Offending path.
        path: PathBuf,
        /// Canonical workspace root.
        workspace_root: PathBuf,
    },

    /// A path is protected by the sandbox policy.
    #[error("path {path} is a protected sandbox path")]
    ProtectedPath {
        /// Offending path.
        path: PathBuf,
    },

    /// A write was requested in a read-only profile.
    #[error("path {path} cannot be written in the read-only sandbox profile")]
    ReadOnly {
        /// Offending path.
        path: PathBuf,
    },

    /// A filesystem operation failed.
    #[error("sandbox I/O error at {path}: {source}")]
    Io {
        /// Path that caused the failure.
        path: PathBuf,
        /// Underlying I/O error.
        #[source]
        source: std::io::Error,
    },
}

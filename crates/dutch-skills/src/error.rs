use std::path::PathBuf;

use thiserror::Error;

use crate::SkillId;

/// Errors produced while loading project instructions and skills.
#[derive(Debug, Error)]
pub enum SkillsError {
    /// A filesystem operation failed.
    #[error("failed to read {path}: {source}")]
    Io {
        /// Path that caused the failure.
        path: PathBuf,
        /// Underlying I/O error.
        #[source]
        source: std::io::Error,
    },

    /// A `SKILL.md` file is malformed.
    #[error("invalid skill file {path}: {message}")]
    InvalidSkill {
        /// Path of the malformed skill.
        path: PathBuf,
        /// Human-readable explanation.
        message: String,
    },

    /// A skill id is empty, too long or contains forbidden characters.
    #[error("invalid skill id {0:?}")]
    InvalidSkillId(String),

    /// The requested skill id is not registered.
    #[error("skill not found: {0}")]
    SkillNotFound(SkillId),

    /// The current directory is not inside the provided repository root.
    #[error("current directory is outside the repository root: {cwd}")]
    CwdOutsideRepo {
        /// Canonical current directory.
        cwd: PathBuf,
    },
}

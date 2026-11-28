use std::path::PathBuf;

use thiserror::Error;

/// Errors produced while loading or validating configuration.
#[derive(Debug, Error)]
pub enum ConfigError {
    /// The user home directory could not be determined.
    #[error("home directory not found")]
    HomeDirNotFound,

    /// A filesystem operation failed.
    #[error("failed to read {path}: {source}")]
    Io {
        /// Path that caused the failure.
        path: PathBuf,
        /// Underlying I/O error.
        #[source]
        source: std::io::Error,
    },

    /// A TOML file could not be parsed into the expected shape.
    #[error("failed to parse {path}: {source}")]
    Parse {
        /// Path of the malformed file.
        path: PathBuf,
        /// Underlying TOML error.
        #[source]
        source: toml::de::Error,
    },

    /// A local project config attempted to weaken the security policy.
    #[error("security policy violation in {path}: {message}")]
    Policy {
        /// Path of the offending local config.
        path: PathBuf,
        /// Human-readable policy explanation.
        message: String,
    },

    /// A configuration field has an invalid value.
    #[error("invalid configuration field {field}: {message}")]
    InvalidField {
        /// Dotted field name.
        field: &'static str,
        /// Human-readable explanation.
        message: String,
    },

    /// A configuration file has an invalid structure.
    #[error("invalid configuration in {path}: {message}")]
    InvalidValue {
        /// Path of the offending file.
        path: PathBuf,
        /// Human-readable explanation.
        message: String,
    },
}

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use directories::UserDirs;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{AuditError, RedactionFilter, clock::now_utc};

/// One JSONL audit record.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AuditEvent {
    /// UTC timestamp; filled by the logger when empty.
    #[serde(default)]
    pub ts_utc: String,
    /// Session identifier.
    #[serde(default)]
    pub session_id: String,
    /// `single` or `orchestrator`.
    #[serde(default)]
    pub runtime: String,
    /// Agent identifier.
    #[serde(default)]
    pub agent_id: String,
    /// Parent agent identifier.
    #[serde(default)]
    pub parent_agent_id: Option<String>,
    /// Model identifier.
    #[serde(default)]
    pub model_id: Option<String>,
    /// Turn number.
    #[serde(default)]
    pub turn_id: Option<u64>,
    /// Tool call identifier.
    #[serde(default)]
    pub tool_call_id: String,
    /// Permission mode.
    #[serde(default)]
    pub mode: String,
    /// `builtin` or `mcp`.
    #[serde(default)]
    pub tool_source: String,
    /// Tool name.
    #[serde(default)]
    pub tool_name: String,
    /// Redacted arguments.
    #[serde(default)]
    pub args_redacted: Value,
    /// Hook verdict label.
    #[serde(default)]
    pub hook_verdict: String,
    /// Sandbox profile label.
    #[serde(default)]
    pub sandbox_profile: String,
    /// Duration in milliseconds.
    #[serde(default)]
    pub duration_ms: u64,
    /// `ok`, `denied`, `needs_approval` or `error: ...`.
    #[serde(default)]
    pub exit_status: String,
}

/// Thread-safe append-only JSONL logger.
#[derive(Debug)]
pub struct AuditLogger {
    file: Mutex<File>,
    path: PathBuf,
    redaction: RedactionFilter,
}

impl AuditLogger {
    /// Opens (or creates) an audit log in the given directory.
    ///
    /// # Errors
    ///
    /// Returns an error if the directory or file cannot be created/opened.
    pub fn new(
        audit_dir: impl AsRef<Path>,
        session_id: &str,
        redaction: RedactionFilter,
    ) -> Result<Self, AuditError> {
        let audit_dir = audit_dir.as_ref();
        fs::create_dir_all(audit_dir).map_err(|source| AuditError::CreateDir {
            path: audit_dir.to_path_buf(),
            source,
        })?;

        let date = now_utc().date;
        let session = sanitize_session_id(session_id);
        let path = audit_dir.join(format!("{date}_{session}.jsonl"));
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .map_err(|source| AuditError::Open {
                path: path.clone(),
                source,
            })?;

        Ok(Self {
            file: Mutex::new(file),
            path,
            redaction,
        })
    }

    /// Opens the default audit log under `~/.local/share/dutch/audit`.
    ///
    /// # Errors
    ///
    /// Returns an error if the home directory is unavailable or the log cannot
    /// be opened.
    pub fn open_default(session_id: &str, redaction: RedactionFilter) -> Result<Self, AuditError> {
        let user_dirs = UserDirs::new().ok_or(AuditError::HomeDirNotFound)?;
        Self::new(
            user_dirs.home_dir().join(".local/share/dutch/audit"),
            session_id,
            redaction,
        )
    }

    /// Path of the underlying JSONL file.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Appends one redacted event to the JSONL file.
    ///
    /// # Errors
    ///
    /// Returns an error if serialization or the append-only write fails.
    pub fn log(&self, event: &AuditEvent) -> Result<(), AuditError> {
        let mut event = event.clone();
        event.ts_utc = now_utc().rfc3339;
        event.args_redacted = self.redaction.redact_value(&event.args_redacted);

        let mut line =
            serde_json::to_vec(&event).map_err(|source| AuditError::Serialize { source })?;
        line.push(b'\n');

        let mut file = self.file.lock().map_err(|_| AuditError::Write {
            path: self.path.clone(),
            source: std::io::Error::other("audit log mutex poisoned"),
        })?;
        file.write_all(&line).map_err(|source| AuditError::Write {
            path: self.path.clone(),
            source,
        })?;
        file.flush().map_err(|source| AuditError::Write {
            path: self.path.clone(),
            source,
        })
    }
}

fn sanitize_session_id(session_id: &str) -> String {
    let sanitized: String = session_id
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || character == '-' || character == '_' {
                character
            } else {
                '_'
            }
        })
        .collect();
    if sanitized.is_empty() {
        "session".to_string()
    } else {
        sanitized
    }
}

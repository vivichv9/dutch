use std::path::Path;

use crate::{SandboxError, SandboxProfile};

/// A command wrapped by a sandbox backend.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SandboxedCommand {
    /// Program to execute (for example `/usr/bin/sandbox-exec`).
    pub program: String,
    /// Arguments for the program.
    pub args: Vec<String>,
}

/// Platform-independent sandbox contract.
pub trait SandboxBackend: Send + Sync {
    /// Backend name.
    fn name(&self) -> &'static str;

    /// Wraps a command for the requested profile.
    ///
    /// # Errors
    ///
    /// Returns an error when the platform is unsupported, the workspace cannot
    /// be canonicalized, or the profile cannot be generated.
    fn wrap_command(
        &self,
        profile: SandboxProfile,
        workspace_root: &Path,
        program: &str,
        args: &[String],
    ) -> Result<SandboxedCommand, SandboxError>;

    /// Checks whether a path may be written under the profile.
    ///
    /// # Errors
    ///
    /// Returns an error when the path is outside the workspace, protected, or
    /// the profile is read-only.
    fn check_write_path(
        &self,
        profile: SandboxProfile,
        workspace_root: &Path,
        path: &Path,
    ) -> Result<(), SandboxError>;
}

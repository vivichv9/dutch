#[cfg(target_os = "macos")]
use std::fs;
use std::path::{Path, PathBuf};

use crate::{SandboxBackend, SandboxError, SandboxProfile, SandboxedCommand};

/// macOS Seatbelt sandbox based on `/usr/bin/sandbox-exec`.
#[derive(Debug, Clone)]
pub struct MacOsSeatbeltSandbox {
    home_dir: PathBuf,
}

#[cfg(target_os = "macos")]
impl MacOsSeatbeltSandbox {
    /// Creates a sandbox using the current user's home directory.
    ///
    /// # Errors
    ///
    /// Returns [`SandboxError::UnsupportedPlatform`] if the home directory
    /// cannot be determined.
    pub fn new() -> Result<Self, SandboxError> {
        let user_dirs = directories::UserDirs::new().ok_or(SandboxError::UnsupportedPlatform {
            platform: "unknown-home".to_string(),
        })?;
        Ok(Self {
            home_dir: canonicalize(user_dirs.home_dir())?,
        })
    }

    /// Creates a sandbox with an explicit home directory (useful for tests).
    #[must_use]
    pub fn with_home_dir(home_dir: impl Into<PathBuf>) -> Self {
        let home_dir = home_dir.into();
        let home_dir = fs::canonicalize(&home_dir).unwrap_or(home_dir);
        Self { home_dir }
    }

    /// Configured home directory.
    #[must_use]
    pub fn home_dir(&self) -> &Path {
        &self.home_dir
    }

    fn workspace(workspace_root: &Path) -> Result<PathBuf, SandboxError> {
        canonicalize(workspace_root)
    }

    fn profile(&self, profile: SandboxProfile, workspace: &Path) -> String {
        let workspace_str = quote_path(workspace);
        let git_hooks = quote_path(&workspace.join(".git/hooks"));
        let ssh = quote_path(&self.home_dir.join(".ssh"));
        let config = quote_path(&self.home_dir.join(".config/dutch"));

        let mut result = String::from(
            "(version 1)\n\
             (deny default)\n\
             (allow process-exec)\n\
             (allow process-fork)\n\
             (allow sysctl-read)\n\
             (allow mach-lookup)\n\
             (allow file-read*)\n",
        );

        if profile == SandboxProfile::WorkspaceWrite {
            result.push_str("(allow file-write* (subpath ");
            result.push_str(&workspace_str);
            result.push_str("))\n");
            result.push_str("(allow file-write* (literal \"/dev/null\"))\n");
            result.push_str("(allow file-write* (literal \"/dev/tty\"))\n");
            result.push_str("(deny file-write* (subpath ");
            result.push_str(&git_hooks);
            result.push_str("))\n");
            result.push_str("(deny file-write* (subpath ");
            result.push_str(&ssh);
            result.push_str("))\n");
            result.push_str("(deny file-write* (subpath ");
            result.push_str(&config);
            result.push_str("))\n");
        }

        result.push_str("(deny network*)\n");
        result
    }

    fn is_protected(&self, workspace: &Path, path: &Path) -> bool {
        let git_hooks = workspace.join(".git/hooks");
        if path == git_hooks || path.starts_with(&git_hooks) {
            return true;
        }

        let ssh = self.home_dir.join(".ssh");
        if path == ssh || path.starts_with(&ssh) {
            return true;
        }

        let config = self.home_dir.join(".config/dutch");
        path == config || path.starts_with(&config)
    }
}

#[cfg(target_os = "macos")]
impl SandboxBackend for MacOsSeatbeltSandbox {
    fn name(&self) -> &'static str {
        "macos_seatbelt"
    }

    fn wrap_command(
        &self,
        profile: SandboxProfile,
        workspace_root: &Path,
        program: &str,
        args: &[String],
    ) -> Result<SandboxedCommand, SandboxError> {
        if profile == SandboxProfile::Unrestricted {
            return Ok(SandboxedCommand {
                program: program.to_string(),
                args: args.to_vec(),
            });
        }

        let workspace = Self::workspace(workspace_root)?;
        let profile = self.profile(profile, &workspace);
        let mut wrapped_args = vec!["-p".to_string(), profile, program.to_string()];
        wrapped_args.extend(args.iter().cloned());

        Ok(SandboxedCommand {
            program: "/usr/bin/sandbox-exec".to_string(),
            args: wrapped_args,
        })
    }

    fn check_write_path(
        &self,
        profile: SandboxProfile,
        workspace_root: &Path,
        path: &Path,
    ) -> Result<(), SandboxError> {
        if profile == SandboxProfile::Unrestricted {
            return Ok(());
        }

        let workspace = Self::workspace(workspace_root)?;
        let resolved = resolve_path(path)?;

        if self.is_protected(&workspace, &resolved) {
            return Err(SandboxError::ProtectedPath { path: resolved });
        }
        if profile == SandboxProfile::ReadOnly {
            return Err(SandboxError::ReadOnly { path: resolved });
        }
        if !resolved.starts_with(&workspace) {
            return Err(SandboxError::PathOutsideWorkspace {
                path: resolved,
                workspace_root: workspace,
            });
        }
        Ok(())
    }
}

#[cfg(not(target_os = "macos"))]
impl MacOsSeatbeltSandbox {
    /// Returns an unsupported-platform error on non-macOS targets.
    ///
    /// # Errors
    ///
    /// Always returns [`SandboxError::UnsupportedPlatform`].
    pub fn new() -> Result<Self, SandboxError> {
        Err(unsupported_platform())
    }

    /// Creates an inert sandbox handle for tests and type-checking.
    #[must_use]
    pub fn with_home_dir(_home_dir: impl Into<PathBuf>) -> Self {
        Self
    }

    /// Configured home directory (empty on unsupported platforms).
    #[must_use]
    pub fn home_dir(&self) -> &Path {
        Path::new("")
    }
}

#[cfg(not(target_os = "macos"))]
impl SandboxBackend for MacOsSeatbeltSandbox {
    fn name(&self) -> &'static str {
        "macos_seatbelt_unsupported"
    }

    fn wrap_command(
        &self,
        _profile: SandboxProfile,
        _workspace_root: &Path,
        _program: &str,
        _args: &[String],
    ) -> Result<SandboxedCommand, SandboxError> {
        Err(unsupported_platform())
    }

    fn check_write_path(
        &self,
        _profile: SandboxProfile,
        _workspace_root: &Path,
        _path: &Path,
    ) -> Result<(), SandboxError> {
        Err(unsupported_platform())
    }
}

#[cfg(not(target_os = "macos"))]
fn unsupported_platform() -> SandboxError {
    SandboxError::UnsupportedPlatform {
        platform: std::env::consts::OS.to_string(),
    }
}

#[cfg(target_os = "macos")]
fn canonicalize(path: &Path) -> Result<PathBuf, SandboxError> {
    fs::canonicalize(path).map_err(|source| SandboxError::Io {
        path: path.to_path_buf(),
        source,
    })
}

#[cfg(target_os = "macos")]
fn resolve_path(path: &Path) -> Result<PathBuf, SandboxError> {
    if path.exists() {
        return canonicalize(path);
    }

    let parent = path
        .parent()
        .ok_or_else(|| SandboxError::PathOutsideWorkspace {
            path: path.to_path_buf(),
            workspace_root: PathBuf::new(),
        })?;
    let parent = canonicalize(parent)?;
    let file_name = path
        .file_name()
        .ok_or_else(|| SandboxError::PathOutsideWorkspace {
            path: path.to_path_buf(),
            workspace_root: PathBuf::new(),
        })?;
    Ok(parent.join(file_name))
}

#[cfg(target_os = "macos")]
fn quote_path(path: &Path) -> String {
    let text = path.display().to_string();
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

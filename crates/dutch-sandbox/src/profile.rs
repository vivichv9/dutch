use std::fmt;

/// Sandbox profile applied to a command or write operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SandboxProfile {
    /// Read-only: no filesystem writes and no network.
    ReadOnly,
    /// Writes are limited to the workspace root; network is denied.
    WorkspaceWrite,
    /// No sandboxing (used only for explicitly trusted operations).
    Unrestricted,
}

impl SandboxProfile {
    /// Canonical lowercase name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ReadOnly => "read_only",
            Self::WorkspaceWrite => "workspace_write",
            Self::Unrestricted => "unrestricted",
        }
    }
}

impl fmt::Display for SandboxProfile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

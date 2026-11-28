//! Command resolution shared by the stdio transport and the registry.

use std::fs;
use std::path::{Path, PathBuf};

/// Resolves a configured stdio command to a canonical executable path.
///
/// Absolute paths are used as-is, paths with a directory component are
/// resolved against the workspace root, and bare names are looked up in
/// `PATH`.
#[must_use]
pub(crate) fn resolve_command(command: &str, workspace_root: &Path) -> Option<PathBuf> {
    let candidate = Path::new(command);
    let resolved = if candidate.is_absolute() {
        candidate.to_path_buf()
    } else if candidate.components().count() > 1 {
        workspace_root.join(candidate)
    } else {
        find_in_path(command)?
    };
    let canonical = fs::canonicalize(resolved).ok()?;
    canonical.is_file().then_some(canonical)
}

fn find_in_path(program: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join(program))
        .find(|candidate| candidate.is_file())
}

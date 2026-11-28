use std::fs;
use std::path::{Path, PathBuf};

use crate::ToolError;

pub fn canonicalize(path: &Path) -> Result<PathBuf, ToolError> {
    fs::canonicalize(path).map_err(|source| ToolError::Io {
        path: path.to_path_buf(),
        source,
    })
}

pub fn resolve_workspace_path(workspace_root: &Path, path: &str) -> Result<PathBuf, ToolError> {
    let workspace_root = canonicalize(workspace_root)?;
    let candidate = if Path::new(path).is_absolute() {
        PathBuf::from(path)
    } else {
        workspace_root.join(path)
    };

    let resolved = if candidate.exists() {
        canonicalize(&candidate)?
    } else {
        let parent = candidate
            .parent()
            .ok_or_else(|| ToolError::PathOutsideWorkspace {
                path: candidate.clone(),
                workspace_root: workspace_root.clone(),
            })?;
        let parent = canonicalize(parent)?;
        let file_name = candidate
            .file_name()
            .ok_or_else(|| ToolError::PathOutsideWorkspace {
                path: candidate.clone(),
                workspace_root: workspace_root.clone(),
            })?;
        parent.join(file_name)
    };

    if !resolved.starts_with(&workspace_root) {
        return Err(ToolError::PathOutsideWorkspace {
            path: resolved,
            workspace_root,
        });
    }
    Ok(resolved)
}

pub fn display_path(workspace_root: &Path, path: &Path) -> String {
    let workspace_root =
        fs::canonicalize(workspace_root).unwrap_or_else(|_| workspace_root.to_path_buf());
    path.strip_prefix(workspace_root).map_or_else(
        |_| path.display().to_string(),
        |relative| relative.display().to_string(),
    )
}

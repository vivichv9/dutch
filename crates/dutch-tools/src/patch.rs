use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use dutch_sandbox::{SandboxBackend, SandboxProfile};

use crate::ToolError;
use crate::path::resolve_workspace_path;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PatchOperation {
    Add {
        path: PathBuf,
        content: String,
    },
    Update {
        path: PathBuf,
        hunks: Vec<PatchHunk>,
    },
    Delete {
        path: PathBuf,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatchHunk {
    pub old_lines: Vec<String>,
    pub new_lines: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PatchAction {
    Added,
    Updated,
    Deleted,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PatchResult {
    pub path: PathBuf,
    pub action: PatchAction,
}

pub fn parse_patch(text: &str) -> Result<Vec<PatchOperation>, ToolError> {
    let lines: Vec<&str> = text.lines().collect();
    let mut index = 0;
    while index < lines.len() && lines[index].trim().is_empty() {
        index += 1;
    }
    if index >= lines.len() || lines[index].trim() != "*** Begin Patch" {
        return Err(ToolError::Execution(
            "patch must start with '*** Begin Patch'".to_string(),
        ));
    }
    index += 1;

    let mut operations = Vec::new();
    while index < lines.len() {
        let line = lines[index].trim_end();
        if line.trim() == "*** End Patch" {
            return Ok(operations);
        }

        if let Some(path) = line.strip_prefix("*** Add File: ") {
            let (operation, next) = parse_add_file(&lines, index, PathBuf::from(path.trim()))?;
            operations.push(operation);
            index = next;
            continue;
        }

        if let Some(path) = line.strip_prefix("*** Delete File: ") {
            operations.push(PatchOperation::Delete {
                path: PathBuf::from(path.trim()),
            });
            index += 1;
            continue;
        }

        if let Some(path) = line.strip_prefix("*** Update File: ") {
            let (operation, next) = parse_update_file(&lines, index, PathBuf::from(path.trim()))?;
            operations.push(operation);
            index = next;
            continue;
        }

        return Err(ToolError::Execution(format!(
            "unexpected patch line: {line}"
        )));
    }

    Err(ToolError::Execution(
        "patch must end with '*** End Patch'".to_string(),
    ))
}

fn parse_add_file(
    lines: &[&str],
    mut index: usize,
    path: PathBuf,
) -> Result<(PatchOperation, usize), ToolError> {
    index += 1;
    let mut content = String::new();
    while index < lines.len() {
        let next = lines[index];
        if next.starts_with("*** ") {
            break;
        }
        if let Some(text) = next.strip_prefix('+') {
            content.push_str(text);
            content.push('\n');
        } else if next.trim().is_empty() {
            content.push('\n');
        } else {
            return Err(ToolError::Execution(format!(
                "invalid add-file line: {next}"
            )));
        }
        index += 1;
    }
    Ok((PatchOperation::Add { path, content }, index))
}

fn parse_update_file(
    lines: &[&str],
    mut index: usize,
    path: PathBuf,
) -> Result<(PatchOperation, usize), ToolError> {
    index += 1;
    let mut hunks = Vec::new();
    let mut current: Option<PatchHunk> = None;
    while index < lines.len() {
        let next = lines[index];
        if next.starts_with("*** ") {
            break;
        }
        if next.starts_with("@@") {
            if let Some(hunk) = current.take() {
                hunks.push(hunk);
            }
            current = Some(PatchHunk {
                old_lines: Vec::new(),
                new_lines: Vec::new(),
            });
            index += 1;
            continue;
        }
        if next.starts_with('\\') {
            index += 1;
            continue;
        }

        let Some(hunk) = current.as_mut() else {
            return Err(ToolError::Execution(format!(
                "patch line outside hunk: {next}"
            )));
        };
        if let Some(text) = next.strip_prefix(' ') {
            hunk.old_lines.push(text.to_string());
            hunk.new_lines.push(text.to_string());
        } else if let Some(text) = next.strip_prefix('-') {
            hunk.old_lines.push(text.to_string());
        } else if let Some(text) = next.strip_prefix('+') {
            hunk.new_lines.push(text.to_string());
        } else if next.trim().is_empty() {
            hunk.old_lines.push(String::new());
            hunk.new_lines.push(String::new());
        } else {
            return Err(ToolError::Execution(format!("invalid patch line: {next}")));
        }
        index += 1;
    }
    if let Some(hunk) = current.take() {
        hunks.push(hunk);
    }
    if hunks.is_empty() {
        return Err(ToolError::Execution(format!(
            "update patch has no hunks for {}",
            path.display()
        )));
    }
    Ok((PatchOperation::Update { path, hunks }, index))
}

pub fn apply_patch(
    workspace_root: &Path,
    operations: &[PatchOperation],
    sandbox: &dyn SandboxBackend,
    profile: SandboxProfile,
) -> Result<Vec<PatchResult>, ToolError> {
    let mut results = Vec::with_capacity(operations.len());

    for operation in operations {
        match operation {
            PatchOperation::Add { path, content } => {
                let resolved = resolve_workspace_path(workspace_root, &path.to_string_lossy())?;
                sandbox.check_write_path(profile, workspace_root, &resolved)?;
                if resolved.exists() {
                    return Err(ToolError::Execution(format!(
                        "cannot add existing file: {}",
                        resolved.display()
                    )));
                }
                fs::write(&resolved, content).map_err(|source| ToolError::Io {
                    path: resolved.clone(),
                    source,
                })?;
                results.push(PatchResult {
                    path: resolved,
                    action: PatchAction::Added,
                });
            }
            PatchOperation::Update { path, hunks } => {
                let resolved = resolve_workspace_path(workspace_root, &path.to_string_lossy())?;
                sandbox.check_write_path(profile, workspace_root, &resolved)?;
                let content = fs::read_to_string(&resolved).map_err(|source| ToolError::Io {
                    path: resolved.clone(),
                    source,
                })?;
                let updated = apply_hunks(&content, hunks, &resolved)?;
                fs::write(&resolved, updated).map_err(|source| ToolError::Io {
                    path: resolved.clone(),
                    source,
                })?;
                results.push(PatchResult {
                    path: resolved,
                    action: PatchAction::Updated,
                });
            }
            PatchOperation::Delete { path } => {
                let resolved = resolve_workspace_path(workspace_root, &path.to_string_lossy())?;
                sandbox.check_write_path(profile, workspace_root, &resolved)?;
                if !resolved.is_file() {
                    return Err(ToolError::Execution(format!(
                        "cannot delete non-file: {}",
                        resolved.display()
                    )));
                }
                fs::remove_file(&resolved).map_err(|source| ToolError::Io {
                    path: resolved.clone(),
                    source,
                })?;
                results.push(PatchResult {
                    path: resolved,
                    action: PatchAction::Deleted,
                });
            }
        }
    }

    Ok(results)
}

fn apply_hunks(content: &str, hunks: &[PatchHunk], path: &Path) -> Result<String, ToolError> {
    let had_trailing_newline = content.ends_with('\n');
    let mut lines: Vec<String> = content.lines().map(ToOwned::to_owned).collect();

    for hunk in hunks {
        let Some(position) = find_subsequence(&lines, &hunk.old_lines) else {
            return Err(ToolError::Execution(format!(
                "patch hunk not found in {}",
                path.display()
            )));
        };
        lines.splice(
            position..position + hunk.old_lines.len(),
            hunk.new_lines.iter().cloned(),
        );
    }

    let mut result = lines.join("\n");
    if had_trailing_newline && !result.is_empty() {
        result.push('\n');
    }
    Ok(result)
}

fn find_subsequence(haystack: &[String], needle: &[String]) -> Option<usize> {
    if needle.is_empty() {
        return Some(0);
    }
    if needle.len() > haystack.len() {
        return None;
    }
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

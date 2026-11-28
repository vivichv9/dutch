use std::fs;

use async_trait::async_trait;
use dutch_policy::{ToolDescriptor, ToolKind};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::path::{display_path, resolve_workspace_path};
use crate::{Tool, ToolContext, ToolError, ToolOutput};

/// Lists files and directories inside the workspace.
pub struct ListDirTool;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Args {
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    recursive: bool,
    #[serde(default)]
    max_entries: Option<usize>,
}

#[async_trait]
impl Tool for ListDirTool {
    fn descriptor(&self) -> ToolDescriptor {
        ToolDescriptor {
            name: "list_dir".to_string(),
            kind: ToolKind::Read,
            description: "List files and directories inside the workspace.".to_string(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "path": {"type": "string"},
                    "recursive": {"type": "boolean"},
                    "max_entries": {"type": "integer"}
                }
            }),
        }
    }

    async fn execute(
        &self,
        arguments: Value,
        context: &ToolContext<'_>,
    ) -> Result<ToolOutput, ToolError> {
        let args: Args =
            serde_json::from_value(arguments).map_err(|error| ToolError::InvalidArguments {
                tool: "list_dir".to_string(),
                message: error.to_string(),
            })?;
        let path =
            resolve_workspace_path(context.workspace_root, args.path.as_deref().unwrap_or("."))?;
        let metadata = fs::metadata(&path).map_err(|source| ToolError::Io {
            path: path.clone(),
            source,
        })?;
        if !metadata.is_dir() {
            return Err(ToolError::Execution(format!(
                "not a directory: {}",
                path.display()
            )));
        }

        let max_entries = args.max_entries.unwrap_or(1_000).min(10_000);
        let mut entries = Vec::new();
        if args.recursive {
            for entry in walkdir::WalkDir::new(&path).sort_by_file_name() {
                let entry = entry.map_err(|error| ToolError::Execution(error.to_string()))?;
                if entry.path() == path {
                    continue;
                }
                if entries.len() >= max_entries {
                    break;
                }
                entries.push(entry.path().to_path_buf());
            }
        } else {
            for entry in fs::read_dir(&path).map_err(|source| ToolError::Io {
                path: path.clone(),
                source,
            })? {
                let entry = entry.map_err(|source| ToolError::Io {
                    path: path.clone(),
                    source,
                })?;
                if entries.len() >= max_entries {
                    break;
                }
                entries.push(entry.path());
            }
            entries.sort();
        }

        let mut result = Vec::with_capacity(entries.len());
        for entry_path in entries {
            let metadata = fs::metadata(&entry_path).map_err(|source| ToolError::Io {
                path: entry_path.clone(),
                source,
            })?;
            result.push(json!({
                "name": entry_path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or(""),
                "path": display_path(context.workspace_root, &entry_path),
                "is_dir": metadata.is_dir()
            }));
        }

        Ok(ToolOutput {
            content: Value::Array(result),
            is_error: false,
        })
    }
}

use async_trait::async_trait;
use dutch_policy::{ToolDescriptor, ToolKind};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::path::resolve_workspace_path;
use crate::{Tool, ToolContext, ToolError, ToolOutput};

/// Reads a UTF-8 file from the workspace.
pub struct ReadFileTool;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Args {
    path: String,
    #[serde(default)]
    offset: Option<usize>,
    #[serde(default)]
    limit: Option<usize>,
}

#[async_trait]
impl Tool for ReadFileTool {
    fn descriptor(&self) -> ToolDescriptor {
        ToolDescriptor {
            name: "read_file".to_string(),
            kind: ToolKind::Read,
            description: "Read a UTF-8 file inside the workspace.".to_string(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "path": {"type": "string"},
                    "offset": {"type": "integer"},
                    "limit": {"type": "integer"}
                },
                "required": ["path"]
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
                tool: "read_file".to_string(),
                message: error.to_string(),
            })?;
        let path = resolve_workspace_path(context.workspace_root, &args.path)?;
        let file_content =
            tokio::fs::read_to_string(&path)
                .await
                .map_err(|source| ToolError::Io {
                    path: path.clone(),
                    source,
                })?;

        let lines: Vec<&str> = file_content.lines().collect();
        let start = args.offset.unwrap_or(0);
        let limit = args.limit.unwrap_or(usize::MAX);
        let selected: Vec<&str> = lines.iter().skip(start).take(limit).copied().collect();

        Ok(ToolOutput {
            content: Value::String(selected.join("\n")),
            is_error: false,
        })
    }
}

use async_trait::async_trait;
use dutch_policy::{ToolDescriptor, ToolKind};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::patch::{apply_patch, parse_patch};
use crate::{Tool, ToolContext, ToolError, ToolOutput};

/// Applies an `*** Begin Patch`-style patch inside the workspace.
pub struct ApplyPatchTool;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Args {
    patch: String,
}

#[async_trait]
impl Tool for ApplyPatchTool {
    fn descriptor(&self) -> ToolDescriptor {
        ToolDescriptor {
            name: "apply_patch".to_string(),
            kind: ToolKind::Write,
            description: "Apply an add/update/delete patch inside the workspace.".to_string(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "patch": {"type": "string"}
                },
                "required": ["patch"]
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
                tool: "apply_patch".to_string(),
                message: error.to_string(),
            })?;
        let operations = parse_patch(&args.patch)?;
        let results = apply_patch(
            context.workspace_root,
            &operations,
            context.sandbox,
            context.sandbox_profile,
        )?;
        let result_value = serde_json::to_value(results).map_err(|error| {
            ToolError::Execution(format!("failed to encode patch result: {error}"))
        })?;
        Ok(ToolOutput {
            content: result_value,
            is_error: false,
        })
    }
}

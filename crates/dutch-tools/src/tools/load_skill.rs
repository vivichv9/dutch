use async_trait::async_trait;
use dutch_policy::{ToolDescriptor, ToolKind};
use dutch_skills::SkillId;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{Tool, ToolContext, ToolError, ToolOutput};

/// Loads the full body of a registered skill.
pub struct LoadSkillTool;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Args {
    id: String,
}

#[async_trait]
impl Tool for LoadSkillTool {
    fn descriptor(&self) -> ToolDescriptor {
        ToolDescriptor {
            name: "load_skill".to_string(),
            kind: ToolKind::Read,
            description: "Load the full body of a skill by id.".to_string(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "id": {"type": "string"}
                },
                "required": ["id"]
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
                tool: "load_skill".to_string(),
                message: error.to_string(),
            })?;
        let loader = context
            .skills
            .ok_or_else(|| ToolError::Execution("skills are not available".to_string()))?;
        let id = SkillId::parse(args.id).map_err(|error| ToolError::InvalidArguments {
            tool: "load_skill".to_string(),
            message: error.to_string(),
        })?;
        let skill = loader
            .load_full_body(&id)
            .map_err(|error| ToolError::Execution(error.to_string()))?;

        Ok(ToolOutput {
            content: Value::String(skill.body),
            is_error: false,
        })
    }
}

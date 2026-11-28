use std::fs::File;
use std::io::{BufRead, BufReader};

use async_trait::async_trait;
use dutch_policy::{ToolDescriptor, ToolKind};
use regex::RegexBuilder;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::path::{display_path, resolve_workspace_path};
use crate::{Tool, ToolContext, ToolError, ToolOutput};

/// Searches file contents with a regular expression, respecting ignore files.
pub struct GrepSearchTool;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Args {
    pattern: String,
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    case_insensitive: bool,
    #[serde(default)]
    max_results: Option<usize>,
}

#[async_trait]
impl Tool for GrepSearchTool {
    fn descriptor(&self) -> ToolDescriptor {
        ToolDescriptor {
            name: "grep_search".to_string(),
            kind: ToolKind::Read,
            description: "Search file contents with a regular expression.".to_string(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "pattern": {"type": "string"},
                    "path": {"type": "string"},
                    "case_insensitive": {"type": "boolean"},
                    "max_results": {"type": "integer"}
                },
                "required": ["pattern"]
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
                tool: "grep_search".to_string(),
                message: error.to_string(),
            })?;
        let regex = RegexBuilder::new(&args.pattern)
            .case_insensitive(args.case_insensitive)
            .build()
            .map_err(|error| ToolError::InvalidArguments {
                tool: "grep_search".to_string(),
                message: error.to_string(),
            })?;
        let path =
            resolve_workspace_path(context.workspace_root, args.path.as_deref().unwrap_or("."))?;
        if !path.is_dir() {
            return Err(ToolError::Execution(format!(
                "not a directory: {}",
                path.display()
            )));
        }

        let max_results = args.max_results.unwrap_or(100).min(1_000);
        let mut matches = Vec::new();
        for entry in ignore::WalkBuilder::new(&path).build() {
            let entry = entry.map_err(|error| ToolError::Execution(error.to_string()))?;
            if !entry
                .file_type()
                .is_some_and(|file_type| file_type.is_file())
            {
                continue;
            }

            let file = File::open(entry.path()).map_err(|source| ToolError::Io {
                path: entry.path().to_path_buf(),
                source,
            })?;
            let reader = BufReader::new(file);
            for (index, line) in reader.lines().enumerate() {
                let line = line.map_err(|source| ToolError::Io {
                    path: entry.path().to_path_buf(),
                    source,
                })?;
                if regex.is_match(&line) {
                    matches.push(json!({
                        "path": display_path(context.workspace_root, entry.path()),
                        "line_number": index + 1,
                        "line": line
                    }));
                    if matches.len() >= max_results {
                        return Ok(ToolOutput {
                            content: Value::Array(matches),
                            is_error: false,
                        });
                    }
                }
            }
        }

        Ok(ToolOutput {
            content: Value::Array(matches),
            is_error: false,
        })
    }
}

//! Formatting of tool arguments and outputs for the transcript.

use serde_json::{Map, Value};

const MAX_ARGUMENT_CHARS: usize = 120;
const MAX_OUTPUT_CHARS: usize = 200;

/// Compacts tool arguments for a one-line header.
#[must_use]
pub fn format_tool_arguments(arguments: &Value) -> String {
    truncate_chars(&arguments.to_string(), MAX_ARGUMENT_CHARS)
}

/// Formats a tool output as display lines.
#[must_use]
pub fn format_tool_output(output: &Value) -> Vec<String> {
    let lines = match output {
        Value::String(text) => text.lines().map(str::to_owned).collect(),
        Value::Array(items) if items.iter().all(Value::is_string) => items
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect(),
        Value::Array(items) => items.iter().map(format_item).collect(),
        Value::Object(map) => format_object(map),
        _ => vec![output.to_string()],
    };
    lines
        .into_iter()
        .map(|line| truncate_chars(&line, MAX_OUTPUT_CHARS))
        .collect()
}

fn format_object(map: &Map<String, Value>) -> Vec<String> {
    if let Some(error) = map.get("error").and_then(Value::as_str) {
        let mut lines = vec![format!("error: {error}")];
        for (key, value) in map {
            if key == "error" {
                continue;
            }
            lines.push(format!("{key}: {}", scalar_to_string(value)));
        }
        return lines;
    }

    if let Some(stdout) = map.get("stdout").and_then(Value::as_str) {
        let mut lines = stdout.lines().map(str::to_owned).collect::<Vec<_>>();
        if let Some(stderr) = map.get("stderr").and_then(Value::as_str)
            && !stderr.is_empty()
        {
            if !lines.is_empty() {
                lines.push(String::new());
            }
            lines.extend(stderr.lines().map(|line| format!("stderr: {line}")));
        }
        if let Some(code) = map.get("exit_code").and_then(Value::as_i64) {
            lines.push(format!("exit_code: {code}"));
        }
        if map.get("truncated").and_then(Value::as_bool) == Some(true) {
            lines.push("truncated: true".to_string());
        }
        return lines;
    }

    let object = Value::Object(map.clone());
    serde_json::to_string_pretty(&object).map_or_else(
        |_| vec![object.to_string()],
        |text| text.lines().map(str::to_owned).collect(),
    )
}

fn format_item(item: &Value) -> String {
    let Some(map) = item.as_object() else {
        return item.to_string();
    };
    if let Some(text) = map.get("text").and_then(Value::as_str) {
        return text.to_string();
    }
    if let (Some(path), Some(line_number), Some(line)) = (
        map.get("path").and_then(Value::as_str),
        map.get("line_number").and_then(Value::as_i64),
        map.get("line").and_then(Value::as_str),
    ) {
        return format!("{path}:{line_number}: {line}");
    }
    if let Some(path) = map.get("path").and_then(Value::as_str) {
        if map.get("is_dir").and_then(Value::as_bool) == Some(true) {
            return format!("{path}/");
        }
        if let Some(action) = map.get("action").and_then(Value::as_str) {
            return format!("{path} ({action})");
        }
        return path.to_string();
    }
    if let Some(name) = map.get("name").and_then(Value::as_str) {
        if map.get("is_dir").and_then(Value::as_bool) == Some(true) {
            return format!("{name}/");
        }
        return name.to_string();
    }
    item.to_string()
}

fn scalar_to_string(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => "null".to_string(),
        _ => value.to_string(),
    }
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let mut truncated: String = text.chars().take(max_chars.saturating_sub(1)).collect();
    truncated.push('…');
    truncated
}

#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::fs;
use std::sync::Arc;

use dutch_audit::{AuditError, AuditEvent, AuditLogger, RedactionFilter};
use serde_json::{Value, json};
use tempfile::TempDir;

#[test]
fn redaction_filter_masks_bearer_and_api_keys() {
    let filter = RedactionFilter::new(&[], &[]).expect("filter");
    let redacted = filter.redact_str(
        "Authorization: Bearer abc123 and api_key=sk-abcdefghijklmnop and password=hunter2",
    );

    assert!(!redacted.contains("abc123"));
    assert!(!redacted.contains("sk-abcdefghijklmnop"));
    assert!(!redacted.contains("hunter2"));
    assert!(redacted.contains("[REDACTED]"));
}

#[test]
fn redaction_filter_masks_json_keys_and_nested_values() {
    let filter = RedactionFilter::new(&["X-Custom-Secret".to_string()], &[]).expect("filter");
    let value = json!({
        "X-Custom-Secret": "value",
        "nested": {"X-Custom-Secret": "value2", "password": "hunter2"},
        "list": [{"api_key": "sk-abcdefghijklmnop"}],
        "visible": "ok"
    });

    let redacted = filter.redact_value(&value);
    assert_eq!(redacted["X-Custom-Secret"], json!("[REDACTED]"));
    assert_eq!(redacted["nested"]["X-Custom-Secret"], json!("[REDACTED]"));
    assert_eq!(redacted["nested"]["password"], json!("[REDACTED]"));
    assert_eq!(redacted["list"][0]["api_key"], json!("[REDACTED]"));
    assert_eq!(redacted["visible"], json!("ok"));
}

#[test]
fn redaction_filter_supports_custom_patterns() {
    let filter = RedactionFilter::new(&[], &[r"token=\d+".to_string()]).expect("filter");
    assert_eq!(filter.redact_str("token=12345"), "[REDACTED]");
}

#[test]
fn invalid_custom_pattern_is_rejected() {
    let error = RedactionFilter::new(&[], &["[".to_string()]).expect_err("invalid regex must fail");
    assert!(matches!(error, AuditError::InvalidPattern { .. }));
}

#[test]
fn non_string_values_are_preserved() {
    let filter = RedactionFilter::new(&[], &[]).expect("filter");
    let value = json!({"n": 42, "b": true, "null": null, "array": [1, 2, 3]});
    assert_eq!(filter.redact_value(&value), value);
}

#[test]
fn logger_writes_redacted_jsonl() {
    let temp = TempDir::new().expect("temp dir");
    let filter = RedactionFilter::new(&["X-Custom-Secret".to_string()], &[]).expect("filter");
    let logger = AuditLogger::new(temp.path(), "session/1", filter).expect("open audit log");

    let event = AuditEvent {
        session_id: "session/1".to_string(),
        runtime: "single".to_string(),
        tool_name: "shell_exec".to_string(),
        args_redacted: json!({
            "cmd": "echo Bearer abc123",
            "Authorization": "Bearer topsecret",
            "nested": {"password": "hunter2"},
            "api_key": "sk-abcdefghijklmnop"
        }),
        hook_verdict: "Allow".to_string(),
        sandbox_profile: "workspace_write".to_string(),
        exit_status: "ok".to_string(),
        ..AuditEvent::default()
    };
    logger.log(&event).expect("write audit event");

    let path = logger.path();
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .expect("audit file name");
    assert!(file_name.contains("session_1"));
    assert_eq!(
        std::path::Path::new(file_name)
            .extension()
            .and_then(|extension| extension.to_str()),
        Some("jsonl")
    );

    let text = fs::read_to_string(path).expect("read audit log");
    let line = text.lines().next().expect("audit line");
    assert!(!line.contains("topsecret"));
    assert!(!line.contains("hunter2"));
    assert!(!line.contains("sk-abcdefghijklmnop"));
    assert!(line.contains("[REDACTED]"));

    let value: Value = serde_json::from_str(line).expect("valid JSON line");
    assert!(!value["ts_utc"].as_str().expect("timestamp").is_empty());
    assert_eq!(value["tool_name"], json!("shell_exec"));
}

#[test]
fn logger_is_thread_safe() {
    let temp = TempDir::new().expect("temp dir");
    let filter = RedactionFilter::new(&[], &[]).expect("filter");
    let logger =
        Arc::new(AuditLogger::new(temp.path(), "session", filter).expect("open audit log"));

    let mut handles = Vec::new();
    for thread in 0..8 {
        let logger = Arc::clone(&logger);
        handles.push(std::thread::spawn(move || {
            for index in 0..10 {
                let event = AuditEvent {
                    session_id: "session".to_string(),
                    tool_name: format!("tool_{thread}_{index}"),
                    ..AuditEvent::default()
                };
                logger.log(&event).expect("write audit event");
            }
        }));
    }
    for handle in handles {
        handle.join().expect("join audit thread");
    }

    let text = fs::read_to_string(logger.path()).expect("read audit log");
    assert_eq!(text.lines().count(), 80);
}

#[test]
fn session_id_is_sanitized_in_file_name() {
    let temp = TempDir::new().expect("temp dir");
    let filter = RedactionFilter::new(&[], &[]).expect("filter");
    let logger = AuditLogger::new(temp.path(), "bad/session id", filter).expect("open audit log");

    let file_name = logger
        .path()
        .file_name()
        .and_then(|name| name.to_str())
        .expect("audit file name");
    assert!(file_name.contains("bad_session_id"));
    assert!(!file_name.contains('/'));
}

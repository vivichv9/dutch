#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::fs;
use std::process::Command;

use clap::Parser;
use dutch_cli::cli::{Cli, Command as CliCommand};
use dutch_cli::exec::{ExecOptions, run_exec};
use dutch_cli::runtime::{RuntimeContext, trust_project};
use dutch_config::{
    Config, ConfigPaths, CostClass, ModelCatalogEntry, ProjectTrustState, TrustRegistry,
};
use dutch_protocol::{AgentRuntimeKind, ExecutionMode, SessionId};
use serde_json::json;
use tempfile::TempDir;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn model(id: &str, tiers: &[&str], context_window: u32, cost: CostClass) -> ModelCatalogEntry {
    ModelCatalogEntry {
        id: id.to_string(),
        provider: "openai".to_string(),
        context_window,
        tiers: tiers.iter().map(ToString::to_string).collect(),
        cost_class: cost,
    }
}

fn context(
    base_url: Option<String>,
    temp: &TempDir,
    catalog: Vec<ModelCatalogEntry>,
) -> RuntimeContext {
    let global_dir = temp.path().join("global");
    let project_root = temp.path().join("project");
    fs::create_dir_all(&global_dir).expect("global dir");
    fs::create_dir_all(&project_root).expect("project dir");
    let workspace_root = fs::canonicalize(&project_root).expect("canonical project");

    let mut config = Config::default();
    config.execution.mode = ExecutionMode::Auto;
    config.gateway.base_url = base_url;
    config.gateway.timeout_secs = 5;
    config.gateway.max_retries = 0;
    config.gateway.catalog = catalog;

    RuntimeContext {
        config,
        global_dir,
        project_root: Some(workspace_root.clone()),
        workspace_root,
        trust: ProjectTrustState::Trusted,
        session_id: SessionId::new(),
        runtime: AgentRuntimeKind::Single,
        audit_dir: Some(temp.path().join("audit")),
    }
}

fn sse_body(text: &str) -> String {
    let first = json!({
        "id": "chatcmpl-1",
        "choices": [{
            "index": 0,
            "delta": { "content": text },
            "finish_reason": null
        }]
    });
    let second = json!({
        "id": "chatcmpl-1",
        "choices": [{
            "index": 0,
            "delta": {},
            "finish_reason": "stop"
        }],
        "usage": { "prompt_tokens": 1, "completion_tokens": 2, "total_tokens": 3 }
    });
    format!("data: {first}\n\ndata: {second}\n\ndata: [DONE]\n\n")
}

#[test]
fn parses_runtime_mode_and_model() {
    let cli = Cli::try_parse_from([
        "dutch",
        "--runtime",
        "orchestrator",
        "--mode",
        "plan",
        "--model",
        "gateway/x",
    ])
    .expect("parse");
    assert_eq!(cli.runtime(), Some(AgentRuntimeKind::Orchestrator));
    assert_eq!(cli.mode(), Some(ExecutionMode::Plan));
    assert_eq!(cli.model.as_deref(), Some("gateway/x"));
}

#[test]
fn orchestrator_alias_selects_orchestrator() {
    let cli = Cli::try_parse_from(["dutch", "--orchestrator"]).expect("parse");
    assert_eq!(cli.runtime(), Some(AgentRuntimeKind::Orchestrator));
}

#[test]
fn skip_permissions_sets_mode() {
    let cli = Cli::try_parse_from(["dutch", "--dangerously-skip-permissions"]).expect("parse");
    assert_eq!(cli.mode(), Some(ExecutionMode::SkipPermission));
}

#[test]
fn exec_subcommand_is_parsed() {
    let cli = Cli::try_parse_from(["dutch", "exec", "--json", "hello"]).expect("parse");
    match cli.command {
        Some(CliCommand::Exec { json, prompt }) => {
            assert!(json);
            assert_eq!(prompt, "hello");
        }
        None => panic!("expected exec subcommand"),
    }
}

#[test]
fn runtime_and_alias_conflict() {
    assert!(Cli::try_parse_from(["dutch", "--runtime", "single", "--orchestrator"]).is_err());
}

#[test]
fn mode_and_skip_permissions_conflict() {
    assert!(
        Cli::try_parse_from(["dutch", "--mode", "plan", "--dangerously-skip-permissions"]).is_err()
    );
}

#[test]
fn binary_reports_version() {
    let output = Command::new(env!("CARGO_BIN_EXE_dutch"))
        .arg("--version")
        .output()
        .expect("run dutch --version");
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("dutch"), "stdout: {stdout}");
}

#[tokio::test]
async fn exec_json_runs_single_turn() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_raw(sse_body("Hello from exec"), "text/event-stream"),
        )
        .mount(&server)
        .await;
    let temp = TempDir::new().expect("temp dir");
    let runtime_context = context(
        Some(server.uri()),
        &temp,
        vec![model(
            "gateway/coder-pro",
            &["coding"],
            128_000,
            CostClass::Medium,
        )],
    );

    let output = run_exec(
        runtime_context,
        ExecOptions {
            json: true,
            prompt: "say hello".to_string(),
            runtime: AgentRuntimeKind::Single,
            mode: Some(ExecutionMode::Auto),
            model: Some("gateway/coder-pro".to_string()),
        },
    )
    .await
    .expect("exec");

    let json = output.json.expect("json output");
    assert_eq!(json["runtime"], "single");
    assert_eq!(json["mode"], "auto");
    assert_eq!(json["model"], "gateway/coder-pro");
    assert_eq!(json["text"], "Hello from exec");
    assert_eq!(json["model_calls"], 1);
    assert!(
        json["events"]
            .as_array()
            .expect("events array")
            .iter()
            .any(|event| event["type"] == "turn_completed")
    );
}

#[tokio::test]
async fn exec_json_runs_orchestrator() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(
            ResponseTemplate::new(200).set_body_raw(sse_body("orchestrated"), "text/event-stream"),
        )
        .mount(&server)
        .await;
    let temp = TempDir::new().expect("temp dir");
    let runtime_context = context(
        Some(server.uri()),
        &temp,
        vec![
            model("gateway/coder", &["coding"], 128_000, CostClass::Medium),
            model("gateway/explorer", &["exploration"], 32_000, CostClass::Low),
        ],
    );

    let output = run_exec(
        runtime_context,
        ExecOptions {
            json: true,
            prompt: "run the task".to_string(),
            runtime: AgentRuntimeKind::Orchestrator,
            mode: Some(ExecutionMode::Auto),
            model: Some("gateway/coder".to_string()),
        },
    )
    .await
    .expect("exec");

    let json = output.json.expect("json output");
    assert_eq!(json["runtime"], "orchestrator");
    let tasks = json["tasks"].as_array().expect("tasks");
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0]["output"], "orchestrated");
    assert_eq!(tasks[0]["model"], "gateway/coder");
    assert!(
        !tasks[0]["rationale"]
            .as_str()
            .expect("rationale")
            .is_empty()
    );
}

#[test]
fn trust_project_persists_registry() {
    let temp = TempDir::new().expect("temp dir");
    let global_dir = temp.path().join("global");
    let project_root = temp.path().join("project");
    fs::create_dir_all(&global_dir).expect("global dir");
    fs::create_dir_all(&project_root).expect("project dir");
    let canonical = fs::canonicalize(&project_root).expect("canonical project");
    let runtime_context = RuntimeContext {
        config: Config::default(),
        global_dir: global_dir.clone(),
        project_root: Some(canonical.clone()),
        workspace_root: canonical.clone(),
        trust: ProjectTrustState::Untrusted,
        session_id: SessionId::new(),
        runtime: AgentRuntimeKind::Single,
        audit_dir: None,
    };

    assert!(trust_project(&runtime_context).expect("trust"));
    let paths = ConfigPaths::with_project_root(global_dir, canonical.clone());
    let registry = TrustRegistry::load(&paths.trust_registry_path()).expect("load registry");
    assert!(registry.is_trusted(&canonical));
    assert!(!trust_project(&runtime_context).expect("trust again"));
}

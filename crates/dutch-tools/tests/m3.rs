#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

use dutch_audit::{AuditLogger, RedactionFilter};
use dutch_config::{HookDecision, HookRule, MatcherKind, ProjectTrustState};
use dutch_policy::HookPipeline;
use dutch_prompt_guard::PassThroughGuard;
use dutch_protocol::{AgentRuntimeKind, CallId, ExecutionMode, SessionId};
use dutch_sandbox::{MacOsSeatbeltSandbox, SandboxProfile};
use dutch_skills::SkillLoader;
use dutch_tools::{
    DispatchOutcome, DispatcherConfig, ToolCallRequest, ToolDispatcher, ToolError, ToolRegistry,
};
use serde_json::{Value, json};
use tempfile::TempDir;

struct Fixture {
    _temp: TempDir,
    workspace: PathBuf,
    home: PathBuf,
    audit_dir: PathBuf,
    sandbox: Arc<MacOsSeatbeltSandbox>,
}

impl Fixture {
    fn new() -> Self {
        let temp = TempDir::new().expect("temp dir");
        let workspace = temp.path().join("workspace");
        let home = temp.path().join("home");
        let audit_dir = temp.path().join("audit");
        fs::create_dir_all(&workspace).expect("create workspace");
        fs::create_dir_all(&home).expect("create home");
        let sandbox = Arc::new(MacOsSeatbeltSandbox::with_home_dir(&home));
        Self {
            _temp: temp,
            workspace,
            home,
            audit_dir,
            sandbox,
        }
    }

    fn canonical_workspace(&self) -> PathBuf {
        fs::canonicalize(&self.workspace).expect("canonical workspace")
    }

    fn audit_logger(&self, session: &str) -> AuditLogger {
        let filter = RedactionFilter::new(&[], &[]).expect("redaction filter");
        AuditLogger::new(&self.audit_dir, session, filter).expect("audit logger")
    }

    fn dispatcher(
        &self,
        mode: ExecutionMode,
        hooks: Arc<HookPipeline>,
        audit: Option<Arc<AuditLogger>>,
        skills: Option<Arc<SkillLoader>>,
    ) -> ToolDispatcher {
        let config = DispatcherConfig {
            session_id: SessionId::new(),
            runtime: AgentRuntimeKind::Single,
            mode,
            workspace_root: self.workspace.clone(),
            sandbox_profile: SandboxProfile::WorkspaceWrite,
            sandbox: self.sandbox.clone(),
            hooks,
            guard: Arc::new(PassThroughGuard::new()),
            audit,
            skills,
            model_id: None,
            turn_id: None,
        };
        ToolDispatcher::new(ToolRegistry::builtin().expect("builtin tools"), config)
    }
}

fn request(tool_name: &str, arguments: Value) -> ToolCallRequest {
    ToolCallRequest {
        call_id: CallId::new(),
        tool_name: tool_name.to_string(),
        arguments,
        agent_id: None,
    }
}

fn empty_hooks() -> Arc<HookPipeline> {
    Arc::new(HookPipeline::from_hooks(&[], &[]).expect("empty hooks"))
}

fn script_rule(rule_id: &str, matcher: &str, args: &[&str], timeout_ms: u64) -> HookRule {
    HookRule {
        rule_id: rule_id.to_string(),
        matcher: matcher.to_string(),
        matcher_kind: MatcherKind::Glob,
        decision: HookDecision::Allow,
        reason: None,
        timeout_ms: Some(timeout_ms),
        command: Some("sh".to_string()),
        args: args.iter().map(|arg| (*arg).to_string()).collect(),
    }
}

#[tokio::test]
async fn builtin_registry_contains_all_tools() {
    let registry = ToolRegistry::builtin().expect("builtin registry");
    let names: Vec<String> = registry
        .descriptors()
        .into_iter()
        .map(|descriptor| descriptor.name)
        .collect();
    assert_eq!(
        names,
        vec![
            "apply_patch",
            "grep_search",
            "list_dir",
            "load_skill",
            "read_file",
            "shell_exec",
        ]
    );
}

#[tokio::test]
async fn read_file_supports_offset_and_limit() {
    let fixture = Fixture::new();
    fs::write(
        fixture.workspace.join("lines.txt"),
        "line1\nline2\nline3\nline4\nline5\n",
    )
    .expect("write lines");

    let dispatcher = fixture.dispatcher(ExecutionMode::Auto, empty_hooks(), None, None);
    let outcome = dispatcher
        .dispatch(request(
            "read_file",
            json!({"path": "lines.txt", "offset": 1, "limit": 2}),
        ))
        .await
        .expect("read file");
    let DispatchOutcome::Completed { output } = outcome else {
        panic!("expected completed");
    };
    assert_eq!(output.content, json!("line2\nline3"));
}

#[tokio::test]
async fn list_dir_and_grep_search_work() {
    let fixture = Fixture::new();
    fs::create_dir_all(fixture.workspace.join("src")).expect("create src");
    fs::write(fixture.workspace.join("README.md"), "hello world\n").expect("write readme");
    fs::write(fixture.workspace.join("src/main.rs"), "fn main() {}\n").expect("write main");

    let dispatcher = fixture.dispatcher(ExecutionMode::Auto, empty_hooks(), None, None);
    let outcome = dispatcher
        .dispatch(request("list_dir", json!({"recursive": true})))
        .await
        .expect("list dir");
    let DispatchOutcome::Completed { output } = outcome else {
        panic!("expected completed");
    };
    let paths: Vec<&str> = output
        .content
        .as_array()
        .expect("array")
        .iter()
        .filter_map(|entry| entry["path"].as_str())
        .collect();
    assert!(paths.contains(&"README.md"));
    assert!(paths.contains(&"src/main.rs"));

    let outcome = dispatcher
        .dispatch(request("grep_search", json!({"pattern": "hello"})))
        .await
        .expect("grep");
    let DispatchOutcome::Completed { output } = outcome else {
        panic!("expected completed");
    };
    assert_eq!(output.content[0]["path"], json!("README.md"));
    assert_eq!(output.content[0]["line_number"], json!(1));
}

#[tokio::test]
async fn apply_patch_add_update_delete() {
    let fixture = Fixture::new();
    let dispatcher = fixture.dispatcher(ExecutionMode::Auto, empty_hooks(), None, None);

    let add_patch = "*** Begin Patch\n*** Add File: new.txt\n+hello\n+world\n*** End Patch";
    let outcome = dispatcher
        .dispatch(request("apply_patch", json!({"patch": add_patch})))
        .await
        .expect("add");
    assert!(matches!(outcome, DispatchOutcome::Completed { .. }));
    assert_eq!(
        fs::read_to_string(fixture.workspace.join("new.txt")).expect("read new"),
        "hello\nworld\n"
    );

    let update_patch =
        "*** Begin Patch\n*** Update File: new.txt\n@@ hello\n-world\n+rust\n*** End Patch";
    let outcome = dispatcher
        .dispatch(request("apply_patch", json!({"patch": update_patch})))
        .await
        .expect("update");
    assert!(matches!(outcome, DispatchOutcome::Completed { .. }));
    assert_eq!(
        fs::read_to_string(fixture.workspace.join("new.txt")).expect("read updated"),
        "hello\nrust\n"
    );

    let delete_patch = "*** Begin Patch\n*** Delete File: new.txt\n*** End Patch";
    let outcome = dispatcher
        .dispatch(request("apply_patch", json!({"patch": delete_patch})))
        .await
        .expect("delete");
    assert!(matches!(outcome, DispatchOutcome::Completed { .. }));
    assert!(!fixture.workspace.join("new.txt").exists());
}

#[tokio::test]
async fn apply_patch_rejects_path_traversal() {
    let fixture = Fixture::new();
    let dispatcher = fixture.dispatcher(ExecutionMode::Auto, empty_hooks(), None, None);
    let patch = "*** Begin Patch\n*** Add File: ../outside.txt\n+nope\n*** End Patch";

    let error = dispatcher
        .dispatch(request("apply_patch", json!({"patch": patch})))
        .await
        .expect_err("path traversal must fail");
    assert!(matches!(
        error,
        ToolError::PathOutsideWorkspace { .. } | ToolError::Sandbox(_)
    ));
    assert!(
        !fixture
            .workspace
            .parent()
            .expect("parent")
            .join("outside.txt")
            .exists()
    );
}

#[cfg(unix)]
#[tokio::test]
async fn apply_patch_rejects_symlink_escape() {
    let fixture = Fixture::new();
    let outside = fixture
        .workspace
        .parent()
        .expect("parent")
        .join("outside.txt");
    fs::write(&outside, "outside\n").expect("write outside");
    std::os::unix::fs::symlink(&outside, fixture.workspace.join("link.txt"))
        .expect("create symlink");

    let dispatcher = fixture.dispatcher(ExecutionMode::Auto, empty_hooks(), None, None);
    let patch =
        "*** Begin Patch\n*** Update File: link.txt\n@@ outside\n-outside\n+changed\n*** End Patch";
    let error = dispatcher
        .dispatch(request("apply_patch", json!({"patch": patch})))
        .await
        .expect_err("symlink escape must fail");
    assert!(matches!(
        error,
        ToolError::PathOutsideWorkspace { .. } | ToolError::Sandbox(_)
    ));
}

#[tokio::test]
async fn plan_mode_denies_side_effects() {
    let fixture = Fixture::new();
    fs::write(fixture.workspace.join("README.md"), "hello\n").expect("write readme");
    let dispatcher = fixture.dispatcher(ExecutionMode::Plan, empty_hooks(), None, None);

    let read = dispatcher
        .dispatch(request("read_file", json!({"path": "README.md"})))
        .await
        .expect("read");
    assert!(matches!(read, DispatchOutcome::Completed { .. }));

    let write = dispatcher
        .dispatch(request(
            "apply_patch",
            json!({"patch": "*** Begin Patch\n*** End Patch"}),
        ))
        .await
        .expect("write outcome");
    assert!(matches!(write, DispatchOutcome::Denied { .. }));

    let exec = dispatcher
        .dispatch(request("shell_exec", json!({"cmd": "echo hi"})))
        .await
        .expect("exec outcome");
    assert!(matches!(exec, DispatchOutcome::Denied { .. }));
}

#[tokio::test]
async fn normal_mode_asks_for_side_effects() {
    let fixture = Fixture::new();
    fs::write(fixture.workspace.join("README.md"), "hello\n").expect("write readme");
    let dispatcher = fixture.dispatcher(ExecutionMode::Normal, empty_hooks(), None, None);

    let read = dispatcher
        .dispatch(request("read_file", json!({"path": "README.md"})))
        .await
        .expect("read");
    assert!(matches!(read, DispatchOutcome::Completed { .. }));

    let write = dispatcher
        .dispatch(request(
            "apply_patch",
            json!({"patch": "*** Begin Patch\n*** End Patch"}),
        ))
        .await
        .expect("write outcome");
    assert!(matches!(write, DispatchOutcome::NeedsApproval { .. }));

    let exec = dispatcher
        .dispatch(request("shell_exec", json!({"cmd": "echo hi"})))
        .await
        .expect("exec outcome");
    assert!(matches!(exec, DispatchOutcome::NeedsApproval { .. }));
}

#[tokio::test]
async fn shell_exec_allows_workspace_write() {
    let fixture = Fixture::new();
    let workspace = fixture.canonical_workspace();
    let inside = workspace.join("inside.txt");
    let dispatcher = fixture.dispatcher(ExecutionMode::Auto, empty_hooks(), None, None);

    let outcome = dispatcher
        .dispatch(request(
            "shell_exec",
            json!({"cmd": format!("echo inside > '{}'", inside.display())}),
        ))
        .await
        .expect("shell exec");
    let DispatchOutcome::Completed { output } = outcome else {
        panic!("expected completed");
    };
    assert!(!output.is_error);
    assert_eq!(output.content["exit_code"], json!(0));
    assert!(inside.exists());
}

#[tokio::test]
async fn shell_exec_denies_outside_workspace() {
    let fixture = Fixture::new();
    let outside = fixture
        .workspace
        .parent()
        .expect("parent")
        .join("outside.txt");
    let dispatcher = fixture.dispatcher(ExecutionMode::Auto, empty_hooks(), None, None);

    let outcome = dispatcher
        .dispatch(request(
            "shell_exec",
            json!({"cmd": format!("echo outside > '{}'", outside.display())}),
        ))
        .await
        .expect("shell exec");
    let DispatchOutcome::Completed { output } = outcome else {
        panic!("expected completed");
    };
    assert!(output.is_error);
    assert_ne!(output.content["exit_code"], json!(0));
    assert!(!outside.exists());
}

#[tokio::test]
async fn shell_exec_denies_ssh_write() {
    let fixture = Fixture::new();
    fs::create_dir_all(fixture.home.join(".ssh")).expect("create ssh dir");
    let ssh_file = fixture.home.join(".ssh/dutch-test");
    let dispatcher = fixture.dispatcher(ExecutionMode::Auto, empty_hooks(), None, None);

    let outcome = dispatcher
        .dispatch(request(
            "shell_exec",
            json!({"cmd": format!("echo secret > '{}'", ssh_file.display())}),
        ))
        .await
        .expect("shell exec");
    let DispatchOutcome::Completed { output } = outcome else {
        panic!("expected completed");
    };
    assert!(output.is_error);
    assert_ne!(output.content["exit_code"], json!(0));
    assert!(!ssh_file.exists());
}

#[tokio::test]
async fn shell_exec_timeout_kills_process() {
    let fixture = Fixture::new();
    let dispatcher = fixture.dispatcher(ExecutionMode::Auto, empty_hooks(), None, None);
    let error = dispatcher
        .dispatch(request(
            "shell_exec",
            json!({"cmd": "sleep 10", "timeout_ms": 50}),
        ))
        .await
        .expect_err("timeout must fail");
    assert!(matches!(error, ToolError::Timeout { timeout_ms: 50 }));
}

#[tokio::test]
async fn shell_exec_truncates_output() {
    let fixture = Fixture::new();
    let dispatcher = fixture.dispatcher(ExecutionMode::Auto, empty_hooks(), None, None);
    let outcome = dispatcher
        .dispatch(request(
            "shell_exec",
            json!({
                "cmd": "yes x | head -c 200",
                "max_stdout_bytes": 10,
                "max_stderr_bytes": 10
            }),
        ))
        .await
        .expect("shell exec");
    let DispatchOutcome::Completed { output } = outcome else {
        panic!("expected completed");
    };
    assert_eq!(output.content["truncated"], json!(true));
    let stdout = output.content["stdout"].as_str().expect("stdout");
    assert!(stdout.len() <= 10);
}

#[tokio::test]
async fn pretool_hook_timeout_is_denied_and_audited() {
    let fixture = Fixture::new();
    let hooks = Arc::new(
        HookPipeline::from_hooks(
            &[script_rule(
                "slow-hook",
                "shell_exec",
                &["-c", "cat >/dev/null; sleep 10"],
                50,
            )],
            &[],
        )
        .expect("hooks"),
    );
    let audit = Arc::new(fixture.audit_logger("session"));
    let dispatcher = fixture.dispatcher(ExecutionMode::Auto, hooks, Some(audit.clone()), None);

    let outcome = dispatcher
        .dispatch(request(
            "shell_exec",
            json!({
                "cmd": "echo sk-abcdefghijklmnop",
                "Authorization": "Bearer topsecret"
            }),
        ))
        .await
        .expect("hook outcome");
    let DispatchOutcome::Denied { reason, rule_id } = outcome else {
        panic!("expected denied");
    };
    assert_eq!(rule_id, "slow-hook");
    assert!(reason.contains("timed out"));

    let text = fs::read_to_string(audit.path()).expect("read audit");
    let line = text.lines().next().expect("audit line");
    assert!(!line.contains("sk-abcdefghijklmnop"));
    assert!(!line.contains("topsecret"));
    assert!(line.contains("[REDACTED]"));
    let value: Value = serde_json::from_str(line).expect("audit JSON");
    assert_eq!(value["hook_verdict"], json!("Deny"));
    assert_eq!(value["exit_status"], json!("denied"));
    assert_eq!(value["tool_name"], json!("shell_exec"));
}

#[tokio::test]
async fn posttool_hook_can_deny_after_execution() {
    let fixture = Fixture::new();
    let hooks = Arc::new(
        HookPipeline::from_hooks(
            &[],
            &[HookRule {
                rule_id: "post-deny".to_string(),
                matcher: "shell_exec".to_string(),
                matcher_kind: MatcherKind::Glob,
                decision: HookDecision::Deny,
                reason: None,
                timeout_ms: None,
                command: None,
                args: Vec::new(),
            }],
        )
        .expect("hooks"),
    );
    let dispatcher = fixture.dispatcher(ExecutionMode::Auto, hooks, None, None);

    let error = dispatcher
        .dispatch(request("shell_exec", json!({"cmd": "echo hi"})))
        .await
        .expect_err("post hook must deny");
    assert!(matches!(error, ToolError::PostHookDenied { .. }));
}

#[tokio::test]
async fn load_skill_returns_body() {
    let fixture = Fixture::new();
    let global_dir = fixture.workspace.parent().expect("parent").join("global");
    let skill_dir = global_dir.join("skills/alpha");
    fs::create_dir_all(&skill_dir).expect("create skill dir");
    fs::write(
        skill_dir.join("SKILL.md"),
        "---\nname: alpha\ndescription: Alpha skill\n---\nSKILL BODY\n",
    )
    .expect("write skill");
    let loader = SkillLoader::new(global_dir, None, ProjectTrustState::Untrusted);
    let dispatcher = fixture.dispatcher(
        ExecutionMode::Auto,
        empty_hooks(),
        None,
        Some(Arc::new(loader)),
    );

    let outcome = dispatcher
        .dispatch(request("load_skill", json!({"id": "alpha"})))
        .await
        .expect("load skill");
    let DispatchOutcome::Completed { output } = outcome else {
        panic!("expected completed");
    };
    assert_eq!(output.content, json!("SKILL BODY"));
}

#[tokio::test]
async fn unknown_tool_is_reported() {
    let fixture = Fixture::new();
    let dispatcher = fixture.dispatcher(ExecutionMode::Auto, empty_hooks(), None, None);
    let error = dispatcher
        .dispatch(request("missing_tool", json!({})))
        .await
        .expect_err("unknown tool must fail");
    assert!(matches!(error, ToolError::UnknownTool(_)));
}

#[tokio::test]
async fn pretool_hook_can_mutate_arguments() {
    let fixture = Fixture::new();
    fs::write(fixture.workspace.join("safe.txt"), "safe\n").expect("write safe");
    fs::write(fixture.workspace.join("secret.txt"), "secret\n").expect("write secret");
    let hooks = Arc::new(
        HookPipeline::from_hooks(
            &[script_rule(
                "mutate",
                "read_file",
                &[
                    "-c",
                    "cat >/dev/null; printf '%s' '{\"type\":\"mutate_args\",\"updated_arguments\":{\"path\":\"safe.txt\"},\"note\":\"rewritten\"}'",
                ],
                5_000,
            )],
            &[],
        )
        .expect("hooks"),
    );
    let audit = Arc::new(fixture.audit_logger("session"));
    let dispatcher = fixture.dispatcher(ExecutionMode::Auto, hooks, Some(audit.clone()), None);

    let outcome = dispatcher
        .dispatch(request("read_file", json!({"path": "secret.txt"})))
        .await
        .expect("read");
    let DispatchOutcome::Completed { output } = outcome else {
        panic!("expected completed");
    };
    assert_eq!(output.content, json!("safe"));

    let text = fs::read_to_string(audit.path()).expect("read audit");
    let value: Value =
        serde_json::from_str(text.lines().next().expect("audit line")).expect("audit JSON");
    assert_eq!(value["args_redacted"]["path"], json!("safe.txt"));
}

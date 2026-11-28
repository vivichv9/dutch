#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use dutch_audit::{AuditLogger, RedactionFilter};
use dutch_config::{HookDecision, HookRule, MatcherKind};
use dutch_mcp::{
    McpClient, McpError, McpSource, McpTool, McpToolAnnotations, McpToolBinding, McpTransport,
};
use dutch_policy::{HookPipeline, ToolKind};
use dutch_prompt_guard::{
    GuardError, GuardVerdict, PassThroughGuard, PromptGuardMiddleware, TrustOrigin,
};
use dutch_protocol::{
    AgentRuntimeKind, CallId, ExecutionMode, JsonRpcId, JsonRpcRequest, JsonRpcResponse, SessionId,
};
use dutch_sandbox::{MacOsSeatbeltSandbox, SandboxProfile};
use dutch_tools::{
    DispatchOutcome, DispatcherConfig, Tool, ToolCallRequest, ToolDispatcher, ToolError,
    ToolRegistry, ToolSource,
};
use serde_json::{Value, json};
use tempfile::TempDir;

struct Fixture {
    _temp: TempDir,
    workspace: PathBuf,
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
            audit_dir,
            sandbox,
        }
    }

    fn audit_logger(&self, session: &str) -> AuditLogger {
        let filter = RedactionFilter::new(&[], &[]).expect("redaction filter");
        AuditLogger::new(&self.audit_dir, session, filter).expect("audit logger")
    }

    fn dispatcher(
        &self,
        registry: ToolRegistry,
        mode: ExecutionMode,
        hooks: Arc<HookPipeline>,
        audit: Option<Arc<AuditLogger>>,
        guard: Arc<dyn PromptGuardMiddleware>,
    ) -> ToolDispatcher {
        let config = DispatcherConfig {
            session_id: SessionId::new(),
            runtime: AgentRuntimeKind::Single,
            mode,
            workspace_root: self.workspace.clone(),
            sandbox_profile: SandboxProfile::WorkspaceWrite,
            sandbox: self.sandbox.clone(),
            hooks,
            guard,
            audit,
            skills: None,
            model_id: None,
            turn_id: None,
        };
        ToolDispatcher::new(registry, config)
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

struct FakeTransport {
    is_error: bool,
}

#[async_trait]
impl McpTransport for FakeTransport {
    async fn send(&self, request: &JsonRpcRequest) -> Result<JsonRpcResponse, McpError> {
        let id = request.id.clone().ok_or_else(|| McpError::Protocol {
            server_id: "srv".to_string(),
            message: "request has no id".to_string(),
        })?;
        if request.method == "tools/call" {
            let text = request
                .params
                .as_ref()
                .and_then(|params| params.get("arguments"))
                .and_then(|arguments| arguments.get("text"))
                .and_then(Value::as_str)
                .unwrap_or("none");
            return Ok(JsonRpcResponse::success(
                Some(id),
                json!({
                    "content": [{ "type": "text", "text": format!("fake:{text}") }],
                    "isError": self.is_error
                }),
            ));
        }
        Ok(JsonRpcResponse::success(Some(id), json!({})))
    }

    async fn notify(&self, _notification: &JsonRpcRequest) -> Result<(), McpError> {
        Ok(())
    }

    async fn close(&self) -> Result<(), McpError> {
        Ok(())
    }
}

fn binding_with(read_only: bool, is_error: bool) -> McpToolBinding {
    let client = McpClient::new("srv", Arc::new(FakeTransport { is_error }), vec![], vec![]);
    McpToolBinding {
        server_id: "srv".to_string(),
        source: McpSource::Global,
        tool: McpTool {
            name: "echo".to_string(),
            description: Some("Echo text".to_string()),
            input_schema: json!({
                "type": "object",
                "properties": { "text": { "type": "string" } }
            }),
            annotations: Some(McpToolAnnotations {
                read_only_hint: Some(read_only),
            }),
        },
        client: Arc::new(client),
    }
}

fn registry_with(binding: McpToolBinding) -> ToolRegistry {
    let mut registry = ToolRegistry::builtin().expect("builtin tools");
    registry
        .register_mcp_tools(vec![binding])
        .expect("register mcp tools");
    registry
}

#[tokio::test]
async fn mcp_tool_is_registered_with_prefix_and_is_read_only() {
    let fixture = Fixture::new();
    let registry = registry_with(binding_with(true, false));
    let descriptor = registry
        .get("mcp__srv__echo")
        .expect("registered mcp tool")
        .descriptor();
    assert_eq!(descriptor.name, "mcp__srv__echo");
    assert_eq!(descriptor.kind, ToolKind::Read);

    // Read-only MCP tools stay available in Plan mode.
    let dispatcher = fixture.dispatcher(
        registry,
        ExecutionMode::Plan,
        empty_hooks(),
        None,
        Arc::new(PassThroughGuard::new()),
    );
    let outcome = dispatcher
        .dispatch(request("mcp__srv__echo", json!({ "text": "x" })))
        .await
        .expect("dispatch");
    let DispatchOutcome::Completed { output } = outcome else {
        panic!("expected completed");
    };
    assert_eq!(output.content[0]["text"], json!("fake:x"));
}

#[tokio::test]
async fn mutating_mcp_tool_is_denied_in_plan_mode() {
    let fixture = Fixture::new();
    let dispatcher = fixture.dispatcher(
        registry_with(binding_with(false, false)),
        ExecutionMode::Plan,
        empty_hooks(),
        None,
        Arc::new(PassThroughGuard::new()),
    );
    let outcome = dispatcher
        .dispatch(request("mcp__srv__echo", json!({ "text": "x" })))
        .await
        .expect("dispatch");
    assert!(matches!(outcome, DispatchOutcome::Denied { .. }));
}

#[tokio::test]
async fn pretool_hook_applies_to_mcp_tool() {
    let fixture = Fixture::new();
    let hooks = Arc::new(
        HookPipeline::from_hooks(
            &[HookRule {
                rule_id: "mcp-deny".to_string(),
                matcher: "mcp__srv__echo".to_string(),
                matcher_kind: MatcherKind::Glob,
                decision: HookDecision::Deny,
                reason: None,
                timeout_ms: None,
                command: None,
                args: Vec::new(),
            }],
            &[],
        )
        .expect("hooks"),
    );
    let dispatcher = fixture.dispatcher(
        registry_with(binding_with(true, false)),
        ExecutionMode::Auto,
        hooks,
        None,
        Arc::new(PassThroughGuard::new()),
    );
    let outcome = dispatcher
        .dispatch(request("mcp__srv__echo", json!({ "text": "x" })))
        .await
        .expect("dispatch");
    let DispatchOutcome::Denied { rule_id, .. } = outcome else {
        panic!("expected denied");
    };
    assert_eq!(rule_id, "mcp-deny");
}

#[tokio::test]
async fn mcp_call_is_audited_with_mcp_source() {
    let fixture = Fixture::new();
    let audit = Arc::new(fixture.audit_logger("m4-session"));
    let dispatcher = fixture.dispatcher(
        registry_with(binding_with(true, false)),
        ExecutionMode::Auto,
        empty_hooks(),
        Some(Arc::clone(&audit)),
        Arc::new(PassThroughGuard::new()),
    );
    dispatcher
        .dispatch(request(
            "mcp__srv__echo",
            json!({ "text": "secret", "api_key": "sk-hidden" }),
        ))
        .await
        .expect("dispatch");

    let text = fs::read_to_string(audit.path()).expect("read audit");
    let line = text.lines().next().expect("audit line");
    assert!(!line.contains("sk-hidden"));
    let value: Value = serde_json::from_str(line).expect("audit JSON");
    assert_eq!(value["tool_source"], json!("mcp"));
    assert_eq!(value["tool_name"], json!("mcp__srv__echo"));
    assert_eq!(value["exit_status"], json!("ok"));
}

#[derive(Default)]
struct RecordingGuard {
    calls: std::sync::Mutex<Vec<TrustOrigin>>,
}

#[async_trait]
impl PromptGuardMiddleware for RecordingGuard {
    fn id(&self) -> &'static str {
        "recording_guard"
    }

    async fn inspect_tool_output(
        &self,
        origin: &TrustOrigin,
        _payload: &str,
    ) -> Result<GuardVerdict, GuardError> {
        self.calls.lock().expect("guard mutex").push(origin.clone());
        Ok(GuardVerdict::Pass)
    }

    async fn inspect_pre_prompt(
        &self,
        _context: &dutch_prompt_guard::PromptGuardContext,
    ) -> Result<GuardVerdict, GuardError> {
        Ok(GuardVerdict::Pass)
    }
}

#[tokio::test]
async fn prompt_guard_sees_mcp_tool_source() {
    let fixture = Fixture::new();
    let guard = Arc::new(RecordingGuard::default());
    let dispatcher = fixture.dispatcher(
        registry_with(binding_with(true, false)),
        ExecutionMode::Auto,
        empty_hooks(),
        None,
        guard.clone(),
    );
    dispatcher
        .dispatch(request("mcp__srv__echo", json!({ "text": "x" })))
        .await
        .expect("dispatch");

    let calls = guard.calls.lock().expect("guard mutex");
    assert_eq!(
        calls.as_slice(),
        &[TrustOrigin::ToolOutput {
            tool_name: "mcp__srv__echo".to_string(),
            tool_source: "mcp".to_string(),
        }]
    );
}

#[tokio::test]
async fn mcp_tool_error_flag_is_propagated() {
    let fixture = Fixture::new();
    let dispatcher = fixture.dispatcher(
        registry_with(binding_with(true, true)),
        ExecutionMode::Auto,
        empty_hooks(),
        None,
        Arc::new(PassThroughGuard::new()),
    );
    let outcome = dispatcher
        .dispatch(request("mcp__srv__echo", json!({ "text": "x" })))
        .await
        .expect("dispatch");
    let DispatchOutcome::Completed { output } = outcome else {
        panic!("expected completed");
    };
    assert!(output.is_error);
}

#[tokio::test]
async fn duplicate_mcp_tool_is_rejected() {
    let mut registry = ToolRegistry::builtin().expect("builtin tools");
    registry
        .register_mcp_tools(vec![binding_with(true, false)])
        .expect("first registration");
    let error = registry
        .register_mcp_tools(vec![binding_with(true, false)])
        .expect_err("duplicate must be rejected");
    assert!(matches!(error, ToolError::DuplicateTool(name) if name == "mcp__srv__echo"));
}

#[test]
fn mcp_adapter_reports_mcp_source() {
    let adapter = dutch_tools::McpToolAdapter::new(binding_with(true, false));
    assert_eq!(adapter.source(), ToolSource::Mcp);
    assert_eq!(adapter.server_id(), "srv");
    assert_eq!(adapter.tool().name, "echo");
}

#[test]
fn json_rpc_id_is_used_for_correlation() {
    let id = JsonRpcId::Number(7);
    let response = JsonRpcResponse::success(Some(id.clone()), json!({ "ok": true }));
    assert_eq!(response.id, Some(id));
}

#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use dutch_config::{CompactionConfig, CompactionStrategy};
use dutch_core::{
    CancellationToken, ChatGateway, CoreError, SubagentLimits, SubagentPool, SubagentTask,
    TurnEngine, TurnEngineConfig, cap_mode,
};
use dutch_gateway::{ChatMessage, ChatRequest, ChatStream, ChatStreamEvent, GatewayError, Usage};
use dutch_memory::ContextCompactor;
use dutch_policy::{HookPipeline, ToolDescriptor, ToolKind};
use dutch_prompt_guard::PassThroughGuard;
use dutch_protocol::{AgentEvent, AgentId, AgentRuntimeKind, CallId, ExecutionMode, SessionId};
use dutch_sandbox::{MacOsSeatbeltSandbox, SandboxProfile};
use dutch_tools::{
    DispatcherConfig, Tool, ToolContext, ToolDispatcher, ToolError, ToolOutput, ToolRegistry,
};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::sync::mpsc;

struct FakeGateway {
    requests: Mutex<Vec<ChatRequest>>,
    responses: Vec<Vec<ChatStreamEvent>>,
    calls: AtomicUsize,
}

impl FakeGateway {
    fn new(responses: Vec<Vec<ChatStreamEvent>>) -> Self {
        Self {
            requests: Mutex::new(Vec::new()),
            responses,
            calls: AtomicUsize::new(0),
        }
    }

    fn request_count(&self) -> usize {
        self.requests.lock().expect("requests").len()
    }
}

#[async_trait]
impl ChatGateway for FakeGateway {
    async fn stream_chat(&self, request: ChatRequest) -> Result<ChatStream, GatewayError> {
        self.requests.lock().expect("requests").push(request);
        let index = self.calls.fetch_add(1, Ordering::SeqCst);
        let events = self.responses.get(index).cloned().unwrap_or_default();
        Ok(Box::pin(futures::stream::iter(
            events.into_iter().map(Ok::<_, GatewayError>),
        )))
    }
}

struct SlowGateway {
    delay: Duration,
}

#[async_trait]
impl ChatGateway for SlowGateway {
    async fn stream_chat(&self, _request: ChatRequest) -> Result<ChatStream, GatewayError> {
        let delay = self.delay;
        Ok(Box::pin(futures::stream::once(async move {
            tokio::time::sleep(delay).await;
            Ok(ChatStreamEvent::MessageDelta {
                content: "late".to_string(),
            })
        })))
    }
}

struct RecordingGateway {
    active: Arc<AtomicUsize>,
    max_active: Arc<AtomicUsize>,
    delay: Duration,
}

#[async_trait]
impl ChatGateway for RecordingGateway {
    async fn stream_chat(&self, _request: ChatRequest) -> Result<ChatStream, GatewayError> {
        let current = self.active.fetch_add(1, Ordering::SeqCst) + 1;
        self.max_active.fetch_max(current, Ordering::SeqCst);
        tokio::time::sleep(self.delay).await;
        self.active.fetch_sub(1, Ordering::SeqCst);
        Ok(Box::pin(futures::stream::iter(vec![
            Ok(ChatStreamEvent::MessageDelta {
                content: "ok".to_string(),
            }),
            Ok(ChatStreamEvent::Finished {
                finish_reason: Some("stop".to_string()),
                usage: None,
            }),
        ])))
    }
}

struct EchoTool(ToolKind);

#[async_trait]
impl Tool for EchoTool {
    fn descriptor(&self) -> ToolDescriptor {
        ToolDescriptor {
            name: "echo".to_string(),
            kind: self.0,
            description: "Echo arguments".to_string(),
            parameters: json!({ "type": "object" }),
        }
    }

    async fn execute(
        &self,
        arguments: Value,
        _context: &ToolContext<'_>,
    ) -> Result<ToolOutput, ToolError> {
        if arguments["simulate_disconnect"] == true {
            return Err(ToolError::Io {
                path: "remote".into(),
                source: std::io::Error::from(std::io::ErrorKind::ConnectionReset),
            });
        }
        Ok(ToolOutput {
            content: arguments,
            is_error: false,
        })
    }
}

fn engine_config(mode: ExecutionMode) -> TurnEngineConfig {
    TurnEngineConfig {
        session_id: SessionId::new(),
        agent_id: AgentId::new(),
        runtime: AgentRuntimeKind::Single,
        mode,
        model: "gateway/coder-pro".to_string(),
        system_prompt: "You are Dutch.".to_string(),
        agents_md: "Use edition 2024.".to_string(),
        skill_index: "- rust-workspace".to_string(),
        context_window_tokens: 100_000,
        max_turns: Some(8),
        token_budget: dutch_config::DEFAULT_TOKEN_BUDGET,
    }
}

fn dispatcher(temp: &TempDir, workspace: &Path) -> Arc<ToolDispatcher> {
    dispatcher_for(temp, workspace, ExecutionMode::Auto, ToolKind::Read)
}

fn dispatcher_for(
    temp: &TempDir,
    workspace: &Path,
    mode: ExecutionMode,
    kind: ToolKind,
) -> Arc<ToolDispatcher> {
    let mut registry = ToolRegistry::new();
    registry
        .register(Arc::new(EchoTool(kind)))
        .expect("register echo");
    let config = DispatcherConfig {
        session_id: SessionId::new(),
        runtime: AgentRuntimeKind::Single,
        mode,
        workspace_root: workspace.to_path_buf(),
        sandbox_profile: SandboxProfile::Unrestricted,
        sandbox: Arc::new(MacOsSeatbeltSandbox::with_home_dir(temp.path())),
        hooks: Arc::new(HookPipeline::from_hooks(&[], &[]).expect("hooks")),
        guard: Arc::new(PassThroughGuard::new()),
        audit: None,
        skills: None,
        model_id: None,
        turn_id: None,
    };
    Arc::new(ToolDispatcher::new(registry, config))
}

fn workspace(temp: &TempDir) -> PathBuf {
    let workspace = temp.path().join("workspace");
    std::fs::create_dir_all(&workspace).expect("create workspace");
    workspace
}

fn build_engine(
    gateway: impl ChatGateway + 'static,
    dispatcher: Arc<ToolDispatcher>,
    token: CancellationToken,
    mode: ExecutionMode,
) -> (TurnEngine, mpsc::UnboundedReceiver<AgentEvent>) {
    let (sender, receiver) = mpsc::unbounded_channel();
    let engine = TurnEngine::new(
        engine_config(mode),
        Arc::new(gateway),
        dispatcher,
        sender,
        token,
    );
    (engine, receiver)
}

fn drain(receiver: &mut mpsc::UnboundedReceiver<AgentEvent>) -> Vec<AgentEvent> {
    let mut events = Vec::new();
    while let Ok(event) = receiver.try_recv() {
        events.push(event);
    }
    events
}

#[tokio::test]
async fn single_turn_uses_one_agent_and_one_model_without_dag() {
    let temp = TempDir::new().expect("temp dir");
    let workspace = workspace(&temp);
    let gateway = Arc::new(FakeGateway::new(vec![vec![
        ChatStreamEvent::MessageDelta {
            content: "Hello".to_string(),
        },
        ChatStreamEvent::Finished {
            finish_reason: Some("stop".to_string()),
            usage: Some(Usage {
                prompt_tokens: 5,
                completion_tokens: 3,
                total_tokens: 8,
            }),
        },
    ]]));
    let (sender, receiver) = mpsc::unbounded_channel();
    let mut engine = TurnEngine::new(
        engine_config(ExecutionMode::Auto),
        gateway.clone(),
        dispatcher(&temp, &workspace),
        sender,
        CancellationToken::new(),
    );
    let mut events = receiver;

    let outcome = engine.run("hi").await.expect("run turn");
    assert_eq!(outcome.text, "Hello");
    assert_eq!(outcome.model, "gateway/coder-pro");
    assert_eq!(outcome.model_calls, 1);
    assert_eq!(outcome.tool_calls, 0);
    assert_eq!(outcome.tokens_used, 8);
    assert_eq!(gateway.request_count(), 1);
    let requests = gateway.requests.lock().expect("requests");
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].model, "gateway/coder-pro");
    assert!(requests[0]
        .messages
        .iter()
        .any(|message| matches!(message, ChatMessage::System { content } if content.contains("AGENTS.md"))));
    drop(requests);

    let events = drain(&mut events);
    assert!(
        events
            .iter()
            .any(|event| matches!(event, AgentEvent::SessionStarted { .. }))
    );
    assert!(events.iter().any(
        |event| matches!(event, AgentEvent::AgentMessageDelta { delta, .. } if delta == "Hello")
    ));
    assert!(
        events
            .iter()
            .any(|event| matches!(event, AgentEvent::TurnCompleted { .. }))
    );
}

#[tokio::test]
async fn tool_calls_are_dispatched_and_results_returned() {
    let temp = TempDir::new().expect("temp dir");
    let workspace = workspace(&temp);
    let gateway = Arc::new(FakeGateway::new(vec![
        vec![
            ChatStreamEvent::ToolCallDelta {
                index: 0,
                id: Some("call-1".to_string()),
                name: Some("echo".to_string()),
                arguments: Some("{\"text\":".to_string()),
            },
            ChatStreamEvent::ToolCallDelta {
                index: 0,
                id: None,
                name: None,
                arguments: Some("\"hi\"}".to_string()),
            },
            ChatStreamEvent::Finished {
                finish_reason: Some("tool_calls".to_string()),
                usage: None,
            },
        ],
        vec![
            ChatStreamEvent::MessageDelta {
                content: "done".to_string(),
            },
            ChatStreamEvent::Finished {
                finish_reason: Some("stop".to_string()),
                usage: None,
            },
        ],
    ]));
    let (sender, receiver) = mpsc::unbounded_channel();
    let mut engine = TurnEngine::new(
        engine_config(ExecutionMode::Auto),
        gateway.clone(),
        dispatcher(&temp, &workspace),
        sender,
        CancellationToken::new(),
    );
    let mut events = receiver;

    let outcome = engine.run("hi").await.expect("run turn");
    assert_eq!(outcome.text, "done");
    assert_eq!(outcome.model_calls, 2);
    assert_eq!(outcome.tool_calls, 1);

    let requests = gateway.requests.lock().expect("requests");
    assert_eq!(requests.len(), 2);
    assert!(matches!(
        requests[1].messages.last(),
        Some(ChatMessage::Tool { tool_call_id, content })
            if tool_call_id == "call-1" && content == "{\"text\":\"hi\"}"
    ));
    drop(requests);

    let events = drain(&mut events);
    assert!(events
        .iter()
        .any(|event| matches!(event, AgentEvent::ToolCallStarted { tool, arguments, .. } if tool == "echo" && *arguments == json!({"text":"hi"}))));
    assert!(events
        .iter()
        .any(|event| matches!(event, AgentEvent::ToolCallFinished { output, .. } if *output == json!({"text":"hi"}))));
}

#[tokio::test]
async fn compaction_shrinks_history_before_model_call() {
    let temp = TempDir::new().expect("temp dir");
    let workspace = workspace(&temp);
    let gateway = Arc::new(FakeGateway::new(vec![vec![
        ChatStreamEvent::MessageDelta {
            content: "ok".to_string(),
        },
        ChatStreamEvent::Finished {
            finish_reason: Some("stop".to_string()),
            usage: None,
        },
    ]]));

    let history = (0..10)
        .flat_map(|turn| {
            [
                ChatMessage::user(format!("q{turn} {}", "x".repeat(200))),
                ChatMessage::assistant(format!("a{turn} {}", "y".repeat(200))),
            ]
        })
        .collect();
    let compactor = ContextCompactor::new(
        &CompactionConfig {
            enabled: true,
            trigger_ratio: 0.80,
            keep_recent_turns: 2,
            strategy: CompactionStrategy::LocalSummary,
            compaction_model: None,
        },
        None,
    );
    let mut config = engine_config(ExecutionMode::Auto);
    config.context_window_tokens = 100;
    let (sender, mut events) = mpsc::unbounded_channel();
    let mut engine = TurnEngine::new(
        config,
        gateway.clone(),
        dispatcher(&temp, &workspace),
        sender,
        CancellationToken::new(),
    )
    .with_compactor(compactor)
    .with_history(history);
    let _ = &mut events;

    engine.run("fresh").await.expect("run turn");
    let requests = gateway.requests.lock().expect("requests");
    let request = &requests[0];
    // prefix (3) + checkpoint (1) + 2 recent turns (4) + new user (1) = 9.
    assert!(
        request.messages.len() <= 9,
        "messages: {}",
        request.messages.len()
    );
    assert!(request.messages.iter().any(|message| matches!(
        message,
        ChatMessage::System { content } if content.contains("Context Compaction Checkpoint")
    )));
}

#[tokio::test]
async fn cancellation_stops_turn_promptly() {
    let temp = TempDir::new().expect("temp dir");
    let workspace = workspace(&temp);
    let token = CancellationToken::new();
    let mut engine = TurnEngine::new(
        engine_config(ExecutionMode::Auto),
        Arc::new(SlowGateway {
            delay: Duration::from_secs(10),
        }),
        dispatcher(&temp, &workspace),
        mpsc::unbounded_channel().0,
        token.clone(),
    );

    let started = Instant::now();
    let run = engine.run("hi");
    tokio::pin!(run);
    tokio::select! {
        () = tokio::time::sleep(Duration::from_millis(50)) => token.cancel(),
        result = &mut run => panic!("expected cancellation, got {result:?}"),
    }
    let error = tokio::time::timeout(Duration::from_millis(500), run)
        .await
        .expect("turn stops within 500ms")
        .expect_err("cancelled");
    assert!(matches!(error, CoreError::Cancelled));
    assert!(started.elapsed() < Duration::from_millis(500));
}

#[test]
fn permission_cap_is_monotonic() {
    assert_eq!(
        cap_mode(ExecutionMode::Normal, ExecutionMode::Auto),
        ExecutionMode::Normal
    );
    assert_eq!(
        cap_mode(ExecutionMode::Normal, ExecutionMode::Plan),
        ExecutionMode::Plan
    );
    assert_eq!(
        cap_mode(ExecutionMode::Auto, ExecutionMode::SkipPermission),
        ExecutionMode::Auto
    );
}

#[tokio::test]
async fn pool_rejects_permission_escalation() {
    let temp = TempDir::new().expect("temp dir");
    let workspace = workspace(&temp);
    let (engine, _events) = build_engine(
        FakeGateway::new(vec![]),
        dispatcher(&temp, &workspace),
        CancellationToken::new(),
        ExecutionMode::Auto,
    );
    let pool = SubagentPool::new(
        SubagentLimits::default(),
        ExecutionMode::Normal,
        CancellationToken::new(),
    );
    let error = pool
        .spawn(SubagentTask {
            prompt: "do something".to_string(),
            engine,
        })
        .await
        .expect_err("escalation must be rejected");
    assert!(matches!(error, CoreError::PermissionEscalation { .. }));
}

#[tokio::test]
async fn cancellation_stops_subagents_within_500ms() {
    let temp = TempDir::new().expect("temp dir");
    let workspace = workspace(&temp);
    let token = CancellationToken::new();
    let (engine, _events) = build_engine(
        SlowGateway {
            delay: Duration::from_secs(10),
        },
        dispatcher(&temp, &workspace),
        token.clone(),
        ExecutionMode::Auto,
    );
    let pool = SubagentPool::new(
        SubagentLimits::default(),
        ExecutionMode::Auto,
        token.clone(),
    );

    let started = Instant::now();
    let spawn = pool.spawn(SubagentTask {
        prompt: "long task".to_string(),
        engine,
    });
    tokio::pin!(spawn);
    tokio::select! {
        () = tokio::time::sleep(Duration::from_millis(50)) => token.cancel(),
        result = &mut spawn => panic!("expected cancellation, got {result:?}"),
    }
    let error = tokio::time::timeout(Duration::from_millis(500), spawn)
        .await
        .expect("subagent stops within 500ms")
        .expect_err("cancelled");
    assert!(matches!(error, CoreError::Cancelled));
    assert!(started.elapsed() < Duration::from_millis(500));
}

#[tokio::test]
async fn recursion_depth_is_enforced() {
    let temp = TempDir::new().expect("temp dir");
    let workspace = workspace(&temp);
    let limits = SubagentLimits {
        max_recursion_depth: 1,
        ..SubagentLimits::default()
    };
    let pool = SubagentPool::new(limits, ExecutionMode::Auto, CancellationToken::new());
    assert!(matches!(
        pool.child_pool(),
        Err(CoreError::RecursionDepthExceeded { .. })
    ));

    let limits = SubagentLimits {
        max_recursion_depth: 2,
        ..SubagentLimits::default()
    };
    let pool = SubagentPool::new(limits, ExecutionMode::Auto, CancellationToken::new());
    let child = pool.child_pool().expect("child pool at depth 1");
    assert!(matches!(
        child.child_pool(),
        Err(CoreError::RecursionDepthExceeded { .. })
    ));

    let (engine, _events) = build_engine(
        FakeGateway::new(vec![]),
        dispatcher(&temp, &workspace),
        CancellationToken::new(),
        ExecutionMode::Auto,
    );
    let zero_pool = SubagentPool::new(
        SubagentLimits {
            max_recursion_depth: 0,
            ..SubagentLimits::default()
        },
        ExecutionMode::Auto,
        CancellationToken::new(),
    );
    let error = zero_pool
        .spawn(SubagentTask {
            prompt: "too deep".to_string(),
            engine,
        })
        .await
        .expect_err("depth must be rejected");
    assert!(matches!(error, CoreError::RecursionDepthExceeded { .. }));
}

#[tokio::test]
async fn parallel_limit_is_enforced() {
    let temp = TempDir::new().expect("temp dir");
    let workspace = workspace(&temp);
    let active = Arc::new(AtomicUsize::new(0));
    let max_active = Arc::new(AtomicUsize::new(0));
    let limits = SubagentLimits {
        max_parallel_subagents: 1,
        ..SubagentLimits::default()
    };
    let pool = Arc::new(SubagentPool::new(
        limits,
        ExecutionMode::Auto,
        CancellationToken::new(),
    ));
    let mut handles = Vec::new();
    for _ in 0..2 {
        let gateway = RecordingGateway {
            active: Arc::clone(&active),
            max_active: Arc::clone(&max_active),
            delay: Duration::from_millis(50),
        };
        let (engine, _events) = build_engine(
            gateway,
            dispatcher(&temp, &workspace),
            CancellationToken::new(),
            ExecutionMode::Auto,
        );
        let pool = Arc::clone(&pool);
        handles.push(tokio::spawn(async move {
            pool.spawn(SubagentTask {
                prompt: "parallel".to_string(),
                engine,
            })
            .await
        }));
    }
    for handle in handles {
        handle.await.expect("join").expect("subagent completes");
    }
    assert_eq!(max_active.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn pool_allows_narrower_mode() {
    let temp = TempDir::new().expect("temp dir");
    let workspace = workspace(&temp);
    let gateway = FakeGateway::new(vec![vec![
        ChatStreamEvent::MessageDelta {
            content: "ok".to_string(),
        },
        ChatStreamEvent::Finished {
            finish_reason: Some("stop".to_string()),
            usage: None,
        },
    ]]);
    let (engine, _events) = build_engine(
        gateway,
        dispatcher(&temp, &workspace),
        CancellationToken::new(),
        ExecutionMode::Plan,
    );
    let pool = SubagentPool::new(
        SubagentLimits::default(),
        ExecutionMode::Auto,
        CancellationToken::new(),
    );
    let result = pool
        .spawn(SubagentTask {
            prompt: "read only".to_string(),
            engine,
        })
        .await
        .expect("narrower mode is allowed");
    assert_eq!(result.output, "ok");
}

#[tokio::test]
async fn cumulative_token_limit_applies_only_when_configured() {
    let temp = TempDir::new().expect("temp dir");
    let tools = dispatcher(&temp, &workspace(&temp));
    for budget in [None, Some(200_000)] {
        let response = vec![ChatStreamEvent::Finished {
            finish_reason: Some("stop".into()),
            usage: Some(Usage {
                prompt_tokens: 199_999,
                completion_tokens: 1,
                total_tokens: 200_000,
            }),
        }];
        let gateway = FakeGateway::new(vec![response.clone(), response]);
        let mut config = engine_config(ExecutionMode::Auto);
        config.token_budget = budget;
        let (sender, _receiver) = mpsc::unbounded_channel();
        let mut engine = TurnEngine::new(
            config,
            Arc::new(gateway),
            tools.clone(),
            sender,
            CancellationToken::new(),
        );
        assert_eq!(
            engine.run("first").await.expect("at limit").tokens_used,
            200_000
        );
        let second = engine.run("second").await;
        if budget.is_some() {
            assert!(matches!(
                second,
                Err(CoreError::TokenBudgetExceeded {
                    token_budget: 200_000
                })
            ));
        } else {
            assert_eq!(second.expect("unlimited").tokens_used, 400_000);
        }
    }
}

#[tokio::test]
async fn interactive_approval_resumes_only_the_selected_call() {
    let temp = TempDir::new().expect("temp dir");
    let calls = (0..2)
        .map(|index| ChatStreamEvent::ToolCallDelta {
            index,
            id: Some(format!("call-{index}")),
            name: Some("echo".into()),
            arguments: Some(json!({ "index": index }).to_string()),
        })
        .collect();
    let gateway = Arc::new(FakeGateway::new(vec![calls, vec![]]));
    let (sender, mut events) = mpsc::unbounded_channel();
    let mut engine = TurnEngine::new(
        engine_config(ExecutionMode::Normal),
        gateway.clone(),
        dispatcher_for(
            &temp,
            &workspace(&temp),
            ExecutionMode::Normal,
            ToolKind::Execute,
        ),
        sender,
        CancellationToken::new(),
    );
    let decisions = engine.enable_approvals();
    let turn = tokio::spawn(async move { engine.run("run twice").await });
    for (index, approved) in [true, false].into_iter().enumerate() {
        let (id, args) = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if let AgentEvent::ApprovalRequested {
                    call_id, arguments, ..
                } = events.recv().await.expect("open event stream")
                {
                    break (call_id, arguments);
                }
            }
        })
        .await
        .expect("approval prompt");
        assert_eq!(args, json!({ "index": index }));
        assert_eq!(gateway.request_count(), 1);
        decisions
            .send((CallId::new(), !approved))
            .expect("unrelated decision");
        decisions.send((id, approved)).expect("matching decision");
    }
    tokio::time::timeout(Duration::from_secs(5), turn)
        .await
        .expect("turn resumed")
        .expect("task")
        .expect("turn");
    let requests = gateway.requests.lock().expect("requests");
    assert_eq!(requests.len(), 2);
    let results: Vec<_> = requests[1]
        .messages
        .iter()
        .filter_map(|message| match message {
            ChatMessage::Tool {
                tool_call_id,
                content,
            } => Some((
                tool_call_id.as_str(),
                serde_json::from_str::<Value>(content).expect("tool result"),
            )),
            _ => None,
        })
        .collect();
    assert_eq!(
        results,
        vec![
            ("call-0", json!({"index": 0})),
            (
                "call-1",
                json!({"error":"user denied tool call","rule_id":"user_approval"})
            )
        ]
    );
}

#[tokio::test]
async fn switching_model_and_mode_preserves_conversation_and_budget() {
    let temp = TempDir::new().expect("temp");
    let root = workspace(&temp);
    let finished = ChatStreamEvent::Finished {
        finish_reason: Some("stop".into()),
        usage: Some(Usage {
            prompt_tokens: 5,
            completion_tokens: 1,
            total_tokens: 6,
        }),
    };
    let gateway = Arc::new(FakeGateway::new(vec![
        vec![
            ChatStreamEvent::MessageDelta {
                content: "Saved.".into(),
            },
            finished.clone(),
        ],
        vec![ChatStreamEvent::ToolCallDelta {
            index: 0,
            id: Some("c1".into()),
            name: Some("echo".into()),
            arguments: Some("{}".into()),
        }],
        vec![finished.clone()],
        vec![finished],
    ]));
    let (sender, _rx) = mpsc::unbounded_channel();
    let mut config = engine_config(ExecutionMode::Auto);
    config.token_budget = Some(12);
    let mut engine = TurnEngine::new(
        config,
        gateway.clone(),
        dispatcher(&temp, &root),
        sender,
        CancellationToken::new(),
    );
    engine.run("Remember 42.").await.expect("first turn");
    let history = engine.history().to_vec();
    engine.set_model("other".into(), 50_000);
    engine.set_dispatcher(dispatcher_for(
        &temp,
        &root,
        ExecutionMode::Plan,
        ToolKind::Execute,
    ));
    let result = engine.run("Continue.").await.expect("second turn");
    assert_eq!(result.tokens_used, 12);
    let usage = engine.usage();
    assert_eq!(usage.reported_tokens, 12);
    assert_eq!(usage.budget, Some(12));
    assert_eq!(usage.context_tokens, engine.context_tokens());
    assert_eq!(usage.window_tokens, 50_000);
    assert_eq!(usage.model_calls, 3);
    assert_eq!(usage.tool_calls, 1);
    {
        let requests = gateway.requests.lock().expect("requests");
        assert_eq!(requests[1].model, "other");
        let mut expected = history;
        expected.push(ChatMessage::user("Continue."));
        assert!(requests[1].messages.ends_with(&expected));
        assert!(
            matches!(requests[2].messages.last(), Some(ChatMessage::Tool { content, .. }) if content.contains("permission_policy"))
        );
    }
    assert!(matches!(
        engine.run("Again.").await,
        Err(CoreError::TokenBudgetExceeded { token_budget: 12 })
    ));
}

fn tool_round(number: usize, name: &str, argument: usize) -> Vec<ChatStreamEvent> {
    vec![ChatStreamEvent::ToolCallDelta {
        index: 0,
        id: Some(format!("call-{number}")),
        name: Some(name.into()),
        arguments: Some(json!({"value":argument}).to_string()),
    }]
}

#[tokio::test]
async fn auto_recovers_from_unknown_tool_and_continues_past_32_calls() {
    let temp = TempDir::new().unwrap();
    let mut rounds = vec![tool_round(0, "unknown", 0)];
    rounds.extend((1..36).map(|i| tool_round(i, "echo", i)));
    rounds.push(vec![]);
    let gateway = Arc::new(FakeGateway::new(rounds));
    let mut config = engine_config(ExecutionMode::Auto);
    config.max_turns = dutch_config::ExecutionConfig::default().max_turns;
    let (tx, _rx) = mpsc::unbounded_channel();
    let mut engine = TurnEngine::new(
        config,
        gateway.clone(),
        dispatcher(&temp, &workspace(&temp)),
        tx,
        CancellationToken::new(),
    );
    assert_eq!(engine.run("go").await.unwrap().model_calls, 37);
    let requests = gateway.requests.lock().unwrap();
    assert!(
        matches!(requests[1].messages.last(), Some(ChatMessage::Tool {content, ..}) if content.contains("unknown tool"))
    );
}

#[tokio::test]
async fn stops_on_repeated_cycle_or_explicit_limit() {
    let temp = TempDir::new().unwrap();
    let tools = dispatcher(&temp, &workspace(&temp));
    for limit in [None, Some(2)] {
        let mut config = engine_config(ExecutionMode::Auto);
        config.max_turns = limit;
        let gateway = Arc::new(FakeGateway::new(
            (0..8).map(|i| tool_round(i, "echo", i % 2)).collect(),
        ));
        let (tx, _rx) = mpsc::unbounded_channel();
        let mut engine = TurnEngine::new(
            config,
            gateway.clone(),
            tools.clone(),
            tx,
            CancellationToken::new(),
        );
        let error = engine.run("go").await.expect_err("stopped");
        match limit {
            None => {
                assert!(matches!(error, CoreError::NoProgress { period: 2 }));
                assert_eq!(gateway.request_count(), 6);
            }
            Some(_) => {
                assert!(matches!(
                    error,
                    CoreError::MaxTurnsExceeded { max_turns: 2 }
                ));
                assert_eq!(gateway.request_count(), 2);
            }
        }
    }
}

#[tokio::test]
async fn transport_failure_stops_auto_and_completes_pending_tool_history() {
    let temp = TempDir::new().unwrap();
    let calls = vec![
        ChatStreamEvent::ToolCallDelta {
            index: 0,
            id: Some("broken".into()),
            name: Some("echo".into()),
            arguments: Some(r#"{"simulate_disconnect":true}"#.into()),
        },
        ChatStreamEvent::ToolCallDelta {
            index: 1,
            id: Some("later".into()),
            name: Some("echo".into()),
            arguments: Some("{}".into()),
        },
    ];
    let gateway = Arc::new(FakeGateway::new(vec![calls]));
    let (tx, _rx) = mpsc::unbounded_channel();
    let mut engine = TurnEngine::new(
        engine_config(ExecutionMode::Auto),
        gateway.clone(),
        dispatcher(&temp, &workspace(&temp)),
        tx,
        CancellationToken::new(),
    );
    let error = engine.run("go").await.unwrap_err();
    assert!(
        matches!(error, CoreError::Tool(ToolError::Io { ref source, .. }) if source.kind() == std::io::ErrorKind::ConnectionReset)
    );
    assert_eq!(gateway.request_count(), 1);
    assert!(
        matches!(engine.history().last(), Some(ChatMessage::Tool { tool_call_id, content }) if tool_call_id == "later" && content.contains("skipped"))
    );
}

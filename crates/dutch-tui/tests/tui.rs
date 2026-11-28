#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use dutch_protocol::{AgentEvent, AgentId, AgentRuntimeKind, CallId, ExecutionMode};
use dutch_tui::{
    ApprovalRequest, DiffView, MemoryStatus, SessionStatus, SubagentNode, TuiAction, TuiApp,
    TuiEvent, render_diff, render_markdown,
};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use serde_json::json;

fn status(runtime: AgentRuntimeKind) -> SessionStatus {
    SessionStatus {
        runtime,
        model: "gateway/coder-pro".to_string(),
        mode: ExecutionMode::Normal,
        context_used_tokens: 50_000,
        context_window_tokens: 100_000,
        memory: MemoryStatus::Off,
    }
}

fn render(app: &mut TuiApp, width: u16, height: u16) -> String {
    let backend = TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend).expect("terminal");
    terminal.draw(|frame| app.render(frame)).expect("draw");
    terminal
        .backend()
        .buffer()
        .content()
        .iter()
        .map(ratatui::buffer::Cell::symbol)
        .collect()
}

fn key(code: KeyCode) -> TuiEvent {
    TuiEvent::Key(KeyEvent::new(code, KeyModifiers::NONE))
}

fn enter() -> TuiEvent {
    key(KeyCode::Enter)
}

#[test]
fn status_bar_renders_runtime_model_mode_context_memory() {
    let mut app = TuiApp::new(status(AgentRuntimeKind::Single));
    let screen = render(&mut app, 120, 10);

    assert!(screen.contains("Runtime: Single"));
    assert!(screen.contains("gateway/coder-pro"));
    assert!(screen.contains("Mode: Normal"));
    assert!(screen.contains("Context: 50%"));
    assert!(screen.contains("Memory: Off"));
}

#[test]
fn orchestrator_panel_renders_subagents() {
    let mut app = TuiApp::new(status(AgentRuntimeKind::Orchestrator));
    app.subagents = vec![SubagentNode {
        id: "code_edit".to_string(),
        model: "gateway/coder".to_string(),
        status: "running".to_string(),
        children: Vec::new(),
    }];
    let screen = render(&mut app, 120, 12);

    assert!(screen.contains("Subagents"));
    assert!(screen.contains("code_edit"));
    assert!(screen.contains("gateway/coder"));
    assert!(screen.contains("running"));
}

#[test]
fn approval_overlay_renders_tool_and_diff() {
    let mut app = TuiApp::new(status(AgentRuntimeKind::Single));
    app.handle_event(TuiEvent::Approval(ApprovalRequest {
        call_id: CallId::new(),
        tool: "apply_patch".to_string(),
        arguments: json!({ "patch": "*** Begin Patch" }),
        prompt_warning: "wants to modify the workspace".to_string(),
        diff: Some(DiffView::from_patch(
            "*** Begin Patch\n*** Update File: src/lib.rs\n@@\n-old\n+new\n*** End Patch",
        )),
    }));

    let screen = render(&mut app, 100, 20);
    assert!(screen.contains("Approval required"));
    assert!(screen.contains("apply_patch"));
    assert!(screen.contains("wants to modify the workspace"));

    app.handle_event(key(KeyCode::Char('d')));
    let screen = render(&mut app, 100, 20);
    assert!(screen.contains("+new"));
}

#[test]
fn slash_commands_are_parsed() {
    let mut app = TuiApp::new(status(AgentRuntimeKind::Single));

    app.input = "/mode plan".to_string();
    assert_eq!(
        app.handle_event(enter()),
        vec![TuiAction::SetMode(ExecutionMode::Plan)]
    );
    app.input = "/model gateway/reasoning".to_string();
    assert_eq!(
        app.handle_event(enter()),
        vec![TuiAction::SetModel("gateway/reasoning".to_string())]
    );
    app.input = "/compact".to_string();
    assert_eq!(app.handle_event(enter()), vec![TuiAction::Compact]);

    for (command, expected) in [
        ("/dag", TuiAction::ShowDag),
        ("/mcp", TuiAction::ShowMcp),
        ("/skills", TuiAction::ShowSkills),
        ("/agents-md", TuiAction::ShowAgentsMd),
        ("/audit", TuiAction::ShowAudit),
    ] {
        app.input = command.to_string();
        assert_eq!(app.handle_event(enter()), vec![expected.clone()]);
    }
}

#[test]
fn plain_input_is_submitted() {
    let mut app = TuiApp::new(status(AgentRuntimeKind::Single));
    app.handle_event(key(KeyCode::Char('h')));
    app.handle_event(key(KeyCode::Char('i')));
    let actions = app.handle_event(enter());
    assert_eq!(actions, vec![TuiAction::Submit("hi".to_string())]);
    assert_eq!(app.last_submission.as_deref(), Some("hi"));
}

#[test]
fn core_events_update_transcript() {
    let agent_id = AgentId::new();
    let mut app = TuiApp::new(status(AgentRuntimeKind::Single));
    app.handle_event(TuiEvent::Core(AgentEvent::AgentMessageDelta {
        agent_id,
        delta: "Hel".to_string(),
    }));
    app.handle_event(TuiEvent::Core(AgentEvent::AgentMessageDelta {
        agent_id,
        delta: "lo".to_string(),
    }));
    app.handle_event(TuiEvent::Core(AgentEvent::ToolCallStarted {
        agent_id,
        call_id: CallId::new(),
        tool: "read_file".to_string(),
        arguments: json!({ "path": "README.md" }),
    }));
    app.handle_event(TuiEvent::Core(AgentEvent::ToolCallFinished {
        agent_id,
        call_id: CallId::new(),
        output: json!("content"),
    }));
    app.handle_event(TuiEvent::Core(AgentEvent::TurnCompleted { agent_id }));

    let screen = render(&mut app, 120, 20);
    assert!(screen.contains("Hello"));
    assert!(screen.contains("read_file"));
    assert!(screen.contains("content"));
}

#[test]
fn approval_keys_produce_actions() {
    let mut app = TuiApp::new(status(AgentRuntimeKind::Single));
    let call_id = CallId::new();
    app.approval = Some(ApprovalRequest {
        call_id: call_id.clone(),
        tool: "shell_exec".to_string(),
        arguments: json!({ "cmd": "ls" }),
        prompt_warning: "wants to execute".to_string(),
        diff: None,
    });

    let approved = app.handle_event(key(KeyCode::Char('y')));
    assert_eq!(
        approved,
        vec![TuiAction::Approve {
            call_id: call_id.clone(),
            approved: true
        }]
    );

    app.approval = Some(ApprovalRequest {
        call_id,
        tool: "shell_exec".to_string(),
        arguments: json!({ "cmd": "ls" }),
        prompt_warning: "wants to execute".to_string(),
        diff: None,
    });
    let denied = app.handle_event(key(KeyCode::Char('n')));
    assert!(matches!(
        denied.as_slice(),
        [TuiAction::Approve {
            approved: false,
            ..
        }]
    ));
}

#[test]
fn markdown_and_diff_rendering() {
    let markdown = render_markdown("# Title\n\n- item\n`code`");
    assert_eq!(markdown.len(), 4);
    assert!(
        markdown[0]
            .spans
            .iter()
            .any(|span| span.content.contains("Title"))
    );

    let diff = DiffView::from_patch(
        "*** Begin Patch\n*** Update File: src/lib.rs\n@@\n-old\n+new\n*** End Patch",
    );
    assert_eq!(diff.path, "src/lib.rs");
    let lines = render_diff(&diff);
    let text: String = lines
        .iter()
        .map(|line| {
            line.spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect::<String>()
        })
        .collect();
    assert!(text.contains("+new"));
    assert!(text.contains("-old"));
}

#[test]
fn escape_quits() {
    let mut app = TuiApp::new(status(AgentRuntimeKind::Single));
    assert_eq!(app.handle_event(key(KeyCode::Esc)), vec![TuiAction::Quit]);
}

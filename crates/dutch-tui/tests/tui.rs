#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use dutch_protocol::{AgentEvent, AgentId, AgentRuntimeKind, CallId, ExecutionMode};
use dutch_tui::{
    ApprovalRequest, DiffView, LineKind, MemoryStatus, ModelOption, SessionStatus, SubagentNode,
    TuiAction, TuiApp, TuiEvent, render_diff, render_markdown,
};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::style::Color;
use serde_json::{Value, json};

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

fn typed(app: &mut TuiApp, text: &str) {
    for character in text.chars() {
        app.handle_event(key(KeyCode::Char(character)));
    }
}

fn completion_labels(app: &TuiApp) -> Vec<&str> {
    app.completions
        .iter()
        .map(|completion| completion.label.as_str())
        .collect()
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
        ("/usage", TuiAction::ShowUsage),
        ("/dag", TuiAction::ShowDag),
        ("/mcp", TuiAction::ShowMcp),
        ("/skills", TuiAction::ShowSkills),
        ("/agents-md", TuiAction::ShowAgentsMd),
        ("/agents_md", TuiAction::ShowAgentsMd),
        ("/audit", TuiAction::ShowAudit),
        ("/quit", TuiAction::Quit),
        ("/exit", TuiAction::Quit),
    ] {
        app.input = command.to_string();
        assert_eq!(app.handle_event(enter()), vec![expected.clone()]);
    }
}

#[test]
fn slash_completion_filters_commands_by_prefix() {
    let mut app = TuiApp::new(status(AgentRuntimeKind::Single));

    typed(&mut app, "/");
    assert!(completion_labels(&app).contains(&"/usage"));

    typed(&mut app, "m");
    assert_eq!(completion_labels(&app), vec!["/mode", "/model", "/mcp"]);

    typed(&mut app, "o");
    assert_eq!(completion_labels(&app), vec!["/mode", "/model"]);

    typed(&mut app, "d");
    assert_eq!(completion_labels(&app), vec!["/mode", "/model"]);

    typed(&mut app, "e");
    assert_eq!(completion_labels(&app), vec!["/mode", "/model"]);
}

#[test]
fn slash_completion_hides_for_plain_text_and_arguments() {
    let mut app = TuiApp::new(status(AgentRuntimeKind::Single));
    typed(&mut app, "hello");
    assert!(!app.completion_active());

    let mut arguments = TuiApp::new(status(AgentRuntimeKind::Single));
    typed(&mut arguments, "/mode ");
    assert!(!arguments.completion_active());
}

#[test]
fn slash_completion_is_case_insensitive_and_matches_aliases() {
    let mut app = TuiApp::new(status(AgentRuntimeKind::Single));
    typed(&mut app, "/M");
    assert_eq!(completion_labels(&app), vec!["/mode", "/model", "/mcp"]);

    let mut alias = TuiApp::new(status(AgentRuntimeKind::Single));
    typed(&mut alias, "/agents_");
    assert_eq!(completion_labels(&alias), vec!["/agents-md"]);
}

fn model_options() -> Vec<ModelOption> {
    vec![
        ModelOption {
            id: "gateway/coder".to_string(),
            description: "gateway · ctx 128000".to_string(),
        },
        ModelOption {
            id: "gateway/coder-pro".to_string(),
            description: "gateway · ctx 200000".to_string(),
        },
        ModelOption {
            id: "gateway/reasoning".to_string(),
            description: "gateway · ctx 200000".to_string(),
        },
    ]
}

#[test]
fn model_completion_lists_and_filters_available_models() {
    let mut app = TuiApp::new(status(AgentRuntimeKind::Single));
    app.set_available_models(model_options());
    typed(&mut app, "/model");
    assert_eq!(
        completion_labels(&app),
        vec!["gateway/coder", "gateway/coder-pro", "gateway/reasoning"]
    );

    typed(&mut app, " coder");
    assert_eq!(
        completion_labels(&app),
        vec!["gateway/coder", "gateway/coder-pro"]
    );
}

#[test]
fn model_completion_enter_selects_model() {
    let mut app = TuiApp::new(status(AgentRuntimeKind::Single));
    app.set_available_models(model_options());
    typed(&mut app, "/model");

    assert_eq!(
        app.handle_event(enter()),
        vec![TuiAction::SetModel("gateway/coder".to_string())]
    );
    assert!(app.input.is_empty());
}

#[test]
fn model_completion_tab_fills_model_without_submitting() {
    let mut app = TuiApp::new(status(AgentRuntimeKind::Single));
    app.set_available_models(model_options());
    typed(&mut app, "/model");

    app.handle_event(key(KeyCode::Tab));
    assert_eq!(app.input, "/model gateway/coder");
    assert!(!app.completion_active());

    assert_eq!(
        app.handle_event(enter()),
        vec![TuiAction::SetModel("gateway/coder".to_string())]
    );
}

#[test]
fn model_completion_falls_back_to_commands_when_catalog_is_empty() {
    let mut app = TuiApp::new(status(AgentRuntimeKind::Single));
    typed(&mut app, "/model");
    assert_eq!(completion_labels(&app), vec!["/model"]);
}

#[test]
fn model_completion_renders_models() {
    let mut app = TuiApp::new(status(AgentRuntimeKind::Single));
    app.set_available_models(model_options());
    typed(&mut app, "/model");
    let screen = render(&mut app, 100, 20);

    assert!(screen.contains("Models"));
    assert!(screen.contains("gateway/coder"));
    assert!(screen.contains("gateway/reasoning"));
}

#[test]
fn model_command_validates_against_catalog() {
    let mut app = TuiApp::new(status(AgentRuntimeKind::Single));
    app.set_available_models(model_options());

    app.input = "/model GATEWAY/CODER".to_string();
    assert_eq!(
        app.handle_event(enter()),
        vec![TuiAction::SetModel("gateway/coder".to_string())]
    );

    app.input = "/model unknown".to_string();
    assert!(app.handle_event(enter()).is_empty());
    assert!(
        app.notice
            .as_deref()
            .is_some_and(|notice| notice.contains("unknown model"))
    );
}

#[test]
fn slash_completion_tab_accepts_selected_command() {
    let mut app = TuiApp::new(status(AgentRuntimeKind::Single));
    typed(&mut app, "/mo");
    app.handle_event(key(KeyCode::Tab));

    assert_eq!(app.input, "/mode ");
    assert!(!app.completion_active());

    let mut second = TuiApp::new(status(AgentRuntimeKind::Single));
    typed(&mut second, "/m");
    second.handle_event(key(KeyCode::Down));
    second.handle_event(key(KeyCode::Tab));
    assert_eq!(second.input, "/model ");
}

#[test]
fn slash_completion_enter_completes_prefix_but_submits_exact_command() {
    let mut app = TuiApp::new(status(AgentRuntimeKind::Single));
    typed(&mut app, "/comp");
    assert!(app.handle_event(enter()).is_empty());
    assert_eq!(app.input, "/compact");
    assert!(!app.completion_active());

    assert_eq!(app.handle_event(enter()), vec![TuiAction::Compact]);

    typed(&mut app, "/compact");
    assert_eq!(app.handle_event(enter()), vec![TuiAction::Compact]);
}

#[test]
fn slash_completion_escape_closes_popup_without_quitting() {
    let mut app = TuiApp::new(status(AgentRuntimeKind::Single));
    typed(&mut app, "/m");

    assert!(app.handle_event(key(KeyCode::Esc)).is_empty());
    assert!(!app.quit);
    assert!(!app.completion_active());
    assert_eq!(app.input, "/m");

    assert!(app.handle_event(key(KeyCode::Esc)).is_empty());
    assert!(!app.quit);
}

#[test]
fn slash_completion_renders_popup_above_input() {
    let mut app = TuiApp::new(status(AgentRuntimeKind::Single));
    typed(&mut app, "/m");
    let screen = render(&mut app, 100, 20);

    assert!(screen.contains("Commands"));
    assert!(screen.contains("/mode"));
    assert!(screen.contains("/model"));
    assert!(screen.contains("switch permission mode"));

    let mut plain = TuiApp::new(status(AgentRuntimeKind::Single));
    typed(&mut plain, "hello");
    let screen = render(&mut plain, 100, 20);
    assert!(!screen.contains("Commands"));
}

#[test]
fn help_lists_all_registered_commands() {
    let mut app = TuiApp::new(status(AgentRuntimeKind::Single));
    typed(&mut app, "/help");
    assert!(app.handle_event(enter()).is_empty());

    let notice = app.notice.as_deref().unwrap_or_default();
    assert!(notice.contains("/mode"));
    assert!(notice.contains("/model"));
    assert!(notice.contains("/agents-md"));
    assert!(notice.contains("/help"));
    assert!(notice.contains("/quit"));
}

#[test]
fn notice_is_dismissed_by_next_key_press() {
    let mut app = TuiApp::new(status(AgentRuntimeKind::Single));
    app.handle_event(TuiEvent::Notice(
        "Context ~1/1000 tokens · Reported tokens 3".to_string(),
    ));
    assert!(app.notice.is_some());
    assert!(render(&mut app, 120, 20).contains("Reported tokens"));

    app.handle_event(key(KeyCode::Char('a')));
    assert!(app.notice.is_none());
    assert!(!render(&mut app, 120, 20).contains("Reported tokens"));
}

#[test]
fn notice_survives_events_but_not_user_input() {
    let agent_id = AgentId::new();
    let mut app = TuiApp::new(status(AgentRuntimeKind::Single));
    app.handle_event(TuiEvent::Notice("usage shown".to_string()));
    app.handle_event(TuiEvent::Core(AgentEvent::TurnCompleted { agent_id }));
    assert!(app.notice.is_some(), "core events must keep the notice");

    app.handle_event(key(KeyCode::Char('x')));
    assert!(app.notice.is_none(), "a key press must dismiss the notice");
}

#[test]
fn notice_dismissal_does_not_swallow_commands() {
    let mut app = TuiApp::new(status(AgentRuntimeKind::Single));
    app.handle_event(TuiEvent::Notice("stale notice".to_string()));

    typed(&mut app, "/help");
    let actions = app.handle_event(enter());
    assert!(actions.is_empty());
    assert!(
        app.notice
            .as_deref()
            .is_some_and(|notice| notice.contains("commands:"))
    );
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
fn escape_does_not_quit_the_agent() {
    let mut app = TuiApp::new(status(AgentRuntimeKind::Single));
    assert!(app.handle_event(key(KeyCode::Esc)).is_empty());
    assert!(!app.quit);
}

#[test]
fn quit_command_exits_the_agent() {
    let mut app = TuiApp::new(status(AgentRuntimeKind::Single));
    typed(&mut app, "/quit");
    assert_eq!(app.handle_event(enter()), vec![TuiAction::Quit]);
}

#[test]
fn input_line_has_subtle_background_highlight() {
    let mut app = TuiApp::new(status(AgentRuntimeKind::Single));
    typed(&mut app, "hello");

    let backend = TestBackend::new(40, 10);
    let mut terminal = Terminal::new(backend).expect("terminal");
    terminal.draw(|frame| app.render(frame)).expect("draw");
    let buffer = terminal.backend().buffer();

    let input_row = 8;
    assert_eq!(buffer[(1, input_row)].bg, Color::Rgb(30, 34, 44));
    assert_eq!(buffer[(1, input_row)].fg, Color::Cyan);
    assert_eq!(buffer[(3, input_row)].fg, Color::White);
    assert_eq!(buffer[(1, 9)].bg, Color::Cyan);
}

#[test]
fn tool_output_renders_first_lines_and_more_count() {
    let agent_id = AgentId::new();
    let call_id = CallId::new();
    let mut app = TuiApp::new(status(AgentRuntimeKind::Single));

    app.handle_event(TuiEvent::Core(AgentEvent::ToolCallStarted {
        agent_id,
        call_id: call_id.clone(),
        tool: "list_dir".to_string(),
        arguments: json!({ "path": "." }),
    }));

    let entries: Vec<Value> = (0..10)
        .map(|index| {
            json!({
                "name": format!("file{index}.rs"),
                "path": format!("file{index}.rs"),
                "is_dir": false,
            })
        })
        .collect();
    app.handle_event(TuiEvent::Core(AgentEvent::ToolCallFinished {
        agent_id,
        call_id,
        output: Value::Array(entries),
    }));

    let texts: Vec<&str> = app
        .transcript
        .iter()
        .map(|line| line.text.as_str())
        .collect();
    assert_eq!(texts[0], "→ list_dir {\"path\":\".\"}");
    assert_eq!(
        &texts[1..6],
        &["file0.rs", "file1.rs", "file2.rs", "file3.rs", "file4.rs",]
    );
    assert_eq!(texts[6], "5 more");
    assert_eq!(app.transcript.len(), 7);

    let screen = render(&mut app, 80, 20);
    assert!(screen.contains("│ file0.rs"));
    assert!(screen.contains("└ 5 more"));
}

#[test]
fn tool_output_handles_shell_exec_object() {
    let agent_id = AgentId::new();
    let call_id = CallId::new();
    let mut app = TuiApp::new(status(AgentRuntimeKind::Single));
    app.handle_event(TuiEvent::Core(AgentEvent::ToolCallStarted {
        agent_id,
        call_id: call_id.clone(),
        tool: "shell_exec".to_string(),
        arguments: json!({ "cmd": "printf 'a\\nb\\nc\\nd\\ne\\nf'" }),
    }));
    app.handle_event(TuiEvent::Core(AgentEvent::ToolCallFinished {
        agent_id,
        call_id,
        output: json!({
            "stdout": "a\nb\nc\nd\ne\nf",
            "stderr": "",
            "exit_code": 0,
            "truncated": false
        }),
    }));

    let texts: Vec<&str> = app
        .transcript
        .iter()
        .map(|line| line.text.as_str())
        .collect();
    assert_eq!(&texts[1..6], &["a", "b", "c", "d", "e"]);
    assert_eq!(texts[6], "2 more");
}

#[test]
fn working_indicator_tracks_turn_and_approval() {
    let mut app = TuiApp::new(status(AgentRuntimeKind::Single));
    typed(&mut app, "hello");
    app.handle_event(enter());

    assert!(app.is_working());
    let label = app.working_label().expect("working label");
    assert!(label.contains("Working ("));
    assert!(label.ends_with("s)"));

    let agent_id = AgentId::new();
    app.handle_event(TuiEvent::Core(AgentEvent::ToolCallStarted {
        agent_id,
        call_id: CallId::new(),
        tool: "read_file".to_string(),
        arguments: json!({ "path": "README.md" }),
    }));
    assert!(app.is_working());

    app.handle_event(TuiEvent::Core(AgentEvent::TurnCompleted { agent_id }));
    assert!(!app.is_working());

    typed(&mut app, "again");
    app.handle_event(enter());
    assert!(app.is_working());
    app.handle_event(TuiEvent::Approval(ApprovalRequest {
        call_id: CallId::new(),
        tool: "shell_exec".to_string(),
        arguments: json!({ "cmd": "ls" }),
        prompt_warning: "wants to execute".to_string(),
        diff: None,
    }));
    assert!(!app.is_working());
}

#[test]
fn working_indicator_renders_live_label() {
    let mut app = TuiApp::new(status(AgentRuntimeKind::Single));
    typed(&mut app, "hello");
    app.handle_event(enter());
    let screen = render(&mut app, 80, 10);
    assert!(screen.contains("Working ("));
}

#[test]
fn transcript_follows_latest_output_and_scrolls_up() {
    let mut app = TuiApp::new(status(AgentRuntimeKind::Single));
    for index in 0..100 {
        app.push_line(LineKind::Tool, format!("line {index}"));
    }
    app.push_line(LineKind::ToolOutput, "latest output");

    let screen = render(&mut app, 40, 10);
    assert!(screen.contains("latest output"));
    assert!(!screen.contains("line 0"));

    app.handle_event(key(KeyCode::Up));
    let screen = render(&mut app, 40, 10);
    assert!(!screen.contains("latest output"));
}

#[test]
fn manual_compaction_result_is_visible_after_a_long_transcript() {
    let mut app = TuiApp::new(status(AgentRuntimeKind::Single));
    for index in 0..30 {
        app.push_line(LineKind::System, format!("entry {index}"));
    }
    for (after, message) in [(200, "context unchanged"), (100, "context compacted")] {
        typed(&mut app, "/compact");
        assert_eq!(app.handle_event(enter()), vec![TuiAction::Compact]);
        app.handle_event(TuiEvent::Notice("compaction requested".into()));
        app.handle_event(TuiEvent::CompactionFinished { before: 200, after });
        let screen = render(&mut app, 100, 10);
        assert!(screen.contains(message));
        assert!(!screen.contains("compaction requested"));
        assert_eq!(app.status.context_used_tokens, after);
    }
}

#[test]
fn status_tracks_current_context_including_small_prompts() {
    let mut app = TuiApp::new(status(AgentRuntimeKind::Single));
    for (tokens, label) in [(0, "0%"), (25, "<1%"), (12_000, "12%"), (2_000, "2%")] {
        app.handle_event(TuiEvent::ContextUsage(tokens));
        assert!(render(&mut app, 120, 10).contains(&format!("Context: {label}")));
    }
}

#[test]
fn wheel_scrolls_transcript_under_pointer_in_both_directions() {
    use crossterm::event::{MouseEvent, MouseEventKind};
    let mut app = TuiApp::new(status(AgentRuntimeKind::Single));
    for index in 0..25 {
        app.push_line(LineKind::Tool, format!("entry {index}"));
    }
    let wheel = |kind, row| {
        TuiEvent::Mouse(MouseEvent {
            kind,
            column: 2,
            row,
            modifiers: KeyModifiers::NONE,
        })
    };
    let latest = render(&mut app, 60, 15);
    app.handle_event(wheel(MouseEventKind::ScrollUp, 14));
    assert_eq!(render(&mut app, 60, 15), latest);
    app.handle_event(wheel(MouseEventKind::ScrollUp, 2));
    assert!(!render(&mut app, 60, 15).contains("entry 24"));
    app.handle_event(wheel(MouseEventKind::ScrollDown, 2));
    assert_eq!(render(&mut app, 60, 15), latest);
}

#[test]
fn wrapped_unicode_input_keeps_cursor_and_last_line_visible() {
    let mut app = TuiApp::new(status(AgentRuntimeKind::Single));
    let mut terminal = Terminal::new(TestBackend::new(12, 10)).unwrap();
    app.handle_event(TuiEvent::Paste(
        "строка\nстрока\nстрока\nстрока\n12345678界é".into(),
    ));
    terminal.draw(|f| app.render(f)).unwrap();
    let cursor = terminal.get_cursor_position().unwrap();
    assert_eq!((cursor.x, cursor.y), (6, 8));
    let buf = terminal.backend().buffer();
    assert_eq!(buf[(3, 8)].symbol(), "界");
    assert_eq!(buf[(5, 8)].symbol(), "é");
    assert_eq!(app.input.lines().count(), 5);
}

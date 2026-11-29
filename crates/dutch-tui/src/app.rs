//! Pure TUI state machine; rendering is separated from terminal I/O.

use std::collections::HashSet;
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseEventKind};
use dutch_protocol::{AgentEvent, AgentRuntimeKind, CallId, ExecutionMode};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph, Wrap};
use serde_json::Value;

use crate::commands::{SLASH_COMMANDS, complete_slash_commands};
use crate::markdown::{render_diff, render_markdown};
use crate::model::{
    ApprovalRequest, ChatLine, Completion, CompletionKind, DiffView, LineKind, ModelOption,
    SessionStatus, SubagentNode, TuiAction, TuiEvent,
};
use crate::tool_output::{format_tool_arguments, format_tool_output};

const MAX_VISIBLE_COMPLETIONS: usize = 6;
const MAX_TOOL_OUTPUT_LINES: usize = 5;
const INPUT_BACKGROUND: Color = Color::Rgb(30, 34, 44);
const SPINNER: &[char] = &['⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧', '⠇', '⠏'];

/// Interactive TUI application state.
#[derive(Debug, Clone)]
pub struct TuiApp {
    /// Status bar state.
    pub status: SessionStatus,
    /// Transcript entries.
    pub transcript: Vec<ChatLine>,
    /// Currently streaming assistant text.
    pub stream: String,
    /// Current input line.
    pub input: String,
    /// Models available for the `/model` command.
    pub available_models: Vec<ModelOption>,
    /// Completion items matching the current input prefix.
    pub completions: Vec<Completion>,
    /// Selected index in the completion list.
    pub completion_index: usize,
    /// Pending approval overlay.
    pub approval: Option<ApprovalRequest>,
    /// Inline diff shown in the transcript.
    pub diff: Option<DiffView>,
    /// Subagent tree for orchestrator mode.
    pub subagents: Vec<SubagentNode>,
    /// Informational notice.
    pub notice: Option<String>,
    transcript_area: Rect,
    /// Scroll offset.
    pub scroll: u16,
    /// Whether the approval overlay shows the diff.
    pub show_diff: bool,
    /// Last submitted user prompt.
    pub last_submission: Option<String>,
    /// Quit flag.
    pub quit: bool,
    /// When the current job started, if any.
    working_since: Option<Instant>,
    /// Tool calls that have started but not finished.
    pending_tools: HashSet<CallId>,
}

impl TuiApp {
    /// Creates an application with the given status.
    #[must_use]
    pub fn new(status: SessionStatus) -> Self {
        Self {
            status,
            transcript: Vec::new(),
            stream: String::new(),
            input: String::new(),
            available_models: Vec::new(),
            completions: Vec::new(),
            completion_index: 0,
            approval: None,
            diff: None,
            subagents: Vec::new(),
            notice: None,
            transcript_area: Rect::default(),
            scroll: 0,
            show_diff: false,
            last_submission: None,
            quit: false,
            working_since: None,
            pending_tools: HashSet::new(),
        }
    }

    /// Appends a transcript line.
    pub fn push_line(&mut self, kind: LineKind, text: impl Into<String>) {
        self.transcript.push(ChatLine {
            text: text.into(),
            kind,
        });
        self.scroll = 0;
    }

    /// Whether the agent is processing a job.
    #[must_use]
    pub fn is_working(&self) -> bool {
        self.working_since.is_some()
    }

    /// Live working label, e.g. `⠋ Working (3s)`.
    #[must_use]
    pub fn working_label(&self) -> Option<String> {
        self.working_since.map(|start| {
            let elapsed = start.elapsed();
            format!(
                "{} Working ({}s)",
                spinner_frame(elapsed),
                elapsed.as_secs()
            )
        })
    }

    fn start_working(&mut self) {
        if self.working_since.is_none() {
            self.working_since = Some(Instant::now());
        }
    }

    fn stop_working(&mut self) {
        self.working_since = None;
    }

    fn push_tool_output(&mut self, output: &Value) {
        let lines = format_tool_output(output);
        if lines.is_empty() {
            self.push_line(LineKind::ToolOutput, "(no output)");
            return;
        }
        for line in lines.iter().take(MAX_TOOL_OUTPUT_LINES) {
            self.push_line(LineKind::ToolOutput, line.clone());
        }
        if lines.len() > MAX_TOOL_OUTPUT_LINES {
            let more = lines.len() - MAX_TOOL_OUTPUT_LINES;
            self.push_line(LineKind::ToolSummary, format!("{more} more"));
        }
    }

    /// Handles one event and returns actions for the runtime.
    pub fn handle_event(&mut self, event: TuiEvent) -> Vec<TuiAction> {
        match event {
            TuiEvent::Key(key) => self.handle_key(key),
            TuiEvent::Mouse(mouse) => {
                if self.approval.is_none()
                    && self
                        .transcript_area
                        .contains((mouse.column, mouse.row).into())
                {
                    match mouse.kind {
                        MouseEventKind::ScrollUp => self.scroll = self.scroll.saturating_add(3),
                        MouseEventKind::ScrollDown => self.scroll = self.scroll.saturating_sub(3),
                        _ => {}
                    }
                }
                Vec::new()
            }
            TuiEvent::Paste(text) => {
                self.input
                    .push_str(&text.replace("\r\n", "\n").replace('\r', "\n"));
                self.refresh_completions();
                Vec::new()
            }
            TuiEvent::Core(event) => self.handle_core(event),
            TuiEvent::Status(status) => {
                self.status = status;
                Vec::new()
            }
            TuiEvent::Approval(approval) => {
                self.stop_working();
                self.approval = Some(approval);
                Vec::new()
            }
            TuiEvent::Subagents(nodes) => {
                self.subagents = nodes;
                Vec::new()
            }
            TuiEvent::ContextUsage(tokens) => {
                self.status.context_used_tokens = tokens;
                Vec::new()
            }
            TuiEvent::CompactionFinished { before, after } => {
                self.status.context_used_tokens = after;
                self.notice = Some(if after < before {
                    format!("context compacted: {before} → {after} estimated tokens")
                } else {
                    format!(
                        "context unchanged ({after} estimated tokens): no older history could be shortened"
                    )
                });
                Vec::new()
            }
            TuiEvent::Notice(text) => {
                self.notice = Some(text);
                Vec::new()
            }
            TuiEvent::Diff(diff) => {
                self.diff = Some(diff);
                Vec::new()
            }
        }
    }

    fn handle_key(&mut self, key: KeyEvent) -> Vec<TuiAction> {
        if key.kind == KeyEventKind::Release {
            return Vec::new();
        }
        let control = key.modifiers.contains(KeyModifiers::CONTROL);
        if control && matches!(key.code, KeyCode::Char('c' | 'd')) {
            return vec![TuiAction::Quit];
        }

        // Informational notices are transient: the next key press dismisses
        // them so the usage/help/status lines do not linger in the transcript.
        if self.notice.is_some() {
            self.notice = None;
        }

        if let Some(call_id) = self
            .approval
            .as_ref()
            .map(|approval| approval.call_id.clone())
        {
            return self.handle_approval_key(key, call_id);
        }

        match key.code {
            KeyCode::Enter => {
                if let Some(completion) = self.selected_completion() {
                    if completion.submit_on_enter {
                        self.input = completion.replacement;
                        self.completions.clear();
                        self.completion_index = 0;
                        self.submit_input()
                    } else if completion.replacement != self.input {
                        self.accept_completion();
                        Vec::new()
                    } else {
                        self.submit_input()
                    }
                } else {
                    self.submit_input()
                }
            }
            KeyCode::Tab => {
                if self.completion_active() {
                    self.accept_completion();
                }
                Vec::new()
            }
            KeyCode::Backspace => {
                self.input.pop();
                self.refresh_completions();
                Vec::new()
            }
            KeyCode::Up => {
                if self.completion_active() {
                    self.move_completion(false);
                } else {
                    self.scroll = self.scroll.saturating_add(1);
                }
                Vec::new()
            }
            KeyCode::Down => {
                if self.completion_active() {
                    self.move_completion(true);
                } else {
                    self.scroll = self.scroll.saturating_sub(1);
                }
                Vec::new()
            }
            KeyCode::PageUp => {
                self.scroll = self.scroll.saturating_add(10);
                Vec::new()
            }
            KeyCode::PageDown => {
                self.scroll = self.scroll.saturating_sub(10);
                Vec::new()
            }
            KeyCode::Esc => {
                if self.completion_active() {
                    self.completions.clear();
                    self.completion_index = 0;
                }
                Vec::new()
            }
            KeyCode::Char(character) => {
                if !control {
                    self.input.push(character);
                    self.refresh_completions();
                }
                Vec::new()
            }
            _ => Vec::new(),
        }
    }

    fn handle_approval_key(&mut self, key: KeyEvent, call_id: CallId) -> Vec<TuiAction> {
        match key.code {
            KeyCode::Char('y' | 'Y') => {
                self.approval = None;
                self.show_diff = false;
                self.start_working();
                vec![TuiAction::Approve {
                    call_id,
                    approved: true,
                }]
            }
            KeyCode::Char('n' | 'N') | KeyCode::Esc => {
                self.approval = None;
                self.show_diff = false;
                vec![TuiAction::Approve {
                    call_id,
                    approved: false,
                }]
            }
            KeyCode::Char('d' | 'D') => {
                self.show_diff = !self.show_diff;
                Vec::new()
            }
            _ => Vec::new(),
        }
    }

    fn refresh_completions(&mut self) {
        self.completions = self.build_completions(&self.input);
        self.completion_index = 0;
    }

    /// Replaces the models offered by `/model`.
    pub fn set_available_models(&mut self, models: Vec<ModelOption>) {
        let mut models = models;
        models.sort_by(|left, right| left.id.cmp(&right.id));
        self.available_models = models;
        self.refresh_completions();
    }

    fn build_completions(&self, input: &str) -> Vec<Completion> {
        let trimmed = input.trim_start();
        if !trimmed.starts_with('/') {
            return Vec::new();
        }

        let mut parts = trimmed.splitn(2, char::is_whitespace);
        let command = parts.next().unwrap_or_default();
        let argument = parts.next().unwrap_or_default().trim_start();

        if command.eq_ignore_ascii_case("/model") && !self.available_models.is_empty() {
            return self
                .available_models
                .iter()
                .filter(|model| model.matches_prefix(argument))
                .map(|model| Completion {
                    replacement: format!("/model {}", model.id),
                    label: model.id.clone(),
                    hint: String::new(),
                    description: model.description.clone(),
                    kind: CompletionKind::Model,
                    submit_on_enter: true,
                })
                .collect();
        }

        if argument.is_empty() && !trimmed.contains(char::is_whitespace) {
            return complete_slash_commands(trimmed)
                .into_iter()
                .map(|command| Completion {
                    replacement: if command.takes_args() {
                        format!("{} ", command.name)
                    } else {
                        command.name.to_string()
                    },
                    label: command.name.to_string(),
                    hint: command.args_hint.to_string(),
                    description: command.description.to_string(),
                    kind: CompletionKind::Command,
                    submit_on_enter: false,
                })
                .collect();
        }

        Vec::new()
    }

    /// Whether the completion list is visible.
    #[must_use]
    pub fn completion_active(&self) -> bool {
        !self.completions.is_empty()
    }

    /// Currently selected completion, if any.
    #[must_use]
    pub fn selected_completion(&self) -> Option<Completion> {
        self.completions.get(self.completion_index).cloned()
    }

    fn move_completion(&mut self, forward: bool) {
        let len = self.completions.len();
        if len == 0 {
            return;
        }
        self.completion_index = if forward {
            (self.completion_index + 1) % len
        } else {
            (self.completion_index + len - 1) % len
        };
    }

    fn accept_completion(&mut self) {
        let Some(completion) = self.selected_completion() else {
            return;
        };
        self.input = completion.replacement;
        self.completions.clear();
        self.completion_index = 0;
    }

    fn submit_input(&mut self) -> Vec<TuiAction> {
        let text = std::mem::take(&mut self.input);
        self.completions.clear();
        self.completion_index = 0;
        let text = text.trim().to_string();
        if text.is_empty() {
            return Vec::new();
        }

        if text.starts_with('/') {
            self.push_line(LineKind::System, text.clone());
            self.handle_slash(&text)
        } else {
            self.push_line(LineKind::User, text.clone());
            self.last_submission = Some(text.clone());
            self.scroll = 0;
            self.start_working();
            vec![TuiAction::Submit(text)]
        }
    }

    fn handle_slash(&mut self, text: &str) -> Vec<TuiAction> {
        let mut parts = text.split_whitespace();
        let command = parts.next().unwrap_or_default();

        let Some(known) = SLASH_COMMANDS
            .iter()
            .find(|candidate| candidate.matches_name(command))
        else {
            self.notice = Some(format!("unknown command: {command}"));
            return Vec::new();
        };

        match known.name {
            "/mode" => {
                if let Some(mode) = parts.next().and_then(parse_mode) {
                    vec![TuiAction::SetMode(mode)]
                } else {
                    self.notice =
                        Some("usage: /mode <normal|plan|auto|skip_permission>".to_string());
                    Vec::new()
                }
            }
            "/model" => {
                let model = parts.next().unwrap_or_default().trim().to_string();
                if model.is_empty() {
                    self.notice = Some("usage: /model <catalog-model-id>".to_string());
                    Vec::new()
                } else if let Some(known) = self
                    .available_models
                    .iter()
                    .find(|candidate| candidate.id.eq_ignore_ascii_case(&model))
                {
                    let model = known.id.clone();
                    vec![TuiAction::SetModel(model)]
                } else if self.available_models.is_empty() {
                    vec![TuiAction::SetModel(model)]
                } else {
                    self.notice = Some(format!("unknown model: {model}"));
                    Vec::new()
                }
            }
            "/usage" => vec![TuiAction::ShowUsage],
            "/compact" => vec![TuiAction::Compact],
            "/dag" => vec![TuiAction::ShowDag],
            "/mcp" => vec![TuiAction::ShowMcp],
            "/skills" => vec![TuiAction::ShowSkills],
            "/agents-md" => vec![TuiAction::ShowAgentsMd],
            "/audit" => vec![TuiAction::ShowAudit],
            "/quit" => vec![TuiAction::Quit],
            "/help" => {
                let commands = SLASH_COMMANDS
                    .iter()
                    .map(|candidate| candidate.name)
                    .collect::<Vec<_>>()
                    .join(", ");
                self.notice = Some(format!("commands: {commands}"));
                Vec::new()
            }
            _ => Vec::new(),
        }
    }

    fn handle_core(&mut self, event: AgentEvent) -> Vec<TuiAction> {
        match event {
            AgentEvent::SessionStarted { runtime, mode, .. } => {
                self.status.runtime = runtime;
                self.status.mode = mode;
            }
            AgentEvent::AgentMessageDelta { delta, .. } => {
                self.start_working();
                self.stream.push_str(&delta);
            }
            AgentEvent::ToolCallStarted {
                call_id,
                tool,
                arguments,
                ..
            } => {
                self.start_working();
                self.pending_tools.insert(call_id);
                self.push_line(
                    LineKind::Tool,
                    format!("→ {tool} {}", format_tool_arguments(&arguments)),
                );
            }
            AgentEvent::ToolCallFinished {
                call_id, output, ..
            } => {
                if !self.pending_tools.remove(&call_id) {
                    self.push_line(LineKind::Tool, "← tool output");
                }
                self.push_tool_output(&output);
            }
            AgentEvent::ApprovalRequested {
                call_id,
                tool,
                arguments,
                prompt_warning,
                ..
            } => {
                self.stop_working();
                let diff = if tool == "apply_patch" {
                    arguments
                        .get("patch")
                        .and_then(Value::as_str)
                        .map(DiffView::from_patch)
                } else {
                    None
                };
                self.approval = Some(ApprovalRequest {
                    call_id,
                    tool,
                    arguments,
                    prompt_warning,
                    diff,
                });
            }
            AgentEvent::TurnCompleted { .. } => {
                self.stop_working();
                self.pending_tools.clear();
                if !self.stream.trim().is_empty() {
                    let text = std::mem::take(&mut self.stream);
                    self.push_line(LineKind::Assistant, text);
                }
                self.stream.clear();
            }
            AgentEvent::Error { message, .. } => {
                self.stop_working();
                self.pending_tools.clear();
                self.stream.clear();
                self.push_line(LineKind::Error, message);
            }
        }
        Vec::new()
    }

    /// Renders the whole UI.
    pub fn render(&mut self, frame: &mut Frame) {
        let area = frame.area();
        let working_height = u16::from(self.working_since.is_some());
        let (input_rows, cursor_col) = input_layout(
            &self.input,
            usize::from(area.width.saturating_sub(3)).max(1),
        );
        let input_height = u16::try_from(input_rows.len())
            .unwrap_or(u16::MAX)
            .min((area.height / 2).max(1));
        let max_rows = usize::from(
            area.height
                .saturating_sub(6 + working_height + input_height),
        );
        let rows = if self.approval.is_some() {
            0
        } else {
            self.completion_window(max_rows).1.len()
        };
        let completion_height = if rows == 0 {
            0
        } else {
            u16::try_from(rows + 2).unwrap_or(0)
        };
        let chunks = Layout::vertical([
            Constraint::Min(3),
            Constraint::Length(working_height),
            Constraint::Length(completion_height),
            Constraint::Length(input_height),
            Constraint::Length(1),
        ])
        .split(area);

        if self.status.runtime == AgentRuntimeKind::Orchestrator {
            let columns =
                Layout::horizontal([Constraint::Percentage(72), Constraint::Percentage(28)])
                    .split(chunks[0]);
            self.render_transcript(frame, columns[0]);
            self.render_subagents(frame, columns[1]);
        } else {
            self.render_transcript(frame, chunks[0]);
        }

        if working_height > 0 {
            self.render_working(frame, chunks[1]);
        }
        if completion_height > 0 {
            self.render_completions(frame, chunks[2]);
        }
        self.render_input(frame, chunks[3], &input_rows, cursor_col);
        self.render_status(frame, chunks[4]);
        if self.approval.is_some() {
            self.render_approval(frame);
        }
    }

    fn render_transcript(&mut self, frame: &mut Frame, area: Rect) {
        self.transcript_area = area;
        let lines = self.transcript_lines();
        let inner_width = usize::from(area.width.saturating_sub(2));
        let inner_height = usize::from(area.height.saturating_sub(2));
        let content_height: usize = lines
            .iter()
            .map(|line| wrapped_line_count(line, inner_width))
            .sum();
        let max_scroll = content_height.saturating_sub(inner_height);
        self.scroll = self
            .scroll
            .min(u16::try_from(max_scroll).unwrap_or(u16::MAX));
        let top = max_scroll.saturating_sub(usize::from(self.scroll));
        frame.render_widget(
            Paragraph::new(lines)
                .block(Block::default().borders(Borders::ALL).title(" Dutch "))
                .wrap(Wrap { trim: false })
                .scroll((u16::try_from(top).unwrap_or(u16::MAX), 0)),
            area,
        );
    }

    fn render_working(&self, frame: &mut Frame, area: Rect) {
        let Some(label) = self.working_label() else {
            return;
        };
        frame.render_widget(
            Paragraph::new(Line::styled(
                label,
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
            )),
            area,
        );
    }

    fn transcript_lines(&self) -> Vec<Line<'static>> {
        let mut lines = Vec::new();
        for entry in &self.transcript {
            match entry.kind {
                LineKind::User => lines.push(Line::styled(
                    format!("> {}", entry.text),
                    Style::default().fg(Color::Green),
                )),
                LineKind::Assistant => lines.extend(render_markdown(&entry.text)),
                LineKind::Tool => lines.push(Line::styled(
                    format!("  {}", entry.text),
                    Style::default().fg(Color::Cyan),
                )),
                LineKind::ToolOutput => lines.push(Line::styled(
                    format!("  │ {}", entry.text),
                    Style::default().fg(Color::Gray),
                )),
                LineKind::ToolSummary => lines.push(Line::styled(
                    format!("  └ {}", entry.text),
                    Style::default().fg(Color::DarkGray),
                )),
                LineKind::System => lines.push(Line::styled(
                    format!("  {}", entry.text),
                    Style::default().fg(Color::DarkGray),
                )),
                LineKind::Error => lines.push(Line::styled(
                    format!("  ! {}", entry.text),
                    Style::default().fg(Color::Red),
                )),
            }
        }

        if let Some(diff) = &self.diff {
            lines.extend(render_diff(diff));
        }
        if !self.stream.is_empty() {
            lines.push(Line::styled(
                self.stream.clone(),
                Style::default().fg(Color::Yellow),
            ));
        }

        if let Some(notice) = &self.notice {
            lines.push(Line::styled(
                format!("ℹ {notice}"),
                Style::default().fg(Color::Yellow),
            ));
        }

        lines
    }

    fn render_input(&self, frame: &mut Frame, area: Rect, rows: &[String], cursor_col: usize) {
        if area.is_empty() {
            return;
        }
        let first = rows.len().saturating_sub(usize::from(area.height));
        let lines: Vec<_> = rows[first..]
            .iter()
            .enumerate()
            .map(|(index, row)| {
                let prompt = if first + index == 0 { "> " } else { "  " };
                let text = if self.input.is_empty() {
                    Span::styled(
                        "Type a message or / for commands",
                        Style::default().fg(Color::Gray),
                    )
                } else {
                    Span::styled(row.as_str(), Style::default().fg(Color::White))
                };
                Line::from(vec![
                    Span::styled(prompt, Style::default().fg(Color::Cyan)),
                    text,
                ])
            })
            .collect();
        let cursor_row = lines.len().saturating_sub(1);
        frame.render_widget(
            Paragraph::new(lines)
                .style(Style::default().bg(INPUT_BACKGROUND))
                .block(
                    Block::default()
                        .borders(Borders::LEFT)
                        .border_style(Style::default().fg(Color::Cyan)),
                ),
            area,
        );
        if self.approval.is_none() && area.width > 3 {
            frame.set_cursor_position((
                area.x + 3 + u16::try_from(cursor_col).unwrap_or(0),
                area.y + u16::try_from(cursor_row).unwrap_or(0),
            ));
        }
    }

    fn completion_window(&self, max_rows: usize) -> (usize, &[Completion]) {
        let total = self.completions.len();
        let visible = total.min(max_rows).min(MAX_VISIBLE_COMPLETIONS);
        if visible == 0 {
            return (0, &self.completions[..0]);
        }
        let start = self
            .completion_index
            .saturating_sub(visible - 1)
            .min(total - visible);
        (start, &self.completions[start..start + visible])
    }

    fn render_completions(&self, frame: &mut Frame, area: Rect) {
        if area.width < 4 || area.height < 3 {
            return;
        }
        let max_rows = usize::from(area.height.saturating_sub(2));
        let (start, window) = self.completion_window(max_rows);
        if window.is_empty() {
            return;
        }

        let primary_width = window
            .iter()
            .map(|completion| {
                completion.label.len()
                    + if completion.hint.is_empty() {
                        0
                    } else {
                        1 + completion.hint.len()
                    }
            })
            .max()
            .unwrap_or(0);

        let mut lines = Vec::with_capacity(window.len());
        for (offset, completion) in window.iter().enumerate() {
            let selected = start + offset == self.completion_index;
            let primary = if completion.hint.is_empty() {
                completion.label.clone()
            } else {
                format!("{} {}", completion.label, completion.hint)
            };
            let primary_style = if selected {
                Style::default()
                    .fg(Color::White)
                    .add_modifier(Modifier::BOLD)
                    .bg(Color::DarkGray)
            } else {
                Style::default().fg(Color::Cyan)
            };
            let description_style = if selected {
                Style::default()
                    .fg(Color::White)
                    .add_modifier(Modifier::BOLD)
                    .bg(Color::DarkGray)
            } else {
                Style::default().fg(Color::Gray)
            };
            let separator_style = if selected {
                Style::default().bg(Color::DarkGray)
            } else {
                Style::default()
            };
            lines.push(Line::from(vec![
                Span::styled(format!("{primary:<primary_width$}"), primary_style),
                Span::styled("  ", separator_style),
                Span::styled(completion.description.clone(), description_style),
            ]));
        }

        let total = self.completions.len();
        let title = if window
            .first()
            .is_some_and(|completion| completion.kind == CompletionKind::Model)
        {
            " Models "
        } else {
            " Commands "
        };
        frame.render_widget(
            Paragraph::new(lines).block(
                Block::default()
                    .borders(Borders::ALL)
                    .title(format!("{title}({total}) "))
                    .border_style(Style::default().fg(Color::Cyan)),
            ),
            area,
        );
    }

    fn render_status(&self, frame: &mut Frame, area: Rect) {
        let percent = self.status.context_percent();
        let below_one = percent == 0
            && self.status.context_used_tokens > 0
            && self.status.context_window_tokens > 0;
        let context = if below_one {
            "<1".to_string()
        } else {
            percent.to_string()
        };
        let status = format!(
            " Runtime: {} │ Model: {} │ Mode: {} │ Context: {context}% │ Memory: {} ",
            self.status.runtime_label(),
            self.status.model,
            self.status.mode_label(),
            self.status.memory.as_str(),
        );
        frame.render_widget(
            Paragraph::new(status).style(Style::default().fg(Color::Black).bg(Color::Cyan)),
            area,
        );
    }

    fn render_subagents(&self, frame: &mut Frame, area: Rect) {
        let mut lines = Vec::new();
        if self.subagents.is_empty() {
            lines.push(Line::styled(
                "No subagents yet",
                Style::default().fg(Color::DarkGray),
            ));
        } else {
            flatten_subagents(&self.subagents, 0, &mut lines);
        }
        frame.render_widget(
            Paragraph::new(lines)
                .block(
                    Block::default()
                        .borders(Borders::ALL)
                        .title(" Subagents ")
                        .border_style(Style::default().fg(Color::Cyan)),
                )
                .wrap(Wrap { trim: false }),
            area,
        );
    }

    fn render_approval(&mut self, frame: &mut Frame) {
        let Some(approval) = self.approval.clone() else {
            return;
        };
        let area = centered_rect(70, 60, frame.area());
        frame.render_widget(Clear, area);

        let mut lines = vec![
            Line::styled(
                "Approval required",
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
            ),
            Line::styled(
                format!("Tool: {}", approval.tool),
                Style::default().fg(Color::White),
            ),
            Line::styled(
                format!("Warning: {}", approval.prompt_warning),
                Style::default().fg(Color::LightYellow),
            ),
            Line::styled(
                format!("Arguments: {}", approval.arguments),
                Style::default().fg(Color::Gray),
            ),
        ];

        if self.show_diff {
            match &approval.diff {
                Some(diff) => lines.extend(render_diff(diff)),
                None => lines.push(Line::styled(
                    "No diff for this tool",
                    Style::default().fg(Color::DarkGray),
                )),
            }
        }

        lines.push(Line::styled(
            "y = approve · n = deny · d = diff · Esc = cancel",
            Style::default().fg(Color::Cyan),
        ));

        frame.render_widget(
            Paragraph::new(lines)
                .block(
                    Block::default()
                        .borders(Borders::ALL)
                        .border_style(Style::default().fg(Color::Yellow))
                        .title(" Approval "),
                )
                .wrap(Wrap { trim: false }),
            area,
        );
    }
}

fn parse_mode(value: &str) -> Option<ExecutionMode> {
    match value {
        "normal" => Some(ExecutionMode::Normal),
        "plan" => Some(ExecutionMode::Plan),
        "auto" => Some(ExecutionMode::Auto),
        "skip_permission" | "skip" => Some(ExecutionMode::SkipPermission),
        _ => None,
    }
}

fn spinner_frame(elapsed: Duration) -> char {
    let frames = u128::try_from(SPINNER.len()).unwrap_or(1);
    let index = (elapsed.as_millis() / 125) % frames;
    SPINNER[usize::try_from(index).unwrap_or(0)]
}

fn wrapped_line_count(line: &Line<'_>, width: usize) -> usize {
    line.width().max(1).div_ceil(width.max(1))
}

fn flatten_subagents(nodes: &[SubagentNode], depth: usize, lines: &mut Vec<Line<'static>>) {
    for node in nodes {
        lines.push(Line::styled(
            format!(
                "{}{} [{}] {}",
                "  ".repeat(depth),
                node.id,
                node.model,
                node.status
            ),
            Style::default().fg(Color::Cyan),
        ));
        flatten_subagents(&node.children, depth + 1, lines);
    }
}

fn centered_rect(percent_x: u16, percent_y: u16, area: Rect) -> Rect {
    let vertical = Layout::vertical([
        Constraint::Percentage((100 - percent_y) / 2),
        Constraint::Percentage(percent_y),
        Constraint::Percentage((100 - percent_y) / 2),
    ])
    .split(area);
    Layout::horizontal([
        Constraint::Percentage((100 - percent_x) / 2),
        Constraint::Percentage(percent_x),
        Constraint::Percentage((100 - percent_x) / 2),
    ])
    .split(vertical[1])[1]
}

// Use terminal cell widths so wrapping and the cursor agree for wide and combining characters.
fn input_layout(input: &str, width: usize) -> (Vec<String>, usize) {
    let mut rows = Vec::new();
    let mut column = 0;
    for logical_line in input.split('\n') {
        let mut row = String::new();
        column = 0;
        let line = Line::from(logical_line);
        for grapheme in line.styled_graphemes(Style::default()) {
            let cells = Span::raw(grapheme.symbol).width();
            if column > 0 && column + cells > width {
                rows.push(std::mem::take(&mut row));
                column = 0;
            }
            row.push_str(grapheme.symbol);
            column += cells;
        }
        rows.push(row);
    }
    if column >= width {
        rows.push(String::new());
        column = 0;
    }
    (rows, column)
}

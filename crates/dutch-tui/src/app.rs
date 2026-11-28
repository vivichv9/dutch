//! Pure TUI state machine; rendering is separated from terminal I/O.

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use dutch_protocol::{AgentEvent, AgentRuntimeKind, ExecutionMode};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::Line;
use ratatui::widgets::{Block, Borders, Clear, Paragraph, Wrap};
use serde_json::Value;

use crate::markdown::{render_diff, render_markdown};
use crate::model::{
    ApprovalRequest, ChatLine, DiffView, LineKind, SessionStatus, SubagentNode, TuiAction, TuiEvent,
};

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
    /// Pending approval overlay.
    pub approval: Option<ApprovalRequest>,
    /// Inline diff shown in the transcript.
    pub diff: Option<DiffView>,
    /// Subagent tree for orchestrator mode.
    pub subagents: Vec<SubagentNode>,
    /// Informational notice.
    pub notice: Option<String>,
    /// Scroll offset.
    pub scroll: u16,
    /// Whether the approval overlay shows the diff.
    pub show_diff: bool,
    /// Last submitted prompt, used for approval retries.
    pub last_submission: Option<String>,
    /// Quit flag.
    pub quit: bool,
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
            approval: None,
            diff: None,
            subagents: Vec::new(),
            notice: None,
            scroll: 0,
            show_diff: false,
            last_submission: None,
            quit: false,
        }
    }

    /// Appends a transcript line.
    pub fn push_line(&mut self, kind: LineKind, text: impl Into<String>) {
        self.transcript.push(ChatLine {
            text: text.into(),
            kind,
        });
    }

    /// Handles one event and returns actions for the runtime.
    pub fn handle_event(&mut self, event: TuiEvent) -> Vec<TuiAction> {
        match event {
            TuiEvent::Key(key) => self.handle_key(key),
            TuiEvent::Paste(text) => {
                self.input.push_str(&text);
                Vec::new()
            }
            TuiEvent::Core(event) => self.handle_core(event),
            TuiEvent::Status(status) => {
                self.status = status;
                Vec::new()
            }
            TuiEvent::Approval(approval) => {
                self.approval = Some(approval);
                Vec::new()
            }
            TuiEvent::Subagents(nodes) => {
                self.subagents = nodes;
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

        if let Some(call_id) = self
            .approval
            .as_ref()
            .map(|approval| approval.call_id.clone())
        {
            return match key.code {
                KeyCode::Char('y' | 'Y') => {
                    self.approval = None;
                    self.show_diff = false;
                    vec![TuiAction::Approve {
                        call_id,
                        approved: true,
                    }]
                }
                KeyCode::Char('n' | 'N') => {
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
                KeyCode::Esc => {
                    self.approval = None;
                    self.show_diff = false;
                    Vec::new()
                }
                _ => Vec::new(),
            };
        }

        match key.code {
            KeyCode::Enter => self.submit_input(),
            KeyCode::Backspace => {
                self.input.pop();
                Vec::new()
            }
            KeyCode::Up => {
                self.scroll = self.scroll.saturating_sub(1);
                Vec::new()
            }
            KeyCode::Down => {
                self.scroll = self.scroll.saturating_add(1);
                Vec::new()
            }
            KeyCode::PageUp => {
                self.scroll = self.scroll.saturating_sub(10);
                Vec::new()
            }
            KeyCode::PageDown => {
                self.scroll = self.scroll.saturating_add(10);
                Vec::new()
            }
            KeyCode::Esc => vec![TuiAction::Quit],
            KeyCode::Char(character) => {
                if !control {
                    self.input.push(character);
                }
                Vec::new()
            }
            _ => Vec::new(),
        }
    }

    fn submit_input(&mut self) -> Vec<TuiAction> {
        let text = std::mem::take(&mut self.input);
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
            vec![TuiAction::Submit(text)]
        }
    }

    fn handle_slash(&mut self, text: &str) -> Vec<TuiAction> {
        let mut parts = text.split_whitespace();
        let command = parts.next().unwrap_or_default();
        match command {
            "/mode" => {
                if let Some(mode) = parts.next().and_then(parse_mode) {
                    self.status.mode = mode;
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
                } else {
                    self.status.model.clone_from(&model);
                    vec![TuiAction::SetModel(model)]
                }
            }
            "/compact" => vec![TuiAction::Compact],
            "/dag" => vec![TuiAction::ShowDag],
            "/mcp" => vec![TuiAction::ShowMcp],
            "/skills" => vec![TuiAction::ShowSkills],
            "/agents-md" | "/agents_md" => vec![TuiAction::ShowAgentsMd],
            "/audit" => vec![TuiAction::ShowAudit],
            "/help" => {
                self.notice = Some(
                    "commands: /mode, /model, /compact, /dag, /mcp, /skills, /agents-md, /audit"
                        .to_string(),
                );
                Vec::new()
            }
            _ => {
                self.notice = Some(format!("unknown command: {command}"));
                Vec::new()
            }
        }
    }

    fn handle_core(&mut self, event: AgentEvent) -> Vec<TuiAction> {
        match event {
            AgentEvent::SessionStarted { runtime, mode, .. } => {
                self.status.runtime = runtime;
                self.status.mode = mode;
            }
            AgentEvent::AgentMessageDelta { delta, .. } => {
                self.stream.push_str(&delta);
            }
            AgentEvent::ToolCallStarted {
                tool, arguments, ..
            } => {
                self.push_line(LineKind::Tool, format!("→ {tool} {arguments}"));
            }
            AgentEvent::ToolCallFinished { output, .. } => {
                self.push_line(LineKind::Tool, format!("← {output}"));
            }
            AgentEvent::ApprovalRequested {
                call_id,
                tool,
                arguments,
                prompt_warning,
                ..
            } => {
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
                if !self.stream.trim().is_empty() {
                    let text = std::mem::take(&mut self.stream);
                    self.push_line(LineKind::Assistant, text);
                }
                self.stream.clear();
            }
            AgentEvent::Error { message, .. } => {
                self.stream.clear();
                self.push_line(LineKind::Error, message);
            }
        }
        Vec::new()
    }

    /// Renders the whole UI.
    pub fn render(&mut self, frame: &mut Frame) {
        let area = frame.area();
        let chunks = Layout::vertical([Constraint::Min(3), Constraint::Length(1)]).split(area);

        if self.status.runtime == AgentRuntimeKind::Orchestrator {
            let columns =
                Layout::horizontal([Constraint::Percentage(72), Constraint::Percentage(28)])
                    .split(chunks[0]);
            self.render_transcript(frame, columns[0]);
            self.render_subagents(frame, columns[1]);
        } else {
            self.render_transcript(frame, chunks[0]);
        }

        self.render_status(frame, chunks[1]);
        if self.approval.is_some() {
            self.render_approval(frame);
        }
    }

    fn render_transcript(&self, frame: &mut Frame, area: Rect) {
        let lines = self.transcript_lines();
        frame.render_widget(
            Paragraph::new(lines)
                .block(Block::default().borders(Borders::ALL).title(" Dutch "))
                .wrap(Wrap { trim: false })
                .scroll((self.scroll, 0)),
            area,
        );
    }

    fn transcript_lines(&self) -> Vec<Line<'static>> {
        let mut lines = Vec::new();
        if let Some(notice) = &self.notice {
            lines.push(Line::styled(
                format!("ℹ {notice}"),
                Style::default().fg(Color::Yellow),
            ));
        }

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

        lines.push(Line::styled(
            String::new(),
            Style::default().fg(Color::White),
        ));
        lines.push(Line::styled(
            format!("> {}", self.input),
            Style::default().fg(Color::LightBlue),
        ));
        lines
    }

    fn render_status(&self, frame: &mut Frame, area: Rect) {
        let status = format!(
            " Runtime: {} │ Model: {} │ Mode: {} │ Context: {}% │ Memory: {} ",
            self.status.runtime_label(),
            self.status.model,
            self.status.mode_label(),
            self.status.context_percent(),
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

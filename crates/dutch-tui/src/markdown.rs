//! Minimal Markdown and unified-diff rendering.

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};

use crate::model::DiffView;

/// Renders a Markdown fragment into styled lines.
#[must_use]
pub fn render_markdown(text: &str) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    let mut in_code = false;

    for raw in text.lines() {
        let trimmed = raw.trim_start();
        if trimmed.starts_with("```") {
            in_code = !in_code;
            lines.push(Line::styled(
                trimmed.to_string(),
                Style::default().fg(Color::DarkGray),
            ));
            continue;
        }

        if in_code {
            lines.push(Line::styled(
                format!("  {raw}"),
                Style::default().fg(Color::Cyan),
            ));
            continue;
        }

        if let Some(heading) = trimmed.strip_prefix("# ") {
            lines.push(Line::styled(
                heading.to_string(),
                Style::default()
                    .fg(Color::Green)
                    .add_modifier(Modifier::BOLD),
            ));
        } else if let Some(heading) = trimmed.strip_prefix("## ") {
            lines.push(Line::styled(
                heading.to_string(),
                Style::default()
                    .fg(Color::LightGreen)
                    .add_modifier(Modifier::BOLD),
            ));
        } else if let Some(item) = trimmed.strip_prefix("- ") {
            lines.push(Line::styled(
                format!("• {item}"),
                Style::default().fg(Color::White),
            ));
        } else {
            lines.push(inline_code_line(raw, Style::default().fg(Color::White)));
        }
    }

    lines
}

/// Renders a unified diff with +/− coloring.
#[must_use]
pub fn render_diff(diff: &DiffView) -> Vec<Line<'static>> {
    let mut lines = vec![
        Line::styled(
            format!("--- a/{}", diff.path),
            Style::default().fg(Color::Red),
        ),
        Line::styled(
            format!("+++ b/{}", diff.path),
            Style::default().fg(Color::Green),
        ),
    ];

    for hunk in &diff.hunks {
        let style = if hunk.starts_with('+') {
            Style::default().fg(Color::Green)
        } else if hunk.starts_with('-') {
            Style::default().fg(Color::Red)
        } else if hunk.starts_with("@@") {
            Style::default().fg(Color::Cyan)
        } else {
            Style::default().fg(Color::DarkGray)
        };
        lines.push(Line::styled(hunk.clone(), style));
    }
    lines
}

fn inline_code_line(text: &str, base: Style) -> Line<'static> {
    let mut spans = Vec::new();
    let mut in_code = false;
    for part in text.split('`') {
        let style = if in_code {
            Style::default().fg(Color::Cyan)
        } else {
            base
        };
        if !part.is_empty() {
            spans.push(Span::styled(part.to_string(), style));
        }
        in_code = !in_code;
    }
    if spans.is_empty() {
        Line::styled(String::new(), base)
    } else {
        Line::from(spans)
    }
}

//! Built-in context compaction: token accounting, checkpoint summaries and the
//! optional gateway-side `/responses/compact` fast path.

use std::sync::Arc;

use async_trait::async_trait;
use dutch_config::{CompactionConfig, CompactionStrategy};
use dutch_gateway::{ChatMessage, CompactRequest, CompactResponse, LlmGatewayClient};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::MemoryError;
use crate::tokens::{ContextUsage, estimate_messages_tokens};

/// Gateway abstraction used by the compactor.
#[async_trait]
pub trait CompactGateway: Send + Sync {
    /// Compacts a conversation through the gateway.
    ///
    /// # Errors
    ///
    /// Returns a memory error when the gateway call fails.
    async fn compact(&self, request: CompactRequest) -> Result<CompactResponse, MemoryError>;
}

#[async_trait]
impl CompactGateway for LlmGatewayClient {
    async fn compact(&self, request: CompactRequest) -> Result<CompactResponse, MemoryError> {
        LlmGatewayClient::compact(self, request)
            .await
            .map_err(MemoryError::Gateway)
    }
}

/// Input of one compaction run.
#[derive(Debug, Clone, PartialEq)]
pub struct CompactionInput {
    /// Immutable prefix: system prompt, `AGENTS.md` layers, permission rules.
    pub protected_prefix: Vec<ChatMessage>,
    /// Conversation history that may be summarized.
    pub history: Vec<ChatMessage>,
}

/// Structured checkpoint produced by local summarization.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CheckpointSummary {
    /// Goal extracted from the first user turn.
    pub goal: String,
    /// Files touched by `apply_patch` or reported by tools.
    pub changed_files: Vec<String>,
    /// Decisions stated by the assistant.
    pub decisions: Vec<String>,
    /// Unfinished steps found in user messages.
    pub remaining_steps: Vec<String>,
    /// Build/test errors reported by tools.
    pub known_errors: Vec<String>,
}

impl CheckpointSummary {
    /// Renders the checkpoint as a system message.
    #[must_use]
    pub fn to_message(&self) -> ChatMessage {
        ChatMessage::system(self.render())
    }

    /// Renders the checkpoint as plain text.
    #[must_use]
    pub fn render(&self) -> String {
        let mut out = String::from("[Context Compaction Checkpoint]\n");
        out.push_str("Goal: ");
        out.push_str(non_empty(&self.goal));
        out.push('\n');
        out.push_str("Changed files:\n");
        push_list(&mut out, &self.changed_files);
        out.push_str("Decisions:\n");
        push_list(&mut out, &self.decisions);
        out.push_str("Remaining steps:\n");
        push_list(&mut out, &self.remaining_steps);
        out.push_str("Known errors:\n");
        push_list(&mut out, &self.known_errors);
        out
    }
}

/// Which compaction path produced the result.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompactionMode {
    /// Server-side `/responses/compact`.
    Gateway,
    /// Local structured checkpoint.
    LocalSummary,
}

/// Result of one compaction run.
#[derive(Debug, Clone, PartialEq)]
pub struct CompactionResult {
    /// Compacted conversation, starting with the protected prefix.
    pub messages: Vec<ChatMessage>,
    /// Structured checkpoint (always computed, even for gateway mode).
    pub summary: CheckpointSummary,
    /// Path that produced the compacted history.
    pub mode: CompactionMode,
    /// Estimated tokens before compaction.
    pub tokens_before: usize,
    /// Estimated tokens after compaction.
    pub tokens_after: usize,
}

/// Always-on context compactor.
#[derive(Clone)]
pub struct ContextCompactor {
    enabled: bool,
    trigger_ratio: f64,
    keep_recent_turns: usize,
    strategy: CompactionStrategy,
    compaction_model: Option<String>,
    gateway: Option<Arc<dyn CompactGateway>>,
}

impl std::fmt::Debug for ContextCompactor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ContextCompactor")
            .field("enabled", &self.enabled)
            .field("trigger_ratio", &self.trigger_ratio)
            .field("keep_recent_turns", &self.keep_recent_turns)
            .field("strategy", &self.strategy)
            .field("compaction_model", &self.compaction_model)
            .field("has_gateway", &self.gateway.is_some())
            .finish()
    }
}

impl ContextCompactor {
    /// Creates a compactor from configuration.
    #[must_use]
    pub fn new(config: &CompactionConfig, gateway: Option<Arc<dyn CompactGateway>>) -> Self {
        Self {
            enabled: config.enabled,
            trigger_ratio: config.trigger_ratio,
            keep_recent_turns: config.keep_recent_turns,
            strategy: config.strategy,
            compaction_model: config.compaction_model.clone(),
            gateway,
        }
    }

    /// Whether the conversation reached the automatic trigger ratio.
    #[must_use]
    pub fn needs_compaction(&self, messages: &[ChatMessage], window_tokens: usize) -> bool {
        self.enabled
            && ContextUsage::new(estimate_messages_tokens(messages), window_tokens)
                .should_compact(self.trigger_ratio)
    }

    /// Compacts when the trigger ratio is reached.
    ///
    /// # Errors
    ///
    /// Returns a memory error when compaction fails; gateway failures fall
    /// back to local summarization instead of failing the turn.
    pub async fn compact_if_needed(
        &self,
        input: CompactionInput,
        window_tokens: usize,
    ) -> Result<Option<CompactionResult>, MemoryError> {
        let mut all = input.protected_prefix.clone();
        all.extend(input.history.iter().cloned());
        if !self.needs_compaction(&all, window_tokens) {
            return Ok(None);
        }
        self.compact(input).await.map(Some)
    }

    /// Compacts unconditionally (manual `/compact`).
    ///
    /// # Errors
    ///
    /// Never fails in practice: gateway errors fall back to the local summary.
    pub async fn compact(&self, input: CompactionInput) -> Result<CompactionResult, MemoryError> {
        let mut before = input.protected_prefix.clone();
        before.extend(input.history.iter().cloned());
        let tokens_before = estimate_messages_tokens(&before);

        if input.history.is_empty() {
            return Ok(CompactionResult {
                messages: before,
                summary: CheckpointSummary::default(),
                mode: CompactionMode::LocalSummary,
                tokens_before,
                tokens_after: tokens_before,
            });
        }

        let turns = split_turns(&input.history);
        let keep = self.keep_recent_turns.min(turns.len());
        let split_at = turns.len() - keep;
        let old_turns = &turns[..split_at];
        let recent_turns = &turns[split_at..];

        if old_turns.is_empty() {
            let tokens_after = estimate_messages_tokens(&before);
            return Ok(CompactionResult {
                messages: before,
                summary: CheckpointSummary::default(),
                mode: CompactionMode::LocalSummary,
                tokens_before,
                tokens_after,
            });
        }

        let old_messages: Vec<ChatMessage> = old_turns.iter().copied().flatten().cloned().collect();
        let summary = build_checkpoint(&old_messages);
        let old_tokens = estimate_messages_tokens(&old_messages);

        let mut mode = CompactionMode::LocalSummary;
        let mut compacted_old = vec![summary.to_message()];

        if self.strategy == CompactionStrategy::Auto
            && let (Some(gateway), Some(model)) = (&self.gateway, &self.compaction_model)
        {
            let request = CompactRequest {
                model: model.clone(),
                input: old_messages.clone(),
                instructions: Some(
                    "Compact this coding session into a concise checkpoint. Preserve the goal, \
                     changed files, decisions, remaining steps and known build errors."
                        .to_string(),
                ),
            };
            if let Ok(response) = gateway.compact(request).await
                && !response.output.is_empty()
                && estimate_messages_tokens(&response.output) < old_tokens
            {
                compacted_old = response.output;
                mode = CompactionMode::Gateway;
            }
        }

        let mut messages = input.protected_prefix;
        messages.extend(compacted_old);
        messages.extend(recent_turns.iter().copied().flatten().cloned());
        let tokens_after = estimate_messages_tokens(&messages);
        if tokens_after >= tokens_before {
            // Never grow the context: keep the original history and expose the
            // checkpoint summary for audit only.
            return Ok(CompactionResult {
                messages: before,
                summary,
                mode,
                tokens_before,
                tokens_after: tokens_before,
            });
        }

        Ok(CompactionResult {
            messages,
            summary,
            mode,
            tokens_before,
            tokens_after,
        })
    }
}

fn split_turns(history: &[ChatMessage]) -> Vec<&[ChatMessage]> {
    let mut turns = Vec::new();
    let mut start = 0;
    for (index, message) in history.iter().enumerate() {
        if index > start && matches!(message, ChatMessage::User { .. }) {
            turns.push(&history[start..index]);
            start = index;
        }
    }
    if start < history.len() {
        turns.push(&history[start..]);
    }
    turns
}

/// Builds a deterministic checkpoint from old conversation turns.
#[must_use]
pub fn build_checkpoint(messages: &[ChatMessage]) -> CheckpointSummary {
    let goal = messages
        .iter()
        .find_map(|message| match message {
            ChatMessage::User { content } => Some(first_line(content, 240)),
            _ => None,
        })
        .unwrap_or_default();

    let decisions = messages
        .iter()
        .filter_map(|message| match message {
            ChatMessage::Assistant {
                content: Some(content),
                ..
            } => Some(first_line(content, 160)),
            _ => None,
        })
        .filter(|line| !line.is_empty())
        .take(6)
        .collect();

    let remaining_steps = messages
        .iter()
        .filter_map(|message| match message {
            ChatMessage::User { content } => Some(content),
            _ => None,
        })
        .flat_map(|content| content.lines())
        .filter_map(|line| {
            let trimmed = line.trim_start();
            (trimmed.starts_with("- [ ]")
                || trimmed.starts_with("TODO")
                || trimmed.starts_with("todo"))
            .then(|| line.trim().to_string())
        })
        .take(8)
        .collect();

    let known_errors = messages
        .iter()
        .filter_map(|message| match message {
            ChatMessage::Tool { content, .. } => {
                let lower = content.to_ascii_lowercase();
                (lower.contains("error") || lower.contains("failed") || lower.contains("panic"))
                    .then(|| first_line(content, 160))
            }
            _ => None,
        })
        .filter(|line| !line.is_empty())
        .take(8)
        .collect();

    CheckpointSummary {
        goal,
        changed_files: collect_changed_files(messages),
        decisions,
        remaining_steps,
        known_errors,
    }
}

fn collect_changed_files(messages: &[ChatMessage]) -> Vec<String> {
    let mut files: Vec<String> = Vec::new();
    let mut push = |path: &str| {
        let path = path.trim();
        if !path.is_empty() && !files.iter().any(|existing| existing == path) {
            files.push(path.to_string());
        }
    };

    for message in messages {
        match message {
            ChatMessage::Assistant { tool_calls, .. } => {
                for call in tool_calls {
                    if call.function.name != "apply_patch" {
                        continue;
                    }
                    let Ok(arguments) = serde_json::from_str::<Value>(&call.function.arguments)
                    else {
                        continue;
                    };
                    if let Some(patch) = arguments.get("patch").and_then(Value::as_str) {
                        for line in patch.lines() {
                            for prefix in
                                ["*** Add File: ", "*** Update File: ", "*** Delete File: "]
                            {
                                if let Some(path) = line.trim_start().strip_prefix(prefix) {
                                    push(path);
                                }
                            }
                        }
                    }
                }
            }
            ChatMessage::Tool { content, .. } => {
                if let Ok(value) = serde_json::from_str::<Value>(content) {
                    collect_paths(&value, &mut push);
                }
            }
            _ => {}
        }
    }
    files
}

fn collect_paths(value: &Value, push: &mut impl FnMut(&str)) {
    match value {
        Value::Object(map) => {
            if let Some(Value::String(path)) = map.get("path") {
                push(path);
            }
            for child in map.values() {
                collect_paths(child, push);
            }
        }
        Value::Array(items) => {
            for item in items {
                collect_paths(item, push);
            }
        }
        _ => {}
    }
}

fn first_line(text: &str, max_chars: usize) -> String {
    let line = text
        .lines()
        .find(|line| !line.trim().is_empty())
        .unwrap_or_default()
        .trim();
    if line.chars().count() <= max_chars {
        line.to_string()
    } else {
        let mut truncated: String = line.chars().take(max_chars).collect();
        truncated.push('…');
        truncated
    }
}

fn non_empty(value: &str) -> &str {
    if value.trim().is_empty() {
        "(unknown)"
    } else {
        value
    }
}

fn push_list(out: &mut String, items: &[String]) {
    if items.is_empty() {
        out.push_str("- (none)\n");
        return;
    }
    for item in items {
        out.push_str("- ");
        out.push_str(item);
        out.push('\n');
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use dutch_gateway::{FunctionCall, ToolCall};

    fn tool_call(name: &str, arguments: &str) -> ToolCall {
        ToolCall {
            id: "call-1".to_string(),
            kind: "function".to_string(),
            function: FunctionCall {
                name: name.to_string(),
                arguments: arguments.to_string(),
            },
        }
    }

    #[test]
    fn checkpoint_extracts_goal_files_and_errors() {
        let messages = vec![
            ChatMessage::user("Migrate the workspace to Rust 2024\n- [ ] update CI"),
            ChatMessage::assistant_with_tool_calls(vec![tool_call(
                "apply_patch",
                r#"{"patch":"*** Begin Patch\n*** Update File: crates/dutch-core/src/lib.rs\n@@\n-old\n+new\n*** End Patch"}"#,
            )]),
            ChatMessage::tool(
                "call-1",
                r#"{"path":"crates/dutch-core/src/lib.rs","action":"updated"}"#,
            ),
            ChatMessage::assistant("We decided to keep the public API stable."),
            ChatMessage::tool("call-1", "error: linker failed"),
        ];

        let summary = build_checkpoint(&messages);
        assert!(summary.goal.contains("Migrate the workspace"));
        assert_eq!(summary.changed_files, vec!["crates/dutch-core/src/lib.rs"]);
        assert_eq!(
            summary.decisions,
            vec!["We decided to keep the public API stable."]
        );
        assert_eq!(summary.remaining_steps, vec!["- [ ] update CI"]);
        assert_eq!(summary.known_errors, vec!["error: linker failed"]);
        assert!(summary.render().contains("[Context Compaction Checkpoint]"));
    }

    #[test]
    fn turns_split_on_user_messages() {
        let history = vec![
            ChatMessage::user("one"),
            ChatMessage::assistant("a"),
            ChatMessage::tool("c", "t"),
            ChatMessage::user("two"),
            ChatMessage::assistant("b"),
        ];
        let turns = split_turns(&history);
        assert_eq!(turns.len(), 2);
        assert_eq!(turns[0].len(), 3);
        assert_eq!(turns[1].len(), 2);
    }
}

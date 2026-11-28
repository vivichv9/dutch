//! Deterministic token estimation and context-window accounting.

use dutch_gateway::ChatMessage;

/// Approximate overhead added per message (role, framing, delimiters).
const MESSAGE_OVERHEAD_TOKENS: usize = 4;

/// Estimates the token count of a text fragment.
///
/// The estimator is intentionally deterministic and cheap: it combines a
/// character-based and a word-based approximation and takes the maximum. It is
/// used only for compaction thresholds, never for billing.
#[must_use]
pub fn estimate_tokens(text: &str) -> usize {
    if text.is_empty() {
        return 0;
    }
    let chars = text.chars().count();
    let words = text.split_whitespace().count();
    chars.div_ceil(4).max(words).max(1)
}

/// Estimates the token footprint of one chat message.
#[must_use]
pub fn estimate_message_tokens(message: &ChatMessage) -> usize {
    let content = match message {
        ChatMessage::System { content } | ChatMessage::User { content } => estimate_tokens(content),
        ChatMessage::Assistant {
            content,
            tool_calls,
        } => {
            let text = content.as_deref().map_or(0, estimate_tokens);
            let calls = tool_calls
                .iter()
                .map(|call| {
                    estimate_tokens(&call.function.name) + estimate_tokens(&call.function.arguments)
                })
                .sum::<usize>();
            text + calls
        }
        ChatMessage::Tool {
            tool_call_id,
            content,
        } => estimate_tokens(tool_call_id) + estimate_tokens(content),
    };
    content + MESSAGE_OVERHEAD_TOKENS
}

/// Estimates the token footprint of a conversation.
#[must_use]
pub fn estimate_messages_tokens(messages: &[ChatMessage]) -> usize {
    messages.iter().map(estimate_message_tokens).sum()
}

/// Current context-window usage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContextUsage {
    used_tokens: usize,
    window_tokens: usize,
}

impl ContextUsage {
    /// Creates a usage snapshot.
    #[must_use]
    pub const fn new(used_tokens: usize, window_tokens: usize) -> Self {
        Self {
            used_tokens,
            window_tokens,
        }
    }

    /// Tokens used by the current context.
    #[must_use]
    pub const fn used_tokens(self) -> usize {
        self.used_tokens
    }

    /// Model context window in tokens.
    #[must_use]
    pub const fn window_tokens(self) -> usize {
        self.window_tokens
    }

    /// Fraction of the window that is used (`0.0..=1.0+`).
    #[must_use]
    #[allow(clippy::cast_precision_loss)]
    pub fn ratio(self) -> f64 {
        if self.window_tokens == 0 {
            return 0.0;
        }
        self.used_tokens as f64 / self.window_tokens as f64
    }

    /// Whether the trigger ratio has been reached.
    #[must_use]
    pub fn should_compact(self, trigger_ratio: f64) -> bool {
        self.ratio() >= trigger_ratio
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn empty_text_has_no_tokens() {
        assert_eq!(estimate_tokens(""), 0);
    }

    #[test]
    fn estimation_is_deterministic() {
        assert_eq!(
            estimate_tokens("hello world"),
            estimate_tokens("hello world")
        );
        assert!(estimate_tokens(&"a".repeat(400)) >= 100);
    }

    #[test]
    fn usage_ratio_and_trigger() {
        let usage = ContextUsage::new(80, 100);
        assert!((usage.ratio() - 0.8).abs() < f64::EPSILON);
        assert!(usage.should_compact(0.80));
        assert!(!usage.should_compact(0.81));
        assert!((ContextUsage::new(10, 0).ratio() - 0.0).abs() < f64::EPSILON);
    }

    #[test]
    fn message_overhead_is_counted() {
        let message = ChatMessage::user("hello");
        assert!(estimate_message_tokens(&message) > estimate_tokens("hello"));
    }
}

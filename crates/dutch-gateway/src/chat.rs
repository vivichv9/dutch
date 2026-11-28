use std::pin::Pin;

use futures::Stream;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::GatewayError;

/// Stream of parsed chat completion events.
pub type ChatStream = Pin<Box<dyn Stream<Item = Result<ChatStreamEvent, GatewayError>> + Send>>;

/// OpenAI-compatible chat completion request.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChatRequest {
    /// Model id from the gateway catalog.
    pub model: String,
    /// Conversation messages.
    pub messages: Vec<ChatMessage>,
    /// Sampling temperature.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temperature: Option<f32>,
    /// Maximum output tokens.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<u32>,
    /// Tool definitions exposed to the model.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<ToolDefinition>,
    /// Tool selection policy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_choice: Option<ToolChoice>,
    /// Whether the gateway should stream SSE deltas.
    #[serde(default)]
    pub stream: bool,
}

impl ChatRequest {
    /// Creates a non-streaming request with default sampling options.
    #[must_use]
    pub fn new(model: impl Into<String>, messages: Vec<ChatMessage>) -> Self {
        Self {
            model: model.into(),
            messages,
            temperature: None,
            max_tokens: None,
            tools: Vec::new(),
            tool_choice: None,
            stream: false,
        }
    }
}

/// A chat message in OpenAI-compatible format.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "role", rename_all = "snake_case")]
pub enum ChatMessage {
    /// System instructions.
    System {
        /// Instruction text.
        content: String,
    },
    /// User message.
    User {
        /// User text.
        content: String,
    },
    /// Assistant message, optionally with tool calls.
    Assistant {
        /// Assistant text, may be absent when tool calls are present.
        #[serde(default)]
        content: Option<String>,
        /// Tool calls requested by the assistant.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        tool_calls: Vec<ToolCall>,
    },
    /// Tool result.
    Tool {
        /// Identifier of the tool call.
        tool_call_id: String,
        /// Tool output.
        content: String,
    },
}

impl ChatMessage {
    /// Creates a system message.
    #[must_use]
    pub fn system(content: impl Into<String>) -> Self {
        Self::System {
            content: content.into(),
        }
    }

    /// Creates a user message.
    #[must_use]
    pub fn user(content: impl Into<String>) -> Self {
        Self::User {
            content: content.into(),
        }
    }

    /// Creates an assistant message.
    #[must_use]
    pub fn assistant(content: impl Into<String>) -> Self {
        Self::Assistant {
            content: Some(content.into()),
            tool_calls: Vec::new(),
        }
    }

    /// Creates an assistant message with tool calls.
    #[must_use]
    pub fn assistant_with_tool_calls(tool_calls: Vec<ToolCall>) -> Self {
        Self::Assistant {
            content: None,
            tool_calls,
        }
    }

    /// Creates a tool result message.
    #[must_use]
    pub fn tool(tool_call_id: impl Into<String>, content: impl Into<String>) -> Self {
        Self::Tool {
            tool_call_id: tool_call_id.into(),
            content: content.into(),
        }
    }
}

/// A tool call requested by the model.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolCall {
    /// Tool call identifier.
    pub id: String,
    /// Tool call type, normally `function`.
    #[serde(rename = "type", default = "default_tool_type")]
    pub kind: String,
    /// Function call payload.
    pub function: FunctionCall,
}

/// Function name and JSON arguments.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FunctionCall {
    /// Function name.
    pub name: String,
    /// JSON-encoded arguments.
    pub arguments: String,
}

/// A tool definition exposed to the model.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolDefinition {
    /// Tool type, normally `function`.
    #[serde(rename = "type", default = "default_tool_type")]
    pub kind: String,
    /// Function schema.
    pub function: FunctionDefinition,
}

impl ToolDefinition {
    /// Creates a function tool definition.
    #[must_use]
    pub fn function(
        name: impl Into<String>,
        description: impl Into<String>,
        parameters: Value,
    ) -> Self {
        Self {
            kind: default_tool_type(),
            function: FunctionDefinition {
                name: name.into(),
                description: Some(description.into()),
                parameters,
            },
        }
    }
}

/// JSON schema of a function tool.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FunctionDefinition {
    /// Function name.
    pub name: String,
    /// Human-readable description.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// JSON schema of the arguments.
    pub parameters: Value,
}

/// Tool selection policy.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ToolChoice {
    /// Let the model decide.
    Auto,
    /// Disable tool calls.
    None,
    /// Require a tool call.
    Required,
    /// Force a specific function.
    Function {
        /// Function selector.
        function: FunctionChoice,
    },
}

/// Function selector for [`ToolChoice::Function`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FunctionChoice {
    /// Function name.
    pub name: String,
}

/// Non-streaming chat completion response.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct ChatResponse {
    /// Response identifier.
    pub id: String,
    /// Completion choices.
    #[serde(default)]
    pub choices: Vec<ChatChoice>,
    /// Token usage.
    #[serde(default)]
    pub usage: Option<Usage>,
}

/// One completion choice.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct ChatChoice {
    /// Choice index.
    #[serde(default)]
    pub index: u32,
    /// Assistant message.
    pub message: AssistantMessage,
    /// Finish reason.
    pub finish_reason: Option<String>,
}

/// Assistant message from a non-streaming response.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct AssistantMessage {
    /// Role, normally `assistant`.
    pub role: String,
    /// Assistant text.
    pub content: Option<String>,
    /// Tool calls.
    #[serde(default)]
    pub tool_calls: Vec<ToolCall>,
}

/// Token usage reported by the gateway.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Usage {
    /// Prompt tokens.
    #[serde(default)]
    pub prompt_tokens: u32,
    /// Completion tokens.
    #[serde(default)]
    pub completion_tokens: u32,
    /// Total tokens.
    #[serde(default)]
    pub total_tokens: u32,
}

/// A parsed streaming event.
#[derive(Debug, Clone, PartialEq)]
pub enum ChatStreamEvent {
    /// A text delta.
    MessageDelta {
        /// Text delta.
        content: String,
    },
    /// A tool call delta.
    ToolCallDelta {
        /// Tool call index in the response.
        index: u32,
        /// Tool call id, when present.
        id: Option<String>,
        /// Function name, when present.
        name: Option<String>,
        /// JSON arguments delta, when present.
        arguments: Option<String>,
    },
    /// The stream finished.
    Finished {
        /// Finish reason.
        finish_reason: Option<String>,
        /// Final usage.
        usage: Option<Usage>,
    },
}

/// Request to the `/responses/compact` endpoint.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CompactRequest {
    /// Model id.
    pub model: String,
    /// Conversation to compact.
    pub input: Vec<ChatMessage>,
    /// Optional system instructions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instructions: Option<String>,
}

/// Response from the `/responses/compact` endpoint.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct CompactResponse {
    /// Compacted conversation.
    #[serde(default)]
    pub output: Vec<ChatMessage>,
    /// Token usage.
    #[serde(default)]
    pub usage: Option<Usage>,
}

/// Request to the `/embeddings` endpoint.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EmbedRequest {
    /// Model id.
    pub model: String,
    /// Inputs to embed.
    pub input: Vec<String>,
}

/// Response from the `/embeddings` endpoint.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct EmbedResponse {
    /// Embeddings.
    #[serde(default)]
    pub data: Vec<Embedding>,
    /// Token usage.
    #[serde(default)]
    pub usage: Option<Usage>,
}

/// One embedding vector.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Embedding {
    /// Index of the input.
    pub index: u32,
    /// Embedding vector.
    pub embedding: Vec<f32>,
}

fn default_tool_type() -> String {
    "function".to_string()
}

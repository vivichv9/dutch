//! Asynchronous SQ/EQ turn engine: prompt assembly, streaming, tool dispatch,
//! compaction and event emission.

use std::collections::BTreeMap;
use std::sync::Arc;

use dutch_gateway::{
    ChatMessage, ChatRequest, ChatStreamEvent, FunctionCall, ToolCall, ToolDefinition, Usage,
};
use dutch_memory::estimate_messages_tokens;
use dutch_memory::{CompactionInput, ContextCompactor};
use dutch_protocol::{AgentEvent, AgentId, AgentRuntimeKind, CallId, ExecutionMode, SessionId};
use dutch_tools::{DispatchOutcome, ToolApproval, ToolCallRequest, ToolDispatcher};
use futures::StreamExt;
use serde_json::{Value, json};
use tokio::sync::mpsc;

use crate::error::CoreError;
use crate::gateway::ChatGateway;
use crate::token::CancellationToken;

/// Configuration of one agent turn engine.
#[derive(Debug, Clone, PartialEq)]
pub struct TurnEngineConfig {
    /// Session identifier.
    pub session_id: SessionId,
    /// Agent identifier.
    pub agent_id: AgentId,
    /// Selected runtime.
    pub runtime: AgentRuntimeKind,
    /// Permission mode.
    pub mode: ExecutionMode,
    /// Model id from the gateway catalog.
    pub model: String,
    /// System prompt.
    pub system_prompt: String,
    /// Concatenated `AGENTS.md` layers.
    pub agents_md: String,
    /// Compact skill index.
    pub skill_index: String,
    /// Context window of the selected model, in tokens.
    pub context_window_tokens: usize,
    /// Maximum number of model turns.
    pub max_turns: usize,
    /// Token budget for this agent.
    pub token_budget: Option<usize>,
}

impl TurnEngineConfig {
    /// Creates a config from execution defaults.
    #[must_use]
    pub fn from_execution(
        execution: &dutch_config::ExecutionConfig,
        session_id: SessionId,
        agent_id: AgentId,
        model: impl Into<String>,
        context_window_tokens: usize,
    ) -> Self {
        Self {
            session_id,
            agent_id,
            runtime: execution.default_runtime,
            mode: execution.mode,
            model: model.into(),
            system_prompt: String::new(),
            agents_md: String::new(),
            skill_index: String::new(),
            context_window_tokens,
            max_turns: execution.max_turns,
            token_budget: execution.token_budget,
        }
    }
}

/// Current context and cumulative counters for this conversation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionUsage {
    /// Estimated size of the retained messages and protected prefix.
    pub context_tokens: usize,
    /// Selected model's context window.
    pub window_tokens: usize,
    /// Total tokens reported by the chat gateway.
    pub reported_tokens: u64,
    /// Configured cumulative token limit, if any.
    pub budget: Option<usize>,
    /// Chat requests attempted.
    pub model_calls: usize,
    /// Tool calls handled by the dispatcher.
    pub tool_calls: usize,
}

/// Result of one user turn.
#[derive(Debug, Clone, PartialEq)]
pub struct TurnOutcome {
    /// Agent that executed the turn.
    pub agent_id: AgentId,
    /// Model used for every call.
    pub model: String,
    /// Final assistant text.
    pub text: String,
    /// Number of model calls.
    pub model_calls: usize,
    /// Number of executed tool calls.
    pub tool_calls: usize,
    /// Tokens reported by the gateway.
    pub tokens_used: u64,
}

struct InteractiveApproval {
    events: mpsc::UnboundedSender<AgentEvent>,
    agent_id: AgentId,
    decisions: mpsc::UnboundedReceiver<(CallId, bool)>,
}

#[async_trait::async_trait]
impl ToolApproval for InteractiveApproval {
    async fn approve(
        &mut self,
        request: &ToolCallRequest,
        arguments: &Value,
        warning: String,
    ) -> bool {
        let event = AgentEvent::ApprovalRequested {
            agent_id: self.agent_id,
            call_id: request.call_id.clone(),
            tool: request.tool_name.clone(),
            arguments: arguments.clone(),
            prompt_warning: warning,
        };
        if self.events.send(event).is_err() {
            return false;
        }
        while let Some((id, approved)) = self.decisions.recv().await {
            if id == request.call_id {
                return approved;
            }
        }
        false
    }
}

/// One agent conversation loop.
pub struct TurnEngine {
    config: TurnEngineConfig,
    protected_prefix: Vec<ChatMessage>,
    history: Vec<ChatMessage>,
    gateway: Arc<dyn ChatGateway>,
    dispatcher: Arc<ToolDispatcher>,
    events: mpsc::UnboundedSender<AgentEvent>,
    approval: Option<InteractiveApproval>,
    compactor: Option<ContextCompactor>,
    token: CancellationToken,
    session_started: bool,
    model_calls: usize,
    tool_calls: usize,
    tokens_used: u64,
}

impl TurnEngine {
    /// Creates an engine.
    #[must_use]
    pub fn new(
        config: TurnEngineConfig,
        gateway: Arc<dyn ChatGateway>,
        dispatcher: Arc<ToolDispatcher>,
        events: mpsc::UnboundedSender<AgentEvent>,
        token: CancellationToken,
    ) -> Self {
        let protected_prefix = build_protected_prefix(&config);
        Self {
            config,
            protected_prefix,
            history: Vec::new(),
            gateway,
            dispatcher,
            events,
            approval: None,
            compactor: None,
            token,
            session_started: false,
            model_calls: 0,
            tool_calls: 0,
            tokens_used: 0,
        }
    }

    /// Enables interactive approval of pending calls on this engine.
    pub fn enable_approvals(&mut self) -> mpsc::UnboundedSender<(CallId, bool)> {
        let (tx, decisions) = mpsc::unbounded_channel();
        self.approval = Some(InteractiveApproval {
            events: self.events.clone(),
            agent_id: self.config.agent_id,
            decisions,
        });
        tx
    }

    /// Attaches a context compactor.
    #[must_use]
    pub fn with_compactor(mut self, compactor: ContextCompactor) -> Self {
        self.compactor = Some(compactor);
        self
    }

    /// Replaces the cancellation token.
    #[must_use]
    pub fn with_token(mut self, token: CancellationToken) -> Self {
        self.token = token;
        self
    }

    /// Seeds the conversation history.
    #[must_use]
    pub fn with_history(mut self, history: Vec<ChatMessage>) -> Self {
        self.history = history;
        self
    }

    /// Agent identifier.
    #[must_use]
    pub const fn agent_id(&self) -> AgentId {
        self.config.agent_id
    }

    /// Permission mode.
    #[must_use]
    pub const fn mode(&self) -> ExecutionMode {
        self.config.mode
    }

    /// Selected model.
    #[must_use]
    pub fn model(&self) -> &str {
        &self.config.model
    }

    /// Selects the model and context window for subsequent turns.
    pub fn set_model(&mut self, model: String, context_window_tokens: usize) {
        self.config.model = model;
        self.config.context_window_tokens = context_window_tokens;
    }

    /// Applies the new dispatcher's permission mode for subsequent tool calls.
    pub fn set_dispatcher(&mut self, dispatcher: Arc<ToolDispatcher>) {
        self.config.mode = dispatcher.mode();
        self.dispatcher = dispatcher;
    }

    /// Current conversation history (without the protected prefix).
    #[must_use]
    pub fn history(&self) -> &[ChatMessage] {
        &self.history
    }

    /// Estimated tokens currently used by the protected prefix and history.
    #[must_use]
    pub fn context_tokens(&self) -> usize {
        estimate_messages_tokens(&self.protected_prefix) + estimate_messages_tokens(&self.history)
    }

    /// Takes a local snapshot for the interactive usage report.
    #[must_use]
    pub fn usage(&self) -> SessionUsage {
        SessionUsage {
            context_tokens: self.context_tokens(),
            window_tokens: self.config.context_window_tokens,
            reported_tokens: self.tokens_used,
            budget: self.config.token_budget,
            model_calls: self.model_calls,
            tool_calls: self.tool_calls,
        }
    }

    /// Forces a manual context compaction.
    ///
    /// # Errors
    ///
    /// Returns a memory error when compaction fails.
    pub async fn compact_history(&mut self) -> Result<(), CoreError> {
        let Some(compactor) = self.compactor.as_ref() else {
            return Ok(());
        };
        let input = CompactionInput {
            protected_prefix: self.protected_prefix.clone(),
            history: self.history.clone(),
        };
        let result = compactor.compact(input).await?;
        if result.messages.len() >= self.protected_prefix.len() {
            self.history = result.messages[self.protected_prefix.len()..].to_vec();
        }
        Ok(())
    }

    /// Protected prefix (system prompt, `AGENTS.md`, skill index).
    #[must_use]
    pub fn protected_prefix(&self) -> &[ChatMessage] {
        &self.protected_prefix
    }

    /// Runs one user turn to completion.
    ///
    /// # Errors
    ///
    /// Returns a core error when the gateway, compaction or tool dispatch
    /// fails, the turn/token budget is exceeded, or the token is cancelled.
    pub async fn run(&mut self, user_text: impl Into<String>) -> Result<TurnOutcome, CoreError> {
        if !self.session_started {
            self.session_started = true;
            self.emit(AgentEvent::SessionStarted {
                session_id: self.config.session_id,
                runtime: self.config.runtime,
                mode: self.config.mode,
            });
        }

        self.history.push(ChatMessage::user(user_text.into()));

        for _ in 0..self.config.max_turns {
            if self.token.is_cancelled() {
                return Err(CoreError::Cancelled);
            }

            self.maybe_compact().await?;

            let request = self.build_request();
            self.model_calls += 1;
            let mut stream = self.gateway.stream_chat(request).await?;

            let mut content = String::new();
            let mut pending: BTreeMap<u32, PendingToolCall> = BTreeMap::new();
            let mut usage: Option<Usage> = None;

            loop {
                let next = tokio::select! {
                    () = self.token.cancelled() => return Err(CoreError::Cancelled),
                    next = stream.next() => next,
                };
                let Some(event) = next else {
                    break;
                };
                let event = event?;
                match event {
                    ChatStreamEvent::MessageDelta { content: delta } => {
                        content.push_str(&delta);
                        self.emit(AgentEvent::AgentMessageDelta {
                            agent_id: self.config.agent_id,
                            delta,
                        });
                    }
                    ChatStreamEvent::ToolCallDelta {
                        index,
                        id,
                        name,
                        arguments,
                    } => {
                        let entry = pending.entry(index).or_default();
                        if let Some(id) = id {
                            entry.id = Some(id);
                        }
                        if let Some(name) = name {
                            entry.name = Some(name);
                        }
                        if let Some(arguments) = arguments {
                            entry.arguments.push_str(&arguments);
                        }
                    }
                    ChatStreamEvent::Finished {
                        usage: final_usage, ..
                    } => {
                        usage = final_usage;
                    }
                }
            }

            if let Some(usage) = usage {
                self.tokens_used += u64::from(usage.total_tokens);
            }
            if let Some(token_budget) = self.config.token_budget
                && self.tokens_used > u64::try_from(token_budget).unwrap_or(u64::MAX)
            {
                return Err(CoreError::TokenBudgetExceeded { token_budget });
            }

            if pending.is_empty() {
                let text = content.trim().to_string();
                self.history.push(ChatMessage::assistant(content));
                self.emit(AgentEvent::TurnCompleted {
                    agent_id: self.config.agent_id,
                });
                return Ok(TurnOutcome {
                    agent_id: self.config.agent_id,
                    model: self.config.model.clone(),
                    text,
                    model_calls: self.model_calls,
                    tool_calls: self.tool_calls,
                    tokens_used: self.tokens_used,
                });
            }

            let tool_calls = Self::collect_tool_calls(pending)?;
            self.dispatch_tool_calls(content, tool_calls).await?;
        }

        Err(CoreError::MaxTurnsExceeded {
            max_turns: self.config.max_turns,
        })
    }

    async fn maybe_compact(&mut self) -> Result<(), CoreError> {
        let Some(compactor) = self.compactor.as_ref() else {
            return Ok(());
        };
        let input = CompactionInput {
            protected_prefix: self.protected_prefix.clone(),
            history: self.history.clone(),
        };
        let result = compactor
            .compact_if_needed(input, self.config.context_window_tokens)
            .await?;
        if let Some(result) = result
            && result.messages.len() >= self.protected_prefix.len()
        {
            self.history = result.messages[self.protected_prefix.len()..].to_vec();
        }
        Ok(())
    }

    fn build_request(&self) -> ChatRequest {
        let mut messages = self.protected_prefix.clone();
        messages.extend(self.history.iter().cloned());
        let tools = self
            .dispatcher
            .registry()
            .descriptors()
            .into_iter()
            .map(|descriptor| {
                ToolDefinition::function(
                    descriptor.name,
                    descriptor.description,
                    descriptor.parameters,
                )
            })
            .collect();
        ChatRequest {
            model: self.config.model.clone(),
            messages,
            temperature: None,
            max_tokens: None,
            tools,
            tool_choice: None,
            stream: false,
        }
    }

    fn collect_tool_calls(
        pending: BTreeMap<u32, PendingToolCall>,
    ) -> Result<Vec<PendingCall>, CoreError> {
        let mut calls = Vec::with_capacity(pending.len());
        for (index, entry) in pending {
            let id = entry.id.unwrap_or_else(|| format!("call-{index}"));
            let name = entry.name.unwrap_or_default();
            if name.is_empty() {
                return Err(CoreError::InvalidModelResponse(format!(
                    "tool call `{id}` has no function name"
                )));
            }
            let arguments = if entry.arguments.trim().is_empty() {
                json!({})
            } else {
                serde_json::from_str(&entry.arguments).map_err(|error| {
                    CoreError::InvalidToolArguments {
                        tool: name.clone(),
                        message: error.to_string(),
                    }
                })?
            };
            calls.push(PendingCall {
                id,
                name,
                arguments,
            });
        }
        Ok(calls)
    }

    async fn dispatch_tool_calls(
        &mut self,
        content: String,
        calls: Vec<PendingCall>,
    ) -> Result<(), CoreError> {
        let assistant = ChatMessage::Assistant {
            content: (!content.is_empty()).then_some(content),
            tool_calls: calls
                .iter()
                .map(|call| ToolCall {
                    id: call.id.clone(),
                    kind: "function".to_string(),
                    function: FunctionCall {
                        name: call.name.clone(),
                        arguments: call.arguments.to_string(),
                    },
                })
                .collect(),
        };
        self.history.push(assistant);

        for call in calls {
            if self.token.is_cancelled() {
                return Err(CoreError::Cancelled);
            }

            let call_id = CallId::parse(&call.id).unwrap_or_else(|_| CallId::new());
            self.emit(AgentEvent::ToolCallStarted {
                agent_id: self.config.agent_id,
                call_id: call_id.clone(),
                tool: call.name.clone(),
                arguments: call.arguments.clone(),
            });

            let request = ToolCallRequest {
                call_id: call_id.clone(),
                tool_name: call.name.clone(),
                arguments: call.arguments.clone(),
                agent_id: Some(self.config.agent_id),
            };
            let outcome = tokio::select! {
                () = self.token.cancelled() => return Err(CoreError::Cancelled),
                outcome = self.dispatcher.dispatch_with_approval(request, self.approval.as_mut().map(|a| a as &mut dyn ToolApproval)) => outcome?,
            };

            match outcome {
                DispatchOutcome::Completed { output } => {
                    self.emit(AgentEvent::ToolCallFinished {
                        agent_id: self.config.agent_id,
                        call_id,
                        output: output.content.clone(),
                    });
                    self.history
                        .push(ChatMessage::tool(&call.id, output.content.to_string()));
                }
                DispatchOutcome::Denied { reason, rule_id } => {
                    let payload = json!({ "error": reason, "rule_id": rule_id });
                    self.emit(AgentEvent::ToolCallFinished {
                        agent_id: self.config.agent_id,
                        call_id,
                        output: payload.clone(),
                    });
                    self.history
                        .push(ChatMessage::tool(&call.id, payload.to_string()));
                }
                DispatchOutcome::NeedsApproval { prompt_warning } => {
                    self.emit(AgentEvent::ToolCallFinished {
                        agent_id: self.config.agent_id,
                        call_id,
                        output: json!({
                            "error": "approval_required",
                            "prompt_warning": prompt_warning,
                        }),
                    });
                    self.history.push(ChatMessage::tool(
                        &call.id,
                        json!({
                            "error": "approval_required",
                            "prompt_warning": prompt_warning,
                        })
                        .to_string(),
                    ));
                    self.emit(AgentEvent::ApprovalRequested {
                        agent_id: self.config.agent_id,
                        call_id: CallId::parse(&call.id).unwrap_or_else(|_| CallId::new()),
                        tool: call.name.clone(),
                        arguments: call.arguments.clone(),
                        prompt_warning,
                    });
                    return Err(CoreError::ApprovalRequired {
                        tool: call.name,
                        call_id: call.id,
                    });
                }
            }
            self.tool_calls += 1;
        }
        Ok(())
    }

    fn emit(&self, event: AgentEvent) {
        let _ = self.events.send(event);
    }
}

#[derive(Debug, Default)]
struct PendingToolCall {
    id: Option<String>,
    name: Option<String>,
    arguments: String,
}

struct PendingCall {
    id: String,
    name: String,
    arguments: Value,
}

fn build_protected_prefix(config: &TurnEngineConfig) -> Vec<ChatMessage> {
    let mut prefix = Vec::new();
    if !config.system_prompt.trim().is_empty() {
        prefix.push(ChatMessage::system(config.system_prompt.clone()));
    }
    if !config.agents_md.trim().is_empty() {
        prefix.push(ChatMessage::system(format!(
            "AGENTS.md:\n{}",
            config.agents_md
        )));
    }
    if !config.skill_index.trim().is_empty() {
        prefix.push(ChatMessage::system(format!(
            "Skill index:\n{}",
            config.skill_index
        )));
    }
    prefix
}

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use dutch_audit::{AuditEvent, AuditLogger};
use dutch_policy::{
    HookContext, HookPipeline, HookVerdict, PermissionDecision, PermissionPolicy, ToolDescriptor,
};
use dutch_prompt_guard::{GuardVerdict, PromptGuardMiddleware, TrustOrigin};
use dutch_protocol::{AgentId, AgentRuntimeKind, CallId, ExecutionMode, SessionId};
use dutch_sandbox::{SandboxBackend, SandboxProfile};
use dutch_skills::SkillLoader;
use serde_json::Value;

use crate::{ToolContext, ToolError, ToolOutput, ToolRegistry, ToolSource};

/// A tool call requested by the model or a subagent.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolCallRequest {
    /// Tool call identifier.
    pub call_id: CallId,
    /// Tool name.
    pub tool_name: String,
    /// Tool arguments.
    pub arguments: Value,
    /// Agent that requested the call.
    pub agent_id: Option<AgentId>,
}

/// Obtains a decision for one tool call with its effective arguments.
#[async_trait::async_trait]
pub trait ToolApproval: Send + Sync {
    /// Waits for an explicit decision before side effects.
    async fn approve(
        &mut self,
        request: &ToolCallRequest,
        arguments: &Value,
        warning: String,
    ) -> bool;
}

/// Result of dispatching a tool call.
#[derive(Debug, Clone, PartialEq)]
pub enum DispatchOutcome {
    /// The tool executed successfully.
    Completed {
        /// Tool output.
        output: ToolOutput,
    },
    /// The user must approve the call.
    NeedsApproval {
        /// Warning shown to the user.
        prompt_warning: String,
    },
    /// The call was denied before execution.
    Denied {
        /// Deny reason.
        reason: String,
        /// Rule that produced the deny.
        rule_id: String,
    },
}

/// Dispatcher dependencies and session context.
pub struct DispatcherConfig {
    /// Session identifier.
    pub session_id: SessionId,
    /// Runtime kind.
    pub runtime: AgentRuntimeKind,
    /// Permission mode.
    pub mode: ExecutionMode,
    /// Canonical workspace root.
    pub workspace_root: PathBuf,
    /// Sandbox profile for writes/exec.
    pub sandbox_profile: SandboxProfile,
    /// Sandbox backend.
    pub sandbox: Arc<dyn SandboxBackend>,
    /// Hook pipeline.
    pub hooks: Arc<HookPipeline>,
    /// Prompt guard middleware.
    pub guard: Arc<dyn PromptGuardMiddleware>,
    /// Optional audit logger.
    pub audit: Option<Arc<AuditLogger>>,
    /// Optional skill loader for `load_skill`.
    pub skills: Option<Arc<SkillLoader>>,
    /// Optional model id for audit records.
    pub model_id: Option<String>,
    /// Optional turn id for audit records.
    pub turn_id: Option<u64>,
}

/// Unified tool gateway.
pub struct ToolDispatcher {
    registry: ToolRegistry,
    config: DispatcherConfig,
    policy: PermissionPolicy,
}

impl ToolDispatcher {
    /// Creates a dispatcher.
    #[must_use]
    pub fn new(registry: ToolRegistry, config: DispatcherConfig) -> Self {
        let policy = PermissionPolicy::new(config.mode);
        Self {
            registry,
            config,
            policy,
        }
    }

    /// Registered tools.
    #[must_use]
    pub fn registry(&self) -> &ToolRegistry {
        &self.registry
    }

    /// Configured permission mode.
    #[must_use]
    pub const fn mode(&self) -> ExecutionMode {
        self.config.mode
    }

    /// Dispatches one tool call through the full security pipeline.
    ///
    /// # Errors
    ///
    /// Returns a structured error when the tool is unknown, policy/hooks/guard
    /// reject the call, execution fails, or audit logging fails.
    pub async fn dispatch(&self, request: ToolCallRequest) -> Result<DispatchOutcome, ToolError> {
        self.dispatch_with_approval(request, None).await
    }

    /// Dispatches a call, optionally waiting for an interactive approval.
    ///
    /// # Errors
    ///
    /// Propagates the same tool, hook and audit errors as `dispatch`.
    pub async fn dispatch_with_approval(
        &self,
        request: ToolCallRequest,
        approval: Option<&mut dyn ToolApproval>,
    ) -> Result<DispatchOutcome, ToolError> {
        let start = Instant::now();
        let Some(tool) = self.registry.get(&request.tool_name) else {
            self.log_audit(
                &request,
                &request.arguments,
                ToolSource::Builtin,
                start,
                "Error",
                "error: unknown tool",
            )?;
            return Err(ToolError::UnknownTool(request.tool_name));
        };

        let source = tool.source();
        let descriptor = tool.descriptor();
        let mut warning = match self.check_policy(&request, &descriptor, source, start)? {
            Some(DispatchOutcome::NeedsApproval { prompt_warning }) if approval.is_some() => {
                Some(prompt_warning)
            }
            Some(outcome) => return Ok(outcome),
            None => None,
        };

        let mut hook_context = HookContext {
            tool_name: request.tool_name.clone(),
            tool_source: source.as_str().to_string(),
            arguments: request.arguments.clone(),
            mode: self.config.mode,
            agent_id: request.agent_id.map(|id| id.to_string()),
            workspace_root: Some(self.config.workspace_root.clone()),
        };

        let pre_verdict = self.config.hooks.run_pre_tool_use(&hook_context).await?;
        let arguments = match pre_verdict {
            HookVerdict::Deny { reason, rule_id } => {
                self.log_audit(
                    &request,
                    &request.arguments,
                    source,
                    start,
                    "Deny",
                    "denied",
                )?;
                return Ok(DispatchOutcome::Denied { reason, rule_id });
            }
            HookVerdict::Ask { prompt_warning } => {
                self.log_audit(
                    &request,
                    &request.arguments,
                    source,
                    start,
                    "Ask",
                    "needs_approval",
                )?;
                warning = Some(match warning {
                    Some(policy) => format!("{policy} {prompt_warning}"),
                    None => prompt_warning,
                });
                request.arguments.clone()
            }
            HookVerdict::MutateArgs {
                updated_arguments, ..
            } => updated_arguments,
            HookVerdict::Allow => request.arguments.clone(),
        };
        if let Some(prompt_warning) = warning {
            let Some(handler) = approval else {
                return Ok(DispatchOutcome::NeedsApproval { prompt_warning });
            };
            if !handler.approve(&request, &arguments, prompt_warning).await {
                self.log_audit(&request, &arguments, source, start, "Deny", "denied")?;
                return Ok(DispatchOutcome::Denied {
                    reason: "user denied tool call".into(),
                    rule_id: "user_approval".into(),
                });
            }
        }
        hook_context.arguments = arguments.clone();

        let context = ToolContext {
            workspace_root: &self.config.workspace_root,
            mode: self.config.mode,
            agent_id: request.agent_id,
            call_id: request.call_id.clone(),
            sandbox_profile: self.config.sandbox_profile,
            sandbox: self.config.sandbox.as_ref(),
            skills: self.config.skills.as_deref(),
        };

        let mut output = match tool.execute(arguments.clone(), &context).await {
            Ok(output) => output,
            Err(error) => {
                let status = format!("error: {error}");
                self.log_audit(&request, &arguments, source, start, "Allow", &status)?;
                return Err(error);
            }
        };

        self.inspect_tool_output(&request, &arguments, source, &mut output, start)
            .await?;

        let post_verdict = self.config.hooks.run_post_tool_use(&hook_context).await?;
        if let HookVerdict::Deny { reason, rule_id } = post_verdict {
            self.log_audit(
                &request,
                &arguments,
                source,
                start,
                "Deny",
                "error: post hook denied",
            )?;
            return Err(ToolError::PostHookDenied { reason, rule_id });
        }

        self.log_audit(&request, &arguments, source, start, "Allow", "ok")?;
        Ok(DispatchOutcome::Completed { output })
    }

    async fn inspect_tool_output(
        &self,
        request: &ToolCallRequest,
        arguments: &Value,
        source: ToolSource,
        output: &mut ToolOutput,
        start: Instant,
    ) -> Result<(), ToolError> {
        let payload = serde_json::to_string(&output.content).map_err(|error| {
            ToolError::Execution(format!("failed to encode tool output: {error}"))
        })?;
        match self
            .config
            .guard
            .inspect_tool_output(
                &TrustOrigin::ToolOutput {
                    tool_name: request.tool_name.clone(),
                    tool_source: source.as_str().to_string(),
                },
                &payload,
            )
            .await?
        {
            GuardVerdict::Pass | GuardVerdict::AnnotateRisk { .. } => {}
            GuardVerdict::Quarantine { sanitized } => {
                output.content = Value::String(sanitized);
            }
            GuardVerdict::BlockAndEscalate { reason } => {
                self.log_audit(
                    request,
                    arguments,
                    source,
                    start,
                    "Deny",
                    "error: prompt guard blocked",
                )?;
                return Err(ToolError::PromptGuardBlocked { reason });
            }
        }
        Ok(())
    }

    fn check_policy(
        &self,
        request: &ToolCallRequest,
        descriptor: &ToolDescriptor,
        source: ToolSource,
        start: Instant,
    ) -> Result<Option<DispatchOutcome>, ToolError> {
        match self.policy.decide(descriptor) {
            PermissionDecision::Deny { reason } => {
                self.log_audit(request, &request.arguments, source, start, "Deny", "denied")?;
                Ok(Some(DispatchOutcome::Denied {
                    reason,
                    rule_id: "permission_policy".to_string(),
                }))
            }
            PermissionDecision::Ask { prompt_warning } => {
                self.log_audit(
                    request,
                    &request.arguments,
                    source,
                    start,
                    "Ask",
                    "needs_approval",
                )?;
                Ok(Some(DispatchOutcome::NeedsApproval { prompt_warning }))
            }
            PermissionDecision::Allow => Ok(None),
        }
    }

    fn log_audit(
        &self,
        request: &ToolCallRequest,
        arguments: &Value,
        source: ToolSource,
        start: Instant,
        hook_verdict: &str,
        exit_status: &str,
    ) -> Result<(), ToolError> {
        let Some(audit) = &self.config.audit else {
            return Ok(());
        };

        let event = AuditEvent {
            ts_utc: String::new(),
            session_id: self.config.session_id.to_string(),
            runtime: self.config.runtime.as_str().to_string(),
            agent_id: request
                .agent_id
                .map(|id| id.to_string())
                .unwrap_or_default(),
            parent_agent_id: None,
            model_id: self.config.model_id.clone(),
            turn_id: self.config.turn_id,
            tool_call_id: request.call_id.to_string(),
            mode: self.config.mode.as_str().to_string(),
            tool_source: source.as_str().to_string(),
            tool_name: request.tool_name.clone(),
            args_redacted: arguments.clone(),
            hook_verdict: hook_verdict.to_string(),
            sandbox_profile: self.config.sandbox_profile.as_str().to_string(),
            duration_ms: u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX),
            exit_status: exit_status.to_string(),
        };
        audit.log(&event).map_err(ToolError::Audit)
    }
}

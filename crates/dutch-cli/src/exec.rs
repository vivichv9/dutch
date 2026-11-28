//! Headless `dutch exec` execution.

use std::sync::Arc;

use anyhow::Result;
use async_trait::async_trait;
use dutch_memory::estimate_tokens;
use dutch_orchestrator::{
    ComplexityTier, ModelRouter, Orchestrator, OrchestratorError, RoutingDecision, TaskDag,
    TaskExecutor, TaskKind, TaskNode,
};
use dutch_protocol::{AgentId, AgentRuntimeKind, ExecutionMode};
use serde_json::{Value, json};

use crate::runtime::{AgentRuntime, RuntimeContext};

/// Options for `dutch exec`.
#[derive(Debug, Clone)]
pub struct ExecOptions {
    /// Emit a JSON document.
    pub json: bool,
    /// User prompt.
    pub prompt: String,
    /// Execution runtime.
    pub runtime: AgentRuntimeKind,
    /// Permission mode override.
    pub mode: Option<ExecutionMode>,
    /// Model override.
    pub model: Option<String>,
}

/// Captured output of `dutch exec`.
#[derive(Debug, Clone)]
pub struct ExecOutput {
    /// JSON document when `--json` was requested.
    pub json: Option<Value>,
    /// Plain-text output.
    pub text: String,
}

impl ExecOutput {
    /// Renders the output for stdout.
    #[must_use]
    pub fn render(&self) -> String {
        match &self.json {
            Some(value) => serde_json::to_string_pretty(value).unwrap_or_else(|_| "{}".to_string()),
            None => self.text.clone(),
        }
    }
}

/// Runs one headless prompt.
pub async fn run_exec(context: RuntimeContext, options: ExecOptions) -> Result<ExecOutput> {
    let runtime = Arc::new(AgentRuntime::load(context).await?);
    let mode = options
        .mode
        .unwrap_or(runtime.context.config.execution.mode);
    let model = runtime.resolve_model(options.model.as_deref());

    match options.runtime {
        AgentRuntimeKind::Single => {
            run_single(runtime, mode, model, &options.prompt, options.json).await
        }
        AgentRuntimeKind::Orchestrator => {
            run_orchestrator(runtime, mode, model, &options.prompt, options.json).await
        }
    }
}

async fn run_single(
    runtime: Arc<AgentRuntime>,
    mode: ExecutionMode,
    model: String,
    prompt: &str,
    json_output: bool,
) -> Result<ExecOutput> {
    let (mut engine, mut events) = runtime.engine(AgentId::new(), mode, &model)?;
    let outcome = engine.run(prompt).await?;

    let mut collected = Vec::new();
    while let Ok(event) = events.try_recv() {
        collected.push(event);
    }

    if json_output {
        let document = json!({
            "runtime": "single",
            "mode": mode.as_str(),
            "model": outcome.model,
            "text": outcome.text,
            "model_calls": outcome.model_calls,
            "tool_calls": outcome.tool_calls,
            "tokens_used": outcome.tokens_used,
            "events": collected,
        });
        Ok(ExecOutput {
            json: Some(document),
            text: String::new(),
        })
    } else {
        Ok(ExecOutput {
            json: None,
            text: outcome.text,
        })
    }
}

async fn run_orchestrator(
    runtime: Arc<AgentRuntime>,
    mode: ExecutionMode,
    model: String,
    prompt: &str,
    json_output: bool,
) -> Result<ExecOutput> {
    let context_tokens = estimate_tokens(prompt).max(1);
    let dag = TaskDag::build(vec![TaskNode {
        id: "main".to_string(),
        kind: TaskKind::CodeEdit,
        complexity: ComplexityTier::Medium,
        prompt: prompt.to_string(),
        write_scope: vec!["**".to_string()],
        depends_on: Vec::new(),
        context_tokens,
        hint: None,
    }])?;
    let router = ModelRouter::new(runtime.context.config.gateway.catalog.clone());
    let orchestrator = Orchestrator::new(dag, router);
    let executor = Arc::new(CoreExecutor { runtime, mode });
    let result = orchestrator.run(executor).await?;

    if json_output {
        let tasks: Vec<Value> = result
            .tasks
            .iter()
            .map(|(id, task)| {
                json!({
                    "id": id,
                    "model": task.model,
                    "output": task.output,
                    "rationale": task.rationale,
                })
            })
            .collect();
        let document = json!({
            "runtime": "orchestrator",
            "mode": mode.as_str(),
            "model": model,
            "levels": result.levels,
            "routing": result.routing,
            "tasks": tasks,
        });
        Ok(ExecOutput {
            json: Some(document),
            text: String::new(),
        })
    } else {
        Ok(ExecOutput {
            json: None,
            text: result.summary(),
        })
    }
}

struct CoreExecutor {
    runtime: Arc<AgentRuntime>,
    mode: ExecutionMode,
}

#[async_trait]
impl TaskExecutor for CoreExecutor {
    async fn execute(
        &self,
        task: &TaskNode,
        decision: &RoutingDecision,
    ) -> Result<String, OrchestratorError> {
        let (mut engine, _events) = self
            .runtime
            .engine(AgentId::new(), self.mode, &decision.model)
            .map_err(|error| OrchestratorError::Execution {
                task: task.id.clone(),
                message: error.to_string(),
            })?;
        let outcome =
            engine
                .run(&task.prompt)
                .await
                .map_err(|error| OrchestratorError::Execution {
                    task: task.id.clone(),
                    message: error.to_string(),
                })?;
        Ok(outcome.text)
    }
}

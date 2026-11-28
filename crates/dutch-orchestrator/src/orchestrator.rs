//! DAG executor: routes tasks, runs independent levels in parallel and
//! aggregates results.

use std::collections::BTreeMap;
use std::sync::Arc;

use async_trait::async_trait;

use crate::error::OrchestratorError;
use crate::router::{ModelRouter, RoutingDecision};
use crate::task::{TaskDag, TaskNode};

/// Executes one task with the model selected by the router.
#[async_trait]
pub trait TaskExecutor: Send + Sync {
    /// Runs a task and returns its final text.
    ///
    /// # Errors
    ///
    /// Returns an orchestrator error when execution fails.
    async fn execute(
        &self,
        task: &TaskNode,
        decision: &RoutingDecision,
    ) -> Result<String, OrchestratorError>;
}

/// Result of one task.
#[derive(Debug, Clone, PartialEq)]
pub struct TaskResult {
    /// Final task output.
    pub output: String,
    /// Model used.
    pub model: String,
    /// Routing rationale.
    pub rationale: String,
}

/// Aggregated orchestrator result.
#[derive(Debug, Clone, PartialEq)]
pub struct OrchestratorResult {
    /// Task results keyed by task id.
    pub tasks: BTreeMap<String, TaskResult>,
    /// Routing decisions in task order.
    pub routing: Vec<RoutingDecision>,
    /// Number of execution levels.
    pub levels: usize,
}

impl OrchestratorResult {
    /// Result of one task.
    #[must_use]
    pub fn task(&self, id: &str) -> Option<&TaskResult> {
        self.tasks.get(id)
    }

    /// Human-readable aggregation of all task outputs.
    #[must_use]
    pub fn summary(&self) -> String {
        let mut out = String::from("Orchestrator result:\n");
        for (id, result) in &self.tasks {
            out.push_str("- ");
            out.push_str(id);
            out.push_str(" [");
            out.push_str(&result.model);
            out.push_str("]: ");
            out.push_str(&result.output);
            out.push('\n');
        }
        out
    }
}

/// Task DAG orchestrator.
#[derive(Debug, Clone)]
pub struct Orchestrator {
    dag: TaskDag,
    router: ModelRouter,
}

impl Orchestrator {
    /// Creates an orchestrator.
    #[must_use]
    pub fn new(dag: TaskDag, router: ModelRouter) -> Self {
        Self { dag, router }
    }

    /// Task DAG.
    #[must_use]
    pub fn dag(&self) -> &TaskDag {
        &self.dag
    }

    /// Model router.
    #[must_use]
    pub fn router(&self) -> &ModelRouter {
        &self.router
    }

    /// Routing decisions for the whole DAG.
    ///
    /// # Errors
    ///
    /// Returns an error when a task has no suitable model.
    pub fn routing(&self) -> Result<Vec<RoutingDecision>, OrchestratorError> {
        let decisions = self.router.route_all(&self.dag)?;
        Ok(decisions.into_values().collect())
    }

    /// Runs the DAG level by level; tasks inside a level run in parallel.
    ///
    /// # Errors
    ///
    /// Returns an error when routing or any task execution fails.
    pub async fn run(
        &self,
        executor: Arc<dyn TaskExecutor>,
    ) -> Result<OrchestratorResult, OrchestratorError> {
        let routing_map = self.router.route_all(&self.dag)?;
        let routing: Vec<RoutingDecision> = routing_map.values().cloned().collect();
        let mut tasks = BTreeMap::new();
        let levels = self.dag.levels();

        for level in &levels {
            let mut handles = Vec::with_capacity(level.len());
            for node in level {
                let decision = routing_map.get(&node.id).cloned().ok_or_else(|| {
                    OrchestratorError::Execution {
                        task: node.id.clone(),
                        message: "missing routing decision".to_string(),
                    }
                })?;
                let executor = Arc::clone(&executor);
                let node = node.clone();
                handles.push(tokio::spawn(async move {
                    let result = executor.execute(&node, &decision).await;
                    (node.id, decision, result)
                }));
            }

            for handle in handles {
                let (task_id, decision, result) =
                    handle.await.map_err(|error| OrchestratorError::Join {
                        task: "unknown".to_string(),
                        message: error.to_string(),
                    })?;
                let output = result?;
                tasks.insert(
                    task_id,
                    TaskResult {
                        output,
                        model: decision.model,
                        rationale: decision.rationale,
                    },
                );
            }
        }

        Ok(OrchestratorResult {
            tasks,
            routing,
            levels: levels.len(),
        })
    }
}

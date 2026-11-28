//! Dynamic model router over the gateway catalog.

use std::collections::BTreeMap;

use dutch_config::{CostClass, ModelCatalogEntry};
use serde::{Deserialize, Serialize};

use crate::error::OrchestratorError;
use crate::task::{TaskDag, TaskNode};

/// Model selected for one task.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RoutingDecision {
    /// Task id.
    pub task_id: String,
    /// Model id from the catalog.
    pub model: String,
    /// Human-readable routing rationale.
    pub rationale: String,
}

/// Selects a catalog model per task using kind, complexity, context size and
/// an optional orchestrator hint.
#[derive(Debug, Clone)]
pub struct ModelRouter {
    catalog: Vec<ModelCatalogEntry>,
}

impl ModelRouter {
    /// Creates a router from catalog entries.
    #[must_use]
    pub fn new(catalog: Vec<ModelCatalogEntry>) -> Self {
        Self { catalog }
    }

    /// Catalog entries.
    #[must_use]
    pub fn catalog(&self) -> &[ModelCatalogEntry] {
        &self.catalog
    }

    /// Routes one task using its own hint.
    ///
    /// # Errors
    ///
    /// Returns [`OrchestratorError::NoSuitableModel`] when no catalog entry
    /// fits the task context.
    pub fn route(&self, task: &TaskNode) -> Result<RoutingDecision, OrchestratorError> {
        self.route_with_hint(task, task.hint.as_deref())
    }

    /// Routes one task with an explicit hint (overrides the task hint).
    ///
    /// # Errors
    ///
    /// Returns [`OrchestratorError::NoSuitableModel`] when no catalog entry
    /// fits the task context.
    pub fn route_with_hint(
        &self,
        task: &TaskNode,
        hint: Option<&str>,
    ) -> Result<RoutingDecision, OrchestratorError> {
        let required_context = task.context_tokens.max(1);
        let mut best: Option<(&ModelCatalogEntry, u32, u8)> = None;

        for model in &self.catalog {
            if (model.context_window as usize) < required_context {
                continue;
            }

            let mut score = 0_u32;
            if hint == Some(model.id.as_str()) {
                score += 100;
            }
            if model
                .tiers
                .iter()
                .any(|tier| tier == task.kind.preferred_tier())
            {
                score += 10;
            }
            if model.tiers.iter().any(|tier| tier == "coding") {
                score += 3;
            }
            if model.tiers.iter().any(|tier| tier == "all") {
                score += 1;
            }
            match task.complexity {
                crate::task::ComplexityTier::High => {
                    if matches!(model.cost_class, CostClass::High | CostClass::Medium) {
                        score += 2;
                    }
                }
                crate::task::ComplexityTier::Low => {
                    if matches!(model.cost_class, CostClass::Low) {
                        score += 2;
                    }
                }
                crate::task::ComplexityTier::Medium => {}
            }

            let cost_rank = match model.cost_class {
                CostClass::Low => 0,
                CostClass::Medium => 1,
                CostClass::High => 2,
            };
            let replace = match &best {
                None => true,
                Some((best_model, best_score, best_cost)) => {
                    score > *best_score
                        || (score == *best_score && cost_rank < *best_cost)
                        || (score == *best_score
                            && cost_rank == *best_cost
                            && model.id < best_model.id)
                }
            };
            if replace {
                best = Some((model, score, cost_rank));
            }
        }

        let (model, score, cost_rank) = best.ok_or_else(|| OrchestratorError::NoSuitableModel {
            task: task.id.clone(),
            context_tokens: task.context_tokens,
        })?;

        Ok(RoutingDecision {
            task_id: task.id.clone(),
            model: model.id.clone(),
            rationale: format!(
                "kind={} complexity={:?} context_tokens={} score={score} cost_rank={cost_rank} hint={}",
                task.kind.as_str(),
                task.complexity,
                task.context_tokens,
                hint.unwrap_or("none"),
            ),
        })
    }

    /// Routes every task of a DAG.
    ///
    /// # Errors
    ///
    /// Returns an error when any task has no suitable model.
    pub fn route_all(
        &self,
        dag: &TaskDag,
    ) -> Result<BTreeMap<String, RoutingDecision>, OrchestratorError> {
        let mut decisions = BTreeMap::new();
        for node in dag.nodes() {
            let decision = self.route(node)?;
            decisions.insert(node.id.clone(), decision);
        }
        Ok(decisions)
    }
}

//! Task DAG planner, write-scope barriers and dynamic model router.

#![cfg_attr(test, allow(clippy::todo))]

mod error;
mod orchestrator;
mod router;
mod task;

pub use error::OrchestratorError;
pub use orchestrator::{Orchestrator, OrchestratorResult, TaskExecutor, TaskResult};
pub use router::{ModelRouter, RoutingDecision};
pub use task::{ComplexityTier, TaskDag, TaskEdge, TaskKind, TaskNode};

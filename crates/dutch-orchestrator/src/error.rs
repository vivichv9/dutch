use thiserror::Error;

/// Errors produced by the DAG planner, router and executor.
#[derive(Debug, Error)]
pub enum OrchestratorError {
    /// The DAG has no tasks.
    #[error("empty task DAG")]
    EmptyDag,

    /// Two tasks share an id.
    #[error("duplicate task id `{0}`")]
    DuplicateTask(String),

    /// A task has no prompt.
    #[error("task `{task}` has an empty prompt")]
    EmptyPrompt {
        /// Task id.
        task: String,
    },

    /// A dependency references a missing task.
    #[error("task `{task}` depends on unknown task `{dependency}`")]
    UnknownDependency {
        /// Task id.
        task: String,
        /// Missing dependency.
        dependency: String,
    },

    /// A task depends on itself.
    #[error("task `{task}` depends on itself")]
    SelfDependency {
        /// Task id.
        task: String,
    },

    /// The dependency graph is cyclic.
    #[error("task DAG contains a cycle near `{task}`")]
    Cycle {
        /// Task id used for diagnostics.
        task: String,
    },

    /// No catalog model fits the task context.
    #[error("no suitable model for task `{task}` with context {context_tokens} tokens")]
    NoSuitableModel {
        /// Task id.
        task: String,
        /// Required context size.
        context_tokens: usize,
    },

    /// Task execution failed.
    #[error("task `{task}` execution failed: {message}")]
    Execution {
        /// Task id.
        task: String,
        /// Executor explanation.
        message: String,
    },

    /// A spawned task panicked or was cancelled.
    #[error("task `{task}` join failed: {message}")]
    Join {
        /// Task id, or `unknown` if unavailable.
        task: String,
        /// Join explanation.
        message: String,
    },
}

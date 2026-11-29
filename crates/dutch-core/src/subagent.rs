//! Subagent pool with permission narrowing, parallelism and cancellation.

use std::sync::Arc;
use std::time::Instant;

use dutch_config::ExecutionConfig;
use dutch_protocol::{AgentId, ExecutionMode};
use tokio::sync::Semaphore;

use crate::error::CoreError;
use crate::token::CancellationToken;
use crate::{TurnEngine, TurnOutcome};

/// Limits applied to a subagent tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SubagentLimits {
    /// Maximum number of concurrently running subagents.
    pub max_parallel_subagents: usize,
    /// Maximum nesting depth.
    pub max_recursion_depth: usize,
    /// Maximum model turns per subagent.
    pub max_turns: Option<usize>,
    /// Token budget per subagent.
    pub token_budget: Option<usize>,
}

impl Default for SubagentLimits {
    fn default() -> Self {
        Self {
            max_parallel_subagents: dutch_config::DEFAULT_MAX_PARALLEL_SUBAGENTS,
            max_recursion_depth: dutch_config::DEFAULT_MAX_RECURSION_DEPTH,
            max_turns: dutch_config::DEFAULT_MAX_TURNS,
            token_budget: dutch_config::DEFAULT_TOKEN_BUDGET,
        }
    }
}

impl SubagentLimits {
    /// Builds limits from execution configuration.
    #[must_use]
    pub fn from_config(config: &ExecutionConfig) -> Self {
        Self {
            max_parallel_subagents: config.max_parallel_subagents,
            max_recursion_depth: config.max_recursion_depth,
            max_turns: config.max_turns,
            token_budget: config.token_budget,
        }
    }
}

/// Permission rank; higher means more permissive.
#[must_use]
pub const fn mode_rank(mode: ExecutionMode) -> u8 {
    match mode {
        ExecutionMode::Plan => 0,
        ExecutionMode::Normal => 1,
        ExecutionMode::Auto => 2,
        ExecutionMode::SkipPermission => 3,
    }
}

/// Caps a requested mode so a child can never exceed its parent.
#[must_use]
pub const fn cap_mode(parent: ExecutionMode, requested: ExecutionMode) -> ExecutionMode {
    if mode_rank(requested) > mode_rank(parent) {
        parent
    } else {
        requested
    }
}

/// A subagent task and its isolated engine.
pub struct SubagentTask {
    /// User prompt for the child agent.
    pub prompt: String,
    /// Isolated turn engine.
    pub engine: TurnEngine,
}

/// Result of one subagent run.
#[derive(Debug, Clone, PartialEq)]
pub struct SubagentResult {
    /// Child agent identifier.
    pub agent_id: AgentId,
    /// Model used by the child.
    pub model: String,
    /// Final assistant text.
    pub output: String,
    /// Wall-clock duration in milliseconds.
    pub duration_ms: u64,
}

/// Pool that spawns child engines under shared limits.
#[derive(Debug, Clone)]
pub struct SubagentPool {
    limits: SubagentLimits,
    parent_mode: ExecutionMode,
    token: CancellationToken,
    semaphore: Arc<Semaphore>,
    depth: usize,
}

impl SubagentPool {
    /// Creates a root pool.
    #[must_use]
    pub fn new(
        limits: SubagentLimits,
        parent_mode: ExecutionMode,
        token: CancellationToken,
    ) -> Self {
        Self {
            limits,
            parent_mode,
            token,
            semaphore: Arc::new(Semaphore::new(limits.max_parallel_subagents)),
            depth: 0,
        }
    }

    /// Creates a nested pool, enforcing `max_recursion_depth`.
    ///
    /// # Errors
    ///
    /// Returns [`CoreError::RecursionDepthExceeded`] when the nesting limit is
    /// reached.
    pub fn child_pool(&self) -> Result<Self, CoreError> {
        let depth = self.depth + 1;
        if depth >= self.limits.max_recursion_depth {
            return Err(CoreError::RecursionDepthExceeded {
                max_recursion_depth: self.limits.max_recursion_depth,
            });
        }
        Ok(Self {
            limits: self.limits,
            parent_mode: self.parent_mode,
            token: self.token.clone(),
            semaphore: Arc::clone(&self.semaphore),
            depth,
        })
    }

    /// Narrows a requested permission mode to the parent cap.
    #[must_use]
    pub const fn effective_mode(&self, requested: ExecutionMode) -> ExecutionMode {
        cap_mode(self.parent_mode, requested)
    }

    /// Configured limits.
    #[must_use]
    pub const fn limits(&self) -> SubagentLimits {
        self.limits
    }

    /// Nesting depth of this pool.
    #[must_use]
    pub const fn depth(&self) -> usize {
        self.depth
    }

    /// Pool cancellation token.
    #[must_use]
    pub fn token(&self) -> CancellationToken {
        self.token.clone()
    }

    /// Runs one child engine under the pool limits.
    ///
    /// # Errors
    ///
    /// Returns a core error when the depth or permission cap is violated, the
    /// token is cancelled, or the child engine fails.
    pub async fn spawn(&self, task: SubagentTask) -> Result<SubagentResult, CoreError> {
        if self.depth >= self.limits.max_recursion_depth {
            return Err(CoreError::RecursionDepthExceeded {
                max_recursion_depth: self.limits.max_recursion_depth,
            });
        }

        let requested = task.engine.mode();
        if mode_rank(requested) > mode_rank(self.parent_mode) {
            return Err(CoreError::PermissionEscalation {
                parent: self.parent_mode.as_str().to_string(),
                requested: requested.as_str().to_string(),
            });
        }

        let permit = tokio::select! {
            () = self.token.cancelled() => return Err(CoreError::Cancelled),
            permit = self.semaphore.clone().acquire_owned() => {
                permit.map_err(|_| CoreError::Cancelled)?
            }
        };
        let token = self.token.child();
        let mut engine = task.engine.with_token(token.clone());
        let started = Instant::now();

        let result = tokio::select! {
            () = token.cancelled() => Err(CoreError::Cancelled),
            result = engine.run(task.prompt) => result,
        };
        drop(permit);

        result.map(|outcome: TurnOutcome| {
            let duration_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
            SubagentResult {
                agent_id: outcome.agent_id,
                model: outcome.model,
                output: outcome.text,
                duration_ms,
            }
        })
    }
}

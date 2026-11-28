#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use dutch_config::{CostClass, ModelCatalogEntry};
use dutch_orchestrator::{
    ComplexityTier, ModelRouter, Orchestrator, OrchestratorError, RoutingDecision, TaskDag,
    TaskExecutor, TaskKind, TaskNode,
};

type Intervals = Arc<Mutex<Vec<(String, Instant, Instant)>>>;
type Counters = (Arc<AtomicUsize>, Arc<AtomicUsize>, Intervals);

fn model(
    id: &str,
    tiers: &[&str],
    context_window: u32,
    cost_class: CostClass,
) -> ModelCatalogEntry {
    ModelCatalogEntry {
        id: id.to_string(),
        provider: "openai".to_string(),
        context_window,
        tiers: tiers.iter().map(ToString::to_string).collect(),
        cost_class,
    }
}

fn catalog() -> Vec<ModelCatalogEntry> {
    vec![
        model("gateway/explorer", &["exploration"], 32_000, CostClass::Low),
        model("gateway/coder", &["coding"], 128_000, CostClass::Medium),
        model("gateway/tester", &["test"], 64_000, CostClass::Low),
    ]
}

fn task(
    id: &str,
    kind: TaskKind,
    complexity: ComplexityTier,
    scope: &[&str],
    depends_on: &[&str],
    context_tokens: usize,
) -> TaskNode {
    TaskNode {
        id: id.to_string(),
        kind,
        complexity,
        prompt: format!("execute {id}"),
        write_scope: scope.iter().map(ToString::to_string).collect(),
        depends_on: depends_on.iter().map(ToString::to_string).collect(),
        context_tokens,
        hint: None,
    }
}

fn routing_dag() -> TaskDag {
    TaskDag::build(vec![
        task(
            "exploration",
            TaskKind::Exploration,
            ComplexityTier::Low,
            &["docs/**"],
            &[],
            5_000,
        ),
        task(
            "code_edit",
            TaskKind::CodeEdit,
            ComplexityTier::Medium,
            &["src/**"],
            &[],
            12_000,
        ),
        task(
            "test_gen",
            TaskKind::TestGen,
            ComplexityTier::Low,
            &["tests/**"],
            &[],
            8_000,
        ),
    ])
    .expect("routing dag")
}

fn serialized_dag() -> TaskDag {
    TaskDag::build(vec![
        task(
            "a",
            TaskKind::CodeEdit,
            ComplexityTier::Medium,
            &["src/**"],
            &[],
            1_000,
        ),
        task(
            "b",
            TaskKind::CodeEdit,
            ComplexityTier::Medium,
            &["src/core/**"],
            &[],
            1_000,
        ),
        task(
            "c",
            TaskKind::Exploration,
            ComplexityTier::Low,
            &["docs/**"],
            &[],
            1_000,
        ),
    ])
    .expect("serialized dag")
}

struct RecordingExecutor {
    active: Arc<AtomicUsize>,
    max_active: Arc<AtomicUsize>,
    intervals: Intervals,
    delay: Duration,
    fail_task: Option<String>,
}

impl RecordingExecutor {
    fn new(
        active: Arc<AtomicUsize>,
        max_active: Arc<AtomicUsize>,
        intervals: Intervals,
        delay: Duration,
    ) -> Self {
        Self {
            active,
            max_active,
            intervals,
            delay,
            fail_task: None,
        }
    }

    fn failing(
        active: Arc<AtomicUsize>,
        max_active: Arc<AtomicUsize>,
        intervals: Intervals,
        fail_task: &str,
    ) -> Self {
        Self {
            active,
            max_active,
            intervals,
            delay: Duration::from_millis(1),
            fail_task: Some(fail_task.to_string()),
        }
    }
}

#[async_trait]
impl TaskExecutor for RecordingExecutor {
    async fn execute(
        &self,
        task: &TaskNode,
        _decision: &RoutingDecision,
    ) -> Result<String, OrchestratorError> {
        if self.fail_task.as_deref() == Some(task.id.as_str()) {
            return Err(OrchestratorError::Execution {
                task: task.id.clone(),
                message: "boom".to_string(),
            });
        }

        let current = self.active.fetch_add(1, Ordering::SeqCst) + 1;
        self.max_active.fetch_max(current, Ordering::SeqCst);
        let started = Instant::now();
        tokio::time::sleep(self.delay).await;
        self.active.fetch_sub(1, Ordering::SeqCst);
        self.intervals
            .lock()
            .expect("intervals")
            .push((task.id.clone(), started, Instant::now()));
        Ok(format!("{}:{}", task.kind.as_str(), task.id))
    }
}

fn counters() -> Counters {
    (
        Arc::new(AtomicUsize::new(0)),
        Arc::new(AtomicUsize::new(0)),
        Arc::new(Mutex::new(Vec::new())),
    )
}

#[test]
fn router_assigns_distinct_models_to_three_task_kinds() {
    let router = ModelRouter::new(catalog());
    let decisions = router.route_all(&routing_dag()).expect("route all");

    assert_eq!(
        decisions["exploration"].model, "gateway/explorer",
        "exploration should use the exploration tier"
    );
    assert_eq!(
        decisions["code_edit"].model, "gateway/coder",
        "code edit should use the coding tier"
    );
    assert_eq!(
        decisions["test_gen"].model, "gateway/tester",
        "test generation should use the test tier"
    );
    assert!(
        decisions
            .values()
            .all(|decision| !decision.rationale.is_empty())
    );
    assert!(decisions["code_edit"].rationale.contains("kind=code_edit"));
}

#[test]
fn router_honors_orchestrator_hint() {
    let router = ModelRouter::new(catalog());
    let mut node = task(
        "test_gen",
        TaskKind::TestGen,
        ComplexityTier::Low,
        &["tests/**"],
        &[],
        8_000,
    );
    node.hint = Some("gateway/coder".to_string());

    let decision = router.route(&node).expect("route");
    assert_eq!(decision.model, "gateway/coder");
    assert!(decision.rationale.contains("hint=gateway/coder"));
}

#[test]
fn router_rejects_context_larger_than_catalog() {
    let router = ModelRouter::new(catalog());
    let node = task(
        "huge",
        TaskKind::CodeEdit,
        ComplexityTier::High,
        &["src/**"],
        &[],
        200_000,
    );
    let error = router.route(&node).expect_err("no model fits");
    assert!(matches!(
        error,
        OrchestratorError::NoSuitableModel {
            context_tokens: 200_000,
            ..
        }
    ));
}

#[test]
fn dag_serializes_overlapping_write_scopes() {
    let dag = serialized_dag();
    let levels = dag.levels();
    let level_of = |id: &str| {
        levels
            .iter()
            .position(|level| level.iter().any(|node| node.id == id))
            .expect("task is scheduled")
    };
    assert_ne!(level_of("a"), level_of("b"));
    assert_eq!(level_of("c"), 0);
    assert!(
        dag.edges()
            .iter()
            .any(|edge| edge.from == "a" && edge.to == "b")
    );
}

#[tokio::test]
async fn orchestrator_runs_three_tasks_and_aggregates() {
    let (active, max_active, intervals) = counters();
    let executor = Arc::new(RecordingExecutor::new(
        active,
        max_active,
        intervals,
        Duration::from_millis(30),
    ));
    let orchestrator = Orchestrator::new(routing_dag(), ModelRouter::new(catalog()));

    let result = orchestrator.run(executor).await.expect("run dag");
    assert_eq!(result.tasks.len(), 3);
    assert_eq!(result.levels, 1);
    assert_eq!(result.routing.len(), 3);
    assert_eq!(
        result.task("exploration").expect("task").model,
        "gateway/explorer"
    );
    assert_eq!(
        result.task("code_edit").expect("task").model,
        "gateway/coder"
    );
    assert_eq!(
        result.task("test_gen").expect("task").model,
        "gateway/tester"
    );
    assert!(result.summary().contains("exploration:exploration"));
    assert!(result.summary().contains("code_edit:code_edit"));
    assert!(result.summary().contains("test_gen:test_gen"));
    assert!(
        result
            .routing
            .iter()
            .all(|decision| !decision.rationale.is_empty())
    );
}

#[tokio::test]
async fn orchestrator_runs_independent_tasks_in_parallel() {
    let (active, max_active, intervals) = counters();
    let executor = Arc::new(RecordingExecutor::new(
        Arc::clone(&active),
        Arc::clone(&max_active),
        intervals,
        Duration::from_millis(40),
    ));
    let orchestrator = Orchestrator::new(routing_dag(), ModelRouter::new(catalog()));

    orchestrator.run(executor).await.expect("run dag");
    assert_eq!(max_active.load(Ordering::SeqCst), 3);
}

#[tokio::test]
async fn orchestrator_serializes_overlapping_scopes_at_runtime() {
    let (active, max_active, intervals) = counters();
    let executor = Arc::new(RecordingExecutor::new(
        active,
        max_active,
        Arc::clone(&intervals),
        Duration::from_millis(40),
    ));
    let orchestrator = Orchestrator::new(serialized_dag(), ModelRouter::new(catalog()));

    orchestrator.run(executor).await.expect("run dag");
    let intervals = intervals.lock().expect("intervals");
    let interval = |id: &str| {
        intervals
            .iter()
            .find(|(task_id, _, _)| task_id == id)
            .map(|(_, started, finished)| (*started, *finished))
            .expect("task recorded")
    };
    let a = interval("a");
    let b = interval("b");
    let overlaps = a.0 < b.1 && b.0 < a.1;
    assert!(
        !overlaps,
        "overlapping write scopes must not run concurrently"
    );
}

#[tokio::test]
async fn orchestrator_propagates_executor_errors() {
    let (active, max_active, intervals) = counters();
    let executor = Arc::new(RecordingExecutor::failing(
        active,
        max_active,
        intervals,
        "code_edit",
    ));
    let orchestrator = Orchestrator::new(routing_dag(), ModelRouter::new(catalog()));

    let error = orchestrator.run(executor).await.expect_err("task failure");
    assert!(matches!(
        error,
        OrchestratorError::Execution { ref task, .. } if task == "code_edit"
    ));
}

#[test]
fn dag_rejects_cycles() {
    let mut a = task(
        "a",
        TaskKind::CodeEdit,
        ComplexityTier::Medium,
        &["src/**"],
        &[],
        1_000,
    );
    let mut b = task(
        "b",
        TaskKind::CodeEdit,
        ComplexityTier::Medium,
        &["docs/**"],
        &[],
        1_000,
    );
    a.depends_on = vec!["b".to_string()];
    b.depends_on = vec!["a".to_string()];
    let error = TaskDag::build(vec![a, b]).expect_err("cycle must be rejected");
    assert!(matches!(error, OrchestratorError::Cycle { .. }));
}

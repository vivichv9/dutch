//! Task DAG with acyclicity validation and write-scope barriers.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::error::OrchestratorError;

/// Kind of a DAG task.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskKind {
    /// Read-only exploration.
    Exploration,
    /// Code modification.
    CodeEdit,
    /// Test generation.
    TestGen,
}

impl TaskKind {
    /// Canonical lowercase name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Exploration => "exploration",
            Self::CodeEdit => "code_edit",
            Self::TestGen => "test_gen",
        }
    }

    /// Catalog tier preferred for this kind.
    #[must_use]
    pub const fn preferred_tier(self) -> &'static str {
        match self {
            Self::Exploration => "exploration",
            Self::CodeEdit => "coding",
            Self::TestGen => "test",
        }
    }
}

/// Estimated task complexity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ComplexityTier {
    /// Small, mechanical task.
    Low,
    /// Medium task.
    Medium,
    /// Large or ambiguous task.
    High,
}

/// One DAG task.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TaskNode {
    /// Stable task id.
    pub id: String,
    /// Task kind.
    pub kind: TaskKind,
    /// Complexity estimate.
    pub complexity: ComplexityTier,
    /// Prompt for the subagent.
    pub prompt: String,
    /// Glob patterns this task may write to.
    #[serde(default)]
    pub write_scope: Vec<String>,
    /// Explicit dependencies.
    #[serde(default)]
    pub depends_on: Vec<String>,
    /// Estimated context tokens required.
    #[serde(default)]
    pub context_tokens: usize,
    /// Optional orchestrator hint (usually a model id).
    #[serde(default)]
    pub hint: Option<String>,
}

/// Directed edge between tasks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskEdge {
    /// Source task id.
    pub from: String,
    /// Target task id.
    pub to: String,
}

/// Validated task DAG in topological order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TaskDag {
    nodes: Vec<TaskNode>,
    edges: Vec<TaskEdge>,
    order: Vec<String>,
}

impl TaskDag {
    /// Validates dependencies, rejects cycles and serializes overlapping
    /// write scopes.
    ///
    /// # Errors
    ///
    /// Returns an error for duplicate ids, empty prompts, unknown or
    /// self-dependencies, and cycles.
    pub fn build(nodes: Vec<TaskNode>) -> Result<Self, OrchestratorError> {
        if nodes.is_empty() {
            return Err(OrchestratorError::EmptyDag);
        }

        let mut index = BTreeMap::new();
        for (position, node) in nodes.iter().enumerate() {
            if index.insert(node.id.as_str(), position).is_some() {
                return Err(OrchestratorError::DuplicateTask(node.id.clone()));
            }
            if node.prompt.trim().is_empty() {
                return Err(OrchestratorError::EmptyPrompt {
                    task: node.id.clone(),
                });
            }
        }

        let mut edges = Vec::new();
        for node in &nodes {
            for dependency in &node.depends_on {
                if dependency == &node.id {
                    return Err(OrchestratorError::SelfDependency {
                        task: node.id.clone(),
                    });
                }
                if !index.contains_key(dependency.as_str()) {
                    return Err(OrchestratorError::UnknownDependency {
                        task: node.id.clone(),
                        dependency: dependency.clone(),
                    });
                }
                edges.push(TaskEdge {
                    from: dependency.clone(),
                    to: node.id.clone(),
                });
            }
        }

        let order = topological_order(&nodes, &edges)?;
        let position: BTreeMap<&str, usize> = order
            .iter()
            .enumerate()
            .map(|(position, id)| (id.as_str(), position))
            .collect();

        // Serialize tasks whose write scopes overlap. Edges always follow the
        // existing topological order, so this cannot introduce a cycle.
        for left in &nodes {
            for right in &nodes {
                if left.id >= right.id {
                    continue;
                }
                let Some(&left_position) = position.get(left.id.as_str()) else {
                    continue;
                };
                let Some(&right_position) = position.get(right.id.as_str()) else {
                    continue;
                };
                if scopes_overlap(&left.write_scope, &right.write_scope) {
                    let (from, to) = if left_position < right_position {
                        (left.id.clone(), right.id.clone())
                    } else {
                        (right.id.clone(), left.id.clone())
                    };
                    if !edges.iter().any(|edge| edge.from == from && edge.to == to) {
                        edges.push(TaskEdge { from, to });
                    }
                }
            }
        }

        let order = topological_order(&nodes, &edges)?;
        Ok(Self {
            nodes,
            edges,
            order,
        })
    }

    /// All nodes in declaration order.
    #[must_use]
    pub fn nodes(&self) -> &[TaskNode] {
        &self.nodes
    }

    /// Node by id.
    #[must_use]
    pub fn node(&self, id: &str) -> Option<&TaskNode> {
        self.nodes.iter().find(|node| node.id == id)
    }

    /// Explicit and inferred edges.
    #[must_use]
    pub fn edges(&self) -> &[TaskEdge] {
        &self.edges
    }

    /// Topological order of task ids.
    #[must_use]
    pub fn order(&self) -> &[String] {
        &self.order
    }

    /// Parallel execution levels; tasks inside one level are independent.
    #[must_use]
    pub fn levels(&self) -> Vec<Vec<TaskNode>> {
        let index: BTreeMap<&str, usize> = self
            .nodes
            .iter()
            .enumerate()
            .map(|(position, node)| (node.id.as_str(), position))
            .collect();
        let mut indegree = vec![0usize; self.nodes.len()];
        let mut adjacency = vec![Vec::<usize>::new(); self.nodes.len()];
        for edge in &self.edges {
            let (Some(&from), Some(&to)) =
                (index.get(edge.from.as_str()), index.get(edge.to.as_str()))
            else {
                continue;
            };
            adjacency[from].push(to);
            indegree[to] += 1;
        }

        let mut ready: BTreeSet<usize> = indegree
            .iter()
            .enumerate()
            .filter_map(|(position, degree)| (*degree == 0).then_some(position))
            .collect();
        let mut levels = Vec::new();
        while !ready.is_empty() {
            let current: Vec<usize> = ready.iter().copied().collect();
            ready.clear();
            let mut level = Vec::with_capacity(current.len());
            for position in current {
                level.push(self.nodes[position].clone());
                for next in &adjacency[position] {
                    indegree[*next] -= 1;
                    if indegree[*next] == 0 {
                        ready.insert(*next);
                    }
                }
            }
            levels.push(level);
        }
        levels
    }
}

fn topological_order(
    nodes: &[TaskNode],
    edges: &[TaskEdge],
) -> Result<Vec<String>, OrchestratorError> {
    let index: BTreeMap<&str, usize> = nodes
        .iter()
        .enumerate()
        .map(|(position, node)| (node.id.as_str(), position))
        .collect();
    let mut indegree = vec![0usize; nodes.len()];
    let mut adjacency = vec![Vec::<usize>::new(); nodes.len()];
    for edge in edges {
        let (Some(&from), Some(&to)) = (index.get(edge.from.as_str()), index.get(edge.to.as_str()))
        else {
            return Err(OrchestratorError::UnknownDependency {
                task: edge.to.clone(),
                dependency: edge.from.clone(),
            });
        };
        adjacency[from].push(to);
        indegree[to] += 1;
    }

    let mut ready: BTreeSet<usize> = indegree
        .iter()
        .enumerate()
        .filter_map(|(position, degree)| (*degree == 0).then_some(position))
        .collect();
    let mut order = Vec::with_capacity(nodes.len());
    while let Some(position) = ready.pop_first() {
        order.push(nodes[position].id.clone());
        for next in &adjacency[position] {
            indegree[*next] -= 1;
            if indegree[*next] == 0 {
                ready.insert(*next);
            }
        }
    }

    if order.len() != nodes.len() {
        let task = nodes
            .iter()
            .find(|node| !order.contains(&node.id))
            .map_or_else(|| "unknown".to_string(), |node| node.id.clone());
        return Err(OrchestratorError::Cycle { task });
    }
    Ok(order)
}

fn scopes_overlap(left: &[String], right: &[String]) -> bool {
    left.iter().any(|left_scope| {
        right
            .iter()
            .any(|right_scope| scope_pair_overlaps(left_scope, right_scope))
    })
}

fn scope_pair_overlaps(left: &str, right: &str) -> bool {
    if left == right || left == "**" || right == "**" {
        return true;
    }
    let left_prefix = scope_prefix(left);
    let right_prefix = scope_prefix(right);
    if left_prefix.is_empty() || right_prefix.is_empty() {
        return false;
    }
    left_prefix.starts_with(right_prefix) || right_prefix.starts_with(left_prefix)
}

fn scope_prefix(pattern: &str) -> &str {
    pattern
        .split('*')
        .next()
        .unwrap_or_default()
        .trim_end_matches('/')
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn node(id: &str, scope: &[&str]) -> TaskNode {
        TaskNode {
            id: id.to_string(),
            kind: TaskKind::CodeEdit,
            complexity: ComplexityTier::Medium,
            prompt: format!("do {id}"),
            write_scope: scope.iter().map(ToString::to_string).collect(),
            depends_on: Vec::new(),
            context_tokens: 0,
            hint: None,
        }
    }

    #[test]
    fn overlapping_scopes_are_serialized() {
        let dag = TaskDag::build(vec![
            node("a", &["src/**"]),
            node("b", &["src/core/**"]),
            node("c", &["docs/**"]),
        ])
        .unwrap();
        assert!(
            dag.edges()
                .iter()
                .any(|edge| edge.from == "a" && edge.to == "b")
        );
        let levels = dag.levels();
        let level_of = |id: &str| {
            levels
                .iter()
                .position(|level| level.iter().any(|node| node.id == id))
                .unwrap()
        };
        assert_ne!(level_of("a"), level_of("b"));
    }

    #[test]
    fn independent_scopes_stay_in_one_level() {
        let dag = TaskDag::build(vec![node("a", &["src/**"]), node("b", &["docs/**"])]).unwrap();
        assert_eq!(dag.levels().len(), 1);
    }

    #[test]
    fn cycles_are_rejected() {
        let mut a = node("a", &[]);
        let mut b = node("b", &[]);
        a.depends_on = vec!["b".to_string()];
        b.depends_on = vec!["a".to_string()];
        let error = TaskDag::build(vec![a, b]).unwrap_err();
        assert!(matches!(error, OrchestratorError::Cycle { .. }));
    }
}

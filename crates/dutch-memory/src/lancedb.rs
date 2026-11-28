//! Local embedded vector index backing the `LanceDbMemory` adapter.
//!
//! The MVP stores one JSONL file per workspace under the configured directory
//! (`~/.local/share/dutch/memory.lance` by default) and performs an exact
//! cosine search. The on-disk contract is intentionally simple so the native
//! `LanceDB` engine can replace it after MVP without changing the port.

use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use dutch_gateway::EmbedRequest;
use serde::{Deserialize, Serialize};

use crate::MemoryError;
use crate::port::{EmbeddingGateway, MemoryRecord, MemorySearchResult, VectorMemoryPort};

/// Embedded local vector memory.
pub struct LanceDbMemory {
    root: PathBuf,
    embeddings: Arc<dyn EmbeddingGateway>,
    embedding_model: String,
    top_k: usize,
}

impl std::fmt::Debug for LanceDbMemory {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LanceDbMemory")
            .field("root", &self.root)
            .field("embedding_model", &self.embedding_model)
            .field("top_k", &self.top_k)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredRecord {
    workspace_hash: String,
    text: String,
    #[serde(default)]
    metadata: BTreeMap<String, String>,
    vector: Vec<f32>,
}

impl LanceDbMemory {
    /// Creates an embedded index rooted at `root`.
    #[must_use]
    pub fn new(
        root: impl Into<PathBuf>,
        embeddings: Arc<dyn EmbeddingGateway>,
        embedding_model: impl Into<String>,
        top_k: u32,
    ) -> Self {
        Self {
            root: root.into(),
            embeddings,
            embedding_model: embedding_model.into(),
            top_k: top_k as usize,
        }
    }

    /// Configured index directory.
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    fn records_path(&self, workspace_hash: &str) -> PathBuf {
        self.root
            .join("workspaces")
            .join(workspace_hash)
            .join("records.jsonl")
    }

    async fn embed_text(&self, text: &str) -> Result<Vec<f32>, MemoryError> {
        let response = self
            .embeddings
            .embed(EmbedRequest {
                model: self.embedding_model.clone(),
                input: vec![text.to_string()],
            })
            .await?;
        let embedding = response
            .data
            .into_iter()
            .next()
            .ok_or_else(|| MemoryError::Backend("embedding response is empty".to_string()))?;
        Ok(embedding.embedding)
    }
}

#[async_trait]
impl VectorMemoryPort for LanceDbMemory {
    fn backend_name(&self) -> &'static str {
        "lancedb"
    }

    async fn remember(&self, record: MemoryRecord) -> Result<(), MemoryError> {
        if record.text.trim().is_empty() {
            return Err(MemoryError::InvalidInput(
                "memory record text must not be empty".to_string(),
            ));
        }

        let vector = self.embed_text(&record.text).await?;
        let path = self.records_path(&record.workspace_hash);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|source| MemoryError::Io {
                path: parent.to_path_buf(),
                source,
            })?;
        }

        let stored = StoredRecord {
            workspace_hash: record.workspace_hash,
            text: record.text,
            metadata: record.metadata,
            vector,
        };
        let mut line = serde_json::to_vec(&stored)?;
        line.push(b'\n');

        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .map_err(|source| MemoryError::Io {
                path: path.clone(),
                source,
            })?;
        file.write_all(&line).map_err(|source| MemoryError::Io {
            path: path.clone(),
            source,
        })?;
        file.flush()
            .map_err(|source| MemoryError::Io { path, source })?;
        Ok(())
    }

    async fn search(
        &self,
        query: &str,
        workspace_hash: &str,
        top_k: usize,
    ) -> Result<Vec<MemorySearchResult>, MemoryError> {
        let limit = top_k.min(self.top_k);
        if limit == 0 {
            return Ok(Vec::new());
        }

        let path = self.records_path(workspace_hash);
        if !path.exists() {
            return Ok(Vec::new());
        }

        let query_vector = self.embed_text(query).await?;
        let text = fs::read_to_string(&path).map_err(|source| MemoryError::Io {
            path: path.clone(),
            source,
        })?;

        let mut results = Vec::new();
        for line in text.lines() {
            let Ok(stored) = serde_json::from_str::<StoredRecord>(line) else {
                continue;
            };
            if stored.workspace_hash != workspace_hash {
                continue;
            }
            results.push(MemorySearchResult {
                workspace_hash: stored.workspace_hash,
                text: stored.text,
                score: cosine(&query_vector, &stored.vector),
                metadata: stored.metadata,
            });
        }

        results.sort_by(|left, right| right.score.total_cmp(&left.score));
        results.truncate(limit);
        Ok(results)
    }

    async fn close(&self) -> Result<(), MemoryError> {
        Ok(())
    }
}

fn cosine(left: &[f32], right: &[f32]) -> f32 {
    if left.len() != right.len() || left.is_empty() {
        return 0.0;
    }
    let dot: f32 = left.iter().zip(right).map(|(a, b)| a * b).sum();
    let left_norm = left.iter().map(|value| value * value).sum::<f32>().sqrt();
    let right_norm = right.iter().map(|value| value * value).sum::<f32>().sqrt();
    if left_norm == 0.0 || right_norm == 0.0 {
        0.0
    } else {
        dot / (left_norm * right_norm)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::cosine;

    #[test]
    fn cosine_handles_zero_and_mismatched_vectors() {
        assert!((cosine(&[], &[1.0]) - 0.0).abs() < f32::EPSILON);
        assert!((cosine(&[0.0, 0.0], &[1.0, 1.0]) - 0.0).abs() < f32::EPSILON);
        assert!((cosine(&[1.0, 0.0], &[1.0, 0.0]) - 1.0).abs() < f32::EPSILON);
    }
}

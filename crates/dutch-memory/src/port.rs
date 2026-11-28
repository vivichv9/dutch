//! Vector memory port, records and the default no-op implementation.

use std::collections::BTreeMap;
use std::path::Path;

use async_trait::async_trait;
use dutch_gateway::{EmbedRequest, EmbedResponse, LlmGatewayClient};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::MemoryError;

/// One memory record written to a vector store.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemoryRecord {
    /// Isolation key derived from the canonical workspace root.
    pub workspace_hash: String,
    /// Text to embed and store.
    pub text: String,
    /// Arbitrary metadata.
    #[serde(default)]
    pub metadata: BTreeMap<String, String>,
}

impl MemoryRecord {
    /// Creates a record for a workspace.
    #[must_use]
    pub fn new(workspace_hash: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            workspace_hash: workspace_hash.into(),
            text: text.into(),
            metadata: BTreeMap::new(),
        }
    }

    /// Adds a metadata entry.
    #[must_use]
    pub fn with_metadata(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.metadata.insert(key.into(), value.into());
        self
    }
}

/// One search hit.
#[derive(Debug, Clone, PartialEq)]
pub struct MemorySearchResult {
    /// Isolation key of the record.
    pub workspace_hash: String,
    /// Stored text.
    pub text: String,
    /// Similarity score; higher is better.
    pub score: f32,
    /// Stored metadata.
    pub metadata: BTreeMap<String, String>,
}

/// Optional vector memory backend.
#[async_trait]
pub trait VectorMemoryPort: Send + Sync {
    /// Stable backend label (`none`, `lancedb`, `qdrant`).
    fn backend_name(&self) -> &'static str;

    /// Stores one record.
    ///
    /// # Errors
    ///
    /// Returns a memory error when embedding or persistence fails.
    async fn remember(&self, record: MemoryRecord) -> Result<(), MemoryError>;

    /// Searches for records similar to `query` inside one workspace.
    ///
    /// # Errors
    ///
    /// Returns a memory error when embedding or the backend query fails.
    async fn search(
        &self,
        query: &str,
        workspace_hash: &str,
        top_k: usize,
    ) -> Result<Vec<MemorySearchResult>, MemoryError>;

    /// Releases backend resources.
    ///
    /// # Errors
    ///
    /// Returns a memory error when shutdown fails.
    async fn close(&self) -> Result<(), MemoryError>;
}

/// Default backend: performs no filesystem or network operations.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoopMemoryPort;

#[async_trait]
impl VectorMemoryPort for NoopMemoryPort {
    fn backend_name(&self) -> &'static str {
        "none"
    }

    async fn remember(&self, _record: MemoryRecord) -> Result<(), MemoryError> {
        Ok(())
    }

    async fn search(
        &self,
        _query: &str,
        _workspace_hash: &str,
        _top_k: usize,
    ) -> Result<Vec<MemorySearchResult>, MemoryError> {
        Ok(Vec::new())
    }

    async fn close(&self) -> Result<(), MemoryError> {
        Ok(())
    }
}

/// Embedding gateway abstraction.
#[async_trait]
pub trait EmbeddingGateway: Send + Sync {
    /// Embeds the requested texts.
    ///
    /// # Errors
    ///
    /// Returns a memory error when the gateway call fails.
    async fn embed(&self, request: EmbedRequest) -> Result<EmbedResponse, MemoryError>;
}

#[async_trait]
impl EmbeddingGateway for LlmGatewayClient {
    async fn embed(&self, request: EmbedRequest) -> Result<EmbedResponse, MemoryError> {
        LlmGatewayClient::embed(self, request)
            .await
            .map_err(MemoryError::Gateway)
    }
}

/// Derives a stable isolation key for a workspace root.
#[must_use]
pub fn workspace_hash(root: &Path) -> String {
    let canonical = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let mut hasher = Sha256::new();
    hasher.update(canonical.display().to_string().as_bytes());
    hex::encode(hasher.finalize())[..16].to_string()
}

/// Resolves an optional `env:VAR` reference.
pub(crate) fn resolve_env_value(value: &str) -> Result<String, MemoryError> {
    match value.strip_prefix("env:") {
        Some(name) => std::env::var(name).map_err(|_| MemoryError::EnvVarMissing {
            name: name.to_string(),
        }),
        None => Ok(value.to_string()),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn workspace_hash_is_stable_and_isolated() {
        let temp = tempfile::TempDir::new().unwrap();
        let first = temp.path().join("a");
        let second = temp.path().join("b");
        std::fs::create_dir_all(&first).unwrap();
        std::fs::create_dir_all(&second).unwrap();
        assert_eq!(workspace_hash(&first), workspace_hash(&first));
        assert_ne!(workspace_hash(&first), workspace_hash(&second));
        assert_eq!(workspace_hash(&first).len(), 16);
    }
}

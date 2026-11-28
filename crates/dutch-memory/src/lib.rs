//! Context compaction (always on) and optional vector memory for Dutch.
//!
//! The crate never touches the filesystem or the network unless vector memory
//! is explicitly enabled in `[memory.vector]`.

#![cfg_attr(test, allow(clippy::todo))]

mod compaction;
mod error;
mod lancedb;
mod port;
mod qdrant;
mod tokens;

use std::path::PathBuf;
use std::sync::Arc;

use dutch_config::{VectorBackend, VectorConfig};

pub use compaction::{
    CheckpointSummary, CompactGateway, CompactionInput, CompactionMode, CompactionResult,
    ContextCompactor,
};
pub use error::MemoryError;
pub use lancedb::LanceDbMemory;
pub use port::{
    EmbeddingGateway, MemoryRecord, MemorySearchResult, NoopMemoryPort, VectorMemoryPort,
    workspace_hash,
};
pub use qdrant::QdrantMemory;
pub use tokens::{
    ContextUsage, estimate_message_tokens, estimate_messages_tokens, estimate_tokens,
};

/// Builds the configured vector memory backend.
///
/// With the default `enabled = false` this returns a [`NoopMemoryPort`] that
/// performs no filesystem or network operations and needs no embeddings.
///
/// # Errors
///
/// Returns an error when an enabled configuration is invalid or its embedding
/// gateway is missing.
pub fn build_vector_memory(
    config: &VectorConfig,
    embeddings: Option<Arc<dyn EmbeddingGateway>>,
) -> Result<Box<dyn VectorMemoryPort>, MemoryError> {
    config
        .validate()
        .map_err(|error| MemoryError::Config(error.to_string()))?;

    if !config.enabled {
        return Ok(Box::new(NoopMemoryPort));
    }

    let embeddings = embeddings.ok_or(MemoryError::EmbeddingsUnavailable)?;
    match config.backend {
        VectorBackend::None => Err(MemoryError::Config(
            "vector memory is enabled but backend is none".to_string(),
        )),
        VectorBackend::LanceDb => {
            let root = expand_home(&config.lancedb.path);
            Ok(Box::new(LanceDbMemory::new(
                root,
                embeddings,
                config.embedding_model.clone(),
                config.top_k,
            )))
        }
        VectorBackend::Qdrant => {
            let api_key = match config.qdrant.api_key.as_deref() {
                Some(value) => Some(port::resolve_env_value(value)?),
                None => None,
            };
            Ok(Box::new(QdrantMemory::new(
                &config.qdrant.url,
                &config.qdrant.collection,
                api_key.as_deref(),
                embeddings,
                config.embedding_model.clone(),
                config.top_k,
            )?))
        }
    }
}

fn expand_home(path: &str) -> PathBuf {
    let text = path.trim();
    if let Some(rest) = text.strip_prefix('~')
        && let Some(home) = directories::UserDirs::new()
    {
        return home.home_dir().join(rest.trim_start_matches('/'));
    }
    PathBuf::from(text)
}

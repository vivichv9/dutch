//! Qdrant adapter over the REST API (no gRPC dependency).

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use dutch_gateway::EmbedRequest;
use reqwest::StatusCode;
use serde::Deserialize;
use tokio::sync::Mutex;

use crate::MemoryError;
use crate::port::{EmbeddingGateway, MemoryRecord, MemorySearchResult, VectorMemoryPort};

/// Remote Qdrant vector memory.
pub struct QdrantMemory {
    http: reqwest::Client,
    base_url: String,
    collection: String,
    api_key: Option<String>,
    embeddings: Arc<dyn EmbeddingGateway>,
    embedding_model: String,
    top_k: usize,
    collection_ready: Mutex<Option<usize>>,
}

impl std::fmt::Debug for QdrantMemory {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("QdrantMemory")
            .field("base_url", &self.base_url)
            .field("collection", &self.collection)
            .field("embedding_model", &self.embedding_model)
            .field("top_k", &self.top_k)
            .finish_non_exhaustive()
    }
}

#[derive(Deserialize)]
struct SearchResponse {
    #[serde(default)]
    result: Vec<SearchHit>,
}

#[derive(Deserialize)]
struct SearchHit {
    #[serde(default)]
    score: f32,
    #[serde(default)]
    payload: SearchPayload,
}

#[derive(Default, Deserialize)]
struct SearchPayload {
    #[serde(default)]
    text: String,
    #[serde(default)]
    workspace_hash: String,
    #[serde(default)]
    metadata: BTreeMap<String, String>,
}

impl QdrantMemory {
    /// Creates a Qdrant adapter.
    ///
    /// # Errors
    ///
    /// Returns an error for an invalid URL or a missing `env:` variable.
    pub fn new(
        url: &str,
        collection: &str,
        api_key: Option<&str>,
        embeddings: Arc<dyn EmbeddingGateway>,
        embedding_model: impl Into<String>,
        top_k: u32,
    ) -> Result<Self, MemoryError> {
        let parsed = reqwest::Url::parse(url)
            .map_err(|error| MemoryError::Config(format!("invalid qdrant url: {error}")))?;
        if !matches!(parsed.scheme(), "http" | "https") {
            return Err(MemoryError::Config(
                "qdrant url must use http or https".to_string(),
            ));
        }
        let api_key = match api_key {
            Some(value) => Some(crate::port::resolve_env_value(value)?),
            None => None,
        };
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(30))
            .build()
            .map_err(|error| MemoryError::Backend(format!("qdrant http client: {error}")))?;

        Ok(Self {
            http,
            base_url: url.trim_end_matches('/').to_string(),
            collection: collection.to_string(),
            api_key,
            embeddings,
            embedding_model: embedding_model.into(),
            top_k: top_k as usize,
            collection_ready: Mutex::new(None),
        })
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

    fn authorize(&self, request: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        match &self.api_key {
            Some(key) => request.header("api-key", key),
            None => request,
        }
    }

    async fn ensure_collection(&self, dimension: usize) -> Result<(), MemoryError> {
        let mut ready = self.collection_ready.lock().await;
        if ready.is_some() {
            return Ok(());
        }

        let url = format!("{}/collections/{}", self.base_url, self.collection);
        let body = serde_json::json!({
            "vectors": { "size": dimension, "distance": "Cosine" }
        });
        let response = self
            .authorize(self.http.put(&url).json(&body))
            .send()
            .await
            .map_err(|error| MemoryError::Backend(format!("qdrant create collection: {error}")))?;
        if !response.status().is_success() {
            return Err(MemoryError::Backend(format!(
                "qdrant create collection returned HTTP {}",
                response.status().as_u16()
            )));
        }
        *ready = Some(dimension);
        Ok(())
    }
}

#[async_trait]
impl VectorMemoryPort for QdrantMemory {
    fn backend_name(&self) -> &'static str {
        "qdrant"
    }

    async fn remember(&self, record: MemoryRecord) -> Result<(), MemoryError> {
        if record.text.trim().is_empty() {
            return Err(MemoryError::InvalidInput(
                "memory record text must not be empty".to_string(),
            ));
        }

        let vector = self.embed_text(&record.text).await?;
        self.ensure_collection(vector.len()).await?;

        let url = format!("{}/collections/{}/points", self.base_url, self.collection);
        let body = serde_json::json!({
            "points": [{
                "id": uuid::Uuid::new_v4().to_string(),
                "vector": vector,
                "payload": {
                    "workspace_hash": record.workspace_hash,
                    "text": record.text,
                    "metadata": record.metadata,
                }
            }]
        });
        let response = self
            .authorize(self.http.put(&url).json(&body))
            .send()
            .await
            .map_err(|error| MemoryError::Backend(format!("qdrant upsert: {error}")))?;
        if response.status() != StatusCode::OK {
            return Err(MemoryError::Backend(format!(
                "qdrant upsert returned HTTP {}",
                response.status().as_u16()
            )));
        }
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

        let vector = self.embed_text(query).await?;
        let url = format!(
            "{}/collections/{}/points/search",
            self.base_url, self.collection
        );
        let body = serde_json::json!({
            "vector": vector,
            "limit": limit,
            "with_payload": true,
            "filter": {
                "must": [{
                    "key": "workspace_hash",
                    "match": { "value": workspace_hash }
                }]
            }
        });
        let response = self
            .authorize(self.http.post(&url).json(&body))
            .send()
            .await
            .map_err(|error| MemoryError::Backend(format!("qdrant search: {error}")))?;
        if !response.status().is_success() {
            return Err(MemoryError::Backend(format!(
                "qdrant search returned HTTP {}",
                response.status().as_u16()
            )));
        }

        let parsed: SearchResponse = response
            .json()
            .await
            .map_err(|error| MemoryError::Backend(format!("qdrant search body: {error}")))?;
        Ok(parsed
            .result
            .into_iter()
            .map(|hit| MemorySearchResult {
                workspace_hash: hit.payload.workspace_hash,
                text: hit.payload.text,
                score: hit.score,
                metadata: hit.payload.metadata,
            })
            .collect())
    }

    async fn close(&self) -> Result<(), MemoryError> {
        Ok(())
    }
}

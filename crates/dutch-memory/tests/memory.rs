#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use async_trait::async_trait;
use dutch_config::{
    CompactionConfig, CompactionStrategy, LanceDbConfig, QdrantConfig, VectorBackend, VectorConfig,
};
use dutch_gateway::{
    ChatMessage, CompactRequest, CompactResponse, EmbedRequest, EmbedResponse, Embedding,
};
use dutch_memory::{
    CompactGateway, CompactionInput, CompactionMode, CompactionResult, ContextCompactor,
    EmbeddingGateway, MemoryError, MemoryRecord, build_vector_memory, estimate_messages_tokens,
    workspace_hash,
};
use serde_json::json;
use tempfile::TempDir;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn vector_for(text: &str) -> Vec<f32> {
    let mut vector = vec![0.0_f32; 4];
    for word in text.to_ascii_lowercase().split_whitespace() {
        vector[word.len() % 4] += 1.0;
    }
    if vector.iter().all(|value| *value == 0.0) {
        vector[0] = 1.0;
    }
    vector
}

struct FakeEmbeddings;

#[async_trait]
impl EmbeddingGateway for FakeEmbeddings {
    async fn embed(&self, request: EmbedRequest) -> Result<EmbedResponse, MemoryError> {
        let data = request
            .input
            .iter()
            .enumerate()
            .map(|(index, text)| Embedding {
                index: u32::try_from(index).unwrap_or(u32::MAX),
                embedding: vector_for(text),
            })
            .collect();
        Ok(EmbedResponse { data, usage: None })
    }
}

struct FakeCompactGateway {
    calls: AtomicUsize,
    fail: bool,
    output: Option<Vec<ChatMessage>>,
}

impl FakeCompactGateway {
    fn new(fail: bool) -> Self {
        Self {
            calls: AtomicUsize::new(0),
            fail,
            output: None,
        }
    }
}

#[async_trait]
impl CompactGateway for FakeCompactGateway {
    async fn compact(&self, _request: CompactRequest) -> Result<CompactResponse, MemoryError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if self.fail {
            return Err(MemoryError::Backend("boom".to_string()));
        }
        if let Some(output) = &self.output {
            return Ok(CompactResponse {
                output: output.clone(),
                usage: None,
            });
        }
        Ok(CompactResponse {
            output: vec![ChatMessage::user("gateway checkpoint")],
            usage: None,
        })
    }
}

fn prefix() -> Vec<ChatMessage> {
    vec![
        ChatMessage::system("SYSTEM PROMPT: you are Dutch"),
        ChatMessage::system("AGENTS.md: use edition 2024"),
    ]
}

fn history(turns: usize) -> Vec<ChatMessage> {
    let mut messages = Vec::new();
    for turn in 0..turns {
        messages.push(ChatMessage::user(format!(
            "question {turn} {}",
            "x".repeat(200)
        )));
        messages.push(ChatMessage::assistant(format!(
            "answer {turn} {}",
            "y".repeat(200)
        )));
    }
    messages
}

fn compactor(
    strategy: CompactionStrategy,
    keep_recent_turns: usize,
    gateway: Option<Arc<dyn CompactGateway>>,
) -> ContextCompactor {
    let config = CompactionConfig {
        enabled: true,
        trigger_ratio: 0.80,
        keep_recent_turns,
        strategy,
        compaction_model: Some("gateway/fast-mini".to_string()),
    };
    ContextCompactor::new(&config, gateway)
}

fn assert_is_checkpoint(message: &ChatMessage) {
    let ChatMessage::System { content } = message else {
        panic!("expected system checkpoint, got {message:?}");
    };
    assert!(content.contains("[Context Compaction Checkpoint]"));
}

#[tokio::test]
async fn local_summary_preserves_prefix_and_recent_turns() {
    let compactor = compactor(CompactionStrategy::LocalSummary, 4, None);
    let input = CompactionInput {
        protected_prefix: prefix(),
        history: history(10),
    };

    let result: CompactionResult = compactor.compact(input).await.expect("compact");
    assert_eq!(result.mode, CompactionMode::LocalSummary);
    assert_eq!(result.messages.len(), 2 + 1 + 8);
    assert_eq!(result.messages[..2], prefix()[..]);
    assert_is_checkpoint(&result.messages[2]);
    assert_eq!(result.messages[3..], history(10)[12..]);
    assert!(result.tokens_after < result.tokens_before);
    assert!(result.summary.goal.contains("question 0"));
    assert!(result.summary.changed_files.is_empty());
}

#[tokio::test]
async fn auto_uses_gateway_when_available() {
    let gateway = Arc::new(FakeCompactGateway::new(false));
    let compactor = compactor(CompactionStrategy::Auto, 4, Some(gateway.clone()));
    let input = CompactionInput {
        protected_prefix: prefix(),
        history: history(10),
    };

    let result = compactor.compact(input).await.expect("compact");
    assert_eq!(result.mode, CompactionMode::Gateway);
    assert_eq!(result.messages[..2], prefix()[..]);
    assert!(matches!(
        &result.messages[2],
        ChatMessage::User { content } if content == "gateway checkpoint"
    ));
    assert_eq!(result.messages[3..], history(10)[12..]);
    assert_eq!(gateway.calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn auto_falls_back_to_local_without_gateway() {
    let compactor = compactor(CompactionStrategy::Auto, 2, None);
    let result = compactor
        .compact(CompactionInput {
            protected_prefix: prefix(),
            history: history(6),
        })
        .await
        .expect("compact");

    assert_eq!(result.mode, CompactionMode::LocalSummary);
    assert_is_checkpoint(&result.messages[2]);
    assert_eq!(result.messages.len(), 2 + 1 + 4);
}

#[tokio::test]
async fn auto_falls_back_on_gateway_error() {
    let gateway = Arc::new(FakeCompactGateway::new(true));
    let compactor = compactor(CompactionStrategy::Auto, 2, Some(gateway));
    let result = compactor
        .compact(CompactionInput {
            protected_prefix: prefix(),
            history: history(6),
        })
        .await
        .expect("compact");

    assert_eq!(result.mode, CompactionMode::LocalSummary);
    assert_is_checkpoint(&result.messages[2]);
}

#[tokio::test]
async fn gateway_output_that_does_not_shrink_falls_back_to_local() {
    let gateway = Arc::new(FakeCompactGateway {
        calls: AtomicUsize::new(0),
        fail: false,
        output: Some(vec![ChatMessage::user("z".repeat(5_000))]),
    });
    let compactor = compactor(CompactionStrategy::Auto, 2, Some(gateway));
    let result = compactor
        .compact(CompactionInput {
            protected_prefix: prefix(),
            history: history(6),
        })
        .await
        .expect("compact");

    assert_eq!(result.mode, CompactionMode::LocalSummary);
    assert_is_checkpoint(&result.messages[2]);
}

#[tokio::test]
async fn compact_if_needed_respects_trigger_ratio() {
    let compactor = compactor(CompactionStrategy::LocalSummary, 2, None);
    let mut all = prefix();
    all.extend(history(4));
    let used = estimate_messages_tokens(&all);

    let skipped = compactor
        .compact_if_needed(
            CompactionInput {
                protected_prefix: prefix(),
                history: history(4),
            },
            used + 1_000,
        )
        .await
        .expect("check");
    assert!(skipped.is_none());

    let triggered = compactor
        .compact_if_needed(
            CompactionInput {
                protected_prefix: prefix(),
                history: history(4),
            },
            1,
        )
        .await
        .expect("compact");
    assert!(triggered.is_some());
}

#[tokio::test]
async fn manual_compact_below_history_floor_is_noop() {
    let compactor = compactor(CompactionStrategy::LocalSummary, 4, None);
    let result = compactor
        .compact(CompactionInput {
            protected_prefix: prefix(),
            history: history(2),
        })
        .await
        .expect("compact");
    assert_eq!(result.tokens_after, result.tokens_before);
    assert_eq!(result.messages.len(), 2 + 4);
}

#[tokio::test]
async fn disabled_vector_memory_creates_no_files() {
    let temp = TempDir::new().expect("temp dir");
    let root = temp.path().join("memory.lance");
    let mut config = VectorConfig::default();
    config.lancedb.path = root.display().to_string();

    let port = build_vector_memory(&config, None).expect("build noop memory");
    assert_eq!(port.backend_name(), "none");
    port.remember(MemoryRecord::new("hash", "text"))
        .await
        .expect("noop remember");
    let results = port.search("query", "hash", 5).await.expect("noop search");
    assert!(results.is_empty());
    assert!(!root.exists());
}

#[tokio::test]
async fn lancedb_isolates_workspaces() {
    let temp = TempDir::new().expect("temp dir");
    let workspace_a = temp.path().join("a");
    let workspace_b = temp.path().join("b");
    std::fs::create_dir_all(&workspace_a).expect("workspace a");
    std::fs::create_dir_all(&workspace_b).expect("workspace b");
    let hash_a = workspace_hash(&workspace_a);
    let hash_b = workspace_hash(&workspace_b);
    assert_ne!(hash_a, hash_b);

    let root = temp.path().join("memory.lance");
    let config = VectorConfig {
        enabled: true,
        backend: VectorBackend::LanceDb,
        embedding_model: "fake-embedding".to_string(),
        top_k: 8,
        lancedb: LanceDbConfig {
            path: root.display().to_string(),
        },
        ..VectorConfig::default()
    };
    let port = build_vector_memory(&config, Some(Arc::new(FakeEmbeddings))).expect("build lancedb");
    assert_eq!(port.backend_name(), "lancedb");

    port.remember(MemoryRecord::new(&hash_a, "rust async tokio"))
        .await
        .expect("remember a");
    port.remember(MemoryRecord::new(&hash_b, "python django web"))
        .await
        .expect("remember b");

    let results_a = port.search("rust", &hash_a, 8).await.expect("search a");
    assert_eq!(results_a.len(), 1);
    assert_eq!(results_a[0].text, "rust async tokio");
    assert!(results_a[0].score > 0.0);

    let results_b = port.search("python", &hash_b, 8).await.expect("search b");
    assert_eq!(results_b.len(), 1);
    assert_eq!(results_b[0].text, "python django web");

    assert!(
        root.join("workspaces")
            .join(&hash_a)
            .join("records.jsonl")
            .exists()
    );
    assert!(
        root.join("workspaces")
            .join(&hash_b)
            .join("records.jsonl")
            .exists()
    );
}

#[tokio::test]
async fn qdrant_saves_and_searches_against_mock() {
    let server = MockServer::start().await;
    Mock::given(method("PUT"))
        .and(path("/collections/dutch_knowledge"))
        .respond_with(ResponseTemplate::new(200))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/collections/dutch_knowledge/points"))
        .respond_with(ResponseTemplate::new(200))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/collections/dutch_knowledge/points/search"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "result": [{
                "score": 0.9,
                "payload": {
                    "workspace_hash": "hash-a",
                    "text": "needle",
                    "metadata": { "k": "v" }
                }
            }],
            "status": "ok"
        })))
        .expect(1)
        .mount(&server)
        .await;

    let config = VectorConfig {
        enabled: true,
        backend: VectorBackend::Qdrant,
        embedding_model: "fake-embedding".to_string(),
        top_k: 4,
        qdrant: QdrantConfig {
            url: server.uri(),
            collection: "dutch_knowledge".to_string(),
            api_key: Some("test-key".to_string()),
        },
        ..VectorConfig::default()
    };
    let port = build_vector_memory(&config, Some(Arc::new(FakeEmbeddings))).expect("build qdrant");
    assert_eq!(port.backend_name(), "qdrant");

    port.remember(MemoryRecord::new("hash-a", "needle text"))
        .await
        .expect("remember");
    let results = port.search("query", "hash-a", 4).await.expect("search");
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].text, "needle");
    assert!((results[0].score - 0.9).abs() < f32::EPSILON);
    assert_eq!(results[0].metadata["k"], "v");

    let requests = server.received_requests().await.expect("requests");
    assert_eq!(requests.len(), 3);
    assert_eq!(
        requests[0]
            .headers
            .get("api-key")
            .and_then(|value| value.to_str().ok()),
        Some("test-key")
    );
    assert!(String::from_utf8_lossy(&requests[1].body).contains("\"workspace_hash\":\"hash-a\""));
    assert!(String::from_utf8_lossy(&requests[2].body).contains("\"workspace_hash\""));
}

#[tokio::test]
async fn enabled_vector_memory_requires_embeddings() {
    let temp = TempDir::new().expect("temp dir");
    let config = VectorConfig {
        enabled: true,
        backend: VectorBackend::LanceDb,
        embedding_model: "fake-embedding".to_string(),
        top_k: 8,
        lancedb: LanceDbConfig {
            path: temp.path().join("memory.lance").display().to_string(),
        },
        ..VectorConfig::default()
    };

    let error = build_vector_memory(&config, None)
        .err()
        .expect("embeddings are required");
    assert!(matches!(error, MemoryError::EmbeddingsUnavailable));
}

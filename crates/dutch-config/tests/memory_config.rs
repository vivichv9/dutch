#![allow(clippy::expect_used, clippy::unwrap_used)]

use dutch_config::{CompactionStrategy, Config, VectorBackend, VectorConfig};

#[test]
fn vector_defaults_are_disabled() {
    let config = Config::default();
    assert!(!config.memory.vector.enabled);
    assert_eq!(config.memory.vector.backend, VectorBackend::None);
    assert_eq!(
        config.memory.vector.embedding_model,
        "gateway/text-embedding-3-small"
    );
    assert_eq!(config.memory.vector.top_k, 8);
    assert_eq!(
        config.memory.vector.lancedb.path,
        "~/.local/share/dutch/memory.lance"
    );
    assert_eq!(config.memory.vector.qdrant.collection, "dutch_knowledge");
    assert!(config.memory.compaction.compaction_model.is_none());
    config.validate().expect("default config is valid");
}

#[test]
fn lancedb_vector_config_is_parsed() {
    let config: Config = toml::from_str(
        r#"
[memory.compaction]
enabled = true
trigger_ratio = 0.8
keep_recent_turns = 4
strategy = "auto"
compaction_model = "gateway/fast-mini"

[memory.vector]
enabled = true
backend = "lancedb"
embedding_model = "gateway/text-embedding-3-small"
top_k = 16

[memory.vector.lancedb]
path = "/tmp/dutch-memory.lance"
"#,
    )
    .expect("parse config");

    assert_eq!(config.memory.compaction.strategy, CompactionStrategy::Auto);
    assert_eq!(
        config.memory.compaction.compaction_model.as_deref(),
        Some("gateway/fast-mini")
    );
    assert_eq!(config.memory.vector.backend, VectorBackend::LanceDb);
    assert_eq!(config.memory.vector.top_k, 16);
    assert_eq!(config.memory.vector.lancedb.path, "/tmp/dutch-memory.lance");
    config.validate().expect("valid config");
}

#[test]
fn qdrant_vector_config_is_parsed() {
    let config: Config = toml::from_str(
        r#"
[memory.vector]
enabled = true
backend = "qdrant"
embedding_model = "gateway/text-embedding-3-small"
top_k = 8

[memory.vector.qdrant]
url = "https://qdrant.internal:6333"
collection = "dutch_knowledge"
api_key = "env:QDRANT_API_KEY"
"#,
    )
    .expect("parse config");

    assert_eq!(config.memory.vector.backend, VectorBackend::Qdrant);
    assert_eq!(
        config.memory.vector.qdrant.url,
        "https://qdrant.internal:6333"
    );
    assert_eq!(
        config.memory.vector.qdrant.api_key.as_deref(),
        Some("env:QDRANT_API_KEY")
    );
    config.validate().expect("valid config");
}

#[test]
fn none_backend_is_parsed_from_config() {
    let config: Config = toml::from_str(
        r#"
[memory.vector]
enabled = false
backend = "none"
"#,
    )
    .expect("parse config");
    assert_eq!(config.memory.vector.backend, VectorBackend::None);
    config.validate().expect("valid config");
}

#[test]
fn enabled_vector_requires_backend() {
    let config = Config {
        memory: dutch_config::MemoryConfig {
            vector: VectorConfig {
                enabled: true,
                backend: VectorBackend::None,
                ..VectorConfig::default()
            },
            ..dutch_config::MemoryConfig::default()
        },
        ..Config::default()
    };
    let error = config.validate().expect_err("backend is required");
    assert!(error.to_string().contains("backend"));
}

#[test]
fn enabled_qdrant_requires_http_url() {
    let config = Config {
        memory: dutch_config::MemoryConfig {
            vector: VectorConfig {
                enabled: true,
                backend: VectorBackend::Qdrant,
                qdrant: dutch_config::QdrantConfig {
                    url: "ftp://qdrant.internal".to_string(),
                    ..dutch_config::QdrantConfig::default()
                },
                ..VectorConfig::default()
            },
            ..dutch_config::MemoryConfig::default()
        },
        ..Config::default()
    };
    let error = config.validate().expect_err("http url is required");
    assert!(error.to_string().contains("qdrant.url"));
}

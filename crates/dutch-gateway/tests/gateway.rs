#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

mod common;

use std::collections::BTreeMap;
use std::fmt::Write;
use std::time::Duration;

use common::MockGatewayServer;
use dutch_config::{CostClass, GatewayConfig, GatewayProtocol, ModelCatalogEntry, ProviderConfig};
use dutch_gateway::{
    ChatMessage, ChatRequest, ChatStreamEvent, CompactRequest, EmbedRequest, GatewayError,
    LlmGatewayClient, ModelCatalog, Usage,
};
use futures::StreamExt;
use serde_json::json;

fn test_config(base_url: &str) -> GatewayConfig {
    GatewayConfig {
        base_url: Some(base_url.to_string()),
        api_key: Some("test-key".to_string()),
        timeout_secs: 5,
        max_retries: 0,
        catalog: vec![ModelCatalogEntry {
            id: "gateway/test".to_string(),
            provider: "test-provider".to_string(),
            context_window: 128_000,
            tiers: vec!["coding".to_string()],
            cost_class: CostClass::Medium,
        }],
        ..GatewayConfig::default()
    }
}

fn chat_request() -> ChatRequest {
    ChatRequest::new("gateway/test", vec![ChatMessage::user("hello")])
}

fn sse_body() -> String {
    let chunks = [
        json!({"id":"chatcmpl-1","choices":[{"index":0,"delta":{"role":"assistant","content":""},"finish_reason":null}]}),
        json!({"id":"chatcmpl-1","choices":[{"index":0,"delta":{"content":"Hello"},"finish_reason":null}]}),
        json!({"id":"chatcmpl-1","choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"id":"call_1","function":{"name":"read_file","arguments":"{}"}}]},"finish_reason":null}]}),
        json!({"id":"chatcmpl-1","choices":[{"index":0,"delta":{},"finish_reason":"stop"}],"usage":{"prompt_tokens":1,"completion_tokens":2,"total_tokens":3}}),
    ];
    let mut body = String::new();
    for chunk in chunks {
        write!(body, "data: {chunk}\n\n").expect("write SSE chunk");
    }
    body.push_str("data: [DONE]\n\n");
    body
}

fn success_json() -> serde_json::Value {
    json!({
        "id": "chatcmpl-1",
        "choices": [{
            "index": 0,
            "message": {"role": "assistant", "content": "Hi"},
            "finish_reason": "stop"
        }],
        "usage": {"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2}
    })
}

#[tokio::test]
async fn stream_chat_emits_events_and_sends_headers() {
    let server = MockGatewayServer::start().await;
    let config = test_config(&server.uri());
    server
        .mount_chat_stream(
            &[("Authorization", "Bearer test-key"), ("X-Test", "global")],
            &sse_body(),
        )
        .await;

    let mut client_config = config;
    client_config
        .headers
        .insert("X-Test".to_string(), "global".to_string());
    let client = LlmGatewayClient::from_config(&client_config).expect("client");
    let mut stream = client
        .stream_chat(chat_request())
        .await
        .expect("start stream");

    let mut events = Vec::new();
    while let Some(event) = stream.next().await {
        events.push(event.expect("stream event"));
    }

    assert_eq!(
        events,
        vec![
            ChatStreamEvent::MessageDelta {
                content: "Hello".to_string(),
            },
            ChatStreamEvent::ToolCallDelta {
                index: 0,
                id: Some("call_1".to_string()),
                name: Some("read_file".to_string()),
                arguments: Some("{}".to_string()),
            },
            ChatStreamEvent::Finished {
                finish_reason: Some("stop".to_string()),
                usage: Some(Usage {
                    prompt_tokens: 1,
                    completion_tokens: 2,
                    total_tokens: 3,
                }),
            },
        ]
    );
    server.verify().await;
}

#[tokio::test]
async fn header_priority_is_sent_over_http() {
    let server = MockGatewayServer::start().await;
    let mut config = test_config(&server.uri());
    config
        .headers
        .insert("X-Test".to_string(), "global".to_string());
    config
        .headers
        .insert("X-Global".to_string(), "global".to_string());
    config.providers.insert(
        "test-provider".to_string(),
        ProviderConfig {
            headers: BTreeMap::from([
                ("X-Test".to_string(), "provider".to_string()),
                ("X-Provider".to_string(), "provider".to_string()),
            ]),
        },
    );
    config.model_headers.insert(
        "gateway/test".to_string(),
        BTreeMap::from([
            ("X-Test".to_string(), "model".to_string()),
            ("X-Model".to_string(), "model".to_string()),
        ]),
    );

    server
        .mount_chat_stream(
            &[
                ("X-Test", "model"),
                ("X-Global", "global"),
                ("X-Provider", "provider"),
                ("X-Model", "model"),
            ],
            "data: [DONE]\n\n",
        )
        .await;

    let client = LlmGatewayClient::from_config(&config).expect("client");
    let mut stream = client.stream_chat(chat_request()).await.expect("stream");
    while let Some(event) = stream.next().await {
        event.expect("stream event");
    }
    server.verify().await;
}

#[tokio::test]
async fn missing_env_var_fails_before_http_request() {
    let server = MockGatewayServer::start().await;
    let mut config = test_config(&server.uri());
    config.headers.insert(
        "X-Missing".to_string(),
        "env:DUTCH_DEFINITELY_MISSING_VAR".to_string(),
    );

    let client = LlmGatewayClient::from_config(&config).expect("client");
    let error = client
        .complete(chat_request())
        .await
        .expect_err("missing env must fail");

    assert!(matches!(
        error,
        GatewayError::MissingEnvVar { header, var }
            if header == "X-Missing" && var == "DUTCH_DEFINITELY_MISSING_VAR"
    ));
    assert!(server.received_requests().await.is_empty());
}

#[tokio::test]
async fn retry_on_500_then_success() {
    let server = MockGatewayServer::start().await;
    server.mount_retry_sequence(500, 2, success_json()).await;

    let mut config = test_config(&server.uri());
    config.max_retries = 2;
    let client = LlmGatewayClient::from_config(&config)
        .expect("client")
        .with_retry_base_delay(Duration::ZERO);

    let response = client.complete(chat_request()).await.expect("success");
    assert_eq!(response.choices[0].message.content.as_deref(), Some("Hi"));
    assert_eq!(server.received_requests().await.len(), 3);
    server.verify().await;
}

#[tokio::test]
async fn retry_on_429_then_success() {
    let server = MockGatewayServer::start().await;
    server.mount_retry_sequence(429, 2, success_json()).await;

    let mut config = test_config(&server.uri());
    config.max_retries = 2;
    let client = LlmGatewayClient::from_config(&config)
        .expect("client")
        .with_retry_base_delay(Duration::ZERO);

    client.complete(chat_request()).await.expect("success");
    assert_eq!(server.received_requests().await.len(), 3);
    server.verify().await;
}

#[tokio::test]
async fn http_error_is_returned_after_retries() {
    let server = MockGatewayServer::start().await;
    server.mount_failures("/chat/completions", 500, 3).await;

    let mut config = test_config(&server.uri());
    config.max_retries = 2;
    let client = LlmGatewayClient::from_config(&config)
        .expect("client")
        .with_retry_base_delay(Duration::ZERO);

    let error = client
        .complete(chat_request())
        .await
        .expect_err("exhausted retries must fail");
    assert!(matches!(error, GatewayError::HttpStatus { .. }));
    assert_eq!(server.received_requests().await.len(), 3);
    server.verify().await;
}

#[tokio::test]
async fn http_error_body_is_truncated() {
    let server = MockGatewayServer::start().await;
    server
        .mount_json("/chat/completions", 400, json!({"error": "x".repeat(2000)}))
        .await;

    let client = LlmGatewayClient::from_config(&test_config(&server.uri())).expect("client");
    let error = client
        .complete(chat_request())
        .await
        .expect_err("bad request must fail");

    let GatewayError::HttpStatus { body, .. } = error else {
        panic!("expected HttpStatus");
    };
    assert!(body.chars().count() <= 1025);
    assert!(body.ends_with('…'));
    server.verify().await;
}

#[tokio::test]
async fn complete_parses_response() {
    let server = MockGatewayServer::start().await;
    server
        .mount_json("/chat/completions", 200, success_json())
        .await;

    let client = LlmGatewayClient::from_config(&test_config(&server.uri())).expect("client");
    let response = client.complete(chat_request()).await.expect("complete");

    assert_eq!(response.id, "chatcmpl-1");
    assert_eq!(response.choices[0].message.content.as_deref(), Some("Hi"));
    assert_eq!(response.usage.expect("usage").total_tokens, 2);
    server.verify().await;
}

#[tokio::test]
async fn embed_parses_response() {
    let server = MockGatewayServer::start().await;
    server
        .mount_json(
            "/embeddings",
            200,
            json!({
                "data": [{"index": 0, "embedding": [0.1, 0.2]}],
                "usage": {"prompt_tokens": 1, "completion_tokens": 0, "total_tokens": 1}
            }),
        )
        .await;

    let client = LlmGatewayClient::from_config(&test_config(&server.uri())).expect("client");
    let response = client
        .embed(EmbedRequest {
            model: "gateway/test".to_string(),
            input: vec!["hello".to_string()],
        })
        .await
        .expect("embed");

    assert_eq!(response.data[0].index, 0);
    assert_eq!(response.data[0].embedding, vec![0.1, 0.2]);
    server.verify().await;
}

#[tokio::test]
async fn compact_parses_response() {
    let server = MockGatewayServer::start().await;
    server
        .mount_json(
            "/responses/compact",
            200,
            json!({
                "output": [{"role": "assistant", "content": "summary"}],
                "usage": {"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2}
            }),
        )
        .await;

    let client = LlmGatewayClient::from_config(&test_config(&server.uri())).expect("client");
    let response = client
        .compact(CompactRequest {
            model: "gateway/test".to_string(),
            input: vec![ChatMessage::user("hello")],
            instructions: None,
        })
        .await
        .expect("compact");

    assert_eq!(response.output.len(), 1);
    assert_eq!(response.usage.expect("usage").total_tokens, 2);
    server.verify().await;
}

#[tokio::test]
async fn responses_api_is_reported_unsupported() {
    let mut config = test_config("http://127.0.0.1:1");
    config.protocol = GatewayProtocol::ResponsesApi;
    let client = LlmGatewayClient::from_config(&config).expect("client");

    let error = client
        .complete(chat_request())
        .await
        .expect_err("responses API is not implemented in M2");
    assert!(matches!(error, GatewayError::UnsupportedProtocol { .. }));
}

#[tokio::test]
async fn unknown_model_is_reported() {
    let server = MockGatewayServer::start().await;
    let client = LlmGatewayClient::from_config(&test_config(&server.uri())).expect("client");

    let mut request = chat_request();
    request.model = "gateway/missing".to_string();
    let error = client
        .complete(request)
        .await
        .expect_err("unknown model must fail");
    assert!(matches!(error, GatewayError::ModelNotFound { .. }));
    assert!(server.received_requests().await.is_empty());
}

#[tokio::test]
async fn client_debug_redacts_api_key() {
    let client = LlmGatewayClient::from_config(&test_config("http://127.0.0.1:1")).expect("client");
    let debug = format!("{client:?}");
    assert!(debug.contains("[REDACTED]"));
    assert!(!debug.contains("test-key"));
}

#[test]
fn model_catalog_helpers_work() {
    let config = test_config("http://127.0.0.1:1");
    let catalog = ModelCatalog::from_config(&config).expect("catalog");
    assert_eq!(catalog.len(), 1);
    assert!(!catalog.is_empty());
    assert_eq!(catalog.ids().collect::<Vec<_>>(), vec!["gateway/test"]);
    assert_eq!(catalog.all().len(), 1);
    assert!(catalog.get("gateway/test").is_some());
    assert!(catalog.resolve("gateway/test").is_ok());
    assert!(matches!(
        catalog.resolve("missing").expect_err("missing model"),
        GatewayError::ModelNotFound { .. }
    ));
}

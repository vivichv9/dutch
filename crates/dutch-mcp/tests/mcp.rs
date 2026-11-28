#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::collections::BTreeMap;
use std::io::{BufRead, Write};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use dutch_config::{
    McpConfig, McpSandboxProfile, McpServerConfig, McpTransportKind, ProjectTrustState,
};
use dutch_mcp::{
    McpClient, McpError, McpHub, McpRegistry, SseTransport, StdioTransport,
    StreamableHttpTransport, TrustedMcpPolicy, mcp_tool_name,
};
use dutch_sandbox::{MacOsSeatbeltSandbox, SandboxBackend};
use reqwest::header::HeaderMap;
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio::sync::{broadcast, watch};
use url::Url;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn init_result() -> Value {
    json!({
        "protocolVersion": "2025-11-25",
        "capabilities": { "tools": {} },
        "serverInfo": { "name": "mock-server", "version": "1.0.0" }
    })
}

fn respond(request: &Value) -> Option<Value> {
    let id = request.get("id").cloned()?;
    let method = request.get("method")?.as_str()?;
    match method {
        "initialize" => Some(json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": init_result()
        })),
        "ping" => Some(json!({ "jsonrpc": "2.0", "id": id, "result": {} })),
        "tools/list" => Some(json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {
                "tools": [{
                    "name": "echo",
                    "description": "Echo the provided text",
                    "inputSchema": {
                        "type": "object",
                        "properties": { "text": { "type": "string" } },
                        "required": ["text"]
                    },
                    "annotations": { "readOnlyHint": true }
                }]
            }
        })),
        "tools/call" => {
            let params = request.get("params")?;
            let arguments = params.get("arguments").cloned().unwrap_or(Value::Null);
            let text = arguments
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or("ok");
            Some(json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "content": [{ "type": "text", "text": format!("echo:{text}") }],
                    "isError": false
                }
            }))
        }
        _ => Some(json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": { "code": -32601, "message": "method not found" }
        })),
    }
}

/// Acts as the stdio MCP server when spawned by the parent test.
#[test]
fn stdio_server_entrypoint() {
    if std::env::var_os("DUTCH_MCP_STDIO_MOCK").is_none() {
        return;
    }

    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    let mut stdout = stdout.lock();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let Ok(request) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let Some(response) = respond(&request) else {
            continue;
        };
        let mut encoded = serde_json::to_string(&response).expect("encode response");
        encoded.push('\n');
        if stdout.write_all(encoded.as_bytes()).is_err() {
            break;
        }
        let _ = stdout.flush();
    }
}

fn stdio_config(exe: &Path) -> McpServerConfig {
    McpServerConfig {
        transport: McpTransportKind::Stdio,
        command: Some(exe.display().to_string()),
        args: vec![
            "--exact".to_string(),
            "stdio_server_entrypoint".to_string(),
            "--nocapture".to_string(),
        ],
        env: BTreeMap::from([("DUTCH_MCP_STDIO_MOCK".to_string(), "1".to_string())]),
        sandbox_profile: McpSandboxProfile::Unrestricted,
        ..McpServerConfig::default()
    }
}

fn workspace() -> (TempDir, PathBuf) {
    let temp = TempDir::new().expect("temp dir");
    let root = temp.path().canonicalize().expect("canonical workspace");
    (temp, root)
}

#[tokio::test]
async fn stdio_transport_calls_tool() {
    let (temp, workspace_root) = workspace();
    let exe = std::env::current_exe().expect("current exe");
    let config = stdio_config(&exe);
    let sandbox: Arc<dyn SandboxBackend> =
        Arc::new(MacOsSeatbeltSandbox::with_home_dir(temp.path()));

    let transport = StdioTransport::spawn(
        "stdio_server",
        &config,
        &workspace_root,
        &sandbox,
        Duration::from_secs(10),
    )
    .expect("spawn stdio server");
    let client = McpClient::new("stdio_server", Arc::new(transport), vec![], vec![]);

    let init = client.initialize().await.expect("initialize");
    assert_eq!(init.server_name, "mock-server");
    assert_eq!(init.protocol_version, "2025-11-25");

    let tools = client.list_tools().await.expect("tools/list");
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0].name, "echo");
    assert!(tools[0].is_read_only());

    let result = client
        .call_tool("echo", json!({ "text": "hello" }))
        .await
        .expect("tools/call");
    assert_eq!(result.content[0]["text"], json!("echo:hello"));
    assert!(!result.is_error);

    client.close().await.expect("close");
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn stdio_runs_inside_read_only_seatbelt() {
    let (temp, workspace_root) = workspace();
    let exe = std::env::current_exe().expect("current exe");
    let mut config = stdio_config(&exe);
    config.sandbox_profile = McpSandboxProfile::ReadOnly;
    let sandbox: Arc<dyn SandboxBackend> =
        Arc::new(MacOsSeatbeltSandbox::with_home_dir(temp.path()));

    let transport = StdioTransport::spawn(
        "sandboxed_stdio",
        &config,
        &workspace_root,
        &sandbox,
        Duration::from_secs(10),
    )
    .expect("spawn sandboxed server");
    let client = McpClient::new("sandboxed_stdio", Arc::new(transport), vec![], vec![]);
    let init = client.initialize().await.expect("initialize in sandbox");
    assert_eq!(init.server_name, "mock-server");
    client.close().await.expect("close");
}

#[tokio::test]
async fn streamable_http_calls_tool_and_sends_session_id() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/mcp"))
        .respond_with(|request: &wiremock::Request| {
            let body: Value = serde_json::from_slice(&request.body).expect("json body");
            let Some(response) = respond(&body) else {
                return ResponseTemplate::new(202);
            };
            let mut template = ResponseTemplate::new(200).set_body_json(response);
            if body.get("method").and_then(Value::as_str) == Some("initialize") {
                template = template.insert_header("mcp-session-id", "sess-1");
            }
            template
        })
        .mount(&server)
        .await;

    let url = Url::parse(&format!("{}/mcp", server.uri())).expect("url");
    let transport =
        StreamableHttpTransport::new("http_server", url, HeaderMap::new(), Duration::from_secs(5))
            .expect("transport");
    let client = McpClient::new("http_server", Arc::new(transport), vec![], vec![]);

    client.initialize().await.expect("initialize");
    let tools = client.list_tools().await.expect("tools/list");
    assert_eq!(tools[0].name, "echo");
    let result = client
        .call_tool("echo", json!({ "text": "hello" }))
        .await
        .expect("tools/call");
    assert_eq!(result.content[0]["text"], json!("echo:hello"));

    let requests = server.received_requests().await.expect("received requests");
    // initialize, notifications/initialized, tools/list, tools/call
    assert_eq!(requests.len(), 4);
    let accept = requests[0]
        .headers
        .get("accept")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default();
    assert!(accept.contains("application/json"));
    assert!(accept.contains("text/event-stream"));
    assert!(requests[0].headers.get("mcp-session-id").is_none());
    assert!(String::from_utf8_lossy(&requests[1].body).contains("notifications/initialized"));
    assert_eq!(
        requests[2]
            .headers
            .get("mcp-session-id")
            .and_then(|value| value.to_str().ok()),
        Some("sess-1")
    );
}

#[tokio::test]
async fn streamable_http_parses_sse_response() {
    let server = MockServer::start().await;
    let body = "event: message\ndata: {\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"content\":[{\"type\":\"text\",\"text\":\"sse-response\"}],\"isError\":false}}\n\n";
    Mock::given(method("POST"))
        .and(path("/mcp"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(body, "text/event-stream"))
        .mount(&server)
        .await;

    let url = Url::parse(&format!("{}/mcp", server.uri())).expect("url");
    let transport = StreamableHttpTransport::new(
        "http_sse_server",
        url,
        HeaderMap::new(),
        Duration::from_secs(5),
    )
    .expect("transport");
    let client = McpClient::new("http_sse_server", Arc::new(transport), vec![], vec![]);

    let result = client
        .call_tool("echo", json!({ "text": "x" }))
        .await
        .expect("tools/call");
    assert_eq!(result.content[0]["text"], json!("sse-response"));
}

struct MockSseServer {
    addr: SocketAddr,
    shutdown: watch::Sender<bool>,
    handle: tokio::task::JoinHandle<()>,
}

impl MockSseServer {
    async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("local addr");
        let (shutdown, _) = watch::channel(false);
        let (events, _) = broadcast::channel(64);
        let task_shutdown = shutdown.clone();
        let task_events = events.clone();
        let handle = tokio::spawn(async move {
            let mut shutdown_rx = task_shutdown.subscribe();
            loop {
                tokio::select! {
                    _ = shutdown_rx.changed() => break,
                    accepted = listener.accept() => {
                        let Ok((stream, _)) = accepted else { continue };
                        let events = task_events.clone();
                        let shutdown_rx = task_shutdown.subscribe();
                        tokio::spawn(handle_connection(stream, addr, events, shutdown_rx));
                    }
                }
            }
        });
        Self {
            addr,
            shutdown,
            handle,
        }
    }

    fn origin(&self) -> String {
        format!("http://{}", self.addr)
    }

    fn url(&self, path: &str) -> Url {
        Url::parse(&format!("http://{}{path}", self.addr)).expect("url")
    }

    fn stop(self) {
        let _ = self.shutdown.send(true);
        self.handle.abort();
    }
}

async fn handle_connection(
    stream: tokio::net::TcpStream,
    addr: SocketAddr,
    events: broadcast::Sender<String>,
    shutdown: watch::Receiver<bool>,
) {
    let (reader, mut writer) = stream.into_split();
    let mut reader = BufReader::new(reader);
    let mut request_line = String::new();
    if reader.read_line(&mut request_line).await.is_err() {
        return;
    }

    let mut content_length = 0usize;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).await.is_err() {
            return;
        }
        if line == "\r\n" || line == "\n" {
            break;
        }
        if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
            content_length = value.trim().parse().unwrap_or(0);
        }
    }

    let mut body = vec![0u8; content_length];
    if content_length > 0 && reader.read_exact(&mut body).await.is_err() {
        return;
    }

    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or_default();
    let path = parts.next().unwrap_or_default();
    match (method, path) {
        ("GET", "/sse") => {
            let headers = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\n\r\n";
            if writer.write_all(headers.as_bytes()).await.is_err() {
                return;
            }
            let frame = format!("event: endpoint\ndata: http://{addr}/messages\n\n");
            if writer.write_all(frame.as_bytes()).await.is_err() {
                return;
            }

            let mut receiver = events.subscribe();
            let mut shutdown = shutdown;
            loop {
                tokio::select! {
                    _ = shutdown.changed() => break,
                    event = receiver.recv() => match event {
                        Ok(event) => {
                            let frame = format!("event: message\ndata: {event}\n\n");
                            if writer.write_all(frame.as_bytes()).await.is_err() {
                                break;
                            }
                        }
                        Err(broadcast::error::RecvError::Lagged(_)) => {}
                        Err(_) => break,
                    }
                }
            }
        }
        ("POST", "/messages") => {
            if let Ok(request) = serde_json::from_slice::<Value>(&body)
                && let Some(response) = respond(&request)
            {
                let _ = events.send(response.to_string());
            }
            let _ = writer
                .write_all(b"HTTP/1.1 202 Accepted\r\nContent-Length: 0\r\n\r\n")
                .await;
        }
        _ => {
            let _ = writer
                .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n")
                .await;
        }
    }
}

#[tokio::test]
async fn sse_transport_calls_tool() {
    let server = MockSseServer::start().await;
    let url = server.url("/sse");
    let transport = SseTransport::new(
        "sse_server",
        &url,
        HeaderMap::new(),
        Duration::from_secs(5),
        Duration::from_millis(50),
    )
    .expect("transport");
    let client = McpClient::new("sse_server", Arc::new(transport), vec![], vec![]);

    let init = client.initialize().await.expect("initialize");
    assert_eq!(init.server_name, "mock-server");
    let tools = client.list_tools().await.expect("tools/list");
    assert_eq!(tools[0].name, "echo");
    let result = client
        .call_tool("echo", json!({ "text": "hi" }))
        .await
        .expect("tools/call");
    assert_eq!(result.content[0]["text"], json!("echo:hi"));

    client.close().await.expect("close");
    server.stop();
}

#[tokio::test]
async fn hub_connects_to_sse_server_and_discovers_tools() {
    let server = MockSseServer::start().await;
    let (temp, workspace_root) = workspace();

    let mut config = McpConfig::default();
    config.trust.allowed_http_origins.push(server.origin());
    config.servers.insert(
        "sse_server".to_string(),
        McpServerConfig {
            transport: McpTransportKind::Sse,
            url: Some(server.url("/sse").to_string()),
            ..McpServerConfig::default()
        },
    );

    let registry = McpRegistry::from_config(&config, ProjectTrustState::Trusted, &workspace_root)
        .expect("registry");
    let sandbox: Arc<dyn SandboxBackend> =
        Arc::new(MacOsSeatbeltSandbox::with_home_dir(temp.path()));
    let hub = McpHub::connect(registry, &workspace_root, sandbox, Duration::from_secs(5))
        .await
        .expect("connect");
    let bindings = hub.discover_tools().await.expect("discover tools");

    assert_eq!(bindings.len(), 1);
    assert_eq!(bindings[0].qualified_name(), "mcp__sse_server__echo");
    let result = bindings[0]
        .client
        .call_tool("echo", json!({ "text": "hub" }))
        .await
        .expect("call");
    assert_eq!(result.content[0]["text"], json!("echo:hub"));

    hub.close().await.expect("close");
    server.stop();
}

#[test]
fn mismatched_sha256_is_rejected_at_startup() {
    let temp = TempDir::new().expect("temp dir");
    let binary = temp.path().join("fake-mcp");
    std::fs::write(&binary, "#!/bin/sh\n").expect("write fake binary");

    let mut config = McpConfig::default();
    config.project_servers.push("local".to_string());
    config.servers.insert(
        "local".to_string(),
        McpServerConfig {
            transport: McpTransportKind::Stdio,
            command: Some(binary.display().to_string()),
            sha256: Some("0".repeat(64)),
            ..McpServerConfig::default()
        },
    );

    let error = McpRegistry::from_config(&config, ProjectTrustState::Trusted, temp.path())
        .expect_err("mismatched digest must be rejected");
    assert!(matches!(error, McpError::Sha256Mismatch { .. }));
}

#[test]
fn missing_sha256_for_project_stdio_is_rejected() {
    let temp = TempDir::new().expect("temp dir");
    let binary = temp.path().join("fake-mcp");
    std::fs::write(&binary, "#!/bin/sh\n").expect("write fake binary");

    let mut config = McpConfig::default();
    config.project_servers.push("local".to_string());
    config.servers.insert(
        "local".to_string(),
        McpServerConfig {
            transport: McpTransportKind::Stdio,
            command: Some(binary.display().to_string()),
            ..McpServerConfig::default()
        },
    );

    let error = McpRegistry::from_config(&config, ProjectTrustState::Trusted, temp.path())
        .expect_err("missing digest must be rejected");
    assert!(matches!(error, McpError::Sha256Required { .. }));
}

#[test]
fn matching_sha256_is_accepted() {
    let temp = TempDir::new().expect("temp dir");
    let binary = temp.path().join("fake-mcp");
    std::fs::write(&binary, "#!/bin/sh\n").expect("write fake binary");
    let digest = sha256_of(&binary);

    let mut config = McpConfig::default();
    config.project_servers.push("local".to_string());
    config.servers.insert(
        "local".to_string(),
        McpServerConfig {
            transport: McpTransportKind::Stdio,
            command: Some(binary.display().to_string()),
            sha256: Some(digest),
            ..McpServerConfig::default()
        },
    );

    McpRegistry::from_config(&config, ProjectTrustState::Trusted, temp.path())
        .expect("matching digest must be accepted");
}

#[test]
fn disallowed_http_origin_is_rejected() {
    let temp = TempDir::new().expect("temp dir");
    let mut config = McpConfig::default();
    config.trust.allowed_http_origins = vec!["https://mcp.corp.internal".to_string()];
    config.servers.insert(
        "docs".to_string(),
        McpServerConfig {
            transport: McpTransportKind::StreamableHttp,
            url: Some("https://evil.example/mcp".to_string()),
            ..McpServerConfig::default()
        },
    );

    let error = McpRegistry::from_config(&config, ProjectTrustState::Trusted, temp.path())
        .expect_err("disallowed origin must be rejected");
    assert!(matches!(error, McpError::OriginNotAllowed { .. }));
}

#[test]
fn plain_http_non_loopback_is_rejected() {
    let temp = TempDir::new().expect("temp dir");
    let mut config = McpConfig::default();
    config.trust.allowed_http_origins = vec!["http://evil.example".to_string()];
    config.servers.insert(
        "docs".to_string(),
        McpServerConfig {
            transport: McpTransportKind::StreamableHttp,
            url: Some("http://evil.example/mcp".to_string()),
            ..McpServerConfig::default()
        },
    );

    let error = McpRegistry::from_config(&config, ProjectTrustState::Trusted, temp.path())
        .expect_err("plain HTTP must be rejected");
    assert!(matches!(error, McpError::InsecureOrigin { .. }));
}

#[test]
fn local_server_requires_project_trust() {
    let temp = TempDir::new().expect("temp dir");
    let binary = temp.path().join("fake-mcp");
    std::fs::write(&binary, "#!/bin/sh\n").expect("write fake binary");
    let digest = sha256_of(&binary);

    let mut config = McpConfig::default();
    config.project_servers.push("local".to_string());
    config.servers.insert(
        "local".to_string(),
        McpServerConfig {
            transport: McpTransportKind::Stdio,
            command: Some(binary.display().to_string()),
            sha256: Some(digest),
            ..McpServerConfig::default()
        },
    );

    let error = McpRegistry::from_config(&config, ProjectTrustState::Untrusted, temp.path())
        .expect_err("untrusted local server must be rejected");
    assert!(matches!(error, McpError::TrustRequired { .. }));
}

#[test]
fn server_allowlist_rejects_unknown_ids() {
    let temp = TempDir::new().expect("temp dir");
    let mut config = McpConfig::default();
    config.trust.allowed_server_ids = vec!["docs".to_string()];
    config.trust.allowed_http_origins = vec!["https://mcp.corp.internal".to_string()];
    config.servers.insert(
        "other".to_string(),
        McpServerConfig {
            transport: McpTransportKind::Sse,
            url: Some("https://mcp.corp.internal/sse".to_string()),
            ..McpServerConfig::default()
        },
    );

    let error = McpRegistry::from_config(&config, ProjectTrustState::Trusted, temp.path())
        .expect_err("unknown server id must be rejected");
    assert!(matches!(error, McpError::NotAllowed { .. }));
}

#[test]
fn policy_is_derived_from_trust_config() {
    let trust = dutch_config::McpTrustConfig {
        allowed_http_origins: vec!["https://mcp.corp.internal".to_string()],
        allowed_server_ids: vec!["docs".to_string()],
        ..dutch_config::McpTrustConfig::default()
    };
    let policy = TrustedMcpPolicy::from(&trust);
    assert!(policy.trusted_only);
    assert!(policy.require_sha256_for_project_stdio);
    assert_eq!(policy.allowed_server_ids, vec!["docs".to_string()]);
}

#[test]
fn tool_name_uses_server_prefix() {
    assert_eq!(mcp_tool_name("docs", "search"), "mcp__docs__search");
}

#[test]
fn denied_tool_is_filtered_by_client() {
    let transport = Arc::new(NoopTransport);
    let client = McpClient::new("srv", transport, vec![], vec!["danger".to_string()]);
    assert!(matches!(
        client.check_tool_allowed("danger"),
        Err(McpError::ToolDenied { .. })
    ));
    assert!(client.check_tool_allowed("safe").is_ok());
}

struct NoopTransport;

#[async_trait::async_trait]
impl dutch_mcp::McpTransport for NoopTransport {
    async fn send(
        &self,
        _request: &dutch_protocol::JsonRpcRequest,
    ) -> Result<dutch_protocol::JsonRpcResponse, McpError> {
        Err(McpError::Disconnected {
            server_id: "srv".to_string(),
        })
    }

    async fn notify(&self, _notification: &dutch_protocol::JsonRpcRequest) -> Result<(), McpError> {
        Ok(())
    }

    async fn close(&self) -> Result<(), McpError> {
        Ok(())
    }
}

fn sha256_of(path: &std::path::Path) -> String {
    use sha2::{Digest, Sha256};
    let bytes = std::fs::read(path).expect("read file");
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex::encode(hasher.finalize())
}

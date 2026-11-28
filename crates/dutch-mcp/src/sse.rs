//! Legacy HTTP+SSE MCP transport (protocol 2024-11-05).
//!
//! The client opens a GET event stream, waits for the `endpoint` event and
//! POSTs JSON-RPC messages to that endpoint. Responses arrive as SSE
//! `message` events. The reader task reconnects with a fixed delay until the
//! transport is closed.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use dutch_protocol::{JsonRpcRequest, JsonRpcResponse};
use eventsource_stream::{Event, Eventsource};
use futures::StreamExt;
use reqwest::header::{ACCEPT, CONTENT_TYPE};
use tokio::sync::{Mutex, broadcast, watch};
use tokio::task::JoinHandle;
use url::Url;

use crate::McpError;
use crate::transport::McpTransport;

/// Legacy SSE transport.
#[derive(Debug)]
pub struct SseTransport {
    server_id: String,
    client: reqwest::Client,
    headers: reqwest::header::HeaderMap,
    shared: Arc<Shared>,
    reader: Mutex<Option<JoinHandle<()>>>,
    timeout: Duration,
}

#[derive(Debug)]
struct Shared {
    endpoint: watch::Sender<Option<Url>>,
    responses: broadcast::Sender<JsonRpcResponse>,
    closed: watch::Sender<bool>,
}

impl SseTransport {
    /// Creates the transport and starts the background SSE reader.
    ///
    /// # Errors
    ///
    /// Returns an error when the HTTP client cannot be built.
    pub fn new(
        server_id: &str,
        url: &Url,
        headers: reqwest::header::HeaderMap,
        timeout: Duration,
        reconnect_delay: Duration,
    ) -> Result<Self, McpError> {
        let client = reqwest::Client::builder()
            .timeout(timeout)
            .build()
            .map_err(|error| McpError::Transport {
                server_id: server_id.to_string(),
                message: error.to_string(),
            })?;

        let (endpoint, _) = watch::channel(None);
        let (responses, _) = broadcast::channel(128);
        let (closed, _) = watch::channel(false);
        let shared = Arc::new(Shared {
            endpoint,
            responses,
            closed,
        });

        let reader = tokio::spawn(run_reader(
            client.clone(),
            url.clone(),
            headers.clone(),
            Arc::clone(&shared),
            reconnect_delay,
        ));

        Ok(Self {
            server_id: server_id.to_string(),
            client,
            headers,
            shared,
            reader: Mutex::new(Some(reader)),
            timeout,
        })
    }

    fn transport_error(&self, error: &reqwest::Error) -> McpError {
        if error.is_timeout() {
            return McpError::Timeout {
                server_id: self.server_id.clone(),
                timeout_ms: self.timeout.as_millis().try_into().unwrap_or(u64::MAX),
            };
        }
        McpError::Transport {
            server_id: self.server_id.clone(),
            message: error.to_string(),
        }
    }

    async fn wait_for_endpoint(&self) -> Result<Url, McpError> {
        let mut receiver = self.shared.endpoint.subscribe();
        if let Some(endpoint) = receiver.borrow().clone() {
            return Ok(endpoint);
        }
        match tokio::time::timeout(self.timeout, receiver.wait_for(Option::is_some)).await {
            Ok(Ok(endpoint)) => (*endpoint).clone().ok_or_else(|| McpError::Disconnected {
                server_id: self.server_id.clone(),
            }),
            Ok(Err(_)) => Err(McpError::Disconnected {
                server_id: self.server_id.clone(),
            }),
            Err(_) => Err(McpError::Timeout {
                server_id: self.server_id.clone(),
                timeout_ms: self.timeout.as_millis().try_into().unwrap_or(u64::MAX),
            }),
        }
    }

    async fn post(&self, endpoint: &Url, request: &JsonRpcRequest) -> Result<(), McpError> {
        let body = serde_json::to_vec(request).map_err(|error| McpError::Protocol {
            server_id: self.server_id.clone(),
            message: format!("failed to encode request: {error}"),
        })?;
        let response = self
            .client
            .post(endpoint.clone())
            .headers(self.headers.clone())
            .header(CONTENT_TYPE, "application/json")
            .body(body)
            .send()
            .await
            .map_err(|error| self.transport_error(&error))?;
        if response.status().is_success() {
            Ok(())
        } else {
            Err(McpError::HttpStatus {
                server_id: self.server_id.clone(),
                status: response.status().as_u16(),
            })
        }
    }
}

#[async_trait]
impl McpTransport for SseTransport {
    async fn send(&self, request: &JsonRpcRequest) -> Result<JsonRpcResponse, McpError> {
        let endpoint = self.wait_for_endpoint().await?;
        let id = request.id.clone().ok_or_else(|| McpError::Protocol {
            server_id: self.server_id.clone(),
            message: "request has no id".to_string(),
        })?;

        // Subscribe before posting so the response cannot be missed.
        let mut responses = self.shared.responses.subscribe();
        self.post(&endpoint, request).await?;

        let deadline = tokio::time::Instant::now() + self.timeout;
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                return Err(McpError::Timeout {
                    server_id: self.server_id.clone(),
                    timeout_ms: self.timeout.as_millis().try_into().unwrap_or(u64::MAX),
                });
            }
            match tokio::time::timeout(remaining, responses.recv()).await {
                Ok(Ok(response)) => {
                    if response.id.as_ref() == Some(&id) {
                        response.validate().map_err(|error| McpError::Protocol {
                            server_id: self.server_id.clone(),
                            message: error.to_string(),
                        })?;
                        return Ok(response);
                    }
                }
                Ok(Err(broadcast::error::RecvError::Lagged(_))) => {}
                Ok(Err(_)) => {
                    return Err(McpError::Disconnected {
                        server_id: self.server_id.clone(),
                    });
                }
                Err(_) => {
                    return Err(McpError::Timeout {
                        server_id: self.server_id.clone(),
                        timeout_ms: self.timeout.as_millis().try_into().unwrap_or(u64::MAX),
                    });
                }
            }
        }
    }

    async fn notify(&self, notification: &JsonRpcRequest) -> Result<(), McpError> {
        let endpoint = self.wait_for_endpoint().await?;
        self.post(&endpoint, notification).await
    }

    async fn close(&self) -> Result<(), McpError> {
        let _ = self.shared.closed.send(true);
        if let Some(reader) = self.reader.lock().await.take() {
            reader.abort();
        }
        Ok(())
    }
}

async fn run_reader(
    client: reqwest::Client,
    url: Url,
    headers: reqwest::header::HeaderMap,
    shared: Arc<Shared>,
    reconnect_delay: Duration,
) {
    let mut closed = shared.closed.subscribe();
    loop {
        if *closed.borrow() {
            break;
        }

        let attempt = tokio::select! {
            _ = closed.changed() => break,
            result = client
                .get(url.clone())
                .headers(headers.clone())
                .header(ACCEPT, "text/event-stream")
                .send() => result,
        };

        let Ok(response) = attempt else {
            if !sleep_unless_closed(&mut closed, reconnect_delay).await {
                break;
            }
            continue;
        };

        if !response.status().is_success() {
            if !sleep_unless_closed(&mut closed, reconnect_delay).await {
                break;
            }
            continue;
        }

        let mut events = response.bytes_stream().eventsource();
        loop {
            tokio::select! {
                _ = closed.changed() => return,
                event = events.next() => match event {
                    Some(Ok(event)) => handle_event(&shared, &url, &event),
                    Some(Err(_)) | None => break,
                }
            }
        }

        if !sleep_unless_closed(&mut closed, reconnect_delay).await {
            break;
        }
    }
}

async fn sleep_unless_closed(closed: &mut watch::Receiver<bool>, delay: Duration) -> bool {
    tokio::select! {
        _ = closed.changed() => false,
        () = tokio::time::sleep(delay) => true,
    }
}

fn handle_event(shared: &Shared, base: &Url, event: &Event) {
    if event.event == "endpoint" {
        if let Ok(endpoint) = base.join(event.data.trim()) {
            shared.endpoint.send_if_modified(|slot| {
                if slot.as_ref() == Some(&endpoint) {
                    false
                } else {
                    *slot = Some(endpoint.clone());
                    true
                }
            });
        }
        return;
    }

    if let Ok(response) = serde_json::from_str::<JsonRpcResponse>(&event.data)
        && response.validate().is_ok()
    {
        let _ = shared.responses.send(response);
    }
}

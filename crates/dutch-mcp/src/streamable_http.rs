//! Streamable HTTP MCP transport (protocol 2025-03-26 and later).
//!
//! Every JSON-RPC message is a POST to the configured endpoint. The server
//! answers either with a JSON object or with an SSE stream that carries the
//! response for the request.

use std::time::Duration;

use async_trait::async_trait;
use dutch_protocol::{JsonRpcRequest, JsonRpcResponse};
use reqwest::StatusCode;
use reqwest::header::{ACCEPT, CONTENT_TYPE};
use serde_json::Value;
use tokio::sync::Mutex;
use url::Url;

use crate::McpError;
use crate::rpc::response_for;
use crate::transport::McpTransport;

/// Streamable HTTP transport.
#[derive(Debug)]
pub struct StreamableHttpTransport {
    server_id: String,
    client: reqwest::Client,
    url: Url,
    headers: reqwest::header::HeaderMap,
    session_id: Mutex<Option<String>>,
    timeout: Duration,
}

impl StreamableHttpTransport {
    /// Creates a transport for the given endpoint.
    ///
    /// # Errors
    ///
    /// Returns an error when the HTTP client cannot be built.
    pub fn new(
        server_id: &str,
        url: Url,
        headers: reqwest::header::HeaderMap,
        timeout: Duration,
    ) -> Result<Self, McpError> {
        let client = reqwest::Client::builder()
            .timeout(timeout)
            .build()
            .map_err(|error| McpError::Transport {
                server_id: server_id.to_string(),
                message: error.to_string(),
            })?;
        Ok(Self {
            server_id: server_id.to_string(),
            client,
            url,
            headers,
            session_id: Mutex::new(None),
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

    async fn post(&self, request: &JsonRpcRequest) -> Result<reqwest::Response, McpError> {
        let body = serde_json::to_vec(request).map_err(|error| McpError::Protocol {
            server_id: self.server_id.clone(),
            message: format!("failed to encode request: {error}"),
        })?;

        let mut builder = self
            .client
            .post(self.url.clone())
            .headers(self.headers.clone())
            .header(ACCEPT, "application/json, text/event-stream")
            .header(CONTENT_TYPE, "application/json")
            .body(body);
        if let Some(session) = self.session_id.lock().await.clone() {
            builder = builder.header("mcp-session-id", session);
        }
        builder
            .send()
            .await
            .map_err(|error| self.transport_error(&error))
    }
}

#[async_trait]
impl McpTransport for StreamableHttpTransport {
    async fn send(&self, request: &JsonRpcRequest) -> Result<JsonRpcResponse, McpError> {
        let id = request.id.clone().ok_or_else(|| McpError::Protocol {
            server_id: self.server_id.clone(),
            message: "request has no id".to_string(),
        })?;
        let response = self.post(request).await?;
        let status = response.status();

        if status == StatusCode::NOT_FOUND && self.session_id.lock().await.is_some() {
            self.session_id.lock().await.take();
            return Err(McpError::SessionExpired {
                server_id: self.server_id.clone(),
            });
        }
        if status == StatusCode::ACCEPTED {
            return Err(McpError::Protocol {
                server_id: self.server_id.clone(),
                message: "server returned 202 Accepted for a request".to_string(),
            });
        }
        if !status.is_success() {
            return Err(McpError::HttpStatus {
                server_id: self.server_id.clone(),
                status: status.as_u16(),
            });
        }

        if let Some(session) = response
            .headers()
            .get("mcp-session-id")
            .and_then(|value| value.to_str().ok())
        {
            *self.session_id.lock().await = Some(session.to_string());
        }

        let content_type = response
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_ascii_lowercase();
        let bytes = response
            .bytes()
            .await
            .map_err(|error| self.transport_error(&error))?;

        let response_value = if content_type.starts_with("text/event-stream") {
            let text = String::from_utf8_lossy(&bytes);
            parse_sse_frames(&text)
                .into_iter()
                .find_map(|frame| serde_json::from_str::<Value>(&frame).ok())
        } else {
            serde_json::from_slice::<Value>(&bytes).ok()
        };

        let value = response_value.ok_or_else(|| McpError::Protocol {
            server_id: self.server_id.clone(),
            message: "response body is not valid JSON or SSE".to_string(),
        })?;
        response_for(&value, &id).ok_or_else(|| McpError::Protocol {
            server_id: self.server_id.clone(),
            message: "response does not contain a result for the request id".to_string(),
        })
    }

    async fn notify(&self, notification: &JsonRpcRequest) -> Result<(), McpError> {
        let response = self.post(notification).await?;
        if response.status().is_success() {
            Ok(())
        } else {
            Err(McpError::HttpStatus {
                server_id: self.server_id.clone(),
                status: response.status().as_u16(),
            })
        }
    }

    async fn close(&self) -> Result<(), McpError> {
        let Some(session) = self.session_id.lock().await.take() else {
            return Ok(());
        };
        let _ = self
            .client
            .delete(self.url.clone())
            .headers(self.headers.clone())
            .header("mcp-session-id", session)
            .send()
            .await;
        Ok(())
    }
}

/// Splits an SSE body into data frames (`data:` lines joined with newlines).
fn parse_sse_frames(body: &str) -> Vec<String> {
    let mut frames = Vec::new();
    let mut data: Vec<&str> = Vec::new();
    for line in body.lines() {
        if line.is_empty() {
            if !data.is_empty() {
                frames.push(data.join("\n"));
                data.clear();
            }
        } else if let Some(rest) = line.strip_prefix("data:") {
            data.push(rest.strip_prefix(' ').unwrap_or(rest));
        }
    }
    if !data.is_empty() {
        frames.push(data.join("\n"));
    }
    frames
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::parse_sse_frames;

    #[test]
    fn parses_single_and_multiline_frames() {
        let body = "event: message\ndata: {\"id\":1}\n\ndata: line1\ndata: line2\n\n";
        assert_eq!(
            parse_sse_frames(body),
            vec!["{\"id\":1}".to_string(), "line1\nline2".to_string()]
        );
    }
}

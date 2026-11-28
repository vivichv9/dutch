use std::fmt;
use std::time::Duration;

use dutch_config::{GatewayConfig, GatewayProtocol};
use eventsource_stream::Eventsource;
use futures::{StreamExt, stream};
use http::header::{ACCEPT, AUTHORIZATION, HeaderMap, HeaderValue};
use reqwest::{Client, Method, StatusCode, Url};
use serde::Deserialize;
use serde_json::Value;

use crate::chat::{
    ChatRequest, ChatResponse, ChatStream, ChatStreamEvent, CompactRequest, CompactResponse,
    EmbedRequest, EmbedResponse, Usage,
};
use crate::error::GatewayError;
use crate::headers::HeaderResolver;
use crate::model::ModelCatalog;

/// OpenAI-compatible LLM Gateway client.
pub struct LlmGatewayClient {
    http: Client,
    base_url: String,
    protocol: GatewayProtocol,
    api_key: Option<String>,
    timeout: Duration,
    max_retries: u32,
    retry_base_delay: Duration,
    headers: HeaderResolver,
    catalog: ModelCatalog,
}

impl LlmGatewayClient {
    /// Builds a client from the gateway configuration.
    ///
    /// # Errors
    ///
    /// Returns a structured error when the base URL or API key is invalid, the
    /// catalog contains duplicate ids, or the HTTP client cannot be built.
    pub fn from_config(config: &GatewayConfig) -> Result<Self, GatewayError> {
        let base_url = config
            .base_url
            .clone()
            .ok_or(GatewayError::MissingBaseUrl)?;
        let parsed = Url::parse(&base_url).map_err(|source| GatewayError::InvalidBaseUrl {
            url: base_url.clone(),
            source,
        })?;
        if !matches!(parsed.scheme(), "http" | "https") {
            return Err(GatewayError::InvalidConfig {
                message: format!("gateway base URL must use http or https: {base_url}"),
            });
        }
        if config.timeout_secs == 0 {
            return Err(GatewayError::InvalidConfig {
                message: "gateway.timeout_secs must be greater than zero".to_string(),
            });
        }

        let api_key = config.api_key.as_deref().map(resolve_api_key).transpose()?;
        if let Some(key) = &api_key {
            let bearer = format!("Bearer {key}");
            HeaderValue::from_str(&bearer).map_err(|source| GatewayError::InvalidHeaderValue {
                name: "Authorization".to_string(),
                source,
            })?;
        }

        let timeout = Duration::from_secs(config.timeout_secs);
        let http = Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .timeout(timeout)
            .build()
            .map_err(|source| GatewayError::Request { source })?;

        Ok(Self {
            http,
            base_url: base_url.trim_end_matches('/').to_string(),
            protocol: config.protocol,
            api_key,
            timeout,
            max_retries: config.max_retries,
            retry_base_delay: Duration::from_millis(100),
            headers: HeaderResolver::from_config(config),
            catalog: ModelCatalog::from_config(config)?,
        })
    }

    /// Overrides the base delay between retries.
    #[must_use]
    pub fn with_retry_base_delay(mut self, delay: Duration) -> Self {
        self.retry_base_delay = delay;
        self
    }

    /// Model catalog.
    #[must_use]
    pub fn catalog(&self) -> &ModelCatalog {
        &self.catalog
    }

    /// Header resolver.
    #[must_use]
    pub fn headers(&self) -> &HeaderResolver {
        &self.headers
    }

    /// Base URL without a trailing slash.
    #[must_use]
    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    /// Configured gateway protocol.
    #[must_use]
    pub const fn protocol(&self) -> GatewayProtocol {
        self.protocol
    }

    /// Starts a streaming chat completion.
    ///
    /// # Errors
    ///
    /// Returns a structured error before sending the HTTP request when the
    /// protocol is unsupported, the model is unknown, an `env:` variable is
    /// missing, or a header is invalid.
    pub async fn stream_chat(&self, request: ChatRequest) -> Result<ChatStream, GatewayError> {
        self.ensure_openai_compatible()?;
        let model = self.catalog.resolve(&request.model)?;
        let provider = model.provider.clone();
        let headers = self.headers.resolve(&provider, &request.model)?;
        let url = self.endpoint("chat/completions")?;
        let body = ChatRequest {
            stream: true,
            ..request
        };
        let body = serde_json::to_value(body).map_err(|source| GatewayError::Encode { source })?;
        let response = self
            .send_with_retry(Method::POST, url, &headers, body, "text/event-stream")
            .await?;

        let stream = response.bytes_stream().eventsource();
        let mapped = stream
            .filter_map(|event| async move {
                match event {
                    Ok(event) => {
                        if event.data == "[DONE]" {
                            return None;
                        }
                        match serde_json::from_str::<ChatChunk>(&event.data) {
                            Ok(chunk) => Some(events_from_chunk(chunk)),
                            Err(source) => Some(vec![Err(GatewayError::DecodeJson { source })]),
                        }
                    }
                    Err(error) => Some(vec![Err(GatewayError::Stream {
                        message: error.to_string(),
                    })]),
                }
            })
            .flat_map(stream::iter);

        Ok(Box::pin(mapped))
    }

    /// Performs a non-streaming chat completion.
    ///
    /// # Errors
    ///
    /// Returns the same pre-request errors as [`LlmGatewayClient::stream_chat`],
    /// plus HTTP and decoding errors.
    pub async fn complete(&self, request: ChatRequest) -> Result<ChatResponse, GatewayError> {
        self.ensure_openai_compatible()?;
        let model = self.catalog.resolve(&request.model)?;
        let provider = model.provider.clone();
        let headers = self.headers.resolve(&provider, &request.model)?;
        let url = self.endpoint("chat/completions")?;
        let body = ChatRequest {
            stream: false,
            ..request
        };
        let body = serde_json::to_value(body).map_err(|source| GatewayError::Encode { source })?;
        let response = self
            .send_with_retry(Method::POST, url, &headers, body, "application/json")
            .await?;
        response
            .json::<ChatResponse>()
            .await
            .map_err(|source| GatewayError::Decode { source })
    }

    /// Calls the `/responses/compact` endpoint.
    ///
    /// # Errors
    ///
    /// Returns the same errors as [`LlmGatewayClient::complete`].
    pub async fn compact(&self, request: CompactRequest) -> Result<CompactResponse, GatewayError> {
        self.ensure_openai_compatible()?;
        let model = self.catalog.resolve(&request.model)?;
        let provider = model.provider.clone();
        let headers = self.headers.resolve(&provider, &request.model)?;
        let url = self.endpoint("responses/compact")?;
        let body =
            serde_json::to_value(request).map_err(|source| GatewayError::Encode { source })?;
        let response = self
            .send_with_retry(Method::POST, url, &headers, body, "application/json")
            .await?;
        response
            .json::<CompactResponse>()
            .await
            .map_err(|source| GatewayError::Decode { source })
    }

    /// Calls the `/embeddings` endpoint.
    ///
    /// # Errors
    ///
    /// Returns the same errors as [`LlmGatewayClient::complete`].
    pub async fn embed(&self, request: EmbedRequest) -> Result<EmbedResponse, GatewayError> {
        self.ensure_openai_compatible()?;
        let model = self.catalog.resolve(&request.model)?;
        let provider = model.provider.clone();
        let headers = self.headers.resolve(&provider, &request.model)?;
        let url = self.endpoint("embeddings")?;
        let body =
            serde_json::to_value(request).map_err(|source| GatewayError::Encode { source })?;
        let response = self
            .send_with_retry(Method::POST, url, &headers, body, "application/json")
            .await?;
        response
            .json::<EmbedResponse>()
            .await
            .map_err(|source| GatewayError::Decode { source })
    }

    fn ensure_openai_compatible(&self) -> Result<(), GatewayError> {
        if self.protocol == GatewayProtocol::OpenAiCompatible {
            Ok(())
        } else {
            Err(GatewayError::UnsupportedProtocol {
                protocol: format!("{:?}", self.protocol),
            })
        }
    }

    fn endpoint(&self, path: &str) -> Result<Url, GatewayError> {
        let url = format!("{}/{}", self.base_url, path);
        Url::parse(&url).map_err(|source| GatewayError::InvalidBaseUrl { url, source })
    }

    async fn send_with_retry(
        &self,
        method: Method,
        url: Url,
        headers: &crate::headers::ResolvedHeaders,
        body: Value,
        accept: &str,
    ) -> Result<reqwest::Response, GatewayError> {
        let mut attempt = 0_u32;
        loop {
            let mut header_map = HeaderMap::new();
            let accept_value = HeaderValue::from_str(accept).map_err(|source| {
                GatewayError::InvalidHeaderValue {
                    name: "Accept".to_string(),
                    source,
                }
            })?;
            header_map.insert(ACCEPT, accept_value);

            if let Some(api_key) = &self.api_key {
                let bearer = format!("Bearer {api_key}");
                let value = HeaderValue::from_str(&bearer).map_err(|source| {
                    GatewayError::InvalidHeaderValue {
                        name: "Authorization".to_string(),
                        source,
                    }
                })?;
                header_map.insert(AUTHORIZATION, value);
            }
            for (name, value, _) in headers.iter() {
                header_map.insert(name.clone(), value.clone());
            }

            let response = self
                .http
                .request(method.clone(), url.clone())
                .headers(header_map)
                .json(&body)
                .send()
                .await
                .map_err(|source| GatewayError::Request { source })?;

            let status = response.status();
            if status.is_success() {
                return Ok(response);
            }

            let body_text = response.text().await.unwrap_or_default();
            let retryable = status == StatusCode::TOO_MANY_REQUESTS || status.is_server_error();
            if retryable && attempt < self.max_retries {
                attempt += 1;
                tokio::time::sleep(self.retry_delay(attempt)).await;
                continue;
            }

            return Err(GatewayError::HttpStatus {
                status,
                body: truncate_body(&body_text, 1024),
            });
        }
    }

    fn retry_delay(&self, attempt: u32) -> Duration {
        let multiplier = 1_u32 << attempt.saturating_sub(1).min(16);
        self.retry_base_delay
            .saturating_mul(multiplier)
            .min(Duration::from_secs(30))
    }
}

impl fmt::Debug for LlmGatewayClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LlmGatewayClient")
            .field("base_url", &self.base_url)
            .field("protocol", &self.protocol)
            .field("api_key", &self.api_key.as_ref().map(|_| "[REDACTED]"))
            .field("timeout", &self.timeout)
            .field("max_retries", &self.max_retries)
            .field("catalog", &self.catalog)
            .finish_non_exhaustive()
    }
}

fn resolve_api_key(value: &str) -> Result<String, GatewayError> {
    if let Some(var) = value.strip_prefix("env:") {
        if var.is_empty() {
            return Err(GatewayError::InvalidConfig {
                message: "api_key has an empty env variable name".to_string(),
            });
        }
        match std::env::var(var) {
            Ok(value) if !value.is_empty() => Ok(value),
            Ok(_) => Err(GatewayError::InvalidConfig {
                message: format!("environment variable {var:?} for api_key is empty"),
            }),
            Err(std::env::VarError::NotPresent) => Err(GatewayError::MissingEnvVar {
                header: "api_key".to_string(),
                var: var.to_string(),
            }),
            Err(std::env::VarError::NotUnicode(_)) => Err(GatewayError::InvalidEnvVar {
                header: "api_key".to_string(),
                var: var.to_string(),
            }),
        }
    } else if value.is_empty() {
        Err(GatewayError::InvalidConfig {
            message: "api_key must not be empty".to_string(),
        })
    } else {
        Ok(value.to_string())
    }
}

fn truncate_body(body: &str, max_chars: usize) -> String {
    if body.chars().count() <= max_chars {
        body.to_string()
    } else {
        let truncated: String = body.chars().take(max_chars).collect();
        format!("{truncated}…")
    }
}

#[derive(Debug, Deserialize)]
struct ChatChunk {
    #[serde(default)]
    choices: Vec<ChunkChoice>,
    #[serde(default)]
    usage: Option<Usage>,
}

#[derive(Debug, Deserialize)]
struct ChunkChoice {
    #[serde(default)]
    delta: ChunkDelta,
    #[serde(default)]
    finish_reason: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct ChunkDelta {
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    tool_calls: Vec<ToolCallChunk>,
}

#[derive(Debug, Default, Deserialize)]
struct ToolCallChunk {
    #[serde(default)]
    index: Option<u32>,
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    function: Option<FunctionCallChunk>,
}

#[derive(Debug, Default, Deserialize)]
struct FunctionCallChunk {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    arguments: Option<String>,
}

fn events_from_chunk(chunk: ChatChunk) -> Vec<Result<ChatStreamEvent, GatewayError>> {
    let mut events = Vec::new();
    let usage = chunk.usage;

    for choice in chunk.choices {
        if let Some(content) = choice.delta.content
            && !content.is_empty()
        {
            events.push(Ok(ChatStreamEvent::MessageDelta { content }));
        }

        for tool_call in choice.delta.tool_calls {
            let has_payload = tool_call.id.is_some()
                || tool_call.function.as_ref().is_some_and(|function| {
                    function.name.is_some() || function.arguments.is_some()
                });
            if has_payload {
                events.push(Ok(ChatStreamEvent::ToolCallDelta {
                    index: tool_call.index.unwrap_or(0),
                    id: tool_call.id,
                    name: tool_call
                        .function
                        .as_ref()
                        .and_then(|function| function.name.clone()),
                    arguments: tool_call
                        .function
                        .as_ref()
                        .and_then(|function| function.arguments.clone()),
                }));
            }
        }

        if choice.finish_reason.is_some() {
            events.push(Ok(ChatStreamEvent::Finished {
                finish_reason: choice.finish_reason,
                usage,
            }));
        }
    }

    if usage.is_some() && events.is_empty() {
        events.push(Ok(ChatStreamEvent::Finished {
            finish_reason: None,
            usage,
        }));
    }

    events
}

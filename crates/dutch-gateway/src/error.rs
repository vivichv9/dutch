use http::header::{InvalidHeaderName, InvalidHeaderValue};
use thiserror::Error;

/// Errors produced by the LLM Gateway client.
#[derive(Debug, Error)]
pub enum GatewayError {
    /// The gateway base URL is missing.
    #[error("gateway base URL is not configured")]
    MissingBaseUrl,

    /// The configured base URL is not a valid URL.
    #[error("invalid gateway base URL {url:?}: {source}")]
    InvalidBaseUrl {
        /// Raw base URL.
        url: String,
        /// URL parser error.
        #[source]
        source: url::ParseError,
    },

    /// The requested model is not present in the catalog.
    #[error("model {model_id:?} is not present in the gateway catalog")]
    ModelNotFound {
        /// Requested model id.
        model_id: String,
    },

    /// An `env:` variable referenced by a header is not set.
    #[error("environment variable {var:?} for header {header:?} is not set")]
    MissingEnvVar {
        /// Header name.
        header: String,
        /// Missing environment variable.
        var: String,
    },

    /// An `env:` variable is not valid UTF-8.
    #[error("environment variable {var:?} for header {header:?} is not valid UTF-8")]
    InvalidEnvVar {
        /// Header name.
        header: String,
        /// Environment variable name.
        var: String,
    },

    /// A header name failed `http::header::HeaderName` validation.
    #[error("invalid header name {name:?}: {source}")]
    InvalidHeaderName {
        /// Raw header name.
        name: String,
        /// Header parser error.
        #[source]
        source: InvalidHeaderName,
    },

    /// A header value failed `http::header::HeaderValue` validation.
    #[error("invalid value for header {name:?}: {source}")]
    InvalidHeaderValue {
        /// Header name.
        name: String,
        /// Header value parser error.
        #[source]
        source: InvalidHeaderValue,
    },

    /// The gateway configuration is invalid.
    #[error("invalid gateway configuration: {message}")]
    InvalidConfig {
        /// Human-readable explanation.
        message: String,
    },

    /// The configured protocol is not implemented yet.
    #[error("gateway protocol {protocol:?} is not supported yet")]
    UnsupportedProtocol {
        /// Protocol name.
        protocol: String,
    },

    /// The request body could not be serialized.
    #[error("failed to encode gateway request: {source}")]
    Encode {
        /// Serde JSON error.
        #[source]
        source: serde_json::Error,
    },

    /// The HTTP request failed before a response was received.
    #[error("gateway request failed: {source}")]
    Request {
        /// Reqwest error.
        #[source]
        source: reqwest::Error,
    },

    /// The gateway returned a non-success HTTP status.
    #[error("gateway returned HTTP {status}: {body}")]
    HttpStatus {
        /// HTTP status.
        status: reqwest::StatusCode,
        /// Truncated response body.
        body: String,
    },

    /// The response body could not be decoded by reqwest.
    #[error("failed to decode gateway response: {source}")]
    Decode {
        /// Reqwest error.
        #[source]
        source: reqwest::Error,
    },

    /// A JSON payload could not be decoded.
    #[error("failed to decode gateway JSON: {source}")]
    DecodeJson {
        /// Serde JSON error.
        #[source]
        source: serde_json::Error,
    },

    /// The SSE stream failed.
    #[error("gateway SSE stream failed: {message}")]
    Stream {
        /// Human-readable stream error.
        message: String,
    },
}

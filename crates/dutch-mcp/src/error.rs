use thiserror::Error;

use dutch_sandbox::SandboxError;

/// Errors produced by the MCP hub, transports and registry.
#[derive(Debug, Error)]
pub enum McpError {
    /// Configuration could not be loaded or is invalid.
    #[error("MCP configuration error: {0}")]
    Config(#[from] dutch_config::ConfigError),

    /// Sandbox wrapping failed.
    #[error("sandbox error: {0}")]
    Sandbox(#[from] SandboxError),

    /// A server declaration is invalid.
    #[error("invalid MCP server `{server_id}`: {reason}")]
    InvalidServer {
        /// Server identifier.
        server_id: String,
        /// Human-readable explanation.
        reason: String,
    },

    /// The server is not in the trusted allowlist.
    #[error("MCP server `{server_id}` is not allowed: {reason}")]
    NotAllowed {
        /// Server identifier.
        server_id: String,
        /// Human-readable explanation.
        reason: String,
    },

    /// A project-local server was configured in an untrusted project.
    #[error("MCP server `{server_id}` is project-local and requires Project Trust")]
    TrustRequired {
        /// Server identifier.
        server_id: String,
    },

    /// The HTTP origin is not in the allowlist.
    #[error("MCP server `{server_id}` uses a disallowed HTTP origin `{origin}`")]
    OriginNotAllowed {
        /// Server identifier.
        server_id: String,
        /// Offending origin.
        origin: String,
    },

    /// Plain HTTP is only permitted for loopback hosts.
    #[error(
        "MCP server `{server_id}` uses insecure HTTP origin `{origin}`; use HTTPS or localhost"
    )]
    InsecureOrigin {
        /// Server identifier.
        server_id: String,
        /// Offending origin.
        origin: String,
    },

    /// A project stdio server has no SHA-256 digest.
    #[error("MCP server `{server_id}` requires a SHA-256 digest for project stdio servers")]
    Sha256Required {
        /// Server identifier.
        server_id: String,
    },

    /// The executable digest does not match the configured value.
    #[error("MCP server `{server_id}` SHA-256 mismatch: expected {expected}, got {actual}")]
    Sha256Mismatch {
        /// Server identifier.
        server_id: String,
        /// Configured digest.
        expected: String,
        /// Actual digest.
        actual: String,
    },

    /// An `env:` reference points to a missing variable.
    #[error("environment variable `{name}` referenced by MCP server `{server_id}` is not set")]
    EnvVarMissing {
        /// Server identifier.
        server_id: String,
        /// Variable name.
        name: String,
    },

    /// The requested tool is filtered out by server policy.
    #[error("MCP tool `{tool}` is denied by policy")]
    ToolDenied {
        /// Fully-qualified tool name.
        tool: String,
    },

    /// A tool call was rejected with JSON-RPC invalid params.
    #[error("invalid MCP tool parameters: {message}")]
    InvalidToolParams {
        /// Server explanation.
        message: String,
    },

    /// Transport-level failure.
    #[error("MCP transport error for `{server_id}`: {message}")]
    Transport {
        /// Server identifier.
        server_id: String,
        /// Human-readable explanation.
        message: String,
    },

    /// JSON-RPC protocol failure.
    #[error("MCP protocol error for `{server_id}`: {message}")]
    Protocol {
        /// Server identifier.
        server_id: String,
        /// Human-readable explanation.
        message: String,
    },

    /// A request exceeded its timeout.
    #[error("MCP request to `{server_id}` timed out after {timeout_ms} ms")]
    Timeout {
        /// Server identifier.
        server_id: String,
        /// Timeout in milliseconds.
        timeout_ms: u64,
    },

    /// Unexpected HTTP status.
    #[error("MCP server `{server_id}` returned HTTP {status}")]
    HttpStatus {
        /// Server identifier.
        server_id: String,
        /// HTTP status code.
        status: u16,
    },

    /// The server session is no longer valid.
    #[error("MCP session expired for `{server_id}`")]
    SessionExpired {
        /// Server identifier.
        server_id: String,
    },

    /// The transport is disconnected.
    #[error("MCP server `{server_id}` disconnected")]
    Disconnected {
        /// Server identifier.
        server_id: String,
    },

    /// I/O failure.
    #[error("I/O error in MCP server `{server_id}`: {source}")]
    Io {
        /// Server identifier.
        server_id: String,
        /// Underlying error.
        #[source]
        source: std::io::Error,
    },
}

use std::collections::{BTreeMap, HashSet};

use dutch_protocol::{AgentRuntimeKind, ExecutionMode};
use serde::{Deserialize, Serialize};

use crate::ConfigError;

/// Default budget for concatenated `AGENTS.md` layers.
pub const DEFAULT_AGENTS_MD_MAX_BYTES: usize = 32 * 1024;

/// Default gateway request timeout.
pub const DEFAULT_TIMEOUT_SECS: u64 = 120;

/// Default number of gateway retries.
pub const DEFAULT_MAX_RETRIES: u32 = 3;

/// Default context-compaction trigger ratio.
pub const DEFAULT_TRIGGER_RATIO: f64 = 0.80;

/// Default number of recent turns kept verbatim during compaction.
pub const DEFAULT_KEEP_RECENT_TURNS: usize = 4;

/// Root configuration document.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// Execution defaults.
    pub execution: ExecutionConfig,
    /// LLM gateway settings.
    pub gateway: GatewayConfig,
    /// Context and vector memory settings.
    pub memory: MemoryConfig,
    /// Declarative security hooks.
    pub hooks: HooksConfig,
    /// Maximum concatenated size of all `AGENTS.md` layers, in bytes.
    pub agents_md_max_bytes: usize,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            execution: ExecutionConfig::default(),
            gateway: GatewayConfig::default(),
            memory: MemoryConfig::default(),
            hooks: HooksConfig::default(),
            agents_md_max_bytes: DEFAULT_AGENTS_MD_MAX_BYTES,
        }
    }
}

impl Config {
    /// Validates semantic constraints that cannot be expressed in the type system.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError::InvalidField`] when a field has an invalid value,
    /// for example a compaction ratio outside `(0.0, 1.0]` or duplicate catalog
    /// or hook identifiers.
    pub fn validate(&self) -> Result<(), ConfigError> {
        let ratio = self.memory.compaction.trigger_ratio;
        if !(ratio > 0.0 && ratio <= 1.0) {
            return Err(ConfigError::InvalidField {
                field: "memory.compaction.trigger_ratio",
                message: format!("expected a value in (0.0, 1.0], got {ratio}"),
            });
        }

        if self
            .memory
            .compaction
            .compaction_model
            .as_deref()
            .is_some_and(|model| model.trim().is_empty())
        {
            return Err(ConfigError::InvalidField {
                field: "memory.compaction.compaction_model",
                message: "must not be empty".to_string(),
            });
        }
        self.memory.vector.validate()?;

        self.validate_execution()?;

        if self.gateway.timeout_secs == 0 {
            return Err(ConfigError::InvalidField {
                field: "gateway.timeout_secs",
                message: "must be greater than zero".to_string(),
            });
        }

        if self
            .gateway
            .base_url
            .as_deref()
            .is_some_and(|url| url.trim().is_empty())
        {
            return Err(ConfigError::InvalidField {
                field: "gateway.base_url",
                message: "must not be empty".to_string(),
            });
        }

        if self
            .execution
            .model
            .as_deref()
            .is_some_and(|model| model.trim().is_empty())
        {
            return Err(ConfigError::InvalidField {
                field: "execution.model",
                message: "must not be empty".to_string(),
            });
        }

        let mut model_ids = HashSet::new();
        for entry in &self.gateway.catalog {
            if entry.id.trim().is_empty() {
                return Err(ConfigError::InvalidField {
                    field: "gateway.catalog[].id",
                    message: "must not be empty".to_string(),
                });
            }
            if !model_ids.insert(entry.id.as_str()) {
                return Err(ConfigError::InvalidField {
                    field: "gateway.catalog[].id",
                    message: format!("duplicate model id '{}'", entry.id),
                });
            }
        }

        for (phase, rules) in [
            ("hooks.pre_tool_use", &self.hooks.pre_tool_use),
            ("hooks.post_tool_use", &self.hooks.post_tool_use),
        ] {
            let mut rule_ids = HashSet::new();
            for rule in rules {
                if rule.rule_id.trim().is_empty() {
                    return Err(ConfigError::InvalidField {
                        field: "hooks.rule_id",
                        message: format!("{phase}: rule_id must not be empty"),
                    });
                }
                if rule.matcher.trim().is_empty() {
                    return Err(ConfigError::InvalidField {
                        field: "hooks.matcher",
                        message: format!("{phase}: matcher must not be empty"),
                    });
                }
                if !rule_ids.insert(rule.rule_id.as_str()) {
                    return Err(ConfigError::InvalidField {
                        field: "hooks.rule_id",
                        message: format!("{phase}: duplicate rule_id '{}'", rule.rule_id),
                    });
                }
            }
        }

        Ok(())
    }

    fn validate_execution(&self) -> Result<(), ConfigError> {
        for (field, value) in [
            (
                "execution.max_parallel_subagents",
                self.execution.max_parallel_subagents,
            ),
            (
                "execution.max_recursion_depth",
                self.execution.max_recursion_depth,
            ),
            ("execution.max_turns", self.execution.max_turns),
        ] {
            if value == 0 {
                return Err(ConfigError::InvalidField {
                    field,
                    message: "must be greater than zero".to_string(),
                });
            }
        }
        if self.execution.token_budget == Some(0) {
            return Err(ConfigError::InvalidField {
                field: "execution.token_budget",
                message: "must be greater than zero".to_string(),
            });
        }
        Ok(())
    }
}

/// Default maximum number of concurrently running subagents.
pub const DEFAULT_MAX_PARALLEL_SUBAGENTS: usize = 4;

/// Default maximum nesting depth of subagents.
pub const DEFAULT_MAX_RECURSION_DEPTH: usize = 2;

/// Default maximum number of model turns per agent.
pub const DEFAULT_MAX_TURNS: usize = 32;

/// Default token budget per agent, in tokens.
pub const DEFAULT_TOKEN_BUDGET: Option<usize> = None;

/// Execution defaults.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ExecutionConfig {
    /// Permission mode.
    pub mode: ExecutionMode,
    /// Runtime selected when the user does not pass a CLI flag.
    pub default_runtime: AgentRuntimeKind,
    /// Optional default model id from the gateway catalog.
    pub model: Option<String>,
    /// Maximum number of concurrently running subagents.
    pub max_parallel_subagents: usize,
    /// Maximum nesting depth of subagents.
    pub max_recursion_depth: usize,
    /// Maximum number of model turns per agent.
    pub max_turns: usize,
    /// Optional cumulative token limit per agent. Omission means unlimited.
    pub token_budget: Option<usize>,
}

impl Default for ExecutionConfig {
    fn default() -> Self {
        Self {
            mode: ExecutionMode::default(),
            default_runtime: AgentRuntimeKind::default(),
            model: None,
            max_parallel_subagents: DEFAULT_MAX_PARALLEL_SUBAGENTS,
            max_recursion_depth: DEFAULT_MAX_RECURSION_DEPTH,
            max_turns: DEFAULT_MAX_TURNS,
            token_budget: DEFAULT_TOKEN_BUDGET,
        }
    }
}

/// LLM gateway settings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct GatewayConfig {
    /// Gateway base URL; may only be set globally.
    pub base_url: Option<String>,
    /// Wire protocol exposed by the gateway.
    pub protocol: GatewayProtocol,
    /// API key reference, usually `env:VAR_NAME`.
    pub api_key: Option<String>,
    /// Request timeout in seconds.
    pub timeout_secs: u64,
    /// Maximum number of retries for 429/5xx responses.
    pub max_retries: u32,
    /// Header names whose values must be redacted from logs.
    pub redact_headers: Vec<String>,
    /// Level 1 custom headers for every gateway request.
    pub headers: BTreeMap<String, String>,
    /// Provider-specific overrides.
    pub providers: BTreeMap<String, ProviderConfig>,
    /// Model-specific overrides.
    pub model_headers: BTreeMap<String, BTreeMap<String, String>>,
    /// Models exposed by the gateway.
    pub catalog: Vec<ModelCatalogEntry>,
}

impl Default for GatewayConfig {
    fn default() -> Self {
        Self {
            base_url: None,
            protocol: GatewayProtocol::default(),
            api_key: None,
            timeout_secs: DEFAULT_TIMEOUT_SECS,
            max_retries: DEFAULT_MAX_RETRIES,
            redact_headers: default_redact_headers(),
            headers: BTreeMap::new(),
            providers: BTreeMap::new(),
            model_headers: BTreeMap::new(),
            catalog: Vec::new(),
        }
    }
}

/// Gateway wire protocol.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GatewayProtocol {
    /// `OpenAI`-compatible chat completions and tool calling.
    #[default]
    OpenAiCompatible,
    /// `OpenAI` Responses API.
    ResponsesApi,
}

/// Provider-specific gateway settings.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ProviderConfig {
    /// Level 2 custom headers for a provider.
    pub headers: BTreeMap<String, String>,
}

/// One model exposed through the gateway.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelCatalogEntry {
    /// Stable model id, e.g. `gateway/coder-pro`.
    pub id: String,
    /// Provider id from `gateway.providers`.
    pub provider: String,
    /// Context window size in tokens.
    pub context_window: u32,
    /// Capability tiers used by the model router.
    #[serde(default)]
    pub tiers: Vec<String>,
    /// Cost class used by the model router.
    pub cost_class: CostClass,
}

/// Cost class of a model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CostClass {
    /// Low-cost model.
    Low,
    /// Medium-cost model.
    Medium,
    /// High-cost model.
    High,
}

/// Context and vector memory settings.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MemoryConfig {
    /// Always-on context compaction.
    pub compaction: CompactionConfig,
    /// Optional vector memory.
    pub vector: VectorConfig,
}

/// Context compaction settings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CompactionConfig {
    /// Whether automatic compaction is enabled.
    pub enabled: bool,
    /// Ratio of the context window that triggers compaction.
    pub trigger_ratio: f64,
    /// Number of recent turns preserved verbatim.
    pub keep_recent_turns: usize,
    /// Compaction strategy.
    pub strategy: CompactionStrategy,
    /// Optional model id used for gateway-side compaction.
    #[serde(default)]
    pub compaction_model: Option<String>,
}

impl Default for CompactionConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            trigger_ratio: DEFAULT_TRIGGER_RATIO,
            keep_recent_turns: DEFAULT_KEEP_RECENT_TURNS,
            strategy: CompactionStrategy::default(),
            compaction_model: None,
        }
    }
}

/// Compaction strategy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompactionStrategy {
    /// Try the gateway endpoint first, then fall back to local summarization.
    #[default]
    Auto,
    /// Always use local structured summarization.
    LocalSummary,
}

/// Optional vector memory settings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct VectorConfig {
    /// Disabled by default: no vector database, files or network requests.
    pub enabled: bool,
    /// Selected vector backend.
    pub backend: VectorBackend,
    /// Gateway model id used to embed text.
    pub embedding_model: String,
    /// Maximum number of memories returned by a search.
    pub top_k: u32,
    /// `LanceDB` adapter settings.
    pub lancedb: LanceDbConfig,
    /// Qdrant adapter settings.
    pub qdrant: QdrantConfig,
}

impl Default for VectorConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            backend: VectorBackend::default(),
            embedding_model: "gateway/text-embedding-3-small".to_string(),
            top_k: 8,
            lancedb: LanceDbConfig::default(),
            qdrant: QdrantConfig::default(),
        }
    }
}

impl VectorConfig {
    /// Validates the vector memory configuration.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError::InvalidField`] when an enabled configuration is
    /// missing a backend, embedding model, path or URL.
    pub fn validate(&self) -> Result<(), ConfigError> {
        if self.embedding_model.trim().is_empty() {
            return Err(ConfigError::InvalidField {
                field: "memory.vector.embedding_model",
                message: "must not be empty".to_string(),
            });
        }
        if self.top_k == 0 {
            return Err(ConfigError::InvalidField {
                field: "memory.vector.top_k",
                message: "must be greater than zero".to_string(),
            });
        }

        if !self.enabled {
            return Ok(());
        }

        match self.backend {
            VectorBackend::None => {
                return Err(ConfigError::InvalidField {
                    field: "memory.vector.backend",
                    message: "enabled vector memory requires backend = lancedb or qdrant"
                        .to_string(),
                });
            }
            VectorBackend::LanceDb => {
                if self.lancedb.path.trim().is_empty() {
                    return Err(ConfigError::InvalidField {
                        field: "memory.vector.lancedb.path",
                        message: "must not be empty".to_string(),
                    });
                }
            }
            VectorBackend::Qdrant => {
                let url = self.qdrant.url.trim();
                if !(url.starts_with("http://") || url.starts_with("https://")) {
                    return Err(ConfigError::InvalidField {
                        field: "memory.vector.qdrant.url",
                        message: "must use http or https".to_string(),
                    });
                }
                if self.qdrant.collection.trim().is_empty() {
                    return Err(ConfigError::InvalidField {
                        field: "memory.vector.qdrant.collection",
                        message: "must not be empty".to_string(),
                    });
                }
            }
        }

        Ok(())
    }
}

/// Vector memory backend.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VectorBackend {
    /// No vector database (default).
    #[default]
    None,
    /// Local embedded `LanceDB` directory.
    #[serde(rename = "lancedb")]
    LanceDb,
    /// Remote Qdrant server.
    #[serde(rename = "qdrant")]
    Qdrant,
}

/// `LanceDB` adapter settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LanceDbConfig {
    /// Directory of the embedded index; `~` is expanded at startup.
    pub path: String,
}

impl Default for LanceDbConfig {
    fn default() -> Self {
        Self {
            path: "~/.local/share/dutch/memory.lance".to_string(),
        }
    }
}

/// Qdrant adapter settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct QdrantConfig {
    /// Base URL of the Qdrant REST API.
    pub url: String,
    /// Collection name.
    pub collection: String,
    /// API key; may use the `env:VAR` prefix.
    pub api_key: Option<String>,
}

impl Default for QdrantConfig {
    fn default() -> Self {
        Self {
            url: "http://127.0.0.1:6333".to_string(),
            collection: "dutch_knowledge".to_string(),
            api_key: None,
        }
    }
}

/// Declarative security hooks.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct HooksConfig {
    /// Hooks executed before a tool call.
    pub pre_tool_use: Vec<HookRule>,
    /// Hooks executed after a tool call.
    pub post_tool_use: Vec<HookRule>,
}

/// One declarative hook rule.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HookRule {
    /// Stable rule identifier.
    pub rule_id: String,
    /// Tool name or glob pattern.
    pub matcher: String,
    /// How `matcher` is interpreted.
    #[serde(default)]
    pub matcher_kind: MatcherKind,
    /// Decision applied by the rule.
    pub decision: HookDecision,
    /// Optional human-readable reason.
    pub reason: Option<String>,
    /// Optional script timeout in milliseconds.
    pub timeout_ms: Option<u64>,
    /// Optional external script command.
    #[serde(default)]
    pub command: Option<String>,
    /// Arguments for the external script.
    #[serde(default)]
    pub args: Vec<String>,
}

/// How a hook matcher is interpreted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MatcherKind {
    /// Glob pattern matched against the tool name.
    #[default]
    Glob,
    /// Regular expression matched against the tool name.
    Regex,
}

/// Decision returned by a hook.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HookDecision {
    /// Allow the call.
    Allow,
    /// Deny the call.
    Deny,
    /// Ask the user for confirmation.
    Ask,
}

/// Root document of an `mcp.toml` file.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct McpConfigFile {
    /// MCP settings under the `[mcp]` table.
    #[serde(default)]
    pub mcp: McpConfig,
}

/// MCP configuration loaded from global and project-local `mcp.toml` files.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct McpConfig {
    /// Trust policy applied to every configured server.
    #[serde(default)]
    pub trust: McpTrustConfig,
    /// MCP servers keyed by stable id.
    #[serde(default)]
    pub servers: BTreeMap<String, McpServerConfig>,
    /// Server ids that came from the project-local file (filled by the loader).
    #[serde(skip)]
    pub project_servers: Vec<String>,
}

impl McpConfig {
    /// Validates server declarations and the trust policy.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError::InvalidField`] when a server declaration is
    /// incomplete or inconsistent.
    pub fn validate(&self) -> Result<(), ConfigError> {
        for origin in &self.trust.allowed_http_origins {
            if origin.trim().is_empty() {
                return Err(ConfigError::InvalidField {
                    field: "mcp.trust.allowed_http_origins",
                    message: "origins must not be empty".to_string(),
                });
            }
        }

        for (id, server) in &self.servers {
            server.validate(id)?;
        }
        Ok(())
    }
}

/// Trust policy for MCP servers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct McpTrustConfig {
    /// Whether local project MCP servers require an explicit trust record.
    pub trusted_only: bool,
    /// HTTP origins allowed for Streamable HTTP and SSE servers.
    pub allowed_http_origins: Vec<String>,
    /// Require a SHA-256 digest for project-local stdio servers.
    pub require_sha256_for_project_stdio: bool,
    /// Allowlist of server ids; empty means every configured server is allowed.
    pub allowed_server_ids: Vec<String>,
}

impl Default for McpTrustConfig {
    fn default() -> Self {
        Self {
            trusted_only: true,
            allowed_http_origins: Vec::new(),
            require_sha256_for_project_stdio: true,
            allowed_server_ids: Vec::new(),
        }
    }
}

/// Transport used by an MCP server.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum McpTransportKind {
    /// Local child process speaking JSON-RPC over stdin/stdout.
    #[default]
    Stdio,
    /// Single HTTP endpoint returning JSON or an SSE stream.
    StreamableHttp,
    /// Legacy HTTP+SSE transport with a GET event stream and a POST endpoint.
    Sse,
}

/// Sandbox profile for a local stdio MCP server.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum McpSandboxProfile {
    /// Deny all writes (default).
    #[default]
    ReadOnly,
    /// Allow writes inside the workspace.
    WorkspaceWrite,
    /// No sandbox wrapping.
    Unrestricted,
}

/// One MCP server declaration.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct McpServerConfig {
    /// Transport kind.
    pub transport: McpTransportKind,
    /// Executable for stdio servers.
    #[serde(default)]
    pub command: Option<String>,
    /// Arguments for stdio servers.
    #[serde(default)]
    pub args: Vec<String>,
    /// Explicit environment for stdio servers.
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// Endpoint for HTTP and SSE servers.
    #[serde(default)]
    pub url: Option<String>,
    /// HTTP headers; values may use the `env:VAR` prefix.
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    /// Optional SHA-256 digest of the stdio executable.
    #[serde(default)]
    pub sha256: Option<String>,
    /// Sandbox profile for stdio servers.
    #[serde(default)]
    pub sandbox_profile: McpSandboxProfile,
    /// Tools exposed by the server; empty means all.
    #[serde(default)]
    pub allowed_tools: Vec<String>,
    /// Tools that are never exposed.
    #[serde(default)]
    pub denied_tools: Vec<String>,
}

impl McpServerConfig {
    /// Validates that the declaration is complete for its transport.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError::InvalidField`] when a required field is missing or
    /// a field contradicts the selected transport.
    pub fn validate(&self, id: &str) -> Result<(), ConfigError> {
        if id.is_empty()
            || !id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            return Err(ConfigError::InvalidField {
                field: "mcp.servers.<id>",
                message: format!(
                    "server id must be non-empty and contain only [A-Za-z0-9_-], got `{id}`"
                ),
            });
        }

        if let Some(sha256) = &self.sha256
            && (sha256.len() != 64 || !sha256.chars().all(|c| c.is_ascii_hexdigit()))
        {
            return Err(ConfigError::InvalidField {
                field: "mcp.servers.<id>.sha256",
                message: format!("server `{id}` has a malformed SHA-256 digest"),
            });
        }

        for (name, value) in &self.headers {
            if name.trim().is_empty() || value.trim().is_empty() {
                return Err(ConfigError::InvalidField {
                    field: "mcp.servers.<id>.headers",
                    message: format!("server `{id}` has an empty header name or value"),
                });
            }
        }

        for tool in self.allowed_tools.iter().chain(self.denied_tools.iter()) {
            if tool.trim().is_empty() {
                return Err(ConfigError::InvalidField {
                    field: "mcp.servers.<id>.tools",
                    message: format!("server `{id}` has an empty tool name"),
                });
            }
        }

        match self.transport {
            McpTransportKind::Stdio => {
                if self.command.as_deref().is_none_or(str::is_empty) {
                    return Err(ConfigError::InvalidField {
                        field: "mcp.servers.<id>.command",
                        message: format!("stdio server `{id}` requires a command"),
                    });
                }
                if self.url.is_some() {
                    return Err(ConfigError::InvalidField {
                        field: "mcp.servers.<id>.url",
                        message: format!("stdio server `{id}` must not declare a url"),
                    });
                }
            }
            McpTransportKind::StreamableHttp | McpTransportKind::Sse => {
                let Some(url) = self.url.as_deref() else {
                    return Err(ConfigError::InvalidField {
                        field: "mcp.servers.<id>.url",
                        message: format!("server `{id}` requires a url"),
                    });
                };
                if !(url.starts_with("http://") || url.starts_with("https://")) {
                    return Err(ConfigError::InvalidField {
                        field: "mcp.servers.<id>.url",
                        message: format!("server `{id}` url must use http or https"),
                    });
                }
                if self.command.is_some() || self.sha256.is_some() {
                    return Err(ConfigError::InvalidField {
                        field: "mcp.servers.<id>.transport",
                        message: format!(
                            "http/sse server `{id}` must not declare command or sha256"
                        ),
                    });
                }
            }
        }

        Ok(())
    }
}

/// Default sensitive header names.
#[must_use]
pub fn default_redact_headers() -> Vec<String> {
    [
        "Authorization",
        "Proxy-Authorization",
        "X-Api-Key",
        "Api-Key",
        "X-Auth-Token",
        "Cookie",
        "Set-Cookie",
    ]
    .iter()
    .map(|header| (*header).to_string())
    .collect()
}

/// Whether a header name is considered an authorization header.
#[must_use]
pub fn is_authorization_header(name: &str) -> bool {
    const AUTH_HEADERS: &[&str] = &[
        "authorization",
        "proxy-authorization",
        "x-api-key",
        "api-key",
        "x-auth-token",
        "cookie",
        "set-cookie",
    ];
    let lower = name.trim().to_ascii_lowercase();
    AUTH_HEADERS.contains(&lower.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_has_safe_defaults() {
        let config = Config::default();
        assert_eq!(config.execution.mode, ExecutionMode::Normal);
        assert_eq!(config.execution.default_runtime, AgentRuntimeKind::Single);
        assert_eq!(config.agents_md_max_bytes, DEFAULT_AGENTS_MD_MAX_BYTES);
        assert!(!config.memory.vector.enabled);
        assert!(config.memory.compaction.enabled);
        config.validate().expect("default config is valid");
    }

    #[test]
    fn authorization_headers_are_detected_case_insensitively() {
        assert!(is_authorization_header("authorization"));
        assert!(is_authorization_header("X-API-KEY"));
        assert!(!is_authorization_header("X-Client-Name"));
    }

    #[test]
    fn invalid_trigger_ratio_is_rejected() {
        let mut config = Config::default();
        config.memory.compaction.trigger_ratio = 1.5;
        let error = config.validate().expect_err("ratio must be rejected");
        assert!(error.to_string().contains("trigger_ratio"));
    }
}

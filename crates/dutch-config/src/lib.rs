//! Configuration loading, Global/Local TOML merge and Project Trust for Dutch.
//!
//! The loader merges `~/.config/dutch/config.toml` with the project-local
//! `.dutch/config.toml`. Local configuration may refine safe settings but can
//! never weaken the security policy: it cannot enable `skip_permission`,
//! override the gateway base URL, add authorization headers or shadow global
//! deny hooks.

#![cfg_attr(test, allow(clippy::todo))]

mod error;
mod loader;
mod mcp;
mod model;
mod trust;

pub use error::ConfigError;
pub use loader::{ConfigLoader, ConfigPaths, DUTCH_PROJECT_DIR, LoadedConfig};
pub use mcp::{LoadedMcpConfig, McpConfigLoader};
pub use model::{
    CompactionConfig, CompactionStrategy, Config, CostClass, DEFAULT_AGENTS_MD_MAX_BYTES,
    DEFAULT_MAX_PARALLEL_SUBAGENTS, DEFAULT_MAX_RECURSION_DEPTH, DEFAULT_MAX_TURNS,
    DEFAULT_TOKEN_BUDGET, ExecutionConfig, GatewayConfig, GatewayProtocol, HookDecision, HookRule,
    HooksConfig, LanceDbConfig, MatcherKind, McpConfig, McpConfigFile, McpSandboxProfile,
    McpServerConfig, McpTransportKind, McpTrustConfig, MemoryConfig, ModelCatalogEntry,
    ProviderConfig, QdrantConfig, VectorBackend, VectorConfig,
};
pub use trust::{ProjectTrustState, TrustRegistry, TrustRegistryFile, TrustedProject};

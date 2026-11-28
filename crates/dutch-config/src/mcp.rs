//! Loading and merging of MCP configuration (`mcp.toml`).
//!
//! Global servers live in `~/.config/dutch/mcp.toml`. Project-local servers
//! live in `<repo>/.dutch/mcp.toml` and are only loaded after Project Trust.
//! A local file may add servers but can never override `[mcp.trust]` or shadow
//! a global server id.

use std::fs;
use std::path::{Path, PathBuf};

use crate::error::ConfigError;
use crate::loader::{ConfigPaths, MCP_CONFIG_FILE_NAME};
use crate::model::{McpConfig, McpConfigFile, McpTrustConfig};
use crate::trust::{ProjectTrustState, TrustRegistry};

/// Result of loading and merging MCP configuration.
#[derive(Debug, Clone, PartialEq)]
pub struct LoadedMcpConfig {
    /// Merged MCP configuration.
    pub config: McpConfig,
    /// Trust state of the project root.
    pub trust: ProjectTrustState,
    /// Global `mcp.toml`, if it existed.
    pub global_config_path: Option<PathBuf>,
    /// Project-local `mcp.toml`, if it existed.
    pub local_config_path: Option<PathBuf>,
    /// Whether the local file was merged (requires Project Trust).
    pub local_loaded: bool,
}

/// Loads global and project-local MCP configuration.
#[derive(Debug, Clone)]
pub struct McpConfigLoader {
    paths: ConfigPaths,
}

impl McpConfigLoader {
    /// Creates a loader for the given paths.
    #[must_use]
    pub fn new(paths: ConfigPaths) -> Self {
        Self { paths }
    }

    /// Configured paths.
    #[must_use]
    pub fn paths(&self) -> &ConfigPaths {
        &self.paths
    }

    /// Loads, policy-checks and merges MCP configuration.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError::Io`] for filesystem failures,
    /// [`ConfigError::Parse`] for malformed TOML, [`ConfigError::Policy`] when
    /// a local file is loaded without trust or tries to weaken the trust
    /// policy, and [`ConfigError::InvalidField`] for invalid server
    /// declarations.
    pub fn load(&self) -> Result<LoadedMcpConfig, ConfigError> {
        let global_path = self.paths.global_mcp_config_path();
        let global_file = load_mcp_file(&global_path)?;

        let local_path = self.paths.local_mcp_config_path();
        let project_root = match &self.paths.project_root {
            Some(root) => Some(canonicalize(root)?),
            None => None,
        };
        let trust_registry = TrustRegistry::load(&self.paths.trust_registry_path())?;
        let trust = match project_root.as_deref() {
            Some(root) if trust_registry.is_trusted(root) => ProjectTrustState::Trusted,
            _ => ProjectTrustState::Untrusted,
        };

        let local_file = match local_path.as_deref() {
            Some(path) if trust.is_trusted() => load_mcp_file(path)?,
            Some(path) if path.exists() => {
                return Err(ConfigError::Policy {
                    path: path.to_path_buf(),
                    message: "project-local mcp.toml requires Project Trust".to_string(),
                });
            }
            _ => None,
        };

        let mut config = global_file.map_or_else(McpConfig::default, |file| file.mcp);
        let mut local_loaded = false;
        if let Some(local) = local_file {
            let path = local_path
                .clone()
                .unwrap_or_else(|| PathBuf::from(MCP_CONFIG_FILE_NAME));
            if local.mcp.trust != McpTrustConfig::default() {
                return Err(ConfigError::Policy {
                    path,
                    message: "local mcp.toml must not override [mcp.trust]".to_string(),
                });
            }
            for (id, server) in local.mcp.servers {
                if config.servers.contains_key(&id) {
                    return Err(ConfigError::Policy {
                        path,
                        message: format!("local MCP server `{id}` cannot shadow a global server"),
                    });
                }
                config.project_servers.push(id.clone());
                config.servers.insert(id, server);
            }
            local_loaded = true;
        }
        config.validate()?;

        let local_config_path = local_path.filter(|path| path.exists());
        let global_config_path = global_path.exists().then_some(global_path);
        Ok(LoadedMcpConfig {
            config,
            trust,
            global_config_path,
            local_config_path,
            local_loaded,
        })
    }
}

fn load_mcp_file(path: &Path) -> Result<Option<McpConfigFile>, ConfigError> {
    if !path.exists() {
        return Ok(None);
    }
    let text = fs::read_to_string(path).map_err(|source| ConfigError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    let file: McpConfigFile = toml::from_str(&text).map_err(|source| ConfigError::Parse {
        path: path.to_path_buf(),
        source,
    })?;
    Ok(Some(file))
}

fn canonicalize(path: &Path) -> Result<PathBuf, ConfigError> {
    fs::canonicalize(path).map_err(|source| ConfigError::Io {
        path: path.to_path_buf(),
        source,
    })
}

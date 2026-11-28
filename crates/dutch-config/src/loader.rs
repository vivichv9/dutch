use std::fs;
use std::path::{Path, PathBuf};

use dutch_protocol::ExecutionMode;
use toml::Value;
use toml::map::Map;

use crate::ConfigError;
use crate::model::{Config, HookDecision, HooksConfig, is_authorization_header};
use crate::trust::{ProjectTrustState, TrustRegistry};

/// Name of the main configuration file.
pub const CONFIG_FILE_NAME: &str = "config.toml";

/// Name of the trusted projects registry.
pub const TRUST_REGISTRY_FILE_NAME: &str = "trusted_projects.toml";

/// Name of the MCP configuration file.
pub const MCP_CONFIG_FILE_NAME: &str = "mcp.toml";

/// Name of the project-local Dutch directory.
pub const DUTCH_PROJECT_DIR: &str = ".dutch";

/// Filesystem locations used by the loader.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigPaths {
    /// Global configuration directory, normally `~/.config/dutch`.
    pub global_dir: PathBuf,
    /// Canonical project root, if a project was discovered or provided.
    pub project_root: Option<PathBuf>,
}

impl ConfigPaths {
    /// Discovers the global directory and project root from the environment.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError::HomeDirNotFound`] when the home directory cannot
    /// be determined, or [`ConfigError::Io`] when the current directory or a
    /// project root cannot be canonicalized.
    pub fn discover() -> Result<Self, ConfigError> {
        let cwd = std::env::current_dir().map_err(|source| ConfigError::Io {
            path: PathBuf::from("."),
            source,
        })?;
        let project_root = discover_project_root(&cwd)?;
        Ok(Self {
            global_dir: default_global_dir()?,
            project_root,
        })
    }

    /// Creates paths with only a global directory.
    #[must_use]
    pub fn with_global_dir(global_dir: impl Into<PathBuf>) -> Self {
        Self {
            global_dir: global_dir.into(),
            project_root: None,
        }
    }

    /// Creates paths with an explicit global directory and project root.
    #[must_use]
    pub fn with_project_root(
        global_dir: impl Into<PathBuf>,
        project_root: impl Into<PathBuf>,
    ) -> Self {
        Self {
            global_dir: global_dir.into(),
            project_root: Some(project_root.into()),
        }
    }

    /// Global config path.
    #[must_use]
    pub fn global_config_path(&self) -> PathBuf {
        self.global_dir.join(CONFIG_FILE_NAME)
    }

    /// Trust registry path.
    #[must_use]
    pub fn trust_registry_path(&self) -> PathBuf {
        self.global_dir.join(TRUST_REGISTRY_FILE_NAME)
    }

    /// Project-local config path, if a project root is known.
    #[must_use]
    pub fn local_config_path(&self) -> Option<PathBuf> {
        self.project_root
            .as_ref()
            .map(|root| root.join(DUTCH_PROJECT_DIR).join(CONFIG_FILE_NAME))
    }

    /// Global MCP configuration path.
    #[must_use]
    pub fn global_mcp_config_path(&self) -> PathBuf {
        self.global_dir.join(MCP_CONFIG_FILE_NAME)
    }

    /// Project-local MCP configuration path, if a project root is known.
    #[must_use]
    pub fn local_mcp_config_path(&self) -> Option<PathBuf> {
        self.project_root
            .as_ref()
            .map(|root| root.join(DUTCH_PROJECT_DIR).join(MCP_CONFIG_FILE_NAME))
    }
}

/// Result of loading and merging configuration.
#[derive(Debug, Clone, PartialEq)]
pub struct LoadedConfig {
    /// Merged configuration.
    pub config: Config,
    /// Trust state of the project root.
    pub trust: ProjectTrustState,
    /// Global config directory.
    pub global_dir: PathBuf,
    /// Canonical project root, if known.
    pub project_root: Option<PathBuf>,
    /// Global config file, if it existed.
    pub global_config_path: Option<PathBuf>,
    /// Project-local config file, if it existed.
    pub local_config_path: Option<PathBuf>,
    /// Trust registry path (even if the file does not exist).
    pub trust_registry_path: PathBuf,
}

/// Loads global and project-local TOML configuration.
#[derive(Debug, Clone)]
pub struct ConfigLoader {
    paths: ConfigPaths,
}

impl ConfigLoader {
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

    /// Loads, policy-checks and merges configuration.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError::Io`] for filesystem failures, [`ConfigError::Parse`]
    /// for malformed TOML, [`ConfigError::Policy`] when the local config tries to
    /// weaken security, and [`ConfigError::InvalidField`] for semantic errors.
    pub fn load(&self) -> Result<LoadedConfig, ConfigError> {
        let global_path = self.paths.global_config_path();
        let global_value = load_table(&global_path)?;

        let local_path = self.paths.local_config_path();
        let local_value = match &local_path {
            Some(path) => load_table(path)?,
            None => None,
        };

        let project_root = match &self.paths.project_root {
            Some(root) => Some(canonicalize(root)?),
            None => None,
        };

        let trust_registry = TrustRegistry::load(&self.paths.trust_registry_path())?;
        let trust = match project_root.as_deref() {
            Some(root) if trust_registry.is_trusted(root) => ProjectTrustState::Trusted,
            _ => ProjectTrustState::Untrusted,
        };

        let mut merged = match global_value {
            Some(Value::Table(table)) => table,
            Some(_) => {
                return Err(ConfigError::InvalidValue {
                    path: global_path,
                    message: "configuration root must be a table".to_string(),
                });
            }
            None => Map::new(),
        };

        let parse_path = local_path
            .clone()
            .filter(|path| path.exists())
            .unwrap_or_else(|| self.paths.global_config_path());

        if let Some(local) = local_value {
            let Value::Table(local_table) = local else {
                return Err(ConfigError::InvalidValue {
                    path: parse_path,
                    message: "configuration root must be a table".to_string(),
                });
            };
            let mut local_value = Value::Table(local_table);
            enforce_local_policy(
                &mut local_value,
                &Value::Table(merged.clone()),
                trust,
                &parse_path,
            )?;
            if let Value::Table(local_table) = local_value {
                merge_tables(&mut merged, local_table);
            }
        }

        let config: Config =
            Value::Table(merged)
                .try_into()
                .map_err(|source| ConfigError::Parse {
                    path: parse_path,
                    source,
                })?;
        config.validate()?;

        let local_config_path = local_path.filter(|path| path.exists());
        let global_config_path = global_path.exists().then_some(global_path);

        Ok(LoadedConfig {
            config,
            trust,
            global_dir: self.paths.global_dir.clone(),
            project_root,
            global_config_path,
            local_config_path,
            trust_registry_path: self.paths.trust_registry_path(),
        })
    }
}

fn default_global_dir() -> Result<PathBuf, ConfigError> {
    if let Some(dir) = std::env::var_os("DUTCH_CONFIG_HOME") {
        return Ok(PathBuf::from(dir));
    }
    let user_dirs = directories::UserDirs::new().ok_or(ConfigError::HomeDirNotFound)?;
    Ok(user_dirs.home_dir().join(".config").join("dutch"))
}

fn discover_project_root(cwd: &Path) -> Result<Option<PathBuf>, ConfigError> {
    for ancestor in cwd.ancestors() {
        if ancestor.join(".git").exists() || ancestor.join(DUTCH_PROJECT_DIR).is_dir() {
            return canonicalize(ancestor).map(Some);
        }
    }
    Ok(None)
}

fn canonicalize(path: &Path) -> Result<PathBuf, ConfigError> {
    fs::canonicalize(path).map_err(|source| ConfigError::Io {
        path: path.to_path_buf(),
        source,
    })
}

fn load_table(path: &Path) -> Result<Option<Value>, ConfigError> {
    if !path.exists() {
        return Ok(None);
    }
    let text = fs::read_to_string(path).map_err(|source| ConfigError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    let value: Value = toml::from_str(&text).map_err(|source| ConfigError::Parse {
        path: path.to_path_buf(),
        source,
    })?;
    if !value.is_table() {
        return Err(ConfigError::InvalidValue {
            path: path.to_path_buf(),
            message: "configuration root must be a table".to_string(),
        });
    }
    Ok(Some(value))
}

fn enforce_local_policy(
    local: &mut Value,
    global: &Value,
    trust: ProjectTrustState,
    path: &Path,
) -> Result<(), ConfigError> {
    let Some(local_table) = local.as_table_mut() else {
        return Err(ConfigError::InvalidValue {
            path: path.to_path_buf(),
            message: "configuration root must be a table".to_string(),
        });
    };

    let local_mode = local_table
        .get("execution")
        .and_then(Value::as_table)
        .and_then(|table| table.get("mode"))
        .and_then(Value::as_str);
    if local_mode == Some(ExecutionMode::SkipPermission.as_str()) {
        return Err(policy(
            path,
            "execution.mode = \"skip_permission\" cannot be set in a project config",
        ));
    }

    if let Some(gateway) = local_table.get("gateway").and_then(Value::as_table) {
        if gateway.contains_key("base_url") {
            return Err(policy(
                path,
                "gateway.base_url cannot be overridden in a project config",
            ));
        }
        if gateway.contains_key("redact_headers") {
            return Err(policy(
                path,
                "gateway.redact_headers cannot be overridden in a project config",
            ));
        }

        check_auth_headers(path, "gateway.headers", gateway.get("headers"))?;

        if let Some(providers) = gateway.get("providers").and_then(Value::as_table) {
            for (provider_name, provider) in providers {
                if let Some(headers) = provider.get("headers") {
                    check_auth_headers(
                        path,
                        &format!("gateway.providers.{provider_name}.headers"),
                        Some(headers),
                    )?;
                }
            }
        }

        if let Some(model_headers) = gateway.get("model_headers").and_then(Value::as_table) {
            for (model_id, headers) in model_headers {
                check_auth_headers(
                    path,
                    &format!("gateway.model_headers.{model_id}"),
                    Some(headers),
                )?;
            }
        }
    }

    if let Some(hooks) = local_table.get("hooks").cloned() {
        if trust.is_trusted() {
            enforce_hook_policy(path, global, &hooks)?;
        } else {
            local_table.remove("hooks");
        }
    }

    Ok(())
}

fn check_auth_headers(path: &Path, label: &str, value: Option<&Value>) -> Result<(), ConfigError> {
    let Some(value) = value else {
        return Ok(());
    };
    let Some(table) = value.as_table() else {
        return Err(ConfigError::InvalidValue {
            path: path.to_path_buf(),
            message: format!("{label} must be a table"),
        });
    };

    for (name, value) in table {
        if name.contains('\r') || name.contains('\n') {
            return Err(policy(
                path,
                &format!("{label} contains a header name with CR/LF characters"),
            ));
        }
        if is_authorization_header(name) {
            return Err(policy(
                path,
                &format!(
                    "{label}.{name} is an authorization header and cannot be set in a project config"
                ),
            ));
        }
        if let Some(text) = value.as_str()
            && (text.contains('\r') || text.contains('\n'))
        {
            return Err(policy(
                path,
                &format!("{label}.{name} contains a CR/LF character"),
            ));
        }
    }
    Ok(())
}

fn enforce_hook_policy(
    path: &Path,
    global: &Value,
    local_hooks: &Value,
) -> Result<(), ConfigError> {
    let local: HooksConfig =
        local_hooks
            .clone()
            .try_into()
            .map_err(|source| ConfigError::Parse {
                path: path.to_path_buf(),
                source,
            })?;
    let global: HooksConfig = global
        .as_table()
        .and_then(|table| table.get("hooks"))
        .map(|hooks| hooks.clone().try_into())
        .transpose()
        .map_err(|source| ConfigError::Parse {
            path: path.to_path_buf(),
            source,
        })?
        .unwrap_or_default();

    for (phase, local_rules, global_rules) in [
        ("pre_tool_use", &local.pre_tool_use, &global.pre_tool_use),
        ("post_tool_use", &local.post_tool_use, &global.post_tool_use),
    ] {
        for local_rule in local_rules {
            if global_rules
                .iter()
                .any(|global_rule| global_rule.rule_id == local_rule.rule_id)
            {
                return Err(policy(
                    path,
                    &format!(
                        "hooks.{phase}.rule_id '{}' cannot override a global hook",
                        local_rule.rule_id
                    ),
                ));
            }

            if local_rule.decision != HookDecision::Deny
                && global_rules.iter().any(|global_rule| {
                    global_rule.matcher == local_rule.matcher
                        && global_rule.decision == HookDecision::Deny
                })
            {
                return Err(policy(
                    path,
                    &format!(
                        "hooks.{phase}.rule_id '{}' cannot weaken a global deny hook",
                        local_rule.rule_id
                    ),
                ));
            }
        }
    }
    Ok(())
}

fn merge_tables(global: &mut Map<String, Value>, local: Map<String, Value>) {
    for (key, local_value) in local {
        match global.get_mut(&key) {
            Some(Value::Table(global_table)) => {
                if let Value::Table(local_table) = local_value {
                    merge_tables(global_table, local_table);
                } else {
                    global.insert(key, local_value);
                }
            }
            Some(Value::Array(global_array)) => {
                if let Value::Array(local_array) = local_value {
                    let both_are_table_arrays = global_array.iter().all(Value::is_table)
                        && local_array.iter().all(Value::is_table);
                    if both_are_table_arrays {
                        global_array.extend(local_array);
                    } else {
                        *global_array = local_array;
                    }
                } else {
                    global.insert(key, local_value);
                }
            }
            _ => {
                global.insert(key, local_value);
            }
        }
    }
}

fn policy(path: &Path, message: &str) -> ConfigError {
    ConfigError::Policy {
        path: path.to_path_buf(),
        message: message.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merge_tables_overrides_scalars_and_merges_nested_tables() {
        let mut global: Map<String, Value> =
            toml::from_str::<Value>("[a]\nx = 1\ny = 2\n[b]\nz = \"old\"\n")
                .expect("global table")
                .as_table()
                .cloned()
                .expect("table");
        let local: Map<String, Value> = toml::from_str::<Value>("[a]\nx = 10\n[c]\nk = true\n")
            .expect("local table")
            .as_table()
            .cloned()
            .expect("table");

        merge_tables(&mut global, local);

        assert_eq!(global["a"]["x"].as_integer(), Some(10));
        assert_eq!(global["a"]["y"].as_integer(), Some(2));
        assert_eq!(global["b"]["z"].as_str(), Some("old"));
        assert_eq!(global["c"]["k"].as_bool(), Some(true));
    }
}

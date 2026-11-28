use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::ConfigError;

/// Trust state of the current project directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectTrustState {
    /// The canonical project path is listed in the trust registry.
    Trusted,
    /// The project is not listed; local skills, MCP servers and hooks stay off.
    Untrusted,
}

impl ProjectTrustState {
    /// Whether this state is `Trusted`.
    #[must_use]
    pub const fn is_trusted(self) -> bool {
        matches!(self, Self::Trusted)
    }
}

/// One trusted project path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrustedProject {
    /// Absolute path to the project root.
    pub path: PathBuf,
}

/// On-disk trust registry format.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrustRegistryFile {
    /// Registry format version; currently `1`.
    pub version: u32,
    /// Trusted project paths.
    #[serde(default)]
    pub projects: Vec<TrustedProject>,
}

/// Canonicalized set of trusted project directories.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TrustRegistry {
    paths: Vec<PathBuf>,
}

impl TrustRegistry {
    /// Loads the registry from disk. A missing file means an empty registry.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError::Io`] if the file cannot be read, [`ConfigError::Parse`]
    /// if it is malformed, or [`ConfigError::InvalidValue`] if the version is
    /// unsupported or a path is not absolute.
    pub fn load(path: &Path) -> Result<Self, ConfigError> {
        if !path.exists() {
            return Ok(Self::default());
        }

        let text = fs::read_to_string(path).map_err(|source| ConfigError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        let file: TrustRegistryFile =
            toml::from_str(&text).map_err(|source| ConfigError::Parse {
                path: path.to_path_buf(),
                source,
            })?;

        if file.version != 1 {
            return Err(ConfigError::InvalidValue {
                path: path.to_path_buf(),
                message: format!(
                    "unsupported trusted_projects version {} (expected 1)",
                    file.version
                ),
            });
        }

        let mut paths = Vec::with_capacity(file.projects.len());
        for project in file.projects {
            if !project.path.is_absolute() {
                return Err(ConfigError::InvalidValue {
                    path: path.to_path_buf(),
                    message: format!(
                        "trusted project path must be absolute: {}",
                        project.path.display()
                    ),
                });
            }

            let canonical = fs::canonicalize(&project.path).map_err(|source| ConfigError::Io {
                path: project.path.clone(),
                source,
            })?;
            paths.push(canonical);
        }

        Ok(Self { paths })
    }

    /// Whether the canonical project root is trusted.
    #[must_use]
    pub fn is_trusted(&self, project_root: &Path) -> bool {
        let Ok(canonical) = fs::canonicalize(project_root) else {
            return false;
        };
        self.paths.iter().any(|path| path == &canonical)
    }

    /// Canonical trusted paths.
    #[must_use]
    pub fn paths(&self) -> &[PathBuf] {
        &self.paths
    }

    /// Adds a canonical project path to the registry.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError::Io`] when the path cannot be canonicalized.
    pub fn add(&mut self, project_root: &Path) -> Result<bool, ConfigError> {
        let canonical = fs::canonicalize(project_root).map_err(|source| ConfigError::Io {
            path: project_root.to_path_buf(),
            source,
        })?;
        if self.paths.contains(&canonical) {
            return Ok(false);
        }
        self.paths.push(canonical);
        Ok(true)
    }

    /// Persists the registry as TOML.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError::Io`] when the file cannot be written and
    /// [`ConfigError::InvalidValue`] when serialization fails.
    pub fn save(&self, path: &Path) -> Result<(), ConfigError> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|source| ConfigError::Io {
                path: parent.to_path_buf(),
                source,
            })?;
        }
        let file = TrustRegistryFile {
            version: 1,
            projects: self
                .paths
                .iter()
                .map(|path| TrustedProject { path: path.clone() })
                .collect(),
        };
        let text = toml::to_string_pretty(&file).map_err(|error| ConfigError::InvalidValue {
            path: path.to_path_buf(),
            message: error.to_string(),
        })?;
        fs::write(path, text).map_err(|source| ConfigError::Io {
            path: path.to_path_buf(),
            source,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn missing_registry_is_empty() {
        let temp = TempDir::new().expect("temp dir");
        let registry = TrustRegistry::load(&temp.path().join("missing.toml"))
            .expect("missing registry is empty");
        assert!(registry.paths().is_empty());
    }

    #[test]
    fn unsupported_version_is_rejected() {
        let temp = TempDir::new().expect("temp dir");
        let path = temp.path().join("trusted_projects.toml");
        std::fs::write(&path, "version = 2\n").expect("write registry");
        let error = TrustRegistry::load(&path).expect_err("version must be rejected");
        assert!(error.to_string().contains("version"));
    }

    #[test]
    fn relative_path_is_rejected() {
        let temp = TempDir::new().expect("temp dir");
        let path = temp.path().join("trusted_projects.toml");
        std::fs::write(
            &path,
            "version = 1\n\n[[projects]]\npath = \"relative/repo\"\n",
        )
        .expect("write registry");
        let error = TrustRegistry::load(&path).expect_err("relative path must be rejected");
        assert!(error.to_string().contains("absolute"));
    }
}

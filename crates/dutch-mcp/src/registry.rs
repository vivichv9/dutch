//! Trusted MCP registry: validation of server declarations and hub wiring.

use std::fs;
use std::io::Read;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use dutch_config::{McpConfig, McpTransportKind, McpTrustConfig, ProjectTrustState};
use dutch_sandbox::SandboxBackend;
use http::{HeaderMap, HeaderName, HeaderValue};
use sha2::{Digest, Sha256};
use url::{Host, Url};

use crate::client::{McpClient, McpTool};
use crate::command::resolve_command;
use crate::error::McpError;
use crate::sse::SseTransport;
use crate::stdio::StdioTransport;
use crate::streamable_http::StreamableHttpTransport;
use crate::transport::McpTransport;

/// Origin of a configured MCP server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpSource {
    /// Declared in the global `mcp.toml`.
    Global,
    /// Declared in the project-local `.dutch/mcp.toml`.
    Project,
}

impl McpSource {
    /// Stable label used in audit records.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Global => "global",
            Self::Project => "project",
        }
    }
}

/// One validated server declaration.
#[derive(Debug, Clone, PartialEq)]
pub struct RegistryEntry {
    /// Stable server id.
    pub id: String,
    /// Server configuration.
    pub config: dutch_config::McpServerConfig,
    /// Where the declaration came from.
    pub source: McpSource,
}

/// Policy applied to every configured MCP server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrustedMcpPolicy {
    /// Whether project-local servers require Project Trust.
    pub trusted_only: bool,
    /// Allowed HTTP origins for Streamable HTTP and SSE servers.
    pub allowed_http_origins: Vec<String>,
    /// Require SHA-256 for project stdio servers.
    pub require_sha256_for_project_stdio: bool,
    /// Server id allowlist; empty means all.
    pub allowed_server_ids: Vec<String>,
}

impl From<&McpTrustConfig> for TrustedMcpPolicy {
    fn from(trust: &McpTrustConfig) -> Self {
        Self {
            trusted_only: trust.trusted_only,
            allowed_http_origins: trust.allowed_http_origins.clone(),
            require_sha256_for_project_stdio: trust.require_sha256_for_project_stdio,
            allowed_server_ids: trust.allowed_server_ids.clone(),
        }
    }
}

impl TrustedMcpPolicy {
    fn validate(
        &self,
        entry: &RegistryEntry,
        trust: ProjectTrustState,
        workspace_root: &Path,
    ) -> Result<(), McpError> {
        if entry.source == McpSource::Project && self.trusted_only && !trust.is_trusted() {
            return Err(McpError::TrustRequired {
                server_id: entry.id.clone(),
            });
        }

        if !self.allowed_server_ids.is_empty()
            && !self.allowed_server_ids.iter().any(|id| id == &entry.id)
        {
            return Err(McpError::NotAllowed {
                server_id: entry.id.clone(),
                reason: "server id is not in the allowlist".to_string(),
            });
        }

        match entry.config.transport {
            McpTransportKind::Stdio => self.validate_stdio(entry, workspace_root),
            McpTransportKind::StreamableHttp | McpTransportKind::Sse => self.validate_http(entry),
        }
    }

    fn validate_stdio(&self, entry: &RegistryEntry, workspace_root: &Path) -> Result<(), McpError> {
        let command = entry.config.command.as_deref().unwrap_or_default();
        let path =
            resolve_command(command, workspace_root).ok_or_else(|| McpError::InvalidServer {
                server_id: entry.id.clone(),
                reason: format!("command `{command}` was not found or is not a regular file"),
            })?;

        match entry.config.sha256.as_deref() {
            Some(expected) => {
                let actual = sha256_file(&path, &entry.id)?;
                if !actual.eq_ignore_ascii_case(expected) {
                    return Err(McpError::Sha256Mismatch {
                        server_id: entry.id.clone(),
                        expected: expected.to_string(),
                        actual,
                    });
                }
            }
            None if entry.source == McpSource::Project && self.require_sha256_for_project_stdio => {
                return Err(McpError::Sha256Required {
                    server_id: entry.id.clone(),
                });
            }
            None => {}
        }
        Ok(())
    }

    fn validate_http(&self, entry: &RegistryEntry) -> Result<(), McpError> {
        let url = parse_url(entry)?;
        let origin = url.origin().ascii_serialization();
        let allowed = self.allowed_http_origins.iter().any(|allowed| {
            origin_of(allowed).is_some_and(|allowed_origin| allowed_origin == origin)
        });
        if !allowed {
            return Err(McpError::OriginNotAllowed {
                server_id: entry.id.clone(),
                origin,
            });
        }

        if url.scheme() == "http" && !is_loopback(&url) {
            return Err(McpError::InsecureOrigin {
                server_id: entry.id.clone(),
                origin: url.origin().ascii_serialization(),
            });
        }

        for value in entry.config.headers.values() {
            if let Some(name) = value.strip_prefix("env:")
                && std::env::var(name).is_err()
            {
                return Err(McpError::EnvVarMissing {
                    server_id: entry.id.clone(),
                    name: name.to_string(),
                });
            }
        }
        Ok(())
    }
}

/// Validated set of MCP servers.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct McpRegistry {
    entries: Vec<RegistryEntry>,
}

impl McpRegistry {
    /// Validates a merged MCP configuration against the trust policy.
    ///
    /// # Errors
    ///
    /// Returns an error when a server violates the trust, origin, SHA-256 or
    /// environment policy. All checks are fail-closed and run before any
    /// server is spawned.
    pub fn from_config(
        config: &McpConfig,
        trust: ProjectTrustState,
        workspace_root: &Path,
    ) -> Result<Self, McpError> {
        config.validate()?;
        let policy = TrustedMcpPolicy::from(&config.trust);

        let mut entries = Vec::with_capacity(config.servers.len());
        for (id, server) in &config.servers {
            let source = if config.project_servers.iter().any(|local| local == id) {
                McpSource::Project
            } else {
                McpSource::Global
            };
            let entry = RegistryEntry {
                id: id.clone(),
                config: server.clone(),
                source,
            };
            policy.validate(&entry, trust, workspace_root)?;
            entries.push(entry);
        }
        Ok(Self { entries })
    }

    /// Validated entries.
    #[must_use]
    pub fn entries(&self) -> &[RegistryEntry] {
        &self.entries
    }
}

/// One connected MCP server.
#[derive(Clone)]
pub struct McpServer {
    /// Stable server id.
    pub id: String,
    /// Declaration origin.
    pub source: McpSource,
    /// Connected client.
    pub client: Arc<McpClient>,
}

impl std::fmt::Debug for McpServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("McpServer")
            .field("id", &self.id)
            .field("source", &self.source)
            .finish_non_exhaustive()
    }
}

/// A tool bound to a connected server.
#[derive(Debug, Clone)]
pub struct McpToolBinding {
    /// Server id.
    pub server_id: String,
    /// Declaration origin.
    pub source: McpSource,
    /// Tool metadata.
    pub tool: McpTool,
    /// Client used to invoke the tool.
    pub client: Arc<McpClient>,
}

impl McpToolBinding {
    /// Fully-qualified tool name used in the registry.
    #[must_use]
    pub fn qualified_name(&self) -> String {
        mcp_tool_name(&self.server_id, &self.tool.name)
    }
}

/// Builds the `mcp__<server_id>__<tool_name>` registry name.
#[must_use]
pub fn mcp_tool_name(server_id: &str, tool_name: &str) -> String {
    format!("mcp__{server_id}__{tool_name}")
}

/// Connected MCP servers.
#[derive(Debug)]
pub struct McpHub {
    servers: Vec<McpServer>,
}

impl McpHub {
    /// Connects and initializes every validated server.
    ///
    /// # Errors
    ///
    /// Returns an error when a transport cannot be created or the handshake
    /// fails.
    pub async fn connect(
        registry: McpRegistry,
        workspace_root: &Path,
        sandbox: Arc<dyn SandboxBackend>,
        timeout: Duration,
    ) -> Result<Self, McpError> {
        let mut servers = Vec::with_capacity(registry.entries.len());
        for entry in registry.entries {
            let transport: Arc<dyn McpTransport> = match entry.config.transport {
                McpTransportKind::Stdio => Arc::new(StdioTransport::spawn(
                    &entry.id,
                    &entry.config,
                    workspace_root,
                    &sandbox,
                    timeout,
                )?),
                McpTransportKind::StreamableHttp => {
                    let (url, headers) = http_endpoint(&entry)?;
                    Arc::new(StreamableHttpTransport::new(
                        &entry.id, url, headers, timeout,
                    )?)
                }
                McpTransportKind::Sse => {
                    let (url, headers) = http_endpoint(&entry)?;
                    Arc::new(SseTransport::new(
                        &entry.id,
                        &url,
                        headers,
                        timeout,
                        Duration::from_millis(250),
                    )?)
                }
            };

            let client = Arc::new(McpClient::new(
                entry.id.clone(),
                transport,
                entry.config.allowed_tools.clone(),
                entry.config.denied_tools.clone(),
            ));
            client.initialize().await?;
            servers.push(McpServer {
                id: entry.id,
                source: entry.source,
                client,
            });
        }
        Ok(Self { servers })
    }

    /// Discovers tools from every connected server, applying tool filters.
    ///
    /// # Errors
    ///
    /// Returns an error when a server fails to list its tools.
    pub async fn discover_tools(&self) -> Result<Vec<McpToolBinding>, McpError> {
        let mut bindings = Vec::new();
        for server in &self.servers {
            for tool in server.client.list_tools().await? {
                if server.client.check_tool_allowed(&tool.name).is_err() {
                    continue;
                }
                bindings.push(McpToolBinding {
                    server_id: server.id.clone(),
                    source: server.source,
                    tool,
                    client: Arc::clone(&server.client),
                });
            }
        }
        Ok(bindings)
    }

    /// Connected servers.
    #[must_use]
    pub fn servers(&self) -> &[McpServer] {
        &self.servers
    }

    /// Closes every server transport.
    ///
    /// # Errors
    ///
    /// Returns the first shutdown error.
    pub async fn close(&self) -> Result<(), McpError> {
        for server in &self.servers {
            server.client.close().await?;
        }
        Ok(())
    }
}

fn parse_url(entry: &RegistryEntry) -> Result<Url, McpError> {
    Url::parse(entry.config.url.as_deref().unwrap_or_default()).map_err(|error| {
        McpError::InvalidServer {
            server_id: entry.id.clone(),
            reason: format!("invalid url: {error}"),
        }
    })
}

fn origin_of(value: &str) -> Option<String> {
    Url::parse(value.trim())
        .ok()
        .map(|url| url.origin().ascii_serialization())
}

fn is_loopback(url: &Url) -> bool {
    match url.host() {
        Some(Host::Domain(domain)) => domain.eq_ignore_ascii_case("localhost"),
        Some(Host::Ipv4(address)) => address.is_loopback(),
        Some(Host::Ipv6(address)) => address.is_loopback(),
        None => false,
    }
}

fn http_endpoint(entry: &RegistryEntry) -> Result<(Url, HeaderMap), McpError> {
    let url = parse_url(entry)?;
    let mut headers = HeaderMap::new();
    for (name, value) in &entry.config.headers {
        let resolved = resolve_env_value(entry, value)?;
        let header_name =
            HeaderName::from_bytes(name.as_bytes()).map_err(|error| McpError::InvalidServer {
                server_id: entry.id.clone(),
                reason: format!("invalid header name `{name}`: {error}"),
            })?;
        let header_value =
            HeaderValue::from_str(&resolved).map_err(|error| McpError::InvalidServer {
                server_id: entry.id.clone(),
                reason: format!("invalid header value for `{name}`: {error}"),
            })?;
        headers.insert(header_name, header_value);
    }
    Ok((url, headers))
}

fn resolve_env_value(entry: &RegistryEntry, value: &str) -> Result<String, McpError> {
    match value.strip_prefix("env:") {
        Some(name) => std::env::var(name).map_err(|_| McpError::EnvVarMissing {
            server_id: entry.id.clone(),
            name: name.to_string(),
        }),
        None => Ok(value.to_string()),
    }
}

fn sha256_file(path: &Path, server_id: &str) -> Result<String, McpError> {
    let file = fs::File::open(path).map_err(|source| McpError::Io {
        server_id: server_id.to_string(),
        source,
    })?;
    let mut reader = std::io::BufReader::new(file);
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 8192];
    loop {
        let read = reader.read(&mut buffer).map_err(|source| McpError::Io {
            server_id: server_id.to_string(),
            source,
        })?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hex::encode(hasher.finalize()))
}

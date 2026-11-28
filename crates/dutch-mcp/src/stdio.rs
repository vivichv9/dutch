//! stdio MCP transport: a sandboxed child process speaking newline-delimited
//! JSON-RPC over stdin/stdout.

use std::path::Path;
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use dutch_config::{McpSandboxProfile, McpServerConfig, McpTransportKind};
use dutch_protocol::{JsonRpcRequest, JsonRpcResponse};
use dutch_sandbox::{SandboxBackend, SandboxProfile};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::sync::Mutex;

use crate::McpError;
use crate::command::resolve_command;
use crate::rpc::response_from_line;
use crate::transport::McpTransport;

/// stdio transport backed by a child process.
#[derive(Debug)]
pub struct StdioTransport {
    server_id: String,
    io_lock: Mutex<()>,
    stdin: Mutex<Option<ChildStdin>>,
    stdout: Mutex<Option<BufReader<ChildStdout>>>,
    child: Mutex<Option<Child>>,
    broken: AtomicBool,
    timeout: Duration,
}

impl StdioTransport {
    /// Spawns the MCP server process inside the configured sandbox.
    ///
    /// The environment is cleared and replaced with a minimal allowlist
    /// (`PATH`, `HOME`, `TMPDIR`, `LANG`) plus the server's explicit `env`.
    ///
    /// # Errors
    ///
    /// Returns an error when the command cannot be resolved, the sandbox
    /// profile cannot be generated, or the process cannot be spawned.
    pub fn spawn(
        server_id: &str,
        server: &McpServerConfig,
        workspace_root: &Path,
        sandbox: &Arc<dyn SandboxBackend>,
        timeout: Duration,
    ) -> Result<Self, McpError> {
        if server.transport != McpTransportKind::Stdio {
            return Err(McpError::InvalidServer {
                server_id: server_id.to_string(),
                reason: format!("expected stdio transport, got {:?}", server.transport),
            });
        }

        let configured = server.command.as_deref().unwrap_or_default();
        let command_path =
            resolve_command(configured, workspace_root).ok_or_else(|| McpError::InvalidServer {
                server_id: server_id.to_string(),
                reason: format!("command `{configured}` was not found or is not a regular file"),
            })?;

        let wrapped = sandbox.wrap_command(
            map_profile(server.sandbox_profile),
            workspace_root,
            &command_path.display().to_string(),
            &server.args,
        )?;

        let mut command = Command::new(&wrapped.program);
        command
            .args(&wrapped.args)
            .current_dir(workspace_root)
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        apply_base_env(&mut command);
        for (key, value) in &server.env {
            command.env(key, value);
        }

        let server_id = server_id.to_string();
        let mut child = command.spawn().map_err(|source| McpError::Io {
            server_id: server_id.clone(),
            source,
        })?;
        let stdin = child.stdin.take().ok_or_else(|| McpError::Transport {
            server_id: server_id.clone(),
            message: "child stdin was not captured".to_string(),
        })?;
        let stdout = child.stdout.take().ok_or_else(|| McpError::Transport {
            server_id: server_id.clone(),
            message: "child stdout was not captured".to_string(),
        })?;

        Ok(Self {
            server_id,
            io_lock: Mutex::new(()),
            stdin: Mutex::new(Some(stdin)),
            stdout: Mutex::new(Some(BufReader::new(stdout))),
            child: Mutex::new(Some(child)),
            broken: AtomicBool::new(false),
            timeout,
        })
    }

    /// Whether the transport is still usable.
    #[must_use]
    pub fn is_broken(&self) -> bool {
        self.broken.load(Ordering::SeqCst)
    }

    fn ensure_usable(&self) -> Result<(), McpError> {
        if self.broken.load(Ordering::SeqCst) {
            return Err(self.disconnected());
        }
        Ok(())
    }

    fn disconnected(&self) -> McpError {
        McpError::Disconnected {
            server_id: self.server_id.clone(),
        }
    }

    fn io(&self, source: std::io::Error) -> McpError {
        self.broken.store(true, Ordering::SeqCst);
        McpError::Io {
            server_id: self.server_id.clone(),
            source,
        }
    }

    async fn write_line(&self, request: &JsonRpcRequest) -> Result<(), McpError> {
        self.ensure_usable()?;
        let mut line = serde_json::to_vec(request).map_err(|error| McpError::Protocol {
            server_id: self.server_id.clone(),
            message: format!("failed to encode request: {error}"),
        })?;
        line.push(b'\n');

        let mut guard = self.stdin.lock().await;
        let Some(stdin) = guard.as_mut() else {
            return Err(self.disconnected());
        };
        stdin
            .write_all(&line)
            .await
            .map_err(|source| self.io(source))?;
        stdin.flush().await.map_err(|source| self.io(source))?;
        Ok(())
    }
}

#[async_trait]
impl McpTransport for StdioTransport {
    async fn send(&self, request: &JsonRpcRequest) -> Result<JsonRpcResponse, McpError> {
        // Serialize write+read pairs so concurrent requests cannot consume
        // each other's responses from the single stdout stream.
        let _io_guard = self.io_lock.lock().await;
        let id = request.id.clone().ok_or_else(|| McpError::Protocol {
            server_id: self.server_id.clone(),
            message: "request has no id".to_string(),
        })?;
        self.write_line(request).await?;

        let mut guard = self.stdout.lock().await;
        let Some(reader) = guard.as_mut() else {
            return Err(self.disconnected());
        };

        let read = async {
            let mut lines = reader.lines();
            loop {
                let line = lines.next_line().await.map_err(|source| self.io(source))?;
                let Some(line) = line else {
                    self.broken.store(true, Ordering::SeqCst);
                    return Err(self.disconnected());
                };
                if line.trim().is_empty() {
                    continue;
                }
                if let Some(response) = response_from_line(&line, &id) {
                    return Ok(response);
                }
            }
        };

        let Ok(result) = tokio::time::timeout(self.timeout, read).await else {
            self.broken.store(true, Ordering::SeqCst);
            return Err(McpError::Timeout {
                server_id: self.server_id.clone(),
                timeout_ms: self.timeout.as_millis().try_into().unwrap_or(u64::MAX),
            });
        };
        result
    }

    async fn notify(&self, notification: &JsonRpcRequest) -> Result<(), McpError> {
        let _io_guard = self.io_lock.lock().await;
        self.write_line(notification).await
    }

    async fn close(&self) -> Result<(), McpError> {
        self.broken.store(true, Ordering::SeqCst);
        if let Some(mut stdin) = self.stdin.lock().await.take() {
            let _ = stdin.shutdown().await;
        }
        self.stdout.lock().await.take();
        if let Some(mut child) = self.child.lock().await.take() {
            let _ = child.start_kill();
            let _ = child.wait().await;
        }
        Ok(())
    }
}

const fn map_profile(profile: McpSandboxProfile) -> SandboxProfile {
    match profile {
        McpSandboxProfile::ReadOnly => SandboxProfile::ReadOnly,
        McpSandboxProfile::WorkspaceWrite => SandboxProfile::WorkspaceWrite,
        McpSandboxProfile::Unrestricted => SandboxProfile::Unrestricted,
    }
}

fn apply_base_env(command: &mut Command) {
    command.env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin");
    if let Some(home) = std::env::var_os("HOME") {
        command.env("HOME", home);
    }
    if let Some(tmpdir) = std::env::var_os("TMPDIR") {
        command.env("TMPDIR", tmpdir);
    }
    command.env("LANG", "en_US.UTF-8");
}

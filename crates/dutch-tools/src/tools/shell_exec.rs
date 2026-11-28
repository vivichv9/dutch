use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use async_trait::async_trait;
use dutch_policy::{ToolDescriptor, ToolKind};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::io::AsyncReadExt;

use crate::path::resolve_workspace_path;
use crate::{Tool, ToolContext, ToolError, ToolOutput};

#[cfg(unix)]
use nix::sys::signal::Signal;
#[cfg(unix)]
use nix::sys::signal::killpg;
#[cfg(unix)]
use nix::unistd::Pid;

const DEFAULT_TIMEOUT_MS: u64 = 120_000;
const DEFAULT_MAX_OUTPUT_BYTES: usize = 64 * 1024;

/// Executes a shell command inside the configured sandbox.
pub struct ShellExecTool;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Args {
    cmd: String,
    #[serde(default)]
    cwd: Option<String>,
    #[serde(default)]
    timeout_ms: Option<u64>,
    #[serde(default)]
    max_stdout_bytes: Option<usize>,
    #[serde(default)]
    max_stderr_bytes: Option<usize>,
}

#[async_trait]
impl Tool for ShellExecTool {
    fn descriptor(&self) -> ToolDescriptor {
        ToolDescriptor {
            name: "shell_exec".to_string(),
            kind: ToolKind::Execute,
            description: "Execute a shell command inside the workspace sandbox.".to_string(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "cmd": {"type": "string"},
                    "cwd": {"type": "string"},
                    "timeout_ms": {"type": "integer"},
                    "max_stdout_bytes": {"type": "integer"},
                    "max_stderr_bytes": {"type": "integer"}
                },
                "required": ["cmd"]
            }),
        }
    }

    async fn execute(
        &self,
        arguments: Value,
        context: &ToolContext<'_>,
    ) -> Result<ToolOutput, ToolError> {
        let args: Args =
            serde_json::from_value(arguments).map_err(|error| ToolError::InvalidArguments {
                tool: "shell_exec".to_string(),
                message: error.to_string(),
            })?;
        let cwd =
            resolve_workspace_path(context.workspace_root, args.cwd.as_deref().unwrap_or("."))?;
        let metadata = tokio::fs::metadata(&cwd)
            .await
            .map_err(|source| ToolError::Io {
                path: cwd.clone(),
                source,
            })?;
        if !metadata.is_dir() {
            return Err(ToolError::Execution(format!(
                "cwd is not a directory: {}",
                cwd.display()
            )));
        }

        let wrapped = context.sandbox.wrap_command(
            context.sandbox_profile,
            context.workspace_root,
            "/bin/sh",
            &["-c".to_string(), args.cmd.clone()],
        )?;

        let mut command = tokio::process::Command::new(&wrapped.program);
        command
            .args(&wrapped.args)
            .current_dir(&cwd)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        #[cfg(unix)]
        command.process_group(0);

        let mut child = command.spawn().map_err(|source| ToolError::Io {
            path: cwd.clone(),
            source,
        })?;
        #[cfg(unix)]
        let pid = child.id();

        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| ToolError::Execution("stdout is unavailable".to_string()))?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| ToolError::Execution("stderr is unavailable".to_string()))?;

        let max_stdout = args.max_stdout_bytes.unwrap_or(DEFAULT_MAX_OUTPUT_BYTES);
        let max_stderr = args.max_stderr_bytes.unwrap_or(DEFAULT_MAX_OUTPUT_BYTES);
        let max_stdout_u64 = u64::try_from(max_stdout).unwrap_or(u64::MAX);
        let max_stderr_u64 = u64::try_from(max_stderr).unwrap_or(u64::MAX);
        let timeout_ms = args.timeout_ms.unwrap_or(DEFAULT_TIMEOUT_MS);

        let read_outputs =
            read_child_output(child, stdout, stderr, max_stdout_u64, max_stderr_u64, cwd);

        let (mut stdout_buf, mut stderr_buf, status) =
            match tokio::time::timeout(Duration::from_millis(timeout_ms), read_outputs).await {
                Ok(Ok(result)) => result,
                Ok(Err(error)) => return Err(error),
                Err(_) => {
                    #[cfg(unix)]
                    if let Some(pid) = pid
                        && let Ok(pid) = i32::try_from(pid)
                    {
                        let _ = killpg(Pid::from_raw(pid), Signal::SIGKILL);
                    }
                    return Err(ToolError::Timeout { timeout_ms });
                }
            };

        let stdout_truncated = stdout_buf.len() > max_stdout;
        if stdout_truncated {
            stdout_buf.truncate(max_stdout);
        }
        let stderr_truncated = stderr_buf.len() > max_stderr;
        if stderr_truncated {
            stderr_buf.truncate(max_stderr);
        }

        Ok(ToolOutput {
            content: json!({
                "stdout": String::from_utf8_lossy(&stdout_buf),
                "stderr": String::from_utf8_lossy(&stderr_buf),
                "exit_code": status.code(),
                "truncated": stdout_truncated || stderr_truncated
            }),
            is_error: !status.success(),
        })
    }
}

async fn read_child_output(
    mut child: tokio::process::Child,
    stdout: tokio::process::ChildStdout,
    stderr: tokio::process::ChildStderr,
    max_stdout: u64,
    max_stderr: u64,
    cwd: PathBuf,
) -> Result<(Vec<u8>, Vec<u8>, std::process::ExitStatus), ToolError> {
    let mut stdout_buf = Vec::new();
    let mut stderr_buf = Vec::new();
    let mut stdout_reader = stdout.take(max_stdout.saturating_add(1));
    let mut stderr_reader = stderr.take(max_stderr.saturating_add(1));

    let (stdout_result, stderr_result) = tokio::join!(
        stdout_reader.read_to_end(&mut stdout_buf),
        stderr_reader.read_to_end(&mut stderr_buf)
    );
    stdout_result
        .map_err(|source| ToolError::Execution(format!("failed to read stdout: {source}")))?;
    stderr_result
        .map_err(|source| ToolError::Execution(format!("failed to read stderr: {source}")))?;

    let status = child
        .wait()
        .await
        .map_err(|source| ToolError::Io { path: cwd, source })?;
    Ok((stdout_buf, stderr_buf, status))
}

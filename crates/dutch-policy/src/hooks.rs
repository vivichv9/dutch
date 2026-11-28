use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use dutch_config::{HookDecision, HookRule, HooksConfig, MatcherKind};
use dutch_protocol::ExecutionMode;
use globset::Glob;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::io::AsyncWriteExt;

use crate::PolicyError;

/// Verdict returned by a hook.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HookVerdict {
    /// Allow the call.
    Allow,
    /// Deny the call.
    Deny {
        /// Human-readable reason.
        reason: String,
        /// Rule that produced the verdict.
        rule_id: String,
    },
    /// Ask the user for confirmation.
    Ask {
        /// Warning shown to the user.
        prompt_warning: String,
    },
    /// Replace the arguments before execution.
    MutateArgs {
        /// Updated arguments.
        updated_arguments: Value,
        /// Human-readable note.
        note: String,
    },
}

/// Context passed to hooks as JSON on stdin.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HookContext {
    /// Tool name.
    pub tool_name: String,
    /// `builtin` or `mcp`.
    pub tool_source: String,
    /// Tool arguments.
    pub arguments: Value,
    /// Permission mode.
    pub mode: ExecutionMode,
    /// Agent that requested the call, if known.
    pub agent_id: Option<String>,
    /// Canonical workspace root, if known.
    pub workspace_root: Option<PathBuf>,
}

/// Compiled matcher for a hook rule.
#[derive(Debug, Clone)]
pub enum Matcher {
    /// Glob matcher.
    Glob(globset::GlobMatcher),
    /// Regex matcher.
    Regex(Regex),
}

impl Matcher {
    /// Compiles a matcher.
    ///
    /// # Errors
    ///
    /// Returns a human-readable error when the pattern is invalid.
    pub fn compile(pattern: &str, kind: MatcherKind) -> Result<Self, String> {
        match kind {
            MatcherKind::Glob => Glob::new(pattern)
                .map(|glob| Self::Glob(glob.compile_matcher()))
                .map_err(|error| error.to_string()),
            MatcherKind::Regex => Regex::new(pattern)
                .map(Self::Regex)
                .map_err(|error| error.to_string()),
        }
    }

    /// Whether the matcher applies to a tool name.
    #[must_use]
    pub fn is_match(&self, tool_name: &str) -> bool {
        match self {
            Self::Glob(matcher) => matcher.is_match(tool_name),
            Self::Regex(matcher) => matcher.is_match(tool_name),
        }
    }
}

/// Action executed when a hook matches.
#[derive(Debug, Clone)]
pub enum HookAction {
    /// Return a fixed decision.
    Decision(HookDecision),
    /// Run an external script and parse its JSON verdict.
    Script {
        /// Command to run.
        command: String,
        /// Command arguments.
        args: Vec<String>,
        /// Script timeout.
        timeout: Duration,
    },
}

/// A compiled hook rule.
#[derive(Debug, Clone)]
pub struct CompiledHook {
    /// Stable rule identifier.
    pub rule_id: String,
    /// Tool name matcher.
    pub matcher: Matcher,
    /// Action.
    pub action: HookAction,
}

/// Ordered PreToolUse/PostToolUse hook pipeline.
#[derive(Debug, Clone, Default)]
pub struct HookPipeline {
    pre_tool_use: Vec<CompiledHook>,
    post_tool_use: Vec<CompiledHook>,
}

impl HookPipeline {
    /// Compiles pipelines from declarative rules.
    ///
    /// # Errors
    ///
    /// Returns [`PolicyError::InvalidMatcher`] when a glob or regex is invalid.
    pub fn from_hooks(pre: &[HookRule], post: &[HookRule]) -> Result<Self, PolicyError> {
        Ok(Self {
            pre_tool_use: compile_rules(pre)?,
            post_tool_use: compile_rules(post)?,
        })
    }

    /// Compiles pipelines from the gateway configuration.
    ///
    /// # Errors
    ///
    /// Returns [`PolicyError::InvalidMatcher`] when a glob or regex is invalid.
    pub fn from_config(config: &HooksConfig) -> Result<Self, PolicyError> {
        Self::from_hooks(&config.pre_tool_use, &config.post_tool_use)
    }

    /// Runs the `PreToolUse` pipeline.
    ///
    /// # Errors
    ///
    /// Returns [`PolicyError::Encode`] if the hook context cannot be serialized.
    pub async fn run_pre_tool_use(
        &self,
        context: &HookContext,
    ) -> Result<HookVerdict, PolicyError> {
        self.run(&self.pre_tool_use, context).await
    }

    /// Runs the `PostToolUse` pipeline.
    ///
    /// # Errors
    ///
    /// Returns [`PolicyError::Encode`] if the hook context cannot be serialized.
    pub async fn run_post_tool_use(
        &self,
        context: &HookContext,
    ) -> Result<HookVerdict, PolicyError> {
        self.run(&self.post_tool_use, context).await
    }

    async fn run(
        &self,
        hooks: &[CompiledHook],
        context: &HookContext,
    ) -> Result<HookVerdict, PolicyError> {
        let mut current_arguments = context.arguments.clone();
        let mut ask: Option<HookVerdict> = None;
        let mut notes = Vec::new();

        for hook in hooks {
            if !hook.matcher.is_match(&context.tool_name) {
                continue;
            }

            let verdict = match &hook.action {
                HookAction::Decision(decision) => match decision {
                    HookDecision::Allow => HookVerdict::Allow,
                    HookDecision::Deny => HookVerdict::Deny {
                        reason: format!("denied by hook `{}`", hook.rule_id),
                        rule_id: hook.rule_id.clone(),
                    },
                    HookDecision::Ask => HookVerdict::Ask {
                        prompt_warning: format!("hook `{}` requires approval", hook.rule_id),
                    },
                },
                HookAction::Script {
                    command,
                    args,
                    timeout,
                } => run_script(hook, command, args, *timeout, context).await?,
            };

            match verdict {
                HookVerdict::Allow => {}
                HookVerdict::Deny { reason, rule_id } => {
                    return Ok(HookVerdict::Deny { reason, rule_id });
                }
                HookVerdict::Ask { prompt_warning } => {
                    if ask.is_none() {
                        ask = Some(HookVerdict::Ask { prompt_warning });
                    }
                }
                HookVerdict::MutateArgs {
                    updated_arguments,
                    note,
                } => {
                    current_arguments = updated_arguments;
                    notes.push(note);
                }
            }
        }

        if let Some(ask) = ask {
            return Ok(ask);
        }
        if !notes.is_empty() {
            return Ok(HookVerdict::MutateArgs {
                updated_arguments: current_arguments,
                note: notes.join("; "),
            });
        }
        Ok(HookVerdict::Allow)
    }
}

fn compile_rules(rules: &[HookRule]) -> Result<Vec<CompiledHook>, PolicyError> {
    rules
        .iter()
        .map(|rule| {
            let matcher =
                Matcher::compile(&rule.matcher, rule.matcher_kind).map_err(|message| {
                    PolicyError::InvalidMatcher {
                        rule_id: rule.rule_id.clone(),
                        message,
                    }
                })?;
            let action = if let Some(command) = &rule.command {
                HookAction::Script {
                    command: command.clone(),
                    args: rule.args.clone(),
                    timeout: Duration::from_millis(rule.timeout_ms.unwrap_or(5_000)),
                }
            } else {
                HookAction::Decision(rule.decision)
            };
            Ok(CompiledHook {
                rule_id: rule.rule_id.clone(),
                matcher,
                action,
            })
        })
        .collect()
}

fn deny(hook: &CompiledHook, reason: String) -> HookVerdict {
    HookVerdict::Deny {
        reason,
        rule_id: hook.rule_id.clone(),
    }
}

async fn run_script(
    hook: &CompiledHook,
    command: &str,
    args: &[String],
    timeout: Duration,
    context: &HookContext,
) -> Result<HookVerdict, PolicyError> {
    let input = serde_json::to_vec(context).map_err(|source| PolicyError::Encode {
        rule_id: hook.rule_id.clone(),
        source,
    })?;

    let mut command = tokio::process::Command::new(command);
    command
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    if let Some(workspace_root) = &context.workspace_root {
        command.current_dir(workspace_root);
    }

    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => return Ok(deny(hook, format!("failed to spawn hook: {error}"))),
    };
    let Some(mut stdin) = child.stdin.take() else {
        return Ok(deny(hook, "hook stdin is unavailable".to_string()));
    };

    let write_input = async move {
        stdin
            .write_all(&input)
            .await
            .map_err(|error| error.to_string())?;
        stdin.shutdown().await.map_err(|error| error.to_string())?;
        drop(stdin);
        Ok::<(), String>(())
    };

    let output = tokio::time::timeout(timeout, async {
        write_input.await?;
        child
            .wait_with_output()
            .await
            .map_err(|error| error.to_string())
    })
    .await;

    let output = match output {
        Ok(Ok(output)) => output,
        Ok(Err(message)) => return Ok(deny(hook, format!("hook execution failed: {message}"))),
        Err(_) => {
            return Ok(deny(
                hook,
                format!("hook timed out after {} ms", timeout.as_millis()),
            ));
        }
    };

    if !output.status.success() {
        return Ok(deny(hook, format!("hook exited with {}", output.status)));
    }

    match serde_json::from_slice::<HookVerdict>(&output.stdout) {
        Ok(verdict) => Ok(verdict),
        Err(error) => Ok(deny(hook, format!("invalid hook output: {error}"))),
    }
}

//! Loads configuration and assembles gateway, tools, MCP, skills and engine.

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context as _, Result};
use dutch_audit::{AuditLogger, RedactionFilter};
use dutch_config::{
    ConfigLoader, ConfigPaths, LoadedConfig, McpConfigLoader, ProjectTrustState, TrustRegistry,
    VectorBackend,
};
use dutch_core::{CancellationToken, ChatGateway, TurnEngine, TurnEngineConfig};
use dutch_gateway::LlmGatewayClient;
use dutch_mcp::{McpHub, McpRegistry, McpToolBinding};
use dutch_memory::{CompactGateway, ContextCompactor};
use dutch_policy::HookPipeline;
use dutch_prompt_guard::PassThroughGuard;
use dutch_protocol::{AgentEvent, AgentId, AgentRuntimeKind, ExecutionMode, SessionId};
use dutch_sandbox::{MacOsSeatbeltSandbox, SandboxProfile};
use dutch_skills::{AgentsMdLoader, SkillDescriptor, SkillLoader};
use dutch_tools::{DispatcherConfig, ToolDispatcher, ToolRegistry};
use dutch_tui::{MemoryStatus, ModelOption, SessionStatus};
use tokio::sync::mpsc;

use crate::cli::Cli;

/// System prompt used for every agent.
pub const DEFAULT_SYSTEM_PROMPT: &str = "You are Dutch, a terminal coding agent. Follow AGENTS.md. Use tools through the provided function calls. Be concise.";

/// Default context window when the catalog entry is missing.
const DEFAULT_CONTEXT_WINDOW: usize = 128_000;

/// Resolved runtime context.
#[derive(Debug, Clone)]
pub struct RuntimeContext {
    /// Merged configuration.
    pub config: dutch_config::Config,
    /// Global config directory.
    pub global_dir: PathBuf,
    /// Canonical project root, if any.
    pub project_root: Option<PathBuf>,
    /// Canonical workspace root.
    pub workspace_root: PathBuf,
    /// Project trust state.
    pub trust: ProjectTrustState,
    /// Session id.
    pub session_id: SessionId,
    /// Selected runtime.
    pub runtime: AgentRuntimeKind,
    /// Optional audit directory override (used by tests).
    pub audit_dir: Option<PathBuf>,
}

impl RuntimeContext {
    /// Builds a context from a loaded configuration.
    pub fn from_loaded(loaded: LoadedConfig, runtime: AgentRuntimeKind) -> Result<Self> {
        let workspace_root = match &loaded.project_root {
            Some(root) => root.clone(),
            None => fs::canonicalize(std::env::current_dir().context("current directory")?)
                .context("canonicalize current directory")?,
        };
        Ok(Self {
            config: loaded.config,
            global_dir: loaded.global_dir,
            project_root: loaded.project_root,
            workspace_root,
            trust: loaded.trust,
            session_id: SessionId::new(),
            runtime,
            audit_dir: None,
        })
    }

    /// Resolves the effective model id.
    #[must_use]
    pub fn resolve_model(&self, cli_model: Option<&str>) -> String {
        if let Some(model) = cli_model {
            return model.to_string();
        }
        if let Some(model) = &self.config.execution.model {
            return model.clone();
        }
        self.config
            .gateway
            .catalog
            .first()
            .map_or_else(|| "gateway/coder-pro".to_string(), |entry| entry.id.clone())
    }
}

/// Loads configuration from the standard locations.
pub fn load_context(cli: &Cli) -> Result<RuntimeContext> {
    let paths = ConfigPaths::discover()?;
    let loaded = ConfigLoader::new(paths).load()?;
    let runtime = cli
        .runtime()
        .unwrap_or(loaded.config.execution.default_runtime);
    RuntimeContext::from_loaded(loaded, runtime)
}

/// Adds the current project to the trust registry and persists it.
pub fn trust_project(context: &RuntimeContext) -> Result<bool> {
    let Some(project_root) = &context.project_root else {
        anyhow::bail!("--trust requires a project root");
    };
    let paths = ConfigPaths::with_project_root(&context.global_dir, project_root);
    let registry_path = paths.trust_registry_path();
    let mut registry = TrustRegistry::load(&registry_path)?;
    let added = registry.add(project_root)?;
    registry.save(&registry_path)?;
    Ok(added)
}

/// Fully assembled agent runtime.
pub struct AgentRuntime {
    /// Resolved context.
    pub context: RuntimeContext,
    /// LLM gateway.
    pub gateway: Arc<LlmGatewayClient>,
    /// Sandbox backend.
    pub sandbox: Arc<MacOsSeatbeltSandbox>,
    /// Hook pipeline.
    pub hooks: Arc<HookPipeline>,
    /// Audit logger.
    pub audit: Option<Arc<AuditLogger>>,
    /// Skill loader.
    pub skills: Arc<SkillLoader>,
    /// MCP tools discovered at startup.
    pub mcp_bindings: Vec<McpToolBinding>,
    /// MCP server ids.
    pub mcp_server_ids: Vec<String>,
    /// Concatenated `AGENTS.md` content.
    pub agents_md: String,
    /// Warning from `AGENTS.md` loading, if any.
    pub agents_md_warning: Option<String>,
    /// Compact skill index.
    pub skill_index: String,
}

impl AgentRuntime {
    /// Loads every runtime component.
    pub async fn load(context: RuntimeContext) -> Result<Self> {
        let gateway = Arc::new(LlmGatewayClient::from_config(&context.config.gateway)?);
        let sandbox = Arc::new(MacOsSeatbeltSandbox::new()?);
        let hooks = Arc::new(HookPipeline::from_config(&context.config.hooks)?);

        let filter = RedactionFilter::new(&context.config.gateway.redact_headers, &[])?;
        let audit = match &context.audit_dir {
            Some(dir) => Some(Arc::new(AuditLogger::new(
                dir,
                &context.session_id.to_string(),
                filter,
            )?)),
            None => Some(Arc::new(AuditLogger::open_default(
                &context.session_id.to_string(),
                filter,
            )?)),
        };

        let skills = Arc::new(SkillLoader::new(
            context.global_dir.clone(),
            context.project_root.clone(),
            context.trust,
        ));
        let skill_index = skills
            .list_descriptors()
            .map(|descriptors| format_skill_index(&descriptors))
            .unwrap_or_default();

        let (agents_md, agents_md_warning) = match AgentsMdLoader::with_max_bytes(
            &context.global_dir,
            context.config.agents_md_max_bytes,
        )
        .load(context.project_root.as_deref(), &context.workspace_root)
        {
            Ok(document) => (document.content, document.warning),
            Err(error) => (String::new(), Some(format!("AGENTS.md: {error}"))),
        };

        let mcp_paths = ConfigPaths::with_project_root(
            context.global_dir.clone(),
            context
                .project_root
                .clone()
                .unwrap_or_else(|| context.workspace_root.clone()),
        );
        let mcp_config = McpConfigLoader::new(mcp_paths).load()?;
        let registry = McpRegistry::from_config(
            &mcp_config.config,
            mcp_config.trust,
            &context.workspace_root,
        )?;
        let hub = McpHub::connect(
            registry,
            &context.workspace_root,
            sandbox.clone(),
            Duration::from_secs(30),
        )
        .await?;
        let mcp_server_ids = hub
            .servers()
            .iter()
            .map(|server| server.id.clone())
            .collect();
        let mcp_bindings = hub.discover_tools().await?;

        Ok(Self {
            context,
            gateway,
            sandbox,
            hooks,
            audit,
            skills,
            mcp_bindings,
            mcp_server_ids,
            agents_md,
            agents_md_warning,
            skill_index,
        })
    }

    /// Resolves the effective model id.
    #[must_use]
    pub fn resolve_model(&self, cli_model: Option<&str>) -> String {
        self.context.resolve_model(cli_model)
    }

    /// Context window of a catalog model.
    #[must_use]
    pub fn context_window(&self, model: &str) -> usize {
        self.gateway
            .catalog()
            .resolve(model)
            .map_or(DEFAULT_CONTEXT_WINDOW, |entry| {
                usize::try_from(entry.context_window).unwrap_or(DEFAULT_CONTEXT_WINDOW)
            })
    }

    /// Models offered by the `/model` command.
    #[must_use]
    pub fn model_options(&self) -> Vec<ModelOption> {
        self.gateway
            .catalog()
            .all()
            .iter()
            .map(|entry| ModelOption {
                id: entry.id.clone(),
                description: format!("{} · ctx {}", entry.provider, entry.context_window),
            })
            .collect()
    }

    /// Vector memory status for the status bar.
    #[must_use]
    pub fn memory_status(&self) -> MemoryStatus {
        let vector = &self.context.config.memory.vector;
        if !vector.enabled {
            return MemoryStatus::Off;
        }
        match vector.backend {
            VectorBackend::None => MemoryStatus::Off,
            VectorBackend::LanceDb => MemoryStatus::LanceDb,
            VectorBackend::Qdrant => MemoryStatus::Qdrant,
        }
    }

    /// Builds the TUI status bar.
    #[must_use]
    pub fn status(&self, model: &str, mode: ExecutionMode) -> SessionStatus {
        SessionStatus {
            runtime: self.context.runtime,
            model: model.to_string(),
            mode,
            context_used_tokens: 0,
            context_window_tokens: self.context_window(model),
            memory: self.memory_status(),
        }
    }

    /// Human-readable `AGENTS.md` summary for `/agents-md`.
    #[must_use]
    pub fn agents_md_summary(&self) -> String {
        if self.agents_md.is_empty() {
            return "AGENTS.md: no layers loaded".to_string();
        }
        let mut summary = format!("AGENTS.md: {} chars loaded", self.agents_md.chars().count());
        if let Some(warning) = &self.agents_md_warning {
            summary.push_str(" (");
            summary.push_str(warning);
            summary.push(')');
        }
        summary
    }

    /// Audit log path for `/audit`.
    #[must_use]
    pub fn audit_path(&self) -> String {
        self.audit.as_ref().map_or_else(
            || "audit disabled".to_string(),
            |audit| audit.path().display().to_string(),
        )
    }

    /// Builds a registry with built-in and MCP tools.
    pub fn tool_registry(&self) -> Result<ToolRegistry> {
        let mut registry = ToolRegistry::builtin()?;
        registry.register_mcp_tools(self.mcp_bindings.clone())?;
        Ok(registry)
    }

    /// Builds a tool dispatcher for the given mode.
    pub fn dispatcher(&self, mode: ExecutionMode) -> Result<ToolDispatcher> {
        let registry = self.tool_registry()?;
        let sandbox_profile = if mode == ExecutionMode::Plan {
            SandboxProfile::ReadOnly
        } else {
            SandboxProfile::WorkspaceWrite
        };
        let config = DispatcherConfig {
            session_id: self.context.session_id,
            runtime: self.context.runtime,
            mode,
            workspace_root: self.context.workspace_root.clone(),
            sandbox_profile,
            sandbox: self.sandbox.clone(),
            hooks: self.hooks.clone(),
            guard: Arc::new(PassThroughGuard::new()),
            audit: self.audit.clone(),
            skills: Some(Arc::clone(&self.skills)),
            model_id: None,
            turn_id: None,
        };
        Ok(ToolDispatcher::new(registry, config))
    }

    /// Builds a turn engine and its event receiver.
    pub fn engine(
        &self,
        agent_id: AgentId,
        mode: ExecutionMode,
        model: &str,
    ) -> Result<(TurnEngine, mpsc::UnboundedReceiver<AgentEvent>)> {
        let dispatcher = Arc::new(self.dispatcher(mode)?);
        let compactor: Arc<dyn CompactGateway> = self.gateway.clone();
        let compactor =
            ContextCompactor::new(&self.context.config.memory.compaction, Some(compactor));
        let config = TurnEngineConfig {
            session_id: self.context.session_id,
            agent_id,
            runtime: self.context.runtime,
            mode,
            model: model.to_string(),
            system_prompt: DEFAULT_SYSTEM_PROMPT.to_string(),
            agents_md: self.agents_md.clone(),
            skill_index: self.skill_index.clone(),
            context_window_tokens: self.context_window(model),
            max_turns: self.context.config.execution.max_turns,
            token_budget: self.context.config.execution.token_budget,
        };
        let (sender, receiver) = mpsc::unbounded_channel();
        let gateway: Arc<dyn ChatGateway> = self.gateway.clone();
        let engine = TurnEngine::new(
            config,
            gateway,
            dispatcher,
            sender,
            CancellationToken::new(),
        )
        .with_compactor(compactor);
        Ok((engine, receiver))
    }
}

fn format_skill_index(descriptors: &[SkillDescriptor]) -> String {
    descriptors
        .iter()
        .map(|descriptor| format!("- {}: {}", descriptor.id.as_str(), descriptor.description))
        .collect::<Vec<_>>()
        .join("\n")
}

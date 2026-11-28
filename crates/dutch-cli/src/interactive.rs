//! Interactive TUI session.

use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use dutch_protocol::{AgentEvent, AgentId, AgentRuntimeKind, CallId, ExecutionMode};
use dutch_tui::{
    SubagentNode, TuiAction, TuiApp, TuiEvent, TuiTerminal, install_panic_hook, poll_event,
};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use crate::runtime::{AgentRuntime, RuntimeContext};

/// Options for the interactive session.
#[derive(Debug, Clone)]
pub struct InteractiveOptions {
    /// Execution runtime.
    pub runtime: AgentRuntimeKind,
    /// Permission mode.
    pub mode: ExecutionMode,
    /// Model override.
    pub model: Option<String>,
}

enum WorkerCommand {
    Prompt(String),
    Compact,
    Usage,
    SetModel(String),
    SetMode(ExecutionMode),
}

struct InteractiveSession {
    runtime: Arc<AgentRuntime>,
    events_rx: mpsc::UnboundedReceiver<TuiEvent>,
    approval_tx: mpsc::UnboundedSender<(CallId, bool)>,
    command_tx: mpsc::UnboundedSender<WorkerCommand>,
    worker: JoinHandle<()>,
}

impl InteractiveSession {
    fn new(runtime: Arc<AgentRuntime>, mode: ExecutionMode, model: String) -> Result<Self> {
        let (events_tx, events_rx) = mpsc::unbounded_channel();
        let (mut engine, engine_events) = runtime.engine(AgentId::new(), mode, &model)?;
        let approval_tx = engine.enable_approvals();
        let (command_tx, worker) = spawn_worker(runtime.clone(), engine, engine_events, events_tx);
        Ok(Self {
            runtime,
            events_rx,
            approval_tx,
            command_tx,
            worker,
        })
    }

    fn submit(&self, prompt: String) {
        let _ = self.command_tx.send(WorkerCommand::Prompt(prompt));
    }

    fn compact(&self) -> bool {
        self.command_tx.send(WorkerCommand::Compact).is_ok()
    }
}

/// Runs the interactive TUI until the user quits.
///
/// # Errors
///
/// Returns an error when the runtime cannot be loaded, the terminal cannot be
/// initialized, or the event loop fails.
pub async fn run_interactive(context: RuntimeContext, options: InteractiveOptions) -> Result<()> {
    install_panic_hook();
    let runtime = Arc::new(AgentRuntime::load(context).await?);
    let model = runtime.resolve_model(options.model.as_deref());
    let status = runtime.status(&model, options.mode);
    let mut app = TuiApp::new(status);
    app.set_available_models(runtime.model_options());
    let mut terminal = TuiTerminal::new()?;

    let mut session = InteractiveSession::new(runtime, options.mode, model)?;

    let mut outcome = Ok(());
    loop {
        while let Ok(event) = session.events_rx.try_recv() {
            if matches!(event, TuiEvent::Core(AgentEvent::TurnCompleted { .. })) {
                for node in &mut app.subagents {
                    node.status = "done".to_string();
                }
            }
            app.handle_event(event);
        }

        if let Err(error) = terminal.draw(&mut app) {
            outcome = Err(error.into());
            break;
        }
        if app.quit {
            break;
        }

        match poll_event(Duration::from_millis(50)) {
            Ok(Some(event)) => {
                let actions = app.handle_event(event);
                process_actions(&mut app, &mut session, actions)?;
                if app.quit {
                    break;
                }
            }
            Ok(None) => {}
            Err(error) => {
                outcome = Err(error.into());
                break;
            }
        }
    }

    session.worker.abort();
    terminal.restore()?;
    outcome
}

fn process_actions(
    app: &mut TuiApp,
    session: &mut InteractiveSession,
    actions: Vec<TuiAction>,
) -> Result<()> {
    for action in actions {
        if let Some(notice) = show_notice(&session.runtime, &app.status.model, &action) {
            app.handle_event(TuiEvent::Notice(notice));
            continue;
        }

        match action {
            TuiAction::Submit(text) => {
                if session.runtime.context.runtime == AgentRuntimeKind::Orchestrator {
                    app.subagents = vec![SubagentNode {
                        id: "main".to_string(),
                        model: app.status.model.clone(),
                        status: "running".to_string(),
                        children: Vec::new(),
                    }];
                }
                session.submit(text);
            }
            TuiAction::Approve { call_id, approved } => {
                if session.approval_tx.send((call_id, approved)).is_err() {
                    app.handle_event(TuiEvent::Core(AgentEvent::Error {
                        agent_id: None,
                        message: "approval failed: session worker is unavailable".into(),
                    }));
                }
            }
            TuiAction::ShowUsage => {
                if session.command_tx.send(WorkerCommand::Usage).is_err() {
                    app.handle_event(TuiEvent::Notice(
                        "usage unavailable: session worker is offline".into(),
                    ));
                }
            }
            TuiAction::Compact => {
                let notice = if session.compact() {
                    "compaction requested"
                } else {
                    "compaction failed: session worker is unavailable"
                };
                app.handle_event(TuiEvent::Notice(notice.to_string()));
            }
            TuiAction::SetMode(mode) => {
                session
                    .command_tx
                    .send(WorkerCommand::SetMode(mode))
                    .map_err(|_| anyhow::anyhow!("session worker is unavailable"))?;
            }
            TuiAction::SetModel(model) => {
                session
                    .command_tx
                    .send(WorkerCommand::SetModel(model))
                    .map_err(|_| anyhow::anyhow!("session worker is unavailable"))?;
            }
            TuiAction::Quit => app.quit = true,
            TuiAction::ShowDag
            | TuiAction::ShowMcp
            | TuiAction::ShowSkills
            | TuiAction::ShowAgentsMd
            | TuiAction::ShowAudit => {}
        }
    }
    Ok(())
}

fn show_notice(runtime: &AgentRuntime, model: &str, action: &TuiAction) -> Option<String> {
    match action {
        TuiAction::ShowDag => Some(
            if runtime.context.runtime == AgentRuntimeKind::Orchestrator {
                format!("DAG planner active (model {model})")
            } else {
                "DAG planner is only active in orchestrator runtime".to_string()
            },
        ),
        TuiAction::ShowMcp => Some(if runtime.mcp_server_ids.is_empty() {
            "No MCP servers configured".to_string()
        } else {
            format!("MCP servers: {}", runtime.mcp_server_ids.join(", "))
        }),
        TuiAction::ShowSkills => Some(if runtime.skill_index.is_empty() {
            "No skills found".to_string()
        } else {
            runtime.skill_index.clone()
        }),
        TuiAction::ShowAgentsMd => Some(runtime.agents_md_summary()),
        TuiAction::ShowAudit => Some(runtime.audit_path()),
        _ => None,
    }
}

fn spawn_worker(
    runtime: Arc<AgentRuntime>,
    mut engine: dutch_core::TurnEngine,
    mut engine_events: mpsc::UnboundedReceiver<AgentEvent>,
    events_tx: mpsc::UnboundedSender<TuiEvent>,
) -> (mpsc::UnboundedSender<WorkerCommand>, JoinHandle<()>) {
    let _ = events_tx.send(TuiEvent::ContextUsage(engine.context_tokens()));
    let (command_tx, mut command_rx) = mpsc::unbounded_channel();
    let handle = tokio::spawn(async move {
        while let Some(command) = command_rx.recv().await {
            let result = match command {
                WorkerCommand::SetModel(model) => {
                    let window = runtime.context_window(&model);
                    engine.set_model(model, window);
                    publish_settings(
                        &runtime,
                        &engine,
                        &events_tx,
                        format!("model set to {}", engine.model()),
                    );
                    Ok(())
                }
                WorkerCommand::SetMode(mode) => {
                    match runtime.dispatcher(mode) {
                        Ok(dispatcher) => {
                            engine.set_dispatcher(Arc::new(dispatcher));
                            publish_settings(
                                &runtime,
                                &engine,
                                &events_tx,
                                format!("mode set to {}", mode.as_str()),
                            );
                        }
                        Err(error) => {
                            let _ = events_tx
                                .send(TuiEvent::Notice(format!("mode change failed: {error}")));
                        }
                    }
                    Ok(())
                }
                WorkerCommand::Prompt(prompt) => {
                    let result = {
                        let turn = engine.run(prompt);
                        tokio::pin!(turn);
                        loop {
                            tokio::select! {
                                result = &mut turn => break result,
                                Some(event) = engine_events.recv() => {
                                    let _ = events_tx.send(TuiEvent::Core(event));
                                }
                            }
                        }
                    };
                    while let Ok(event) = engine_events.try_recv() {
                        let _ = events_tx.send(TuiEvent::Core(event));
                    }
                    let _ = events_tx.send(TuiEvent::ContextUsage(engine.context_tokens()));
                    result.map(|_| ())
                }
                WorkerCommand::Usage => {
                    let usage = engine.usage();
                    let budget = usage
                        .budget
                        .map_or_else(|| "unlimited".to_owned(), |limit| limit.to_string());
                    let notice = format!(
                        "Context ~{}/{} tokens · Reported tokens {} (budget {}) · Model calls {} · Tool calls {}",
                        usage.context_tokens,
                        usage.window_tokens,
                        usage.reported_tokens,
                        budget,
                        usage.model_calls,
                        usage.tool_calls
                    );
                    let _ = events_tx.send(TuiEvent::Notice(notice));
                    Ok(())
                }
                WorkerCommand::Compact => {
                    let before = engine.context_tokens();
                    let event = match engine.compact_history().await {
                        Ok(()) => TuiEvent::CompactionFinished {
                            before,
                            after: engine.context_tokens(),
                        },
                        Err(error) => TuiEvent::Notice(format!("compaction failed: {error}")),
                    };
                    let _ = events_tx.send(event);
                    Ok(())
                }
            };
            if let Err(error) = result {
                let _ = events_tx.send(TuiEvent::Core(AgentEvent::Error {
                    agent_id: Some(engine.agent_id()),
                    message: error.to_string(),
                }));
            }
        }
    });
    (command_tx, handle)
}

fn publish_settings(
    runtime: &AgentRuntime,
    engine: &dutch_core::TurnEngine,
    events: &mpsc::UnboundedSender<TuiEvent>,
    notice: String,
) {
    let mut status = runtime.status(engine.model(), engine.mode());
    status.context_used_tokens = engine.context_tokens();
    let _ = events.send(TuiEvent::Status(status));
    let _ = events.send(TuiEvent::Notice(notice));
}

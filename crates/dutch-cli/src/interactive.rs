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
}

struct InteractiveSession {
    runtime: Arc<AgentRuntime>,
    events_rx: mpsc::UnboundedReceiver<TuiEvent>,
    approval_tx: mpsc::UnboundedSender<(CallId, bool)>,
    command_tx: mpsc::UnboundedSender<WorkerCommand>,
    worker: JoinHandle<()>,
    mode: ExecutionMode,
    model: String,
}

impl InteractiveSession {
    fn new(runtime: Arc<AgentRuntime>, mode: ExecutionMode, model: String) -> Result<Self> {
        let (events_tx, events_rx) = mpsc::unbounded_channel();
        let (mut engine, engine_events) = runtime.engine(AgentId::new(), mode, &model)?;
        let approval_tx = engine.enable_approvals();
        let (command_tx, worker) = spawn_worker(engine, engine_events, events_tx);
        Ok(Self {
            runtime,
            events_rx,
            approval_tx,
            command_tx,
            worker,
            mode,
            model,
        })
    }

    fn rebuild(&mut self) -> Result<()> {
        let session = Self::new(self.runtime.clone(), self.mode, self.model.clone())?;
        self.worker.abort();
        *self = session;
        Ok(())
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
        if let Some(notice) = show_notice(&session.runtime, &session.model, &action) {
            app.handle_event(TuiEvent::Notice(notice));
            continue;
        }

        match action {
            TuiAction::Submit(text) => {
                if session.runtime.context.runtime == AgentRuntimeKind::Orchestrator {
                    app.subagents = vec![SubagentNode {
                        id: "main".to_string(),
                        model: session.model.clone(),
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
            TuiAction::Compact => {
                let notice = if session.compact() {
                    "compaction requested"
                } else {
                    "compaction failed: session worker is unavailable"
                };
                app.handle_event(TuiEvent::Notice(notice.to_string()));
            }
            TuiAction::SetMode(mode) => {
                session.mode = mode;
                session.rebuild()?;
                app.handle_event(TuiEvent::Status(
                    session.runtime.status(&session.model, session.mode),
                ));
                app.handle_event(TuiEvent::Notice(format!("mode set to {}", mode.as_str())));
            }
            TuiAction::SetModel(model) => {
                session.model = model;
                session.rebuild()?;
                app.handle_event(TuiEvent::Status(
                    session.runtime.status(&session.model, session.mode),
                ));
                app.handle_event(TuiEvent::Notice(format!("model set to {}", session.model)));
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
    mut engine: dutch_core::TurnEngine,
    mut engine_events: mpsc::UnboundedReceiver<AgentEvent>,
    events_tx: mpsc::UnboundedSender<TuiEvent>,
) -> (mpsc::UnboundedSender<WorkerCommand>, JoinHandle<()>) {
    let _ = events_tx.send(TuiEvent::ContextUsage(engine.context_tokens()));
    let forward_tx = events_tx.clone();
    tokio::spawn(async move {
        while let Some(event) = engine_events.recv().await {
            if forward_tx.send(TuiEvent::Core(event)).is_err() {
                break;
            }
        }
    });

    let (command_tx, mut command_rx) = mpsc::unbounded_channel();
    let handle = tokio::spawn(async move {
        while let Some(command) = command_rx.recv().await {
            let result = match command {
                WorkerCommand::Prompt(prompt) => {
                    let result = engine.run(prompt).await;
                    let _ = events_tx.send(TuiEvent::ContextUsage(engine.context_tokens()));
                    result.map(|_| ())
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

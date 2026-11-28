//! Library entry point for the Dutch CLI (kept separate from `main` for tests).

#![cfg_attr(test, allow(clippy::todo))]
// The CLI is a process boundary: errors are reported to stderr in `main`.
#![allow(clippy::missing_errors_doc)]

pub mod cli;
pub mod exec;
pub mod interactive;
pub mod runtime;

use std::io::Write;

use anyhow::Result;

/// Runs the CLI.
pub async fn run(cli: cli::Cli) -> Result<()> {
    let mut context = runtime::load_context(&cli)?;
    if cli.trust {
        let added = runtime::trust_project(&context)?;
        context = runtime::load_context(&cli)?;
        if added && let Some(project_root) = &context.project_root {
            writeln!(std::io::stdout(), "Trusted {}", project_root.display())?;
        }
    }

    let runtime = cli
        .runtime()
        .unwrap_or(context.config.execution.default_runtime);
    let default_mode = context.config.execution.mode;
    let mode = cli.mode();
    let model = cli.model.clone();
    match &cli.command {
        Some(cli::Command::Exec { json, prompt }) => {
            let output = exec::run_exec(
                context,
                exec::ExecOptions {
                    json: *json,
                    prompt: prompt.clone(),
                    runtime,
                    mode,
                    model,
                },
            )
            .await?;
            writeln!(std::io::stdout(), "{}", output.render())?;
        }
        None => {
            interactive::run_interactive(
                context,
                interactive::InteractiveOptions {
                    runtime,
                    mode: mode.unwrap_or(default_mode),
                    model: cli.model.clone(),
                },
            )
            .await?;
        }
    }

    Ok(())
}

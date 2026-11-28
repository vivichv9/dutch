//! Command-line entry point for the Dutch coding agent.

use std::process::ExitCode;

use clap::Parser;
use dutch_cli::cli::Cli;

#[tokio::main]
async fn main() -> ExitCode {
    let cli = Cli::parse();
    match dutch_cli::run(cli).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("dutch: {error:#}");
            ExitCode::FAILURE
        }
    }
}

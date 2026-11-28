use thiserror::Error;

/// Errors produced by the terminal UI.
#[derive(Debug, Error)]
pub enum TuiError {
    /// Terminal or I/O failure.
    #[error("terminal I/O error: {0}")]
    Io(#[from] std::io::Error),

    /// Ratatui failure.
    #[error("terminal error: {0}")]
    Terminal(String),
}

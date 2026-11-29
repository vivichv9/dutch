//! Terminal setup/teardown, panic recovery and non-blocking event polling.

use std::io::{self, Stdout};
use std::time::Duration;

use crossterm::cursor::Show;
use crossterm::event::{
    DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture, Event,
    poll, read,
};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;

use crate::app::TuiApp;
use crate::error::TuiError;
use crate::model::TuiEvent;

/// RAII wrapper around the terminal.
pub struct TuiTerminal {
    terminal: Terminal<CrosstermBackend<Stdout>>,
}

impl TuiTerminal {
    /// Enters raw mode and the alternate screen.
    ///
    /// # Errors
    ///
    /// Returns an error when the terminal cannot be initialized.
    pub fn new() -> Result<Self, TuiError> {
        enable_raw_mode()?;
        let result = execute!(
            io::stdout(),
            EnterAlternateScreen,
            EnableMouseCapture,
            EnableBracketedPaste
        )
        .and_then(|()| Terminal::new(CrosstermBackend::new(io::stdout())));
        if result.is_err() {
            let _ = restore_terminal();
        }
        Ok(Self { terminal: result? })
    }

    /// Draws the application.
    ///
    /// # Errors
    ///
    /// Returns an error when the frame cannot be flushed.
    pub fn draw(&mut self, app: &mut TuiApp) -> Result<(), TuiError> {
        self.terminal
            .draw(|frame| app.render(frame))
            .map_err(TuiError::Io)?;
        Ok(())
    }

    /// Restores raw mode, the alternate screen and the cursor.
    ///
    /// # Errors
    ///
    /// Returns an error when the terminal cannot be restored.
    pub fn restore(&mut self) -> Result<(), TuiError> {
        restore_terminal()?;
        Ok(())
    }
}

fn restore_terminal() -> io::Result<()> {
    let screen = execute!(
        io::stdout(),
        DisableBracketedPaste,
        DisableMouseCapture,
        LeaveAlternateScreen,
        Show
    );
    let raw = disable_raw_mode();
    screen.and(raw)
}

impl Drop for TuiTerminal {
    fn drop(&mut self) {
        let _ = self.restore();
    }
}

/// Installs a panic hook that leaves the alternate screen and disables raw
/// mode before delegating to the previous hook.
pub fn install_panic_hook() {
    let original = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = restore_terminal();
        original(info);
    }));
}

/// Waits up to `timeout` for a terminal event.
///
/// # Errors
///
/// Returns an error when crossterm cannot poll or read events.
pub fn poll_event(timeout: Duration) -> Result<Option<TuiEvent>, TuiError> {
    if !poll(timeout)? {
        return Ok(None);
    }
    match read()? {
        Event::Key(key) => Ok(Some(TuiEvent::Key(key))),
        Event::Paste(text) => Ok(Some(TuiEvent::Paste(text))),
        Event::Mouse(mouse) => Ok(Some(TuiEvent::Mouse(mouse))),
        Event::Resize(_, _) | Event::FocusGained | Event::FocusLost => Ok(None),
    }
}

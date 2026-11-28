//! Terminal setup/teardown, panic recovery and non-blocking event polling.

use std::io::{self, Stdout};
use std::time::Duration;

use crossterm::cursor::Show;
use crossterm::event::{Event, poll, read};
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
        execute!(io::stdout(), EnterAlternateScreen)?;
        let backend = CrosstermBackend::new(io::stdout());
        let terminal = Terminal::new(backend)?;
        Ok(Self { terminal })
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
        disable_raw_mode()?;
        execute!(io::stdout(), LeaveAlternateScreen, Show)?;
        Ok(())
    }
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
        let _ = disable_raw_mode();
        let _ = execute!(io::stdout(), LeaveAlternateScreen, Show);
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
        Event::Resize(_, _) | Event::Mouse(_) | Event::FocusGained | Event::FocusLost => Ok(None),
    }
}

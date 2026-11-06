//! Terminal ownership and restoration; this module never controls a runner.
use crate::RenderState;
pub use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use crossterm::{
    cursor::{Hide, Show},
    event::{self, Event},
    execute,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};
use ratatui::{Terminal, backend::CrosstermBackend};
use std::{
    io::{self, IsTerminal, Stdout},
    time::Duration,
};

#[derive(Debug)]
struct Restore {
    active: bool,
}
impl Restore {
    fn finish(&mut self) -> io::Result<()> {
        if !self.active {
            return Ok(());
        }
        self.active = false;
        let screen = execute!(io::stdout(), Show, LeaveAlternateScreen);
        let raw = disable_raw_mode();
        screen.and(raw)
    }
}
impl Drop for Restore {
    fn drop(&mut self) {
        let _ = self.finish();
    }
}

#[derive(Debug)]
pub struct Session {
    terminal: Terminal<CrosstermBackend<Stdout>>,
    restore: Restore,
}
impl Session {
    /// # Errors
    /// Requires an interactive terminal and restores it if setup fails.
    pub fn enter() -> io::Result<Self> {
        if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
            return Err(io::Error::other("watch requires an interactive terminal"));
        }
        enable_raw_mode()?;
        let restore = Restore { active: true };
        execute!(io::stdout(), EnterAlternateScreen, Hide)?;
        let mut terminal = Terminal::new(CrosstermBackend::new(io::stdout()))?;
        terminal.clear()?;
        Ok(Self { terminal, restore })
    }
    /// # Errors
    /// Reports output or terminal-size errors.
    pub fn draw(&mut self, state: &RenderState<'_>) -> io::Result<()> {
        self.terminal.draw(|frame| crate::render(frame, state))?;
        Ok(())
    }
    /// # Errors
    /// Reports an unavailable terminal size.
    pub fn viewport(&self) -> io::Result<(u16, u16)> {
        let size = self.terminal.size()?;
        Ok((size.width, size.height))
    }
    /// # Errors
    /// Reports terminal event polling errors. Resize is picked up by the next draw.
    pub fn next_key(&self, timeout: Duration) -> io::Result<Option<KeyEvent>> {
        if event::poll(timeout)?
            && let Event::Key(key) = event::read()?
        {
            return Ok(Some(key));
        }
        Ok(None)
    }
    /// # Errors
    /// Reports failures restoring the screen, cursor or input mode.
    pub fn finish(mut self) -> io::Result<()> {
        self.restore.finish()
    }
}

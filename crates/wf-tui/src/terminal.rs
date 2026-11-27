//! Terminal ownership and restoration; this module never controls a runner.
use crate::RenderState;
pub use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use crossterm::{
    cursor::{Hide, Show},
    event::{self, Event, KeyEventKind},
    execute,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};
use ratatui::{Terminal, backend::CrosstermBackend};
use std::{
    io::{self, IsTerminal, Stdout},
    sync::{
        Once,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

static RESTORE_ACTIVE: AtomicBool = AtomicBool::new(false);
static PANIC_HOOK: Once = Once::new();

fn restore_terminal() -> io::Result<()> {
    if !RESTORE_ACTIVE.swap(false, Ordering::AcqRel) {
        return Ok(());
    }
    let screen = execute!(io::stdout(), Show, LeaveAlternateScreen);
    let raw = disable_raw_mode();
    screen.and(raw)
}

#[derive(Debug)]
struct Restore;
impl Drop for Restore {
    fn drop(&mut self) {
        let _ = restore_terminal();
    }
}

#[derive(Debug)]
pub struct Session {
    terminal: Terminal<CrosstermBackend<Stdout>>,
    _restore: Restore,
}
impl Session {
    /// # Errors
    /// Requires an interactive terminal and restores it if setup fails.
    pub fn enter() -> io::Result<Self> {
        if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
            return Err(io::Error::other("watch requires an interactive terminal"));
        }
        PANIC_HOOK.call_once(|| {
            let previous = std::panic::take_hook();
            std::panic::set_hook(Box::new(move |info| {
                let _ = restore_terminal();
                previous(info);
            }));
        });
        if RESTORE_ACTIVE
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return Err(io::Error::other("a watch terminal is already active"));
        }
        let restore = Restore;
        enable_raw_mode()?;
        execute!(io::stdout(), EnterAlternateScreen, Hide)?;
        let mut terminal = Terminal::new(CrosstermBackend::new(io::stdout()))?;
        terminal.clear()?;
        Ok(Self {
            terminal,
            _restore: restore,
        })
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
        let start = Instant::now();
        loop {
            if !event::poll(timeout.saturating_sub(start.elapsed()))? {
                return Ok(None);
            }
            if let Event::Key(key) = event::read()?
                && key.kind != KeyEventKind::Release
            {
                return Ok(Some(key));
            }
            if start.elapsed() >= timeout {
                return Ok(None);
            }
        }
    }
    /// # Errors
    /// Reports failures restoring the screen, cursor or input mode.
    pub fn finish(self) -> io::Result<()> {
        restore_terminal()
    }
}

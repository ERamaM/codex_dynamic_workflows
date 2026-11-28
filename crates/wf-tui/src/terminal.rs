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
    /// Reports an unavailable clipboard sink or a payload too large to submit.
    pub fn copy(&self, text: &str) -> io::Result<&'static str> {
        if text.len() > 64 * 1024 {
            return Err(io::Error::other(
                "Selection exceeds the 64 KiB clipboard limit.",
            ));
        }
        #[cfg(windows)]
        if windows_clipboard(text).is_ok() {
            return Ok("Copied to clipboard.");
        }
        execute!(
            io::stdout(),
            crossterm::clipboard::CopyToClipboard::to_clipboard_from(text),
        )?;
        Ok("Sent to the terminal clipboard.")
    }

    /// # Errors
    /// Reports failures restoring the screen, cursor or input mode.
    pub fn finish(self) -> io::Result<()> {
        restore_terminal()
    }
}

#[cfg(windows)]
fn windows_clipboard(text: &str) -> io::Result<()> {
    use std::{
        io::Write,
        os::windows::process::CommandExt,
        path::PathBuf,
        process::{Command, Stdio},
    };
    let program = PathBuf::from(
        std::env::var_os("SystemRoot").ok_or_else(|| io::Error::other("SystemRoot unavailable"))?,
    )
    .join("System32/clip.exe");
    let mut child = Command::new(program)
        .creation_flags(0x0800_0000)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    let bytes: Vec<u8> = std::iter::once(0xfeff)
        .chain(text.encode_utf16())
        .flat_map(u16::to_le_bytes)
        .collect();
    let input = child.stdin.take();
    let write = std::thread::Builder::new()
        .name("clipboard-input".into())
        .spawn(move || {
            input
                .ok_or_else(|| io::Error::other("clipboard stdin unavailable"))?
                .write_all(&bytes)
        });
    let status = if write.is_ok() {
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        loop {
            match child.try_wait() {
                Ok(Some(status)) => break Ok(status),
                Ok(None) if std::time::Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(20));
                }
                Ok(None) => {
                    break Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "native clipboard timed out",
                    ));
                }
                Err(error) => break Err(error),
            }
        }
    } else {
        Err(io::Error::other("could not start clipboard input"))
    };
    if status.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    let written = write?
        .join()
        .map_err(|_| io::Error::other("clipboard input thread failed"))?;
    let status = status?;
    written?;
    if status.success() {
        Ok(())
    } else {
        Err(io::Error::other("native clipboard process failed"))
    }
}

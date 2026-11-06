//! Version-bound Codex CLI adaptation behind the core backend interface.

mod events;
pub use events::{IgnoreReason, ParsedLine, parse_event_line};
mod backend;
mod command;
mod process;
pub use backend::CodexBackend;
pub use command::{CommandSpec, Env, build_command, resolve_codex};

#[cfg(test)]
mod events_tests;

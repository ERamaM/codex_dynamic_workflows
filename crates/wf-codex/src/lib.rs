//! Version-bound Codex CLI adaptation behind the core backend interface.

mod events;
pub use events::{IgnoreReason, ParsedLine, parse_event_line};

#[cfg(test)]
mod events_tests;

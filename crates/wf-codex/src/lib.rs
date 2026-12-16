//! Version-bound Codex CLI adaptation behind the core backend interface.

mod events;
pub use events::{IgnoreReason, ParsedLine, parse_event_line};
mod admin;
mod backend;
mod command;
mod defaults;
mod host;
mod monitor;
mod private_socket;
mod process;
pub use private_socket::private_socket_dir;
mod session_rpc;
pub use backend::CodexBackend;
pub use command::{CommandSpec, Env, build_command, resolve_codex};
mod worktree;
pub use worktree::{Worktree, git_output};

#[cfg(test)]
mod events_tests;
#[cfg(test)]
mod session_tests;

mod app_server;
pub use app_server::{AppServerBackend, app_server_compatible, simulation};

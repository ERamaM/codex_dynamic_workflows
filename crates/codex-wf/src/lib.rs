//! CLI services shared by the detached runner, MCP server and tests.
pub mod cli;
pub mod commands;
pub mod control;
mod control_transport;
pub mod embedded;
pub mod mcp;
pub mod notify;
#[cfg(windows)]
mod process_env;
pub mod runner;
pub mod terminal;
#[cfg(windows)]
mod windows_identity;

mod repo;

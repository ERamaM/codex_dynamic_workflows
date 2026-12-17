//! CLI services shared by the detached runner, MCP server and tests.
pub mod cli;
pub mod commands;
pub mod control;
mod control_transport;
pub mod embedded;
pub mod integration;
pub mod mcp;
pub mod notify;
#[cfg(windows)]
mod process_env;
pub mod runner;
pub mod summary {
    pub use wf_store::summary::*;
}
pub mod surface;
pub mod terminal;

mod repo;
pub(crate) mod workflow_policy;

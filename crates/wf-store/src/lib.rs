//! Durable per-run data and ownership; no processes or network.

mod agent_types;
pub mod catalog;
pub mod discovery;
mod error;
mod events;
mod journal;
mod lock;
pub mod package;
mod paths;
mod sink;
mod workflows;
pub use agent_types::AgentTypes;
#[cfg(test)]
mod agent_types_tests;
pub use error::StoreError;
pub use events::{append_event, read_events};
pub use journal::{Journal, JournalEntry, StoredOutcome, read_journal};
pub use lock::RunLock;
pub use paths::{RunDir, canonicalize_display, state_root, windows_display_path};
pub use sink::RunSink;
pub use workflows::refuse_links;
pub use workflows::{BUILTIN_WORKFLOWS, CODE_REVIEW_WORKFLOW, WorkflowSourceRef};
pub use workflows::{SavedWorkflow, Scope, Workflows, find_workflows, save_workflow};

#[cfg(test)]
mod tests;

pub mod checkpoint;
pub mod config;
pub mod summary;

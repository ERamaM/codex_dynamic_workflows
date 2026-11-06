//! Workflow scripts and scheduling, independent of processes and terminals.

mod meta;
pub use meta::{ParsedScript, PhaseMeta, ScriptError, WorkflowMeta, parse_script};
mod runtime;
pub use runtime::{EngineHost, RunInput, RunOutput, run_workflow};
pub use wf_core::RunStatus;
mod scheduler;
pub use scheduler::{EventSink, Scheduler};
mod reuse;
pub use reuse::{ReuseDecision, ReusePolicy, WorktreeVerifier};

#[cfg(test)]
mod meta_tests;

#[cfg(test)]
mod runtime_tests;

#[cfg(test)]
mod scheduler_tests;

#[cfg(test)]
mod reuse_tests;

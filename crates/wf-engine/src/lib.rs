//! Workflow scripts and scheduling, independent of processes and terminals.

mod meta;
pub use meta::{ParsedScript, PhaseMeta, ScriptError, WorkflowMeta, parse_script};
mod runtime;
pub use runtime::{EngineHost, RunInput, RunOutput, RunStatus, run_workflow};

#[cfg(test)]
mod meta_tests;

#[cfg(test)]
mod runtime_tests;

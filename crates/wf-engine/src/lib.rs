//! Workflow scripts and scheduling, independent of processes and terminals.

mod meta;
pub use meta::{ParsedScript, PhaseMeta, ScriptError, WorkflowMeta, parse_script};

#[cfg(test)]
mod meta_tests;

//! Workflow scripts and scheduling, independent of processes and terminals.

mod meta;
pub use meta::{ParsedScript, PhaseMeta, ScriptError, WorkflowMeta, parse_script};
mod refs;
mod runtime;
pub use refs::{ScriptRefs, scan_refs};
pub use runtime::{AgentRequest, EngineHost, RunInput, RunOutput, run_workflow};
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
mod agent_types_tests;
#[cfg(test)]
mod reuse_tests;

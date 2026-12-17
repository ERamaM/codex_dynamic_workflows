//! Workflow scripts and scheduling, independent of processes and terminals.

mod adaptive;
mod approvals;
pub use approvals::ApprovalGate;
mod quota;
pub use quota::QuotaWake;
mod agent_result;
pub use agent_result::{AgentReport, HostError};
mod meta;
pub use meta::{
    ParsedScript, PhaseMeta, ScriptError, WorkflowMeta, parse_script, parse_script_with_hint,
};
mod child_sources;
mod children;
pub use child_sources::{ChildRecord, StoredWorkflows, child_records};
pub use children::{LoadedChild, WorkflowIdentity, WorkflowRef, WorkflowSource};
#[cfg(test)]
mod child_sources_tests;
#[cfg(test)]
mod children_tests;
mod race;
mod refs;
mod repo;
pub use repo::{RepoFuture, RepoProvider, RepoRequest};
mod runtime;
pub use refs::{ScriptRefs, scan_refs};
pub use runtime::{AgentRequest, EngineHost, HostReadFuture, RunInput, RunOutput, run_workflow};
pub use wf_core::RunStatus;
mod scheduler;
mod sessions;
pub use sessions::EngineSession;
mod schema;
pub mod team;
mod team_host;
pub use team_host::{encode_snapshot as team_snapshot, team_status};
mod typescript;
pub use scheduler::{EventSink, Scheduler, SteerOutcome};
mod reuse;
pub use reuse::{
    PROVENANCE_VERSION, ProvenanceGraph, ProvenanceNode, ProvenanceRead, ProvenanceReads,
    ReuseDecision, ReusePolicy, WorktreeVerifier,
};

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

#[cfg(test)]
mod repo_tests;

#[cfg(test)]
mod rate_limit_tests;

#[cfg(test)]
mod control_tests;

#[cfg(test)]
mod team_host_tests;

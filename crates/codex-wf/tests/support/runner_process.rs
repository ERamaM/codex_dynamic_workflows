//! Standalone deterministic runner for detachment tests, absent from release packages.
use std::{sync::Arc, time::Duration};
use wf_core::{
    AgentOutcome,
    fake::{FakeBackend, FakePlan},
};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let root = wf_store::state_root()?;
    let id = std::env::args().nth(2).ok_or("missing test run id")?;
    let dir = codex_wf::commands::select_run(&root, Some(&id))?;
    let plan = FakePlan {
        delay: Duration::from_secs(60),
        events: vec![],
        outcome: AgentOutcome::Stopped,
    };
    codex_wf::runner::execute(dir, Arc::new(FakeBackend::new(vec![plan]))).await?;
    Ok(())
}

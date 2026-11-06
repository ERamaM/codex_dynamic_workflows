//! Standalone deterministic runner for detachment tests, absent from release packages.
use std::{sync::Arc, time::Duration};
use wf_core::{
    AgentOutcome,
    fake::{FakeBackend, FakePlan},
};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    if std::env::args().nth(1).as_deref() == Some("exec") {
        use std::io::{Read, Write};
        let mut prompt = String::new();
        std::io::stdin().read_to_string(&mut prompt)?;
        println!("{{\"type\":\"thread.started\",\"thread_id\":\"controlled-test\"}}");
        std::io::stdout().flush()?;
        if matches!(prompt.as_str(), "slow" | "panel-wait") {
            tokio::time::sleep(Duration::from_secs(if prompt == "panel-wait" {
                60
            } else {
                4
            }))
            .await;
        }
        println!(
            "{}",
            serde_json::json!({"type":"item.completed","item":{"type":"agent_message","text":prompt}})
        );
        println!(
            "{{\"type\":\"turn.completed\",\"usage\":{{\"input_tokens\":1,\"output_tokens\":1}}}}"
        );
        return Ok(());
    }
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

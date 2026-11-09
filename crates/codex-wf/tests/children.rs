#![allow(clippy::unwrap_used)] // Temporary workflow fixtures and assertions only.
use codex_wf::{
    commands,
    runner::{self, RunConfig},
};
use std::sync::Arc;
use wf_core::{
    AgentOutcome,
    fake::{FakeBackend, FakePlan},
};

fn prepare() -> (tempfile::TempDir, wf_store::RunDir, std::path::PathBuf) {
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().join("repo");
    let saved = cwd.join(".codex-wf/workflows");
    std::fs::create_dir_all(&saved).unwrap();
    let child = saved.join("child.js");
    std::fs::write(&child,"export const meta={name:'child',description:'Child'};phase('scan');return await agent(args.prompt);").unwrap();
    let dir=commands::prepare_run(&temp.path().join("state"),"export const meta={name:'parent',description:'Parent'};return await workflow('child',{prompt:'original'});",&RunConfig::new(cwd,serde_json::Value::Null,None)).unwrap();
    (temp, dir, child)
}
#[test]
fn preview_announces_child_workflows() {
    let (_temp, dir, _child) = prepare();
    let preview = commands::preview(&dir, false).unwrap();
    assert!(preview.contains("Children: child"));
    assert!(preview.contains("ReadOnly"));
    assert!(preview.contains("may launch child workflows"));
    assert!(!dir.path().join("workflows").exists());
}

#[tokio::test]
async fn workflow_runs_child_by_script_path() {
    let (_temp, dir, _child) = prepare();
    let source = std::fs::read_to_string(dir.script_path()).unwrap().replace(
        "workflow('child'",
        "workflow({scriptPath:'.codex-wf/workflows/child.js'}",
    );
    std::fs::write(dir.script_path(), source).unwrap();
    assert!(
        commands::preview(&dir, false)
            .unwrap()
            .contains("scriptPath:")
    );
    let backend = Arc::new(FakeBackend::new(vec![FakePlan {
        delay: std::time::Duration::ZERO,
        events: vec![],
        outcome: AgentOutcome::Completed {
            text: "OK".into(),
            value: None,
            worktree: None,
        },
    }]));
    assert_eq!(
        runner::execute(dir, backend).await.unwrap().result,
        serde_json::json!("OK")
    );
}
#[tokio::test]
async fn same_script_and_args_resume_with_child_has_full_cache_hit() {
    let (_temp, dir, child) = prepare();
    let backend = Arc::new(FakeBackend::new(vec![FakePlan {
        delay: std::time::Duration::ZERO,
        events: vec![],
        outcome: AgentOutcome::Completed {
            text: "OK".into(),
            value: None,
            worktree: None,
        },
    }]));
    let first = runner::execute(dir.clone(), backend.clone()).await.unwrap();
    assert_eq!(first.result, serde_json::json!("OK"));
    std::fs::write(
        child,
        "export const meta={name:'child',description:'Changed'};return await agent('changed');",
    )
    .unwrap();
    let second = runner::execute(dir.clone(), backend.clone()).await.unwrap();
    assert_eq!(second.result, first.result);
    assert_eq!(backend.requests().unwrap().len(), 1);
    let envelope = codex_wf::mcp::result_envelope(&dir).unwrap();
    assert_eq!(envelope["children"][0]["name"], "child");
    assert_eq!(
        envelope["children"][0]["digest"].as_str().unwrap().len(),
        64
    );
    assert!(
        envelope["children"][0]["source"]
            .as_str()
            .unwrap()
            .contains("child.js")
    );
}

#[tokio::test]
async fn interrupted_child_resume_keeps_completed_agent_and_its_snapshot() {
    let (_temp, dir, child) = prepare();
    std::fs::write(&child,"export const meta={name:'child',description:'Interruptible child'};const a=await agent('first');const b=await agent('pending');return [a,b];").unwrap();
    let backend = Arc::new(FakeBackend::new(vec![
        FakePlan {
            delay: std::time::Duration::ZERO,
            events: vec![],
            outcome: AgentOutcome::Completed {
                text: "A".into(),
                value: None,
                worktree: None,
            },
        },
        FakePlan {
            delay: std::time::Duration::from_secs(60),
            events: vec![],
            outcome: AgentOutcome::Stopped,
        },
    ]));
    let stop = async {
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while backend.requests().unwrap().len() != 2 {
                tokio::time::sleep(std::time::Duration::from_millis(1)).await;
            }
        })
        .await
        .unwrap();
        codex_wf::control::send(&dir, &wf_core::ControlCommand::Stop)
            .await
            .unwrap();
    };
    let (first, ()) = tokio::join!(runner::execute(dir.clone(), backend.clone()), stop);
    assert_eq!(first.unwrap().status, wf_core::RunStatus::Stopped);
    assert_eq!(backend.active(), 0);
    std::fs::write(&child,"export const meta={name:'child',description:'Changed original'};throw Error('must use snapshot');").unwrap();
    let resumed_backend = Arc::new(FakeBackend::new(vec![FakePlan {
        delay: std::time::Duration::ZERO,
        events: vec![],
        outcome: AgentOutcome::Completed {
            text: "B".into(),
            value: None,
            worktree: None,
        },
    }]));
    let out = runner::execute(dir.clone(), resumed_backend.clone())
        .await
        .unwrap();
    assert_eq!(out.result, serde_json::json!(["A", "B"]));
    let requests = resumed_backend.requests().unwrap();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].prompt, "pending");
    assert_eq!(
        wf_store::read_events(&dir)
            .unwrap()
            .iter()
            .filter(|event| matches!(event, wf_core::RunEvent::AgentReused { .. }))
            .count(),
        1
    );
}

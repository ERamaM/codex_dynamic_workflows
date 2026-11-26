#![allow(clippy::unwrap_used)] // Temporary source fixtures and assertions only.
use codex_wf::{commands, embedded, runner::RunConfig};
use wf_core::AgentTypeRegistry;

fn prepare(body: &str) -> (tempfile::TempDir, wf_store::RunDir) {
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().join("repo");
    std::fs::create_dir_all(&cwd).unwrap();
    let config = RunConfig::new(cwd, serde_json::Value::Null, None);
    let dir = commands::prepare_run(
        &temp.path().join("state"),
        &format!("export const meta={{name:'refs',description:'test'}};{body}"),
        &config,
    )
    .unwrap();
    (temp, dir)
}

#[test]
fn preview_shows_type_origin() {
    let (temp, dir) =
        prepare("throw Error('must not execute');await agent('x',{agentType:'code-reviewer'});");
    assert!(
        commands::preview(&dir, false)
            .unwrap()
            .contains("code-reviewer (builtin)")
    );
    let agents = temp.path().join("repo/.codex-wf/agents");
    std::fs::create_dir_all(&agents).unwrap();
    std::fs::write(agents.join("code-reviewer.toml"),"description='project'\ninstructions='Original project instructions'\nsandbox='workspace-write'\n").unwrap();
    let preview = commands::preview(&dir, false).unwrap();
    assert!(preview.contains("code-reviewer (project:"));
    assert!(preview.contains("overrides the builtin type"));
}

#[test]
fn preview_warns_on_missing_literal_type() {
    let (_temp, dir) =
        prepare("await agent('x',{agentType:'missing'});await agent('x',{agentType:args.role});");
    let preview = commands::preview(&dir, false).unwrap();
    assert!(preview.contains("WARNING") && preview.contains("missing"));
    assert!(preview.contains("dynamic references"));
}

#[test]
fn mcp_start_rejects_static_reference_changes_after_preview() {
    for (reference, filename, before, after) in [
        (
            "await agent('test',{agentType:'check'});",
            ".codex-wf/agents/check.toml",
            "description='Review'\ninstructions='Original'\n",
            "description='Review'\ninstructions='Updated'\n",
        ),
        (
            "await workflow({scriptPath:'child.js'});",
            "child.js",
            "export const meta={name:'child',description:'Review'};return 1;",
            "export const meta={name:'child',description:'Review'};return 2;",
        ),
    ] {
        let temp = tempfile::tempdir().unwrap();
        let cwd = temp.path().join("project");
        let path = cwd.join(filename);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, before).unwrap();
        let mut service = codex_wf::mcp::WorkflowService::new(temp.path().join("state"));
        let request = serde_json::from_value(serde_json::json!({
            "cwd": cwd,
            "script": format!("export const meta={{name:'parent',description:'Review'}};{reference}"),
        }))
        .unwrap();
        let prepared = service.prepare(request).unwrap();
        std::fs::write(&path, after).unwrap();
        let result = service
            .take(
                &prepared.token,
                &prepared.preview,
                std::time::Instant::now(),
            )
            .and_then(|pending| pending.launch(|_| panic!("changed reference reached launch")));
        assert!(result.unwrap_err().contains("reference"), "{filename}");
    }
}

#[tokio::test]
async fn runner_checks_static_references_again_after_start() {
    let temp = tempfile::tempdir().unwrap();
    let state = temp.path().join("state");
    let role = temp.path().join(".codex-wf/agents/check.toml");
    let child = temp.path().join("child.js");
    std::fs::create_dir_all(role.parent().unwrap()).unwrap();
    std::fs::write(&role, "description='Review'\ninstructions='Original'\n").unwrap();
    std::fs::write(
        &child,
        "export const meta={name:'child',description:'Review'};return 1;",
    )
    .unwrap();
    let mut service = codex_wf::mcp::WorkflowService::new(state.clone());
    let request = serde_json::from_value(serde_json::json!({
        "cwd": temp.path(),
        "script": "export const meta={name:'parent',description:'Review'};return await parallel([()=>agent('review',{agentType:'check'}),()=>workflow({scriptPath:'child.js'})]);",
    }))
    .unwrap();
    let prepared = service.prepare(request).unwrap();
    let run_id = service
        .take(
            &prepared.token,
            &prepared.preview,
            std::time::Instant::now(),
        )
        .unwrap()
        .launch(|_| Ok(42))
        .unwrap();
    std::fs::write(&role, "description='Review'\ninstructions='Updated'\n").unwrap();
    std::fs::write(
        &child,
        "export const meta={name:'child',description:'Review'};return 2;",
    )
    .unwrap();
    let dir = commands::select_run(&state, Some(&run_id)).unwrap();
    let backend = std::sync::Arc::new(wf_core::fake::FakeBackend::new(vec![]));
    let output = codex_wf::runner::execute(dir.clone(), backend.clone())
        .await
        .unwrap();
    assert_eq!(output.result, serde_json::json!([null, null]));
    assert_eq!(backend.requests().unwrap().len(), 0);
    assert!(!dir.path().join("agent-types").exists());
    assert!(!dir.path().join("workflows/manifest.json").exists());
}

#[test]
fn builtin_agent_types_are_valid() {
    let temp = tempfile::tempdir().unwrap();
    let registry = wf_store::AgentTypes::new(
        temp.path().join("state"),
        temp.path().into(),
        embedded::AGENT_TYPES,
    );
    assert_eq!(embedded::AGENT_TYPES.len(), 4);
    for (name, _) in embedded::AGENT_TYPES {
        let role = registry.resolve(name).unwrap();
        assert_eq!(role.source, "builtin");
        if *name == "general-purpose" {
            assert_eq!(role.instructions, "");
            assert!(role.sandbox.is_none());
        } else {
            assert_eq!(role.sandbox, Some(wf_core::SandboxMode::ReadOnly));
            assert_ne!(role.instructions, "");
        }
    }
}

#[test]
fn embedded_agent_types_match_repo_files() {
    for (name, text) in embedded::AGENT_TYPES {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../assets/agents")
            .join(format!("{name}.toml"));
        assert_eq!(*text, std::fs::read_to_string(path).unwrap());
    }
}

#[tokio::test]
async fn runner_resolves_types_and_resumes_from_snapshot() {
    use wf_core::{
        AgentOutcome,
        fake::{FakeBackend, FakePlan},
    };
    let (temp, dir) = prepare("return await agent('test',{agentType:'explore'});");
    let backend = std::sync::Arc::new(FakeBackend::new(vec![FakePlan {
        delay: std::time::Duration::ZERO,
        events: vec![],
        outcome: AgentOutcome::Completed {
            text: "OK".into(),
            value: None,
            worktree: None,
        },
    }]));
    let first = codex_wf::runner::execute(dir.clone(), backend.clone())
        .await
        .unwrap();
    assert_eq!(first.result, serde_json::json!("OK"));
    assert!(
        dir.path()
            .join("agent-types/explore.snapshot.json")
            .is_file()
    );
    let agents = temp.path().join("repo/.codex-wf/agents");
    std::fs::create_dir_all(&agents).unwrap();
    std::fs::write(
        agents.join("explore.toml"),
        "description='changed'\ninstructions='Changed instructions'\nsandbox='read-only'\n",
    )
    .unwrap();
    assert!(
        commands::preview(&dir, true)
            .unwrap()
            .contains("saved run snapshots")
    );
    let resumed = codex_wf::runner::execute(dir.clone(), backend.clone())
        .await
        .unwrap();
    assert_eq!(resumed.result, first.result);
    let requests = backend.requests().unwrap();
    assert_eq!(requests.len(), 1);
    assert_eq!(
        requests[0].resolved_type.as_ref().unwrap().source,
        "builtin"
    );
    let events = wf_store::read_events(&dir).unwrap();
    assert!(events.iter().any(|event|matches!(event,wf_core::RunEvent::AgentStarted {spec,..} if spec.resolved_type.as_ref().is_some_and(|role|role.name=="explore"))));
    assert!(
        events
            .iter()
            .any(|event| matches!(event, wf_core::RunEvent::AgentReused { .. }))
    );
}

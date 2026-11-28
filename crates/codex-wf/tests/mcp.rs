#![allow(clippy::unwrap_used)] // Temporary fixtures and test assertions only.
use codex_wf::mcp::{RunWorkflowRequest, inspect_workflow};
use serde_json::{Value, json};

const SCRIPT: &str = "export const meta={name:'mcp',description:'approval test'}; throw Error('must not run during prepare');";
fn request(cwd: &std::path::Path) -> RunWorkflowRequest {
    serde_json::from_value(json!({"script":SCRIPT,"cwd":cwd,"args":{"x":1},"budget":100})).unwrap()
}
#[tokio::test]
async fn saved_workflow_runs_with_args_after_service_restart() {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join(".git")).unwrap();
    let mut req = request(root.path());
    req.script =
        Some("export const meta={name:'saved',description:'reuse'}; return args.value;".into());
    let prepared = inspect_workflow(root.path(), req).unwrap();
    let id = prepared.launch(|_| Ok(1)).unwrap();
    let dir = codex_wf::commands::select_run(root.path(), Some(&id)).unwrap();
    wf_store::Workflows::new(root.path().into())
        .save(&dir, wf_store::Scope::Personal, root.path())
        .unwrap();
    let req = serde_json::from_value(json!({"name":"saved","cwd":root.path(),"args":{"value":42}}))
        .unwrap();
    let prepared = inspect_workflow(root.path(), req).unwrap();
    assert!(prepared.preview.contains("saved"));
    let id = prepared.launch(|_| Ok(1)).unwrap();
    let dir = codex_wf::commands::select_run(root.path(), Some(&id)).unwrap();
    let backend = std::sync::Arc::new(wf_core::fake::FakeBackend::new(vec![]));
    let result = codex_wf::runner::execute(dir, backend).await.unwrap();
    assert_eq!(result.result, json!(42));
}
#[test]
fn prepare_preview_shows_exact_json_argument_types() {
    let root = tempfile::tempdir().unwrap();
    for args in [json!([4, 5]), json!("[4,5]"), json!({"value":42})] {
        let mut req = request(root.path());
        req.args = Some(args.clone());
        let prepared = inspect_workflow(root.path(), req).unwrap();
        assert!(
            prepared.preview.contains(&format!("Args (JSON): {args}\n")),
            "{}",
            prepared.preview
        );
    }
}
#[test]
fn prepare_schema_declares_concrete_json_argument_types_for_native_clients() {
    let schema = serde_json::to_value(schemars::schema_for!(RunWorkflowRequest)).unwrap();
    assert_eq!(
        schema["properties"]["args"]["type"],
        json!(["array", "boolean", "null", "number", "object", "string"])
    );
}
#[test]
fn workflow_run_dry_run_validates_without_creating_run_dir() {
    let root = tempfile::tempdir().unwrap();
    let mut req = request(root.path());
    req.script = Some("export const meta={name:'bad',description:'bad'};\n const =;".into());
    assert!(
        inspect_workflow(root.path(), req)
            .unwrap_err()
            .contains("line")
    );
    assert!(!root.path().join("runs").exists());
    let prepared = inspect_workflow(root.path(), request(root.path())).unwrap();
    assert!(prepared.preview.contains("ReadOnly"));
    let snapshot = prepared.dry_run();
    assert_eq!(snapshot["dryRun"], true);
    assert_eq!(snapshot["meta"]["name"], "mcp");
    assert!(snapshot.get("token").is_none());
    assert!(!root.path().join("runs").exists());
}
#[test]
fn prepare_rejects_danger_full_access() {
    let root = tempfile::tempdir().unwrap();
    let mut req = request(root.path());
    req.script = Some(SCRIPT.replace(
        "description:'approval test'",
        "description:'approval test',sandbox:'danger-full-access'",
    ));
    assert!(inspect_workflow(root.path(), req).is_err());
    assert!(!root.path().join("runs").exists());
}
#[tokio::test]
async fn resume_changes_original_only_after_a_validated_start() {
    let root = tempfile::tempdir().unwrap();
    let source = "export const meta={name:'original',description:'resume'}; return 1;";
    let dir = codex_wf::commands::prepare_run(
        root.path(),
        source,
        &codex_wf::runner::RunConfig::new(root.path().into(), json!({"old":true}), Some(99)),
    )
    .unwrap();
    let id = codex_wf::commands::run_id(&dir).unwrap();
    codex_wf::runner::execute(
        dir.clone(),
        std::sync::Arc::new(wf_core::fake::FakeBackend::new(vec![])),
    )
    .await
    .unwrap();
    let req = || {
        serde_json::from_value(
            json!({"resume_from":id,"force":true,"script":source.replace("return 1", "return 2")}),
        )
        .unwrap()
    };
    let prepared = inspect_workflow(root.path(), req()).unwrap();
    assert!(
        prepared
            .preview
            .contains(&format!("Resume {id}: at most 0 cached agents"))
    );
    let _snapshot = prepared.dry_run();
    assert_eq!(std::fs::read_to_string(dir.script_path()).unwrap(), source);
    let prepared = inspect_workflow(root.path(), req()).unwrap();
    std::fs::write(
        dir.script_path(),
        format!("{source}\n// changed after preview"),
    )
    .unwrap();
    assert!(
        prepared
            .launch(|_| unreachable!("modified resume must not launch"))
            .is_err()
    );
    std::fs::write(dir.script_path(), source).unwrap();
    let prepared = inspect_workflow(root.path(), req()).unwrap();
    let resumed = prepared
        .launch(|target| {
            assert_eq!(target, &dir);
            let cfg = codex_wf::runner::RunConfig::load(target).unwrap();
            assert_eq!(cfg.budget, Some(99));
            assert_eq!(cfg.args, json!({"old":true}));
            Ok(123)
        })
        .unwrap();
    assert_eq!(resumed, id);
    assert_eq!(codex_wf::runner::status(&dir).unwrap().status, "prepared");
    assert!(codex_wf::mcp::result_envelope(&dir).unwrap()["result"].is_null());
    assert!(
        std::fs::read_to_string(dir.script_path())
            .unwrap()
            .contains("return 2")
    );
}

#[tokio::test]
async fn resume_cleans_staging_restores_failed_attempt_and_clears_inline_source_path() {
    let root = tempfile::tempdir().unwrap();
    let source = "export const meta={name:'original',description:'resume'}; return 1;";
    let source_path = root.path().join("original.js");
    std::fs::write(&source_path, source).unwrap();
    let mut config = codex_wf::runner::RunConfig::new(root.path().into(), json!(null), None);
    config.source_path = Some(source_path.clone());
    let dir = codex_wf::commands::prepare_run(root.path(), source, &config).unwrap();
    let id = codex_wf::commands::run_id(&dir).unwrap();
    codex_wf::runner::execute(
        dir.clone(),
        std::sync::Arc::new(wf_core::fake::FakeBackend::new(vec![])),
    )
    .await
    .unwrap();
    let request = || {
        serde_json::from_value(
            json!({"resume_from":id,"force":true,"script":source.replace("return 1", "return 2")}),
        )
        .unwrap()
    };
    let prepared = inspect_workflow(root.path(), request()).unwrap();
    assert!(
        prepared
            .launch(|_| Err("fixture launch failed".into()))
            .is_err()
    );
    assert_eq!(codex_wf::runner::status(&dir).unwrap().status, "completed");
    assert_eq!(std::fs::read_to_string(dir.script_path()).unwrap(), source);
    assert_eq!(
        codex_wf::runner::RunConfig::load(&dir).unwrap().source_path,
        Some(source_path)
    );
    let prepared = inspect_workflow(root.path(), request()).unwrap();
    prepared.launch(|_| Ok(123)).unwrap();
    let original_after = codex_wf::runner::RunConfig::load(&dir).unwrap();
    assert_eq!(original_after.source_path, None);
    assert_eq!(codex_wf::commands::list_runs(root.path()).unwrap(), [dir]);
}

#[test]
fn result_envelope_includes_limits_failures_and_worktrees_and_large_result_path() {
    use wf_core::{AgentOutcome, AgentSpec, RunEvent, RunStatus, WorktreeInfo};
    let root = tempfile::tempdir().unwrap();
    let dir = codex_wf::commands::prepare_run(
        root.path(),
        SCRIPT,
        &codex_wf::runner::RunConfig::new(root.path().into(), Value::Null, None),
    )
    .unwrap();
    let id = codex_wf::commands::run_id(&dir).unwrap();
    let tree = root.path().join("retained");
    std::fs::create_dir(&tree).unwrap();
    for event in [
        RunEvent::RunStarted {
            run_id: id,
            name: "mcp".into(),
            phases: vec![],
        },
        RunEvent::AgentStarted {
            id: "agent-1".into(),
            key: wf_core::agent_key(&AgentSpec::new("test"), 1),
            spec: Box::new(AgentSpec::new("test")),
            attempt: 1,
            defaults: None,
        },
        RunEvent::AgentFinished {
            id: "agent-1".into(),
            outcome: AgentOutcome::Completed {
                text: "done".into(),
                value: None,
                worktree: Some(WorktreeInfo {
                    base_commit: None,
                    path: tree.clone(),
                    branch: "test".into(),
                    changed: true,
                    snapshot: Some("internal".into()),
                }),
            },
        },
        RunEvent::AgentFinished {
            id: "agent-2".into(),
            outcome: AgentOutcome::Failed {
                reason: "failure detail".into(),
                kind: wf_core::FailureKind::Generic,
                retryable: false,
            },
        },
        RunEvent::Limit {
            message: "budget exhausted".into(),
        },
        RunEvent::RunFinished {
            status: RunStatus::Completed,
            result: Some(json!("x".repeat(70_000))),
        },
    ] {
        wf_store::append_event(&dir, &event).unwrap();
    }
    let mut state = codex_wf::runner::status(&dir).unwrap();
    codex_wf::runner::write_json(
        &dir.result_path(),
        &json!({"result":"x".repeat(70_000),"status":{"type":"completed"}}),
    )
    .unwrap();
    state.status = "completed".into();
    state.save(&dir).unwrap();
    let envelope = codex_wf::mcp::result_envelope(&dir).unwrap();
    assert_eq!(envelope["agents"]["failed"], 1);
    assert_eq!(envelope["limits"][0], "budget exhausted");
    assert_eq!(envelope["failures"][0]["reason"], "failure detail");
    assert_eq!(envelope["worktrees"][0]["path"], json!(tree));
    assert!(envelope["worktrees"][0].get("snapshot").is_none());
    assert!(envelope["result"].is_null());
    assert_eq!(envelope["resultPath"], json!(dir.result_path()));
    assert!(envelope["tokens"]["total"].is_null());
    state.status = "running".into();
    state.save(&dir).unwrap();
    let _lease = wf_store::RunLock::acquire(&dir).unwrap();
    assert!(codex_wf::mcp::result_envelope(&dir).unwrap()["resultPath"].is_null());
}

#[test]
fn typescript_args_schema_is_enforced_and_included_in_dry_run() {
    let root = tempfile::tempdir().unwrap();
    let state = root.path().join("state");
    let source = "export const meta={name:'typed',description:'fixture',argsSchema:{type:'object',required:['count'],properties:{count:{type:'integer'}}}} as const; const count: number = args.count; return count;";
    let request = |count: serde_json::Value| codex_wf::mcp::RunWorkflowRequest {
        script: Some(source.into()),
        cwd: Some(root.path().into()),
        args: Some(serde_json::json!({ "count": count })),
        dry_run: true,
        ..Default::default()
    };
    let error = inspect_workflow(&state, request("bad".into())).unwrap_err();
    assert!(error.contains("/count"), "{error}");
    let preview = inspect_workflow(&state, request(4.into()))
        .unwrap()
        .dry_run();
    assert_eq!(
        preview["meta"]["argsSchema"]["properties"]["count"]["type"],
        "integer"
    );
    assert!(preview["preview"].as_str().unwrap().contains("Args schema"));
    assert!(!state.exists());
}

#[test]
fn saved_typescript_workflow_keeps_its_extension() {
    let root = tempfile::tempdir().unwrap();
    let source = "export const meta={name:'typed',description:'fixture'}; const value: number = 42; return value;";
    let run = codex_wf::commands::prepare_run(
        root.path(),
        source,
        &codex_wf::runner::RunConfig::new(root.path().into(), serde_json::Value::Null, None),
    )
    .unwrap();
    let dest = wf_store::Workflows::new(root.path().into())
        .save(&run, wf_store::Scope::Personal, root.path())
        .unwrap();
    assert_eq!(dest.extension().unwrap(), "ts");
    assert_eq!(std::fs::read_to_string(dest).unwrap(), source);
}

#[test]
fn workflow_run_decodes_selective_resume_arguments() {
    let request = serde_json::from_value::<codex_wf::mcp::RunWorkflowRequest>(serde_json::json!({
        "resume_from": "run-fixture",
        "rerun_agents": ["agent-2"],
        "from_phase": "docs",
        "invalidate_on_git_change": true
    }));
    assert!(request.is_ok(), "{request:?}");
}

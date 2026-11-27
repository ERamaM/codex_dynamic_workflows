#![allow(clippy::unwrap_used)] // Temporary fixtures and test assertions only.
use codex_wf::mcp::{PrepareRequest, WorkflowService};
use serde_json::{Value, json};
use std::{
    cell::Cell,
    time::{Duration, Instant},
};

const SCRIPT: &str = "export const meta={name:'mcp',description:'approval test'}; throw Error('must not run during prepare');";
fn request(cwd: &std::path::Path) -> PrepareRequest {
    serde_json::from_value(json!({"script":SCRIPT,"cwd":cwd,"args":{"x":1},"budget":100})).unwrap()
}
#[tokio::test]
async fn saved_workflow_runs_with_args_after_service_restart() {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join(".git")).unwrap();
    let mut service = WorkflowService::new(root.path().into());
    let mut req = request(root.path());
    req.script =
        Some("export const meta={name:'saved',description:'reuse'}; return args.value;".into());
    let prepared = service.prepare(req).unwrap();
    let dir = codex_wf::commands::select_run(root.path(), Some(&prepared.run_id)).unwrap();
    wf_store::Workflows::new(root.path().into())
        .save(&dir, wf_store::Scope::Personal, root.path())
        .unwrap();
    drop(service);
    let mut service = WorkflowService::new(root.path().into());
    let req = serde_json::from_value(json!({"name":"saved","cwd":root.path(),"args":{"value":42}}))
        .unwrap();
    let prepared = service.prepare(req).unwrap();
    assert!(prepared.preview.contains("saved"));
    let pending = service
        .take(&prepared.token, &prepared.preview, Instant::now())
        .unwrap();
    let dir = codex_wf::commands::select_run(root.path(), Some(&prepared.run_id)).unwrap();
    pending.launch(|_| Ok(1)).unwrap();
    let backend = std::sync::Arc::new(wf_core::fake::FakeBackend::new(vec![]));
    let result = codex_wf::runner::execute(dir, backend).await.unwrap();
    assert_eq!(result.result, json!(42));
}
#[test]
fn prepare_preview_shows_exact_json_argument_types() {
    let root = tempfile::tempdir().unwrap();
    for args in [json!([4, 5]), json!("[4,5]"), json!({"value":42})] {
        let mut service = WorkflowService::new(root.path().into());
        let mut req = request(root.path());
        req.args = Some(args.clone());
        let prepared = service.prepare(req).unwrap();
        assert!(
            prepared.preview.contains(&format!("Args (JSON): {args}\n")),
            "{}",
            prepared.preview
        );
    }
}
#[test]
fn prepare_schema_declares_concrete_json_argument_types_for_native_clients() {
    let schema = serde_json::to_value(schemars::schema_for!(PrepareRequest)).unwrap();
    assert_eq!(
        schema["properties"]["args"]["type"],
        json!(["array", "boolean", "null", "number", "object", "string"])
    );
}
#[test]
fn prepare_reports_syntax_error_with_line_and_starts_nothing() {
    let root = tempfile::tempdir().unwrap();
    let mut service = WorkflowService::new(root.path().into());
    let mut req = request(root.path());
    req.script = Some("export const meta={name:'bad',description:'bad'};\n const =;".into());
    assert!(service.prepare(req).unwrap_err().contains("line"));
    assert!(!root.path().join("runs").exists());
    let prepared = service.prepare(request(root.path())).unwrap();
    assert!(prepared.preview.contains("ReadOnly"));
    let dir = codex_wf::commands::select_run(root.path(), Some(&prepared.run_id)).unwrap();
    assert_eq!(codex_wf::runner::status(&dir).unwrap().status, "prepared");
    assert!(!dir.events_path().exists());
}
#[test]
fn prepare_rejects_danger_full_access() {
    let root = tempfile::tempdir().unwrap();
    let mut service = WorkflowService::new(root.path().into());
    let mut req = request(root.path());
    req.script = Some(SCRIPT.replace(
        "description:'approval test'",
        "description:'approval test',sandbox:'danger-full-access'",
    ));
    assert!(service.prepare(req).is_err());
    assert!(!root.path().join("runs").exists());
}
#[test]
fn token_is_single_use_and_expires_and_preview_must_match() {
    let root = tempfile::tempdir().unwrap();
    let mut service = WorkflowService::new(root.path().into());
    assert!(service.take("unknown", "", Instant::now()).is_err());
    let prepared = service.prepare(request(root.path())).unwrap();
    assert!(
        service
            .take(&prepared.token, "other preview", Instant::now())
            .is_err()
    );
    assert!(
        service
            .take(&prepared.token, &prepared.preview, Instant::now())
            .is_err()
    );
    let prepared = service.prepare(request(root.path())).unwrap();
    assert!(
        service
            .take(
                &prepared.token,
                &prepared.preview,
                Instant::now() + Duration::from_secs(901)
            )
            .is_err()
    );
    let prepared = service.prepare(request(root.path())).unwrap();
    service
        .take(&prepared.token, &prepared.preview, Instant::now())
        .unwrap();
    assert!(
        service
            .take(&prepared.token, &prepared.preview, Instant::now())
            .is_err()
    );
}
#[test]
fn token_is_invalid_if_script_args_cwd_or_budget_changed() {
    for field in ["script", "args", "cwd", "budget", "meta"] {
        let root = tempfile::tempdir().unwrap();
        let mut service = WorkflowService::new(root.path().into());
        let prepared = service.prepare(request(root.path())).unwrap();
        let dir = codex_wf::commands::select_run(root.path(), Some(&prepared.run_id)).unwrap();
        if field == "script" {
            std::fs::write(dir.script_path(), SCRIPT.replace("must not", "changed")).unwrap();
        } else if field == "meta" {
            std::fs::write(dir.path().join("meta.json"), "{}").unwrap();
        } else {
            let path = dir.path().join("run.json");
            let mut config: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
            config[field] = match field {
                "budget" => json!(101),
                "args" => json!({"x":2}),
                _ => json!(root.path().join("other")),
            };
            std::fs::write(path, serde_json::to_vec(&config).unwrap()).unwrap();
        }
        assert!(
            service
                .take(&prepared.token, &prepared.preview, Instant::now())
                .is_err(),
            "{field}"
        );
    }
}
#[test]
fn changed_files_are_rechecked_before_direct_launch() {
    let root = tempfile::tempdir().unwrap();
    let mut service = WorkflowService::new(root.path().into());
    let prepared = service.prepare(request(root.path())).unwrap();
    let pending = service
        .take(&prepared.token, &prepared.preview, Instant::now())
        .unwrap();
    let launches = Cell::new(0);
    let dir = codex_wf::commands::select_run(root.path(), Some(&prepared.run_id)).unwrap();
    std::fs::write(dir.script_path(), SCRIPT.replace("must not", "changed")).unwrap();
    assert!(
        pending
            .launch(|_| {
                launches.set(launches.get() + 1);
                Ok(42)
            })
            .is_err()
    );
    assert_eq!(launches.get(), 0);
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
    let mut service = WorkflowService::new(root.path().into());
    let req = || {
        serde_json::from_value(
            json!({"resume_from":id,"force":true,"script":source.replace("return 1", "return 2")}),
        )
        .unwrap()
    };
    let prepared = service.prepare(req()).unwrap();
    assert!(
        prepared
            .preview
            .contains(&format!("Resume {id}: at most 0 cached agents"))
    );
    // Preparing or consuming a token alone must not modify the original run.
    let _unlaunched = service
        .take(&prepared.token, &prepared.preview, Instant::now())
        .unwrap();
    assert_eq!(std::fs::read_to_string(dir.script_path()).unwrap(), source);
    let prepared = service.prepare(req()).unwrap();
    let pending = service
        .take(&prepared.token, &prepared.preview, Instant::now())
        .unwrap();
    std::fs::write(
        dir.script_path(),
        format!("{source}\n// changed after preview"),
    )
    .unwrap();
    assert!(
        pending
            .launch(|_| unreachable!("modified resume must not launch"))
            .is_err()
    );
    std::fs::write(dir.script_path(), source).unwrap();
    let prepared = service.prepare(req()).unwrap();
    let resumed = service
        .take(&prepared.token, &prepared.preview, Instant::now())
        .unwrap()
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
async fn resume_cleans_staging_dir_and_preserves_source_path() {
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
    let mut service = WorkflowService::new(root.path().into());
    let request = || {
        serde_json::from_value(
            json!({"resume_from":id,"force":true,"script":source.replace("return 1", "return 2")}),
        )
        .unwrap()
    };
    let prepared = service.prepare(request()).unwrap();
    assert!(
        service
            .take(&prepared.token, &prepared.preview, Instant::now())
            .unwrap()
            .launch(|_| Err("fixture launch failed".into()))
            .is_err()
    );
    assert_eq!(codex_wf::runner::status(&dir).unwrap().status, "completed");
    assert_eq!(std::fs::read_to_string(dir.script_path()).unwrap(), source);
    let prepared = service.prepare(request()).unwrap();
    service
        .take(&prepared.token, &prepared.preview, Instant::now())
        .unwrap()
        .launch(|_| Ok(123))
        .unwrap();
    let original_after = codex_wf::runner::RunConfig::load(&dir).unwrap();
    assert_eq!(original_after.source_path, Some(source_path));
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

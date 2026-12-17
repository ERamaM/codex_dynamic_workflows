#![allow(clippy::unwrap_used)] // Temporary filesystem fixtures and assertions only.
use std::fs;
use wf_store::{BUILTIN_WORKFLOWS, RunDir, Scope, Workflows};

fn project() -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    fs::create_dir(root.path().join(".git")).unwrap();
    root
}
fn saved(cwd: &std::path::Path, name: &str, text: &str) {
    let dir = cwd.join(".codex-wf/workflows");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join(format!("{name}.js")), text).unwrap();
}
fn run(root: &std::path::Path, name: &str) -> RunDir {
    let run = RunDir::create(root, "save").unwrap();
    fs::write(
        run.path().join("meta.json"),
        serde_json::to_vec(&serde_json::json!({"name":name})).unwrap(),
    )
    .unwrap();
    fs::write(run.script_path(), "return args;").unwrap();
    run
}
#[test]
fn project_workflow_overrides_personal() {
    let root = project();
    let personal = tempfile::tempdir().unwrap();
    fs::create_dir(personal.path().join("workflows")).unwrap();
    fs::write(personal.path().join("workflows/audit.js"), "personal").unwrap();
    saved(root.path(), "audit", "project");
    let workflows = Workflows::new(personal.path().into());
    let found = workflows.find(root.path()).unwrap();
    assert_eq!(found.len(), BUILTIN_WORKFLOWS.len() + 1);
    assert_eq!(
        found
            .iter()
            .find(|workflow| workflow.name == "audit")
            .unwrap()
            .source
            .read_text()
            .unwrap(),
        "project"
    );
}
#[test]
fn closest_project_directory_wins() {
    let root = project();
    let personal = tempfile::tempdir().unwrap();
    let child = root.path().join("packages/one");
    fs::create_dir_all(&child).unwrap();
    saved(root.path(), "audit", "root");
    saved(&child, "audit", "closest");
    let found = Workflows::new(personal.path().into()).find(&child).unwrap();
    assert_eq!(
        found
            .iter()
            .find(|workflow| workflow.name == "audit")
            .unwrap()
            .source
            .read_text()
            .unwrap(),
        "closest"
    );
}

#[test]
fn discovery_accepts_uppercase_js_extensions() {
    let root = project();
    let workflow_dir = root.path().join(".codex-wf/workflows");
    fs::create_dir_all(&workflow_dir).unwrap();
    fs::write(workflow_dir.join("Review.JS"), "return 1;").unwrap();
    assert!(
        Workflows::new(root.path().join("state"))
            .find(root.path())
            .unwrap()
            .iter()
            .any(|workflow| workflow.name == "Review")
    );
}

#[cfg(unix)]
#[test]
fn workflows_find_rejects_symlinked_cwd_and_case_collision() {
    let root = project();
    let aliases = tempfile::tempdir().unwrap();
    let linked = aliases.path().join("cwd");
    std::os::unix::fs::symlink(root.path(), &linked).unwrap();
    let workflows = Workflows::new(aliases.path().join("state"));
    assert!(
        workflows
            .find(&linked)
            .unwrap_err()
            .to_string()
            .contains("links")
    );
    saved(root.path(), "Review", "return 1;");
    saved(root.path(), "review", "return 2;");
    assert!(
        workflows
            .find(root.path())
            .unwrap_err()
            .to_string()
            .contains("ambiguous workflow")
    );
}
#[test]
fn save_rejects_path_traversal_in_name() {
    for name in [
        "../escape",
        "x\\escape",
        "..",
        "x:stream",
        "CON",
        "a..b",
        "trailing.",
    ] {
        let root = project();
        let personal = tempfile::tempdir().unwrap();
        let run = run(root.path(), name);
        assert!(
            Workflows::new(personal.path().into())
                .save(&run, Scope::Project, root.path())
                .is_err(),
            "{name}"
        );
        assert!(!root.path().join(".codex-wf").exists());
    }
}
#[test]
fn save_never_overwrites_existing_workflow() {
    let root = project();
    let personal = tempfile::tempdir().unwrap();
    let run = run(root.path(), "audit");
    let workflows = Workflows::new(personal.path().into());
    let path = workflows.save(&run, Scope::Project, root.path()).unwrap();
    assert!(workflows.save(&run, Scope::Project, root.path()).is_err());
    assert_eq!(fs::read_to_string(path).unwrap(), "return args;");
    assert!(
        workflows
            .save(&run, Scope::Personal, root.path())
            .unwrap()
            .starts_with(personal.path())
    );
}

#[test]
fn save_refuses_builtin_scope() {
    let root = project();
    let personal = tempfile::tempdir().unwrap();
    let run = run(root.path(), "audit");
    assert!(
        Workflows::new(personal.path().into())
            .save(&run, Scope::Builtin, root.path())
            .is_err()
    );
}

#[test]
fn builtin_workflow_is_available_without_writing_files() {
    let root = project();
    let personal = tempfile::tempdir().unwrap();
    let found = Workflows::new(personal.path().into())
        .find(root.path())
        .unwrap();
    let builtin = found
        .iter()
        .find(|workflow| workflow.name == "code-review")
        .unwrap();
    assert_eq!(builtin.scope, Scope::Builtin);
    assert!(
        builtin
            .source
            .read_text()
            .unwrap()
            .contains("name: 'code-review'")
    );
    assert!(!root.path().join(".codex-wf").exists());
}
#[test]
fn ultracode_builtin_is_registered_in_builtin_scope() {
    let root = project();
    let personal = tempfile::tempdir().unwrap();
    let found = Workflows::new(personal.path().into())
        .find(root.path())
        .unwrap();
    let builtin = found
        .iter()
        .find(|workflow| workflow.name == "ultracode")
        .unwrap();
    assert_eq!(builtin.scope, Scope::Builtin);
    assert!(builtin.source.read_text().unwrap().contains("ultracode"));
    assert!(
        BUILTIN_WORKFLOWS
            .iter()
            .any(|(name, _)| *name == "ultracode")
    );
}

#[test]
fn cleanup_claim_prevents_new_runner_lease() {
    let root = tempfile::tempdir().unwrap();
    let dir = run(root.path(), "audit");
    fs::write(dir.path().join(".cleaning"), "").unwrap();
    assert!(wf_store::RunLock::acquire(&dir).is_err());
}
#[cfg(unix)]
#[test]
fn save_refuses_symlink_target() {
    let root = project();
    let outside = tempfile::tempdir().unwrap();
    let run = run(root.path(), "audit");
    std::os::unix::fs::symlink(outside.path(), root.path().join(".codex-wf")).unwrap();
    assert!(
        Workflows::new(outside.path().into())
            .save(&run, Scope::Project, root.path())
            .is_err()
    );
    assert!(!outside.path().join("workflows").exists());
}

#[test]
fn event_replay_waits_for_an_in_progress_append() {
    let root = tempfile::tempdir().unwrap();
    let dir = RunDir::create(root.path(), "locked-read").unwrap();
    let file = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(dir.events_path())
        .unwrap();
    file.lock().unwrap();
    let reader = dir.clone();
    let (sender, receiver) = std::sync::mpsc::channel();
    let thread = std::thread::spawn(move || sender.send(wf_store::read_events(&reader)).unwrap());
    assert!(
        receiver
            .recv_timeout(std::time::Duration::from_millis(100))
            .is_err()
    );
    file.unlock().unwrap();
    assert_eq!(
        receiver
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap()
            .unwrap(),
        vec![]
    );
    thread.join().unwrap();
}

#[test]
fn workflows_find_supports_ts_and_js_and_flags_same_name_collision() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("workflows");
    std::fs::create_dir(&dir).unwrap();
    std::fs::write(dir.join("typed.ts"), "type T = number;").unwrap();
    std::fs::write(dir.join("plain.js"), "return 42;").unwrap();
    let workflows = wf_store::Workflows::new(root.path().into());
    let available = workflows.find(root.path()).unwrap();
    assert!(available.iter().any(|workflow| workflow.name == "typed"));
    assert!(available.iter().any(|workflow| workflow.name == "plain"));
    std::fs::write(dir.join("typed.js"), "return 42;").unwrap();
    assert!(
        workflows
            .find(root.path())
            .unwrap_err()
            .to_string()
            .contains("ambiguous workflow typed")
    );
}

#[tokio::test]
async fn run_sink_persists_high_frequency_events_without_losing_journal_durability() {
    use std::time::Duration;
    use wf_core::{AgentEvent, AgentOutcome, AgentSpec, EventSink, RunEvent};
    let root = tempfile::tempdir().unwrap();
    let run = RunDir::create(root.path(), "async-sink").unwrap();
    let sink = wf_store::RunSink::acquire(&run).unwrap();
    let spec = AgentSpec::new("test");
    sink.emit_async(RunEvent::AgentStarted {
        id: "agent-1".into(),
        key: wf_core::agent_key(&spec, 0),
        spec: Box::new(spec),
        attempt: 1,
        defaults: None,
    })
    .await
    .unwrap();
    assert_eq!(wf_store::read_journal(run.journal_path()).unwrap().len(), 1);
    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(run.events_path())
        .unwrap();
    lock.lock().unwrap();
    let unlock = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(150));
        lock.unlock().unwrap();
    });
    let observation = || RunEvent::AgentUpdate {
        id: "agent-1".into(),
        event: AgentEvent::Heartbeat,
    };
    let blocked =
        tokio::time::timeout(Duration::from_millis(10), sink.emit_async(observation())).await;
    unlock.join().unwrap();
    assert!(blocked.is_err(), "event I/O blocked the runtime thread");
    for _ in 0..512 {
        sink.emit_async(observation()).await.unwrap();
    }
    sink.emit_async(RunEvent::AgentFinished {
        id: "agent-1".into(),
        outcome: AgentOutcome::Stopped,
    })
    .await
    .unwrap();
    let entries = wf_store::read_journal(run.journal_path()).unwrap();
    assert_eq!(
        entries
            .iter()
            .filter_map(wf_store::JournalEntry::seq)
            .collect::<Vec<_>>(),
        [1, 2]
    );
    let events = wf_store::read_events(&run).unwrap();
    assert!(events.len() >= 514);
    assert!(matches!(
        events.last(),
        Some(RunEvent::AgentFinished { .. })
    ));
}

// Offline M23 T2/T4 regressions use temporary fixtures and test-only assertions.
#![allow(clippy::unwrap_used)]

use codex_wf::cli::{CatalogCommand, CatalogExportKind};
use codex_wf::integration::decision::{EvidenceStatus, default_matrix};
use codex_wf::integration::inventory::{SurfaceClassification, parse_observation};
use codex_wf::integration::ui::{
    UiEvidence, VisualStatus, browser_probe, card_resource, classify_visual, negotiate_mcp_app,
};
use codex_wf::mcp::McpServer;
use codex_wf::runner::{RunConfig, RunnerState};
use rmcp::ServiceExt;
use serde_json::{Value, json};
use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::task::JoinHandle;
use wf_core::{
    ControlCommand, EventSink, Limits, RunEvent, RunStatus, SandboxMode,
    fake::{FakeBackend, FakePlan},
};
use wf_engine::{RunInput, Scheduler, parse_script, run_workflow};
use wf_store::{Journal, JournalEntry, RunDir, RunLock, RunSink, StoreError};

const CANARY: &str = "m23-synthetic-canary-not-a-secret";
const SIMPLE_SCRIPT: &str =
    "export const meta={name:'m23-fixture',description:'offline fixture'};return 1;";
const EXPORT_SCRIPT: &str = "export const meta = {\n  name: 'm23-export',\n  description: 'fixture',\n  sandbox: 'read-only',\n  argsSchema: { type: 'object', properties: { prompt: { type: 'string' } }, required: ['prompt'], additionalProperties: false }\n};\nreturn 1;\n";

type McpReader = BufReader<tokio::io::ReadHalf<tokio::io::DuplexStream>>;
type McpWriter = tokio::io::WriteHalf<tokio::io::DuplexStream>;

#[derive(Debug)]
struct DiskFullSink;

impl EventSink for DiskFullSink {
    fn emit(&self, event: &RunEvent) -> Result<(), String> {
        if matches!(event, RunEvent::AgentFinished { .. }) {
            Err("synthetic ENOSPC: no space left on device".into())
        } else {
            Ok(())
        }
    }
}

fn prepared(root: &Path, script: &str) -> RunDir {
    codex_wf::commands::prepare_run(
        root,
        script,
        &RunConfig::new(root.to_path_buf(), Value::Null, None),
    )
    .unwrap()
}

fn export_command(source: PathBuf, output: PathBuf) -> CatalogCommand {
    CatalogCommand::Export {
        source: vec![source],
        kind: CatalogExportKind::Package,
        output,
        namespace: None,
        name: None,
        version: None,
        min_engine: None,
        entry: None,
        args_schema: None,
        capability: vec![],
        sandbox: None,
        provenance: None,
        dependency: vec![],
        license: None,
        description: None,
        tag: vec![],
        example: None,
        origin: None,
        codex_home: None,
        state_root: None,
    }
}

async fn write_frame(writer: &mut (impl tokio::io::AsyncWrite + Unpin), value: Value) {
    let mut bytes = serde_json::to_vec(&value).unwrap();
    bytes.push(b'\n');
    writer.write_all(&bytes).await.unwrap();
    writer.flush().await.unwrap();
}

async fn read_frame(reader: &mut (impl tokio::io::AsyncBufRead + Unpin)) -> Value {
    let mut line = String::new();
    tokio::time::timeout(Duration::from_secs(5), reader.read_line(&mut line))
        .await
        .unwrap()
        .unwrap();
    serde_json::from_str(&line).unwrap()
}

async fn mcp_connect(root: &Path) -> (McpReader, McpWriter, JoinHandle<()>) {
    let server = McpServer::with_launcher(root.into(), |_| Ok(1));
    let (server_io, client_io) = tokio::io::duplex(256 * 1024);
    let task = tokio::spawn(async move {
        server
            .serve(server_io)
            .await
            .unwrap()
            .waiting()
            .await
            .unwrap();
    });
    let (reader, mut writer) = tokio::io::split(client_io);
    let mut reader = BufReader::new(reader);
    write_frame(
        &mut writer,
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"m23","version":"0"}}}),
    )
    .await;
    assert!(read_frame(&mut reader).await.get("error").is_none());
    write_frame(
        &mut writer,
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
    )
    .await;
    (reader, writer, task)
}

async fn mcp_call(
    reader: &mut McpReader,
    writer: &mut McpWriter,
    id: u64,
    name: &str,
    arguments: Value,
    meta: Option<Value>,
) -> Value {
    let mut params = json!({"name": name, "arguments": arguments});
    if let Some(meta) = meta {
        params["_meta"] = meta;
    }
    write_frame(
        writer,
        json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":params}),
    )
    .await;
    read_frame(reader).await
}

fn model_with(run_id: &str, name: &str) -> wf_tui::RunModel {
    let mut model = wf_tui::RunModel::default();
    model.apply(&RunEvent::RunStarted {
        run_id: run_id.into(),
        name: name.into(),
        phases: vec!["Scan".into(), "Review".into()],
    });
    for (id, completed) in [("agent-1", false), ("agent-2", true)] {
        let mut spec = wf_core::AgentSpec::new("prompt café");
        spec.label = Some(format!("label {id}"));
        spec.phase = Some("Scan".into());
        model.apply(&RunEvent::AgentStarted {
            id: id.into(),
            key: wf_core::AgentKey(format!("key-{id}")),
            spec: Box::new(spec),
            attempt: 1,
            defaults: None,
        });
        if completed {
            model.apply(&RunEvent::AgentFinished {
                id: id.into(),
                outcome: wf_core::AgentOutcome::Completed {
                    text: "ok".into(),
                    value: None,
                    worktree: None,
                },
            });
        }
    }
    model
}

fn render_text(state: &wf_tui::RenderState<'_>, width: u16, height: u16) -> String {
    use ratatui::{Terminal, backend::TestBackend};
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal.draw(|frame| wf_tui::render(frame, state)).unwrap();
    let buffer = terminal.backend().buffer();
    let mut text = String::new();
    for y in 0..height {
        for x in 0..width {
            text.push_str(buffer.cell((x, y)).unwrap().symbol());
        }
        text.push('\n');
    }
    text
}

#[test]
fn leases_are_exclusive_and_cleanup_claim_blocks_reentry() {
    let root = tempfile::tempdir().unwrap();
    let dir = RunDir::create(root.path(), "m23-lease").unwrap();
    let lease = RunLock::acquire(&dir).unwrap();
    assert!(RunLock::is_held(&dir).unwrap());
    assert!(matches!(
        RunLock::acquire(&dir),
        Err(StoreError::AlreadyRunning(_))
    ));
    assert!(RunSink::acquire(&dir).is_err());
    fs::write(dir.path().join(".cleaning"), b"claimed").unwrap();
    assert!(RunLock::refuse_cleanup(&dir).is_err());
    drop(lease);
    assert!(RunLock::acquire(&dir).is_err());
    assert!(!RunLock::is_held(&dir).unwrap());
    fs::remove_file(dir.path().join(".cleaning")).unwrap();
    let next = RunLock::acquire(&dir).unwrap();
    assert!(RunLock::is_held(&dir).unwrap());
    drop(next);
    assert!(!RunLock::is_held(&dir).unwrap());
}

#[test]
fn rescue_recovers_stale_runner_once_and_marks_unfinished_interrupted() {
    let root = tempfile::tempdir().unwrap();
    let script = "export const meta={name:'m23-recover',description:'fixture'};return 7;";
    let dir = prepared(root.path(), script);
    let sink = RunSink::acquire(&dir).unwrap();
    let mut state: RunnerState = codex_wf::runner::read_json(&dir.state_path()).unwrap();
    state.status = "running".into();
    state.pid = Some(1);
    state.save(&dir).unwrap();
    sink.record_revision(1, "fixture".into()).unwrap();
    sink.emit(&RunEvent::RunStarted {
        run_id: codex_wf::commands::run_id(&dir).unwrap(),
        name: "m23-recover".into(),
        phases: vec![],
    })
    .unwrap();
    codex_wf::runner::write_json(
        &dir.result_path(),
        &json!({"status":{"type":"completed"},"result":7,"revision":1}),
    )
    .unwrap();
    drop(sink);
    let recovered = codex_wf::runner::status(&dir).unwrap();
    assert_eq!(recovered.status, "completed");
    assert_eq!(recovered.pid, None);
    let first = wf_store::read_events(&dir).unwrap();
    assert_eq!(
        first
            .iter()
            .filter(|event| matches!(event, RunEvent::RunFinished { .. }))
            .count(),
        1
    );
    let second = codex_wf::runner::status(&dir).unwrap();
    assert_eq!(second.status, "completed");
    assert_eq!(wf_store::read_events(&dir).unwrap(), first);
    let other = prepared(root.path(), script);
    let mut abandoned: RunnerState = codex_wf::runner::read_json(&other.state_path()).unwrap();
    abandoned.status = "paused".into();
    abandoned.paused = true;
    abandoned.pid = Some(1);
    abandoned.save(&other).unwrap();
    let interrupted = codex_wf::runner::status(&other).unwrap();
    assert_eq!(interrupted.status, "interrupted");
    assert!(!interrupted.paused);
    assert_eq!(interrupted.pid, None);
}

#[test]
fn checkpoint_rescue_rejects_stale_preview_and_preserves_later_user_bytes() {
    let root = tempfile::tempdir().unwrap();
    let dir = RunDir::create(root.path(), "m23-checkpoint").unwrap();
    let worktrees = dir.path().join("worktrees/w");
    fs::create_dir_all(&worktrees).unwrap();
    fs::write(worktrees.join("a.txt"), b"changed").unwrap();
    let canary = b"m23-checkpoint-canary-original";
    let id = wf_store::checkpoint::capture(
        &dir,
        "phase",
        1,
        json!({"partial": false}),
        vec![wf_store::checkpoint::FileChange {
            path: "worktrees/w/a.txt".into(),
            before: Some(canary.to_vec()),
            after: Some(b"changed".to_vec()),
        }],
    )
    .unwrap();
    let listed = wf_store::checkpoint::list(&dir).unwrap().to_string();
    assert!(listed.contains(&id));
    assert!(!listed.contains("m23-checkpoint-canary"));
    let first = wf_store::checkpoint::preview(&dir, &id, "owner").unwrap();
    let hash = first["previewHash"].as_str().unwrap().to_owned();
    assert_eq!(first["restorable"], true);
    let restored = wf_store::checkpoint::restore(&dir, &id, "owner", &hash).unwrap();
    assert_eq!(restored["restored"], true);
    assert_eq!(fs::read(worktrees.join("a.txt")).unwrap(), canary);
    assert!(wf_store::checkpoint::restore(&dir, &id, "owner", &hash).is_err());
    fs::write(worktrees.join("a.txt"), b"later user edit").unwrap();
    let conflict = wf_store::checkpoint::preview(&dir, &id, "owner").unwrap();
    assert_eq!(conflict["restorable"], false);
    assert_eq!(conflict["conflicts"].as_array().unwrap().len(), 1);
    let conflict_hash = conflict["previewHash"].as_str().unwrap().to_owned();
    assert!(wf_store::checkpoint::restore(&dir, &id, "owner", &conflict_hash).is_err());
    assert_eq!(
        fs::read(worktrees.join("a.txt")).unwrap(),
        b"later user edit"
    );
}

#[test]
fn jsonl_repair_only_trims_crash_tails_and_rejects_corrupt_complete_records() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("journal.jsonl");
    let entry = JournalEntry::ScriptRevision {
        revision: 1,
        sha256: "synthetic".into(),
    };
    let mut journal = Journal::open(&path).unwrap();
    journal.append(&entry).unwrap();
    drop(journal);
    {
        let mut append = OpenOptions::new().append(true).open(&path).unwrap();
        append.write_all(b"{\"type\":\0\0").unwrap();
    }
    let mut repaired = Journal::open(&path).unwrap();
    repaired.append(&entry).unwrap();
    assert_eq!(repaired.read_all().unwrap(), vec![entry.clone(), entry]);
    drop(repaired);
    fs::write(
        &path,
        b"not-json\n{\"type\":\"script_revision\",\"revision\":1,\"sha256\":\"x\"}\n",
    )
    .unwrap();
    let journal_result = wf_store::read_journal(&path);
    assert!(matches!(
        journal_result,
        Err(StoreError::Corrupt { line: 1, .. })
    ));

    let dir = RunDir::create(root.path(), "m23-jsonl").unwrap();
    let event = RunEvent::Log {
        message: "café 日本語".into(),
    };
    wf_store::append_event(&dir, &event).unwrap();
    let mut bytes = serde_json::to_vec(&RunEvent::Log {
        message: "truncated 界".into(),
    })
    .unwrap();
    let cut = bytes.iter().position(|byte| *byte >= 0x80).unwrap() + 1;
    bytes.truncate(cut);
    {
        let mut file = OpenOptions::new()
            .append(true)
            .open(dir.events_path())
            .unwrap();
        file.write_all(&bytes).unwrap();
    }
    assert_eq!(wf_store::read_events(&dir).unwrap(), vec![event.clone()]);
    wf_store::append_event(&dir, &event).unwrap();
    assert_eq!(
        wf_store::read_events(&dir).unwrap(),
        vec![event.clone(), event]
    );
    fs::write(dir.events_path(), b"not json\n").unwrap();
    let event_result = wf_store::read_events(&dir);
    assert!(matches!(
        event_result,
        Err(StoreError::Corrupt { line: 1, .. })
    ));
}

#[tokio::test]
async fn injected_disk_full_failure_is_fatal_and_never_caught_by_script() {
    let backend = Arc::new(FakeBackend::new(vec![FakePlan {
        delay: Duration::ZERO,
        events: vec![],
        outcome: wf_core::AgentOutcome::Completed {
            text: "ok".into(),
            value: None,
            worktree: None,
        },
    }]));
    let scheduler = Scheduler::new(backend, Limits::default(), None)
        .unwrap()
        .with_sink(Arc::new(DiskFullSink));
    let script = parse_script(
        "export const meta={name:'m23-disk-full',description:'fixture'}; try { await agent('one'); } catch {} return 42;",
    )
    .unwrap();
    let output = run_workflow(
        RunInput {
            root_identity: None,
            script,
            args: Value::Null,
            budget_total: None,
            limits: Limits::default(),
        },
        Arc::new(scheduler),
    )
    .await;
    let failed = matches!(
        &output.status,
        RunStatus::Failed { message } if message.contains("synthetic ENOSPC")
    );
    let status = &output.status;
    assert!(failed, "{status:?}");
    assert_ne!(output.result, json!(42));
}

#[tokio::test]
async fn stale_controls_are_rejected_and_redact_messages() {
    let root = tempfile::tempdir().unwrap();
    let dir = prepared(root.path(), SIMPLE_SCRIPT);
    let error = codex_wf::control::send(&dir, &ControlCommand::Status)
        .await
        .unwrap_err();
    assert!(error.contains("not alive"), "{error}");
    let mut state: RunnerState = codex_wf::runner::read_json(&dir.state_path()).unwrap();
    state.status = "completed".into();
    state.save(&dir).unwrap();
    for command in [
        ControlCommand::InspectAgent {
            id: "agent-1".into(),
            generation: 1,
        },
        ControlCommand::StopAgent {
            id: "agent-1".into(),
            generation: 1,
        },
        ControlCommand::SteerAgent {
            id: "agent-1".into(),
            generation: 1,
            message: CANARY.into(),
        },
    ] {
        let error = codex_wf::control::send(&dir, &command).await.unwrap_err();
        assert!(error.contains("completed"), "{error}");
    }
    let debug = format!(
        "{:?}",
        ControlCommand::SteerAgent {
            id: "agent-1".into(),
            generation: 1,
            message: CANARY.into(),
        }
    );
    assert!(!debug.contains(CANARY));
    assert!(debug.contains("<redacted>"));
    let scheduler =
        Scheduler::new(Arc::new(FakeBackend::new(vec![])), Limits::default(), None).unwrap();
    let error = scheduler.inspect_agent("agent-1", 1).unwrap_err();
    assert!(error.contains("active"), "{error}");
}

#[test]
fn sandbox_configuration_rejects_dangerous_modes_and_omits_bypass_flags() {
    let root = tempfile::tempdir().unwrap();
    let backend = wf_codex::CodexBackend {
        program: root.path().join("missing-codex-fixture"),
        cwd: root.path().to_path_buf(),
        run_dir: root.path().to_path_buf(),
    };
    for (mode, expected) in [
        (SandboxMode::ReadOnly, "read-only"),
        (SandboxMode::WorkspaceWrite, "workspace-write"),
    ] {
        let mut spec = wf_core::AgentSpec::new("synthetic prompt");
        spec.sandbox = mode;
        let command = wf_codex::build_command(&backend, &spec, None);
        let args: Vec<String> = command
            .args
            .iter()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        assert!(
            args.windows(2)
                .any(|pair| pair[0] == "--sandbox" && pair[1] == expected),
            "{args:?}"
        );
        for forbidden in [
            "danger-full-access",
            "dangerously-bypass-approvals-and-sandbox",
            "ask-for-approval",
        ] {
            assert!(
                args.iter().all(|arg| !arg.contains(forbidden)),
                "unsafe {forbidden} in {args:?}"
            );
        }
        assert_eq!(command.stdin, "synthetic prompt");
    }
    assert!(serde_json::from_str::<SandboxMode>("\"danger-full-access\"").is_err());
    for source in [
        "export const meta={name:'bad',description:'bad',sandbox:'danger-full-access'};return 1;",
        "export const meta={name:'bad',description:'bad',sandbox:'bypass'};return 1;",
    ] {
        assert!(parse_script(source).is_err(), "accepted {source}");
    }
}

#[test]
fn independent_homes_keep_identical_run_ids_and_corruption_isolated() {
    let primary_home = tempfile::tempdir().unwrap();
    let secondary_home = tempfile::tempdir().unwrap();
    let primary_run = RunDir::create(primary_home.path(), "shared-run").unwrap();
    let secondary_run = RunDir::create(secondary_home.path(), "shared-run").unwrap();
    let primary_event = RunEvent::Log {
        message: "home-a".into(),
    };
    let secondary_event = RunEvent::Log {
        message: "home-b".into(),
    };
    wf_store::append_event(&primary_run, &primary_event).unwrap();
    wf_store::append_event(&secondary_run, &secondary_event).unwrap();
    assert_eq!(
        wf_store::read_events(&primary_run).unwrap(),
        vec![primary_event]
    );
    assert_eq!(
        wf_store::read_events(&secondary_run).unwrap(),
        vec![secondary_event.clone()]
    );
    fs::write(primary_run.events_path(), b"corrupt\n").unwrap();
    assert!(wf_store::read_events(&primary_run).is_err());
    assert_eq!(
        wf_store::read_events(&secondary_run).unwrap(),
        vec![secondary_event]
    );
    let primary_state = prepared(
        primary_home.path(),
        "export const meta={name:'a',description:'a'};return 1;",
    );
    let secondary_state = prepared(
        secondary_home.path(),
        "export const meta={name:'b',description:'b'};return 2;",
    );
    assert_ne!(primary_state.path(), secondary_state.path());
    assert_ne!(
        codex_wf::commands::run_id(&primary_state).unwrap(),
        codex_wf::commands::run_id(&secondary_state).unwrap()
    );
    assert_eq!(RunConfig::load(&primary_state).unwrap().args, Value::Null);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::symlink_metadata(primary_run.agents_dir())
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode & 0o077, 0);
    }
}

#[tokio::test]
async fn unicode_paths_names_and_prompts_survive_prepare_and_execute() {
    let fixture = tempfile::Builder::new()
        .prefix("m23 café 日本語 ")
        .tempdir()
        .unwrap();
    let root = fixture.path().join("estado músico 日本");
    fs::create_dir(&root).unwrap();
    let repo_path = fixture.path().join("repositorio ñ");
    fs::create_dir_all(&repo_path).unwrap();
    let repo = wf_store::canonicalize_display(&repo_path).unwrap();
    let meta_name = "revisión-日本語";
    let script = format!(
        "export const meta={{name:'{meta_name}',description:'café 界'}}; return {{saludo:'hola 🎼', numeros:[1,2]}};"
    );
    let dir = codex_wf::commands::prepare_run(
        &root,
        &script,
        &RunConfig::new(repo.clone(), json!({"tema": "música"}), None),
    )
    .unwrap();
    let output = codex_wf::runner::execute(dir.clone(), Arc::new(FakeBackend::new(vec![])))
        .await
        .unwrap();
    assert_eq!(output.status, RunStatus::Completed);
    assert_eq!(output.result["saludo"], "hola 🎼");
    let events = wf_store::read_events(&dir).unwrap();
    let has_started_name = events.iter().any(
        |event| matches!(event, RunEvent::RunStarted { name, .. } if name.as_str() == meta_name),
    );
    assert!(has_started_name);
    let loaded = RunConfig::load(&dir).unwrap();
    assert_eq!(loaded.cwd, repo);
    assert_eq!(loaded.args["tema"], "música");
}

#[test]
fn slow_event_consumer_batches_never_skip_reorder_or_hide_corruption() {
    let root = tempfile::tempdir().unwrap();
    let dir = RunDir::create(root.path(), "m23-slow").unwrap();
    for index in 0..5 {
        wf_store::append_event(
            &dir,
            &RunEvent::Log {
                message: format!("evento {index}"),
            },
        )
        .unwrap();
    }
    let mut reader = wf_tui::EventReader::open(dir.events_path());
    let mut seen = Vec::new();
    for _ in 0..5 {
        let batch = reader.poll_observed_batch(1).unwrap();
        assert_eq!(batch.len(), 1);
        for record in batch {
            seen.push(record.event);
        }
    }
    let expected: Vec<RunEvent> = (0..5)
        .map(|index| RunEvent::Log {
            message: format!("evento {index}"),
        })
        .collect();
    assert_eq!(seen, expected);
    assert!(reader.poll_observed_batch(1).unwrap().is_empty());
    fs::write(dir.events_path(), b"not-json\n").unwrap();
    let mut corrupt = wf_tui::EventReader::open(dir.events_path());
    assert!(corrupt.poll().is_err());
    assert!(corrupt.poll().is_err());
}

#[test]
fn privacy_socket_dirs_and_checkpoint_files_are_private() {
    let root = tempfile::tempdir().unwrap();
    let socket_dir = root.path().join("socket-private");
    fs::create_dir(&socket_dir).unwrap();
    wf_codex::private_socket_dir(&socket_dir).unwrap();
    let run = RunDir::create(root.path(), "m23-private").unwrap();
    let checkpoint = wf_store::checkpoint::capture(
        &run,
        "phase",
        1,
        json!({"partial": false}),
        vec![wf_store::checkpoint::FileChange {
            path: "worktrees/w/a.txt".into(),
            before: Some(b"private canary".to_vec()),
            after: Some(b"snapshot".to_vec()),
        }],
    )
    .unwrap();
    let listed = wf_store::checkpoint::list(&run).unwrap().to_string();
    assert!(listed.contains(&checkpoint));
    assert!(!listed.contains("private canary"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |path: &Path| fs::symlink_metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&socket_dir) & 0o077, 0);
        assert_eq!(mode(run.path()) & 0o077, 0);
        assert_eq!(mode(&run.agents_dir()) & 0o077, 0);
        assert_eq!(mode(&run.path().join("checkpoints")) & 0o077, 0);
        let manifest = run
            .path()
            .join("checkpoints")
            .join(format!("{checkpoint}.json"));
        assert_eq!(mode(&manifest) & 0o077, 0);
    }
}

#[test]
fn privacy_ui_cards_and_exported_artifacts_omit_synthetic_canary() {
    let resource = card_resource(
        "m23 <img src=x> canary",
        "running",
        "<b>m23-synthetic-canary</b>",
    )
    .unwrap();
    assert!(resource.html.contains("&lt;img src=x&gt;"));
    assert!(!resource.html.contains("<img src=x>"));
    assert!(
        resource
            .html
            .contains("&lt;b&gt;m23-synthetic-canary&lt;/b&gt;")
    );
    assert!(!resource.html.contains("<b>m23-synthetic-canary</b>"));
    assert!(!resource.text_fallback.contains("token="));
    let negotiation = negotiate_mcp_app(&json!({}));
    assert!(!negotiation.renderer);
    assert!(!negotiation.model_visible_url.contains("token="));
    let root = tempfile::tempdir().unwrap();
    let state_root = root.path().join("state");
    let source = root.path().join("source");
    fs::create_dir_all(&source).unwrap();
    fs::write(source.join("workflow.js"), EXPORT_SCRIPT).unwrap();
    fs::write(source.join(".env.local"), CANARY).unwrap();
    let output = root.path().join("m23.wfpkg");
    let command = || export_command(source.clone(), output.clone());
    assert!(codex_wf::commands::catalog::execute(&state_root, &command()).is_err());
    assert!(!output.exists());
    fs::remove_file(source.join(".env.local")).unwrap();
    let result = codex_wf::commands::catalog::execute(&state_root, &command()).unwrap();
    let bytes = fs::read(&output).unwrap();
    let package = wf_store::package::decode(&bytes).unwrap();
    assert_eq!(package.files.len(), 1);
    assert!(package.files.contains_key("workflow.js"));
    let encoded = String::from_utf8_lossy(&bytes);
    let state_root_text = state_root.to_string_lossy().into_owned();
    assert!(!encoded.contains(CANARY));
    assert!(!encoded.contains(&state_root_text));
    assert!(!result.to_string().contains(CANARY));
}

#[test]
fn client_matrix_is_final_version_and_marks_native_clients_unknown() {
    let matrix = default_matrix();
    let version = env!("CARGO_PKG_VERSION");
    let mut clients = Vec::new();
    for row in &matrix.rows {
        let client = row.client.as_str();
        clients.push(client);
        assert_eq!(row.cells.len(), 8, "{client}");
        for (column, cell) in &row.cells {
            assert_eq!(cell.version, version, "{client}:{column}");
            assert!(!cell.evidence.trim().is_empty(), "{client}:{column}");
            if matches!(column.as_str(), "browser" | "card") {
                assert_ne!(cell.status, EvidenceStatus::Supported, "{client}:{column}");
            }
        }
        if client != "offline-router" {
            for cell in row.cells.values() {
                assert_eq!(cell.status, EvidenceStatus::Unknown, "{client}");
            }
        }
    }
    for expected in [
        "offline-router",
        "cli-windows",
        "cli-wsl",
        "desktop",
        "ide-extension",
    ] {
        assert!(clients.contains(&expected), "missing {expected}");
    }
    assert!(
        matrix
            .recommendation
            .iter()
            .any(|entry| entry.contains("workflow_run"))
    );
    assert!(
        matrix
            .commands
            .iter()
            .any(|entry| entry.contains("doctor --integration-json"))
    );
    assert!(
        matrix
            .manual_path
            .iter()
            .any(|entry| entry.contains("codex-wf watch"))
    );
    assert!(
        matrix
            .discard_conditions
            .iter()
            .any(|entry| entry.contains("absolute home path"))
    );
}

#[test]
fn client_observation_rejects_future_duplicates_and_unproven_visuals() {
    let v2 = json!({
        "protocolVersion": "2025-11-25",
        "server": {"version": env!("CARGO_PKG_VERSION")},
        "tools": [
            {"name": "workflow_run"},
            {"name": "workflow_control"},
            {"name": "workflow_status"},
            {"name": "workflow_result"},
            {"name": "workflow_wait"}
        ],
        "capabilities": {
            "progress": true,
            "elicitation": false,
            "ui": {"declared": true, "interactionDemonstrated": false}
        }
    });
    let observed = parse_observation(&serde_json::to_vec(&v2).unwrap()).unwrap();
    assert_eq!(observed.classification, SurfaceClassification::V2);
    assert!(observed.capabilities.run_control);
    assert_eq!(observed.capabilities.progress, Some(true));
    assert_eq!(observed.capabilities.ui_declared, Some(true));
    assert_eq!(
        observed.capabilities.ui_interaction_demonstrated,
        Some(false)
    );
    assert!(!observed.capabilities.visual_supported);
    let future = serde_json::to_vec(&json!({
        "protocolVersion": "2099-01-01",
        "tools": [{"name": "workflow_run"}]
    }))
    .unwrap();
    let observed = parse_observation(&future).unwrap();
    assert_eq!(observed.classification, SurfaceClassification::Unknown);
    assert_eq!(observed.protocol_known, Some(false));
    assert!(
        observed
            .warnings
            .iter()
            .any(|warning| warning == "unknown_protocol_version")
    );
    let duplicate = serde_json::to_vec(&json!({
        "protocolVersion": "2025-11-25",
        "tools": [
            {"name": "workflow_run"},
            {"name": "workflow_run"},
            {"name": "workflow_control"}
        ]
    }))
    .unwrap();
    let observed = parse_observation(&duplicate).unwrap();
    assert_eq!(observed.classification, SurfaceClassification::Incomplete);
    assert_eq!(observed.duplicate_tools, vec!["workflow_run"]);
    let unknown_visual = classify_visual(
        true,
        &UiEvidence {
            renderer_negotiated: true,
            interaction_demonstrated: false,
            opened: true,
            closed: true,
        },
    );
    assert_eq!(unknown_visual, VisualStatus::Unknown);
    let supported = classify_visual(
        true,
        &UiEvidence {
            renderer_negotiated: true,
            interaction_demonstrated: true,
            opened: true,
            closed: true,
        },
    );
    assert_eq!(supported, VisualStatus::Supported);
}

#[tokio::test]
async fn text_profile_is_windowless_and_visual_panel_is_optional() {
    let root = tempfile::tempdir().unwrap();
    fs::write(
        root.path().join("config.toml"),
        "[panel]\nsurface = 'text'\nauto_open = false\n",
    )
    .unwrap();
    let (mut reader, mut writer, task) = mcp_connect(root.path()).await;
    let started = mcp_call(
        &mut reader,
        &mut writer,
        2,
        "workflow_run",
        json!({"script":SIMPLE_SCRIPT,"cwd":root.path(),"wait_seconds":0}),
        Some(json!({"threadId":"m23-text"})),
    )
    .await;
    assert_ne!(started["result"]["isError"], true, "{started}");
    let panel = &started["result"]["structuredContent"]["panel"];
    assert_eq!(panel["opened"], false);
    assert_eq!(panel["mode"], "text");
    assert_eq!(panel["fallback"], "text");
    assert_eq!(panel["manual"], true);
    assert!(panel.get("resource").is_none());
    assert!(!started.to_string().contains("token="));
    fs::write(
        root.path().join("config.toml"),
        "[panel]\nsurface = 'auto'\nauto_open = false\n",
    )
    .unwrap();
    let capabilities = json!({
        "extensions": {
            "io.modelcontextprotocol/ui": {"mimeTypes": ["text/html;profile=mcp-app"]}
        }
    });
    let inline = mcp_call(
        &mut reader,
        &mut writer,
        3,
        "workflow_run",
        json!({"script":SIMPLE_SCRIPT,"cwd":root.path(),"wait_seconds":0}),
        Some(json!({
            "threadId": "m23-inline",
            "clientCapabilities": capabilities.clone()
        })),
    )
    .await;
    assert_ne!(inline["result"]["isError"], true, "{inline}");
    let panel = &inline["result"]["structuredContent"]["panel"];
    assert_eq!(panel["opened"], false);
    assert_eq!(panel["mode"], "inline");
    assert_eq!(panel["renderer"], true);
    assert_eq!(panel["resource"]["uri"], "ui://codex-wf/run-card");
    let text_caps = mcp_call(
        &mut reader,
        &mut writer,
        4,
        "workflow_capabilities",
        json!({}),
        Some(json!({"threadId":"m23-text"})),
    )
    .await;
    assert_eq!(
        text_caps["result"]["structuredContent"]["defaultSurface"],
        "text"
    );
    assert_eq!(text_caps["result"]["structuredContent"]["renderer"], false);
    let visual_caps = mcp_call(
        &mut reader,
        &mut writer,
        5,
        "workflow_capabilities",
        json!({"clientCapabilities": capabilities}),
        Some(json!({"threadId":"m23-text"})),
    )
    .await;
    assert_eq!(
        visual_caps["result"]["structuredContent"]["defaultSurface"],
        "inline"
    );
    assert_eq!(visual_caps["result"]["structuredContent"]["renderer"], true);
    drop(writer);
    drop(reader);
    tokio::time::timeout(Duration::from_secs(5), task)
        .await
        .unwrap()
        .unwrap();
}

#[test]
fn keyboard_focus_and_monochrome_contrast_keep_run_identity() {
    let first = model_with("run-a", "primero");
    let mut second = model_with("run-b", "segundo");
    second.terminal = Some(RunStatus::Completed);
    let mut app = wf_tui::App::new(vec![first, second]);
    assert_eq!(app.view, wf_tui::View::Runs);
    let key = |code: wf_tui::terminal::KeyCode| {
        wf_tui::terminal::KeyEvent::new(code, wf_tui::terminal::KeyModifiers::NONE)
    };
    app.handle_key(key(wf_tui::terminal::KeyCode::Down));
    assert_eq!(app.selected_run_id(), Some("run-b"));
    app.handle_key(key(wf_tui::terminal::KeyCode::Enter));
    assert_eq!(app.selected_run_id(), Some("run-b"));
    app.set_alive("run-b", true);
    let pause = app.handle_key(key(wf_tui::terminal::KeyCode::Char('p')));
    assert_eq!(pause, Some(ControlCommand::Pause));
    assert_eq!(app.command_run_id(), Some("run-b"));
    app.extend_runs(vec![model_with("run-c", "tercero")]);
    app.reconcile_selection();
    assert_eq!(app.selected_run_id(), Some("run-b"));
    let mut state = app.render_state();
    state.monochrome = true;
    let screen = render_text(&state, 100, 25);
    for symbol in ["✓", "●"] {
        assert!(screen.contains(symbol), "missing {symbol}: {screen}");
    }
    assert!(
        screen.contains("paused") || screen.contains("●"),
        "{screen}"
    );
}

#[test]
fn long_messages_and_unicode_are_bounded_and_render_without_replacement() {
    assert!(wf_core::validate_steer_message(&"x".repeat(8192)).is_ok());
    assert!(wf_core::validate_steer_message(&"x".repeat(8193)).is_err());
    assert!(wf_core::validate_steer_message(&"é".repeat(4096)).is_ok());
    assert!(wf_core::validate_steer_message(&"é".repeat(4097)).is_err());
    let mut model = model_with("run-long", "revisión 日本語");
    let agent = model.agents.get_mut("agent-1").unwrap();
    agent.spec.prompt = "café 界 👩‍💻 e\u{301}\n".repeat(2000);
    agent.spec.label = Some("partitura 日本語 🎼".repeat(80));
    let mut app = wf_tui::App::new(vec![model]);
    app.view = wf_tui::View::Detail {
        agent: "agent-1".into(),
    };
    let state = app.render_state();
    for width in [20, 60, 120] {
        let screen = render_text(&state, width, 20);
        assert!(!screen.contains('\u{fffd}'), "replacement at {width}");
        assert!(!screen.contains('\u{1b}'), "escape leaked at {width}");
    }
}

#[tokio::test]
async fn mcp_client_disconnect_and_reconnect_keep_run_owned_and_durable() {
    let root = tempfile::tempdir().unwrap();
    let (mut reader, mut writer, task) = mcp_connect(root.path()).await;
    let started = mcp_call(
        &mut reader,
        &mut writer,
        2,
        "workflow_run",
        json!({"script":SIMPLE_SCRIPT,"cwd":root.path(),"wait_seconds":0}),
        Some(json!({"threadId":"m23-client"})),
    )
    .await;
    assert_ne!(started["result"]["isError"], true, "{started}");
    let run_id = started["result"]["structuredContent"]["runId"]
        .as_str()
        .unwrap()
        .to_owned();
    drop(writer);
    drop(reader);
    tokio::time::timeout(Duration::from_secs(5), task)
        .await
        .unwrap()
        .unwrap();
    let (mut reader, mut writer, task) = mcp_connect(root.path()).await;
    let status = mcp_call(
        &mut reader,
        &mut writer,
        3,
        "workflow_status",
        json!({"runId":run_id}),
        Some(json!({"threadId":"m23-client"})),
    )
    .await;
    assert_ne!(status["result"]["isError"], true, "{status}");
    assert_eq!(status["result"]["structuredContent"]["status"], "prepared");
    let dir = codex_wf::commands::select_run(root.path(), Some(&run_id)).unwrap();
    let output = codex_wf::runner::execute(dir, Arc::new(FakeBackend::new(vec![])))
        .await
        .unwrap();
    assert_eq!(output.result, json!(1));
    let result = mcp_call(
        &mut reader,
        &mut writer,
        4,
        "workflow_result",
        json!({"runId":run_id}),
        Some(json!({"threadId":"m23-client"})),
    )
    .await;
    assert_ne!(result["result"]["isError"], true, "{result}");
    assert_eq!(result["result"]["structuredContent"]["status"], "completed");
    assert_eq!(result["result"]["structuredContent"]["result"], json!(1));
    drop(writer);
    drop(reader);
    tokio::time::timeout(Duration::from_secs(5), task)
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn visual_acceptance_transport_is_loopback_manual_and_closes_cleanly() {
    let report = browser_probe().await.unwrap();
    assert_eq!(report.mode, "browser");
    assert!(report.synthetic_data);
    assert!(report.model_url.starts_with("http://127.0.0.1:"));
    assert!(report.origin_rejected);
    assert_eq!(report.origin_status, "403");
    assert!(!report.token_leaked);
    assert!(report.no_renderer_fallback);
    assert!(report.viewer_closed);
    assert!(!report.model_url.contains("token="));
    assert!(!serde_json::to_string(&report).unwrap().contains("token="));
    let no_renderer = negotiate_mcp_app(&json!({}));
    assert!(!no_renderer.renderer);
    assert_eq!(no_renderer.mode, "text-fallback");
    let renderer = negotiate_mcp_app(&json!({
        "extensions": {
            "io.modelcontextprotocol/ui": {"mimeTypes": ["text/html;profile=mcp-app"]}
        }
    }));
    assert!(renderer.renderer);
    assert_eq!(renderer.mode, "mcp-app");
    assert!(renderer.model_visible_url.starts_with("ui://"));
    assert!(!renderer.model_visible_url.contains("token="));
}

#[test]
fn client_acceptance_doc_matches_automated_evidence_and_manual_gaps() {
    let doc = include_str!("../../../docs/client-acceptance.md");
    for expected in [
        "M23",
        "Linux",
        "WSL",
        "Windows",
        "desktop",
        "IDE",
        "m23_",
        "manual",
        "no verificado",
        "CI Linux",
        "mock",
        "navegador",
        "MCP Apps",
    ] {
        assert!(doc.contains(expected), "missing {expected}");
    }
    assert!(!doc.contains("C:\\Users\\"));
    assert!(!doc.contains("/home/"));
}

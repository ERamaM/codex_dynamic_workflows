// Fixture helpers own their synthetic JSON inputs.
#![allow(clippy::needless_pass_by_value)]
#![allow(clippy::unwrap_used, clippy::panic)] // Offline rule fixtures, launchers and assertions only.

use codex_wf::commands::channel_rules::{authorize, trigger, trigger_with};
use codex_wf::runner::RunnerState;
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    thread,
    time::Duration,
};

const OWNER: &str = "owner-1";
const SESSION: &str = "session-1";
const NOW: u64 = 1_000;
const EXPIRES: u64 = 10_000;
const WORKFLOW: &str = "rule-workflow";
const SOURCE: &str = "export const meta = {\n  name: 'rule-workflow',\n  description: 'fixture',\n  sandbox: 'read-only',\n  argsSchema: { type: 'object', required: ['prompt'], properties: { prompt: { type: 'string' } }, additionalProperties: false }\n};\nreturn 1;\n";

struct Fixture {
    _root: tempfile::TempDir,
    _project: tempfile::TempDir,
    root: PathBuf,
    project: PathBuf,
    digest: String,
}

fn fixture() -> Fixture {
    let root = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let project_path = wf_store::canonicalize_display(project.path()).unwrap();
    let dir = project_path.join(".codex-wf/workflows");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(format!("{WORKFLOW}.js")), SOURCE).unwrap();
    Fixture {
        root: root.path().to_path_buf(),
        project: project_path,
        digest: codex_wf::commands::digest(SOURCE.as_bytes()),
        _root: root,
        _project: project,
    }
}

fn create_request(id: &str, digest: &str, sandbox: &str, args: Value, expires: u64) -> Value {
    json!({
        "op": "create",
        "id": id,
        "sourceId": "file-source",
        "kinds": ["file"],
        "filter": "src/",
        "expiresAt": expires,
        "action": {
            "workflow": WORKFLOW,
            "digest": digest,
            "sandbox": sandbox,
            "args": args
        }
    })
}

fn changed(good: &Value, pointer: &str, value: Value) -> Value {
    let mut request = good.clone();
    if pointer == "/action/extra" {
        request["action"]["extra"] = value;
    } else {
        *request.pointer_mut(pointer).unwrap() = value;
    }
    request
}

fn authorize_fixture(fx: &Fixture, id: &str) {
    let request = create_request(
        id,
        &fx.digest,
        "read-only",
        json!({"prompt":"check"}),
        EXPIRES,
    );
    authorize(&fx.root, OWNER, &fx.project, SESSION, &request, NOW).unwrap();
}

fn ingest(fx: &Fixture, event_id: &str, payload: Option<Value>) {
    let mut event = json!({
        "sourceId": "file-source",
        "eventId": event_id,
        "occurredAt": NOW,
        "kind": "file",
        "subject": "src/lib.rs",
        "cursor": format!("source-{event_id}")
    });
    if let Some(payload) = payload {
        event["payload"] = payload;
    }
    wf_watch::channels::dispatch(
        &fx.root,
        OWNER,
        &fx.project,
        SESSION,
        &json!({"op":"ingest","event":event}),
        NOW,
    )
    .unwrap();
}

fn event_cursor(value: &Value) -> Option<u64> {
    value
        .as_u64()
        .or_else(|| value.as_str().and_then(|text| text.parse().ok()))
}

fn pending_event(fx: &Fixture, id: &str, event_id: &str) -> (u64, Value) {
    for request in [json!({"op":"pending"}), json!({"op":"pending","cursor":0})] {
        let pending =
            wf_watch::channels::dispatch(&fx.root, OWNER, &fx.project, SESSION, &request, NOW)
                .unwrap();
        if let Some(events) = pending["events"].as_array() {
            for event in events {
                if event["id"] == id && event["eventId"] == event_id {
                    let cursor = event_cursor(&event["cursor"]).unwrap();
                    return (cursor, event.clone());
                }
            }
        }
        if let Some(events) = pending.as_array() {
            for event in events {
                if event["id"] == id && event["eventId"] == event_id {
                    let cursor = event_cursor(&event["cursor"]).unwrap();
                    return (cursor, event.clone());
                }
            }
        }
    }
    panic!("pending event {event_id} for {id} not found");
}

fn complete_run(root: &Path, run_id: &str) {
    let dir = wf_store::RunDir::open(root, run_id).unwrap();
    RunnerState {
        status: "completed".into(),
        pid: None,
        paused: false,
        endpoint: None,
        updated_at: None,
    }
    .save(&dir)
    .unwrap();
}

fn trigger_error(fx: &Fixture, id: &str, cursor: u64, now_ms: u64) -> String {
    trigger_with(
        &fx.root,
        OWNER,
        &fx.project,
        SESSION,
        &json!({"id":id,"cursor":cursor}),
        now_ms,
        |_dir| Ok(1),
    )
    .unwrap_err()
}

#[test]
fn authorize_requires_registered_workflow_matching_digest_sandbox_args_and_expiry() {
    let fx = fixture();
    let good = create_request(
        "rule-ok",
        &fx.digest,
        "read-only",
        json!({"prompt":"check"}),
        EXPIRES,
    );
    let cases = [
        changed(&good, "/action/workflow", json!("missing-workflow")),
        changed(
            &good,
            "/action/digest",
            json!(codex_wf::commands::digest(b"other")),
        ),
        changed(&good, "/action/sandbox", json!("workspace-write")),
        changed(&good, "/action/sandbox", json!("invalid-sandbox")),
        changed(&good, "/action/args", json!({"prompt": 7})),
        changed(
            &good,
            "/action/args",
            json!({"prompt":"check","extra":true}),
        ),
        changed(&good, "/expiresAt", json!(NOW)),
        changed(&good, "/action/extra", json!("smuggled")),
        changed(&good, "/op", json!("ingest")),
        json!({
            "op":"create","id":"rule-notify","sourceId":"file-source","kinds":["file"],"expiresAt":EXPIRES
        }),
    ];
    for request in cases {
        assert!(
            authorize(&fx.root, OWNER, &fx.project, SESSION, &request, NOW).is_err(),
            "accepted {request}"
        );
    }
    assert!(authorize(&fx.root, OWNER, &fx.project, SESSION, &good, NOW).is_ok());
    let shown = wf_watch::channels::dispatch(
        &fx.root,
        OWNER,
        &fx.project,
        SESSION,
        &json!({"op":"show","id":"rule-ok"}),
        NOW,
    )
    .unwrap();
    assert_eq!(shown["subscription"]["action"]["workflow"], WORKFLOW);
    assert_eq!(
        shown["subscription"]["action"]["digest"],
        fx.digest.as_str()
    );
    assert_eq!(shown["subscription"]["action"]["sandbox"], "read-only");
    assert_eq!(
        shown["subscription"]["action"]["args"],
        json!({"prompt":"check"})
    );
    assert_eq!(shown["subscription"]["expiresAt"], EXPIRES);
    ingest(&fx, "never-runs", None);
    let pending = wf_watch::channels::dispatch(
        &fx.root,
        OWNER,
        &fx.project,
        SESSION,
        &json!({"op":"pending"}),
        NOW,
    )
    .unwrap();
    assert!(
        pending["events"]
            .as_array()
            .into_iter()
            .flatten()
            .all(|event| event["id"] != "rule-notify")
    );
}

#[test]
fn trigger_executes_once_from_pending_cursor_and_never_relaunches_duplicate() {
    let fx = fixture();
    authorize_fixture(&fx, "rule-1");
    ingest(&fx, "event-1", None);
    let (cursor, _event) = pending_event(&fx, "rule-1", "event-1");
    let launches = Arc::new(AtomicUsize::new(0));
    let seen = launches.clone();
    let result = trigger_with(
        &fx.root,
        OWNER,
        &fx.project,
        SESSION,
        &json!({"id":"rule-1","cursor":cursor}),
        NOW,
        move |_dir| {
            seen.fetch_add(1, Ordering::SeqCst);
            Ok(4242)
        },
    )
    .unwrap();
    assert_eq!(launches.load(Ordering::SeqCst), 1);
    assert_eq!(result["id"], "rule-1");
    assert_eq!(result["cursor"], cursor);
    assert_eq!(result["workflow"], WORKFLOW);
    assert!(result["runId"].as_str().is_some());
    let run_id = result["runId"].as_str().unwrap();
    assert!(wf_store::RunDir::open(&fx.root, run_id).is_ok());

    let launches2 = Arc::new(AtomicUsize::new(0));
    let seen2 = launches2.clone();
    assert!(
        trigger_with(
            &fx.root,
            OWNER,
            &fx.project,
            SESSION,
            &json!({"id":"rule-1","cursor":cursor}),
            NOW,
            move |_dir| {
                seen2.fetch_add(1, Ordering::SeqCst);
                Ok(4243)
            },
        )
        .is_err()
    );
    assert_eq!(launches2.load(Ordering::SeqCst), 0);
    assert!(
        trigger(
            &fx.root,
            OWNER,
            &fx.project,
            SESSION,
            &json!({"id":"rule-1","cursor":cursor}),
            NOW,
        )
        .is_err()
    );
}

#[test]
fn trigger_requires_an_existing_pending_cursor_for_this_subscription() {
    let fx = fixture();
    authorize_fixture(&fx, "rule-1");
    ingest(&fx, "event-1", None);
    let (cursor, _) = pending_event(&fx, "rule-1", "event-1");
    let launches = Arc::new(AtomicUsize::new(0));
    for request in [
        json!({"id":"rule-1","cursor":cursor + 99}),
        json!({"id":"other-rule","cursor":cursor}),
        json!({"id":"rule-1"}),
        json!({"id":"rule-1","cursor":"1"}),
    ] {
        let seen = launches.clone();
        assert!(
            trigger_with(
                &fx.root,
                OWNER,
                &fx.project,
                SESSION,
                &request,
                NOW,
                move |_dir| {
                    seen.fetch_add(1, Ordering::SeqCst);
                    Ok(1)
                },
            )
            .is_err(),
            "accepted {request}"
        );
    }
    assert_eq!(launches.load(Ordering::SeqCst), 0);
}

#[test]
fn trigger_revalidates_workflow_and_pauses_subscription_on_authorization_failure() {
    let fx = fixture();
    authorize_fixture(&fx, "rule-1");
    ingest(&fx, "event-1", None);
    let (cursor, _) = pending_event(&fx, "rule-1", "event-1");
    let workflow_path = fx
        .project
        .join(".codex-wf/workflows")
        .join(format!("{WORKFLOW}.js"));
    std::fs::write(&workflow_path, SOURCE.replace("return 1;", "return 2;")).unwrap();
    let error = trigger_error(&fx, "rule-1", cursor, NOW);
    assert!(error.contains("authorization") || error.contains("digest"));
    let shown = wf_watch::channels::dispatch(
        &fx.root,
        OWNER,
        &fx.project,
        SESSION,
        &json!({"op":"show","id":"rule-1"}),
        NOW,
    )
    .unwrap();
    assert_eq!(shown["subscription"]["paused"], json!(true));
    std::fs::write(&workflow_path, SOURCE).unwrap();
    assert!(trigger_error(&fx, "rule-1", cursor, NOW).contains("paused"));
}

#[test]
fn trigger_rejects_expired_deleted_or_foreign_subscriptions() {
    let fx = fixture();
    authorize_fixture(&fx, "rule-1");
    authorize_fixture(&fx, "rule-2");
    ingest(&fx, "event-1", None);
    let (cursor, _) = pending_event(&fx, "rule-1", "event-1");
    let launches = Arc::new(AtomicUsize::new(0));
    for (owner, session, now) in [
        ("owner-other", SESSION, NOW),
        (OWNER, "session-other", NOW),
        (OWNER, SESSION, EXPIRES + 1),
    ] {
        let seen = launches.clone();
        assert!(
            trigger_with(
                &fx.root,
                owner,
                &fx.project,
                session,
                &json!({"id":"rule-1","cursor":cursor}),
                now,
                move |_dir| {
                    seen.fetch_add(1, Ordering::SeqCst);
                    Ok(1)
                },
            )
            .is_err()
        );
    }
    wf_watch::channels::dispatch(
        &fx.root,
        OWNER,
        &fx.project,
        SESSION,
        &json!({"op":"pause","id":"rule-1"}),
        NOW,
    )
    .unwrap();
    assert!(trigger_error(&fx, "rule-1", cursor, NOW).contains("paused"));
    wf_watch::channels::dispatch(
        &fx.root,
        OWNER,
        &fx.project,
        SESSION,
        &json!({"op":"delete","id":"rule-1"}),
        NOW,
    )
    .unwrap();
    let _ = trigger_error(&fx, "rule-1", cursor, NOW);
    assert_eq!(launches.load(Ordering::SeqCst), 0);
}

#[test]
fn active_execution_cap_blocks_a_second_event_until_the_first_run_is_terminal() {
    let fx = fixture();
    authorize_fixture(&fx, "rule-1");
    ingest(&fx, "event-1", None);
    let (first_cursor, _) = pending_event(&fx, "rule-1", "event-1");
    let launches = Arc::new(AtomicUsize::new(0));
    let seen = launches.clone();
    let first = trigger_with(
        &fx.root,
        OWNER,
        &fx.project,
        SESSION,
        &json!({"id":"rule-1","cursor":first_cursor}),
        NOW,
        move |_dir| {
            seen.fetch_add(1, Ordering::SeqCst);
            Ok(9001)
        },
    )
    .unwrap();
    let run_id = first["runId"].as_str().unwrap().to_owned();
    ingest(&fx, "event-2", None);
    let (second_cursor, _) = pending_event(&fx, "rule-1", "event-2");
    let seen = launches.clone();
    let error = trigger_with(
        &fx.root,
        OWNER,
        &fx.project,
        SESSION,
        &json!({"id":"rule-1","cursor":second_cursor}),
        NOW,
        move |_dir| {
            seen.fetch_add(1, Ordering::SeqCst);
            Ok(9002)
        },
    )
    .unwrap_err();
    assert!(error.contains("active") || error.contains("lease"));
    assert_eq!(launches.load(Ordering::SeqCst), 1);
    complete_run(&fx.root, &run_id);
    let seen = launches.clone();
    let second = trigger_with(
        &fx.root,
        OWNER,
        &fx.project,
        SESSION,
        &json!({"id":"rule-1","cursor":second_cursor}),
        NOW,
        move |_dir| {
            seen.fetch_add(1, Ordering::SeqCst);
            Ok(9003)
        },
    )
    .unwrap();
    assert_eq!(launches.load(Ordering::SeqCst), 2);
    assert_ne!(second["runId"], first["runId"]);
}

#[test]
fn causality_markers_referencing_the_rule_or_its_runs_are_rejected_as_loops() {
    let fx = fixture();
    authorize_fixture(&fx, "rule-1");
    ingest(&fx, "event-1", Some(json!({"causedByRule":"rule-1"})));
    let (first_cursor, _) = pending_event(&fx, "rule-1", "event-1");
    assert!(trigger_error(&fx, "rule-1", first_cursor, NOW).contains("loop"));

    authorize_fixture(&fx, "rule-2");
    ingest(&fx, "event-2", None);
    let (cursor2, _) = pending_event(&fx, "rule-2", "event-2");
    let launches = Arc::new(AtomicUsize::new(0));
    let seen = launches.clone();
    let result = trigger_with(
        &fx.root,
        OWNER,
        &fx.project,
        SESSION,
        &json!({"id":"rule-2","cursor":cursor2}),
        NOW,
        move |_dir| {
            seen.fetch_add(1, Ordering::SeqCst);
            Ok(2)
        },
    )
    .unwrap();
    let run_id = result["runId"].as_str().unwrap().to_owned();
    complete_run(&fx.root, &run_id);
    ingest(&fx, "event-3", Some(json!({"causedByRun":run_id})));
    let (cursor3, _) = pending_event(&fx, "rule-2", "event-3");
    let seen = launches.clone();
    assert!(
        trigger_with(
            &fx.root,
            OWNER,
            &fx.project,
            SESSION,
            &json!({"id":"rule-2","cursor":cursor3}),
            NOW,
            move |_dir| {
                seen.fetch_add(1, Ordering::SeqCst);
                Ok(3)
            },
        )
        .is_err()
    );
    assert_eq!(launches.load(Ordering::SeqCst), 1);
}

#[test]
fn concurrent_triggers_are_serialized_by_the_rule_lease_and_only_one_launches() {
    let fx = fixture();
    authorize_fixture(&fx, "rule-1");
    ingest(&fx, "event-1", None);
    ingest(&fx, "event-2", None);
    let (cursor1, _) = pending_event(&fx, "rule-1", "event-1");
    let (cursor2, _) = pending_event(&fx, "rule-1", "event-2");
    let launches = Arc::new(AtomicUsize::new(0));
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let first_root = fx.root.clone();
    let first_project = fx.project.clone();
    let first_launches = launches.clone();
    let first = thread::spawn(move || {
        trigger_with(
            &first_root,
            OWNER,
            &first_project,
            SESSION,
            &json!({"id":"rule-1","cursor":cursor1}),
            NOW,
            move |_dir| {
                first_launches.fetch_add(1, Ordering::SeqCst);
                let _ = entered_tx.send(());
                let _ = release_rx.recv_timeout(Duration::from_secs(5));
                Ok(100)
            },
        )
    });
    entered_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    let seen_second = launches.clone();
    let second_error = trigger_with(
        &fx.root,
        OWNER,
        &fx.project,
        SESSION,
        &json!({"id":"rule-1","cursor":cursor2}),
        NOW,
        move |_dir| {
            seen_second.fetch_add(1, Ordering::SeqCst);
            Ok(101)
        },
    )
    .unwrap_err();
    assert!(
        second_error.contains("lease")
            || second_error.contains("active")
            || second_error.contains("trigger")
    );
    let _ = release_tx.send(());
    assert!(first.join().unwrap().is_ok());
    assert_eq!(launches.load(Ordering::SeqCst), 1);
}

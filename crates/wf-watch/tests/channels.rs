// Fixture helpers own their synthetic JSON inputs.
#![allow(clippy::needless_pass_by_value)]
#![allow(clippy::unwrap_used)] // Durable channel fixtures and synchronous assertions only.
#![allow(clippy::too_many_lines)] // End-to-end channel scenarios stay readable as single flows.
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use wf_watch::channels::dispatch;

fn repo(root: &Path) -> PathBuf {
    let path = root.join("repo");
    std::fs::create_dir_all(&path).unwrap();
    path.canonicalize().unwrap()
}

fn call(
    root: &Path,
    owner: &str,
    project: &Path,
    session: &str,
    req: Value,
    now_ms: u64,
) -> Result<Value, String> {
    dispatch(root, owner, project, session, &req, now_ms)
}

fn ok(root: &Path, owner: &str, project: &Path, session: &str, req: Value, now_ms: u64) -> Value {
    call(root, owner, project, session, req, now_ms).unwrap()
}

fn create(root: &Path, project: &Path, req: Value, now_ms: u64) -> Value {
    ok(root, "owner", project, "session", req, now_ms)
}

fn event(source: &str, id: &str, kind: &str, subject: &str) -> Value {
    json!({
        "sourceId": source,
        "eventId": id,
        "occurredAt": 100,
        "kind": kind,
        "subject": subject,
        "cursor": format!("src-{id}")
    })
}

fn ingest(root: &Path, project: &Path, value: Value, now_ms: u64) -> Value {
    ok(
        root,
        "owner",
        project,
        "session",
        json!({"op": "ingest", "event": value}),
        now_ms,
    )
}

fn pending(root: &Path, project: &Path, now_ms: u64) -> Value {
    ok(
        root,
        "owner",
        project,
        "session",
        json!({"op": "pending"}),
        now_ms,
    )
}

fn find_named(dir: &Path, name: &str) -> Option<PathBuf> {
    if !dir.is_dir() {
        return None;
    }
    for entry in std::fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        let path = entry.path();
        if path.file_name().and_then(|value| value.to_str()) == Some(name) {
            return Some(path);
        }
        if path.is_dir()
            && let Some(found) = find_named(&path, name)
        {
            return Some(found);
        }
    }
    None
}

#[test]
fn subscriptions_create_show_list_pause_resume_delete_and_isolate_scopes() {
    let home = tempfile::tempdir().unwrap();
    let project = repo(home.path());
    let shown = create(
        home.path(),
        &project,
        json!({
            "op": "create",
            "id": "sub-1",
            "sourceId": "ci",
            "kinds": ["build.failed", "build.fixed"],
            "expiresAt": 10_000
        }),
        0,
    );
    assert_eq!(shown["subscription"]["id"], "sub-1");
    assert_eq!(shown["subscription"]["sourceId"], "ci");
    assert_eq!(shown["subscription"]["filter"], Value::Null);
    assert_eq!(shown["subscription"]["paused"], false);
    assert_eq!(shown["subscription"]["action"], "notify");
    assert_eq!(
        ok(
            home.path(),
            "owner",
            &project,
            "session",
            json!({"op": "show", "id": "sub-1"}),
            0
        ),
        shown
    );
    let listed = ok(
        home.path(),
        "owner",
        &project,
        "session",
        json!({"op": "list"}),
        0,
    );
    assert_eq!(listed["subscriptions"].as_array().unwrap().len(), 1);
    let paused = ok(
        home.path(),
        "owner",
        &project,
        "session",
        json!({"op": "pause", "id": "sub-1"}),
        0,
    );
    assert_eq!(paused["subscription"]["paused"], true);
    let resumed = ok(
        home.path(),
        "owner",
        &project,
        "session",
        json!({"op": "resume", "id": "sub-1"}),
        0,
    );
    assert_eq!(resumed["subscription"]["paused"], false);

    // Another owner/session/project cannot see or mutate this destination.
    for (owner, session) in [("other", "session"), ("owner", "other-session")] {
        let listed = ok(
            home.path(),
            owner,
            &project,
            session,
            json!({"op": "list"}),
            0,
        );
        assert_eq!(listed["subscriptions"].as_array().unwrap().len(), 0);
        assert!(
            call(
                home.path(),
                owner,
                &project,
                session,
                json!({"op": "show", "id": "sub-1"}),
                0
            )
            .is_err()
        );
    }
    let other = home.path().join("other-repo");
    std::fs::create_dir_all(&other).unwrap();
    let other = other.canonicalize().unwrap();
    assert!(
        call(
            home.path(),
            "owner",
            &other,
            "session",
            json!({"op": "show", "id": "sub-1"}),
            0
        )
        .is_err()
    );

    ok(
        home.path(),
        "owner",
        &project,
        "session",
        json!({"op": "delete", "id": "sub-1"}),
        0,
    );
    assert!(
        call(
            home.path(),
            "owner",
            &project,
            "session",
            json!({"op": "show", "id": "sub-1"}),
            0
        )
        .is_err()
    );
}

#[test]
fn create_validates_contract_fields_and_actions() {
    let home = tempfile::tempdir().unwrap();
    let project = repo(home.path());
    let invalid = [
        json!({"op":"create","id":"","sourceId":"ci","kinds":["x"],"expiresAt":10}),
        json!({"op":"create","id":"../x","sourceId":"ci","kinds":["x"],"expiresAt":10}),
        json!({"op":"create","id":"s","sourceId":"","kinds":["x"],"expiresAt":10}),
        json!({"op":"create","id":"s","sourceId":"ci","kinds":[],"expiresAt":10}),
        json!({"op":"create","id":"s","sourceId":"ci","kinds":[1],"expiresAt":10}),
        json!({"op":"create","id":"s","sourceId":"ci","kinds":["x"],"expiresAt":10,"filter":7}),
        json!({"op":"create","id":"s","sourceId":"ci","kinds":["x"],"expiresAt":10,"extra":true}),
        json!({"op":"create","id":"s","sourceId":"ci","kinds":["x"],"expiresAt":0}),
        json!({"op":"create","id":"s","sourceId":"ci","kinds":["x"],"expiresAt":10,"action":{"sandbox":"danger-full-access"}}),
    ];
    for req in invalid {
        assert!(
            call(home.path(), "owner", &project, "session", req.clone(), 10).is_err(),
            "{req}"
        );
    }
    assert!(
        call(
            home.path(),
            "",
            &project,
            "session",
            json!({"op":"list"}),
            0
        )
        .is_err()
    );
    assert!(call(home.path(), "owner", &project, "", json!({"op":"list"}), 0).is_err());
    assert!(
        call(
            home.path(),
            "owner",
            Path::new("relative"),
            "session",
            json!({"op":"list"}),
            0
        )
        .is_err()
    );
    assert!(
        call(
            home.path(),
            "owner",
            &project,
            "session",
            json!({"op":"bogus"}),
            0
        )
        .is_err()
    );

    let action = json!({"workflow":"review","digest":"abc","sandbox":"read-only","args":{}});
    let shown = create(
        home.path(),
        &project,
        json!({
            "op":"create",
            "id":"s",
            "sourceId":"ci",
            "kinds":["x"],
            "filter":"repo/",
            "expiresAt":10,
            "action":action
        }),
        0,
    );
    assert_eq!(shown["subscription"]["filter"], "repo/");
    assert_eq!(shown["subscription"]["action"], action);
    assert!(
        call(
            home.path(),
            "owner",
            &project,
            "session",
            json!({"op":"create","id":"s","sourceId":"ci","kinds":["x"],"expiresAt":10}),
            0
        )
        .is_err()
    );
}

#[test]
fn ingest_matches_filters_dedups_and_never_trusts_or_retains_payload() {
    let home = tempfile::tempdir().unwrap();
    let project = repo(home.path());
    create(
        home.path(),
        &project,
        json!({
            "op":"create",
            "id":"sub-1",
            "sourceId":"ci",
            "kinds":["build.failed"],
            "filter":"repo/",
            "expiresAt":10_000
        }),
        0,
    );
    let mut value = event("ci", "evt-1", "build.failed", "repo/main");
    value["payload"] = json!({"log":"secret payload", "n":1});
    let first = ingest(home.path(), &project, value.clone(), 10);
    assert_eq!(first["queued"], 1);
    let second = ingest(home.path(), &project, value.clone(), 10);
    assert_eq!(second["duplicate"], true);
    assert_eq!(
        pending(home.path(), &project, 10)["events"]
            .as_array()
            .unwrap()
            .len(),
        1
    );

    let queued = pending(home.path(), &project, 10);
    let item = &queued["events"][0];
    assert_eq!(item["cursor"], 1);
    assert_eq!(item["id"], "sub-1");
    assert_eq!(item["sourceId"], "ci");
    assert_eq!(item["eventId"], "evt-1");
    assert_eq!(item["kind"], "build.failed");
    assert_eq!(item["subject"], "repo/main");
    assert_eq!(item["status"], "pending");
    assert_eq!(item["trust"], "untrusted");
    assert!(item.get("payload").is_none());
    assert_eq!(queued["cursor"], 1);

    for (kind, subject) in [("build.failed", "other/main"), ("build.fixed", "repo/main")] {
        let result = ingest(
            home.path(),
            &project,
            event("ci", &format!("{kind}-{subject}"), kind, subject),
            10,
        );
        assert_eq!(result["queued"], 0);
    }
    let mut spoofed = event("ci", "evt-2", "build.failed", "repo/main");
    spoofed["trust"] = json!("trusted");
    ingest(home.path(), &project, spoofed, 10);
    let after_spoof = pending(home.path(), &project, 10);
    assert_eq!(after_spoof["events"][0]["trust"], "untrusted");
    let mut oversized = event("ci", "evt-3", "build.failed", "repo/main");
    oversized["payload"] = json!("x".repeat(64 * 1024 + 1));
    assert!(
        call(
            home.path(),
            "owner",
            &project,
            "session",
            json!({"op":"ingest","event":oversized}),
            10
        )
        .is_err()
    );
    assert_eq!(
        pending(home.path(), &project, 10)["events"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn delivery_cursor_transitions_retry_dead_letters_and_replays_notifications() {
    let home = tempfile::tempdir().unwrap();
    let project = repo(home.path());
    create(
        home.path(),
        &project,
        json!({"op":"create","id":"sub","sourceId":"ci","kinds":["x"],"expiresAt":10_000}),
        0,
    );
    ingest(home.path(), &project, event("ci", "e1", "x", "s1"), 1);
    let sent = ok(
        home.path(),
        "owner",
        &project,
        "session",
        json!({"op":"sent","cursor":1}),
        1,
    );
    assert_eq!(sent["status"], "sent");
    let visible = pending(home.path(), &project, 1);
    assert_eq!(visible["events"][0]["status"], "sent");
    let acked = ok(
        home.path(),
        "owner",
        &project,
        "session",
        json!({"op":"ack","cursor":1}),
        1,
    );
    assert_eq!(acked["status"], "acked");
    assert_eq!(
        pending(home.path(), &project, 1)["events"]
            .as_array()
            .unwrap()
            .len(),
        0
    );
    assert!(
        call(
            home.path(),
            "owner",
            &project,
            "session",
            json!({"op":"sent","cursor":99}),
            1
        )
        .is_err()
    );

    ingest(home.path(), &project, event("ci", "e2", "x", "s2"), 2);
    let cursor = pending(home.path(), &project, 2)["events"][0]["cursor"]
        .as_u64()
        .unwrap();
    for attempt in 1..=2 {
        let result = ok(
            home.path(),
            "owner",
            &project,
            "session",
            json!({"op":"fail","cursor":cursor}),
            2,
        );
        assert_eq!(result["status"], "pending");
        assert_eq!(result["event"]["attempts"], attempt);
    }
    let failed = ok(
        home.path(),
        "owner",
        &project,
        "session",
        json!({"op":"fail","cursor":cursor}),
        2,
    );
    assert_eq!(failed["status"], "failed");
    assert_eq!(
        pending(home.path(), &project, 2)["events"]
            .as_array()
            .unwrap()
            .len(),
        0
    );
    let failures = ok(
        home.path(),
        "owner",
        &project,
        "session",
        json!({"op":"failures"}),
        2,
    );
    assert_eq!(failures["failures"].as_array().unwrap().len(), 1);
    assert_eq!(failures["events"].as_array().unwrap().len(), 1);
    assert_eq!(failures["failures"][0]["status"], "failed");
    assert_eq!(failures["failures"][0]["attempts"], 3);

    let replayed = ok(
        home.path(),
        "owner",
        &project,
        "session",
        json!({"op":"replay","cursor":cursor}),
        2,
    );
    assert_eq!(replayed["status"], "pending");
    assert_eq!(replayed["event"]["attempts"], 0);
    assert_eq!(
        pending(home.path(), &project, 2)["events"]
            .as_array()
            .unwrap()
            .len(),
        1
    );

    // Workflow actions are never replayed as notifications.
    create(
        home.path(),
        &project,
        json!({
            "op":"create",
            "id":"workflow-sub",
            "sourceId":"ci",
            "kinds":["x"],
            "expiresAt":10_000,
            "action":{"workflow":"review","digest":"abc","sandbox":"read-only","args":{}}
        }),
        0,
    );
    ingest(home.path(), &project, event("ci", "e3", "x", "s3"), 3);
    let pending_now = pending(home.path(), &project, 3);
    let workflow_cursor = pending_now["events"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["id"] == "workflow-sub")
        .unwrap()["cursor"]
        .as_u64()
        .unwrap();
    ok(
        home.path(),
        "owner",
        &project,
        "session",
        json!({"op":"fail","cursor":workflow_cursor}),
        3,
    );
    ok(
        home.path(),
        "owner",
        &project,
        "session",
        json!({"op":"fail","cursor":workflow_cursor}),
        3,
    );
    ok(
        home.path(),
        "owner",
        &project,
        "session",
        json!({"op":"fail","cursor":workflow_cursor}),
        3,
    );
    assert!(
        call(
            home.path(),
            "owner",
            &project,
            "session",
            json!({"op":"replay","cursor":workflow_cursor}),
            3
        )
        .is_err()
    );
}

#[test]
fn coalescing_keeps_final_event_and_reports_discarded_count() {
    let home = tempfile::tempdir().unwrap();
    let project = repo(home.path());
    create(
        home.path(),
        &project,
        json!({"op":"create","id":"sub","sourceId":"ci","kinds":["x"],"expiresAt":10_000}),
        0,
    );
    for index in 1..=5 {
        ingest(
            home.path(),
            &project,
            event("ci", &format!("e{index}"), "x", "same-subject"),
            10,
        );
    }
    let pending_now = pending(home.path(), &project, 10);
    let events = pending_now["events"].as_array().unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["eventId"], "e5");
    assert_eq!(events[0]["discarded"], 4);
    assert_eq!(events[0]["coalesced"], true);
    assert_eq!(pending_now["cursor"], 5);
    // The prior cursor remains resolvable to the surviving final delivery.
    let old = ingest(home.path(), &project, event("ci", "e6", "x", "other"), 10);
    assert_eq!(old["queued"], 1);
    let all = pending(home.path(), &project, 10);
    assert_eq!(all["events"].as_array().unwrap().len(), 2);
    let acked = ok(
        home.path(),
        "owner",
        &project,
        "session",
        json!({"op":"ack","cursor":1}),
        10,
    );
    assert_eq!(acked["cursor"], 5);
    assert_eq!(
        pending(home.path(), &project, 10)["events"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn pause_expiry_revocation_and_delete_block_delivery_and_replay() {
    let home = tempfile::tempdir().unwrap();
    let project = repo(home.path());
    create(
        home.path(),
        &project,
        json!({"op":"create","id":"sub","sourceId":"ci","kinds":["x"],"expiresAt":1000}),
        0,
    );
    ingest(home.path(), &project, event("ci", "e1", "x", "s"), 999);
    assert_eq!(
        pending(home.path(), &project, 999)["events"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    // At expiry the queued event is no longer deliverable and new events are skipped.
    ingest(home.path(), &project, event("ci", "e2", "x", "s2"), 1000);
    assert_eq!(
        pending(home.path(), &project, 1000)["events"]
            .as_array()
            .unwrap()
            .len(),
        0
    );
    assert!(
        call(
            home.path(),
            "owner",
            &project,
            "session",
            json!({"op":"replay","cursor":1}),
            1000
        )
        .is_err()
    );

    create(
        home.path(),
        &project,
        json!({"op":"create","id":"pausable","sourceId":"ci","kinds":["y"],"expiresAt":10_000}),
        0,
    );
    ok(
        home.path(),
        "owner",
        &project,
        "session",
        json!({"op":"pause","id":"pausable"}),
        0,
    );
    ingest(home.path(), &project, event("ci", "e3", "y", "s3"), 1);
    assert_eq!(
        pending(home.path(), &project, 1)["events"]
            .as_array()
            .unwrap()
            .len(),
        0
    );
    ok(
        home.path(),
        "owner",
        &project,
        "session",
        json!({"op":"resume","id":"pausable"}),
        1,
    );
    ingest(home.path(), &project, event("ci", "e4", "y", "s3"), 1);
    let after_resume = pending(home.path(), &project, 1);
    assert_eq!(after_resume["events"].as_array().unwrap().len(), 1);
    ok(
        home.path(),
        "owner",
        &project,
        "session",
        json!({"op":"delete","id":"pausable"}),
        1,
    );
    ingest(home.path(), &project, event("ci", "e5", "y", "s5"), 1);
    assert_eq!(
        pending(home.path(), &project, 1)["events"]
            .as_array()
            .unwrap()
            .len(),
        0
    );
}

#[test]
fn one_thousand_and_one_events_are_delivered_with_monotonic_cursors() {
    let home = tempfile::tempdir().unwrap();
    let project = repo(home.path());
    create(
        home.path(),
        &project,
        json!({"op":"create","id":"sub","sourceId":"ci","kinds":["x"],"expiresAt":100_000}),
        0,
    );
    for index in 1..=1001 {
        ingest(
            home.path(),
            &project,
            event("ci", &format!("e{index}"), "x", &format!("subject-{index}")),
            10,
        );
    }
    let all = pending(home.path(), &project, 10);
    assert_eq!(all["events"].as_array().unwrap().len(), 1001);
    assert_eq!(all["cursor"], 1001);
    assert_eq!(all["events"][1000]["cursor"], 1001);
}

#[test]
fn storage_rejects_links_private_modes_and_concurrent_lock_holders() {
    let home = tempfile::tempdir().unwrap();
    let project = repo(home.path());
    create(
        home.path(),
        &project,
        json!({"op":"create","id":"sub","sourceId":"ci","kinds":["x"],"expiresAt":10_000}),
        0,
    );
    let state = find_named(home.path(), "state.json").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&state).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let dir_mode = state
            .parent()
            .unwrap()
            .metadata()
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(dir_mode, 0o700);
    }
    let outside = home.path().join("outside-link.json");
    std::fs::hard_link(&state, &outside).unwrap();
    assert!(
        call(
            home.path(),
            "owner",
            &project,
            "session",
            json!({"op":"list"}),
            0
        )
        .is_err()
    );
    std::fs::remove_file(&outside).unwrap();

    let lock = find_named(home.path(), "lock").unwrap();
    let held = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&lock)
        .unwrap();
    held.try_lock().unwrap();
    assert!(
        call(
            home.path(),
            "owner",
            &project,
            "session",
            json!({"op":"list"}),
            0
        )
        .is_err()
    );
    held.unlock().unwrap();
    drop(held);
    ok(
        home.path(),
        "owner",
        &project,
        "session",
        json!({"op":"list"}),
        0,
    );
}

use super::*;
use serde_json::{Value, json};

const C: &str = COORDINATOR;

#[test]
fn write_tasks_require_scoped_paths() {
    for path in [
        "../outside",
        "C:/outside",
        "/outside",
        ".git/index",
        "src/../../file",
        ".",
    ] {
        let mut board = TeamBoard::default();
        let request = json!({"op":"create","members":base_members(),"tasks":[write_task("job","dev",&[path])]});
        assert!(board.apply(C, request, 0).is_err(), "{path}");
    }
}

fn base_members() -> Value {
    json!([
        {"id": "a", "agentType": "dev"},
        {"id": "b", "agentType": "dev"},
        {"id": "r", "agentType": "reviewer"}
    ])
}

fn task(id: &str, role: &str, depends: &[&str]) -> Value {
    json!({
        "id": id,
        "title": format!("Task {id}"),
        "dependsOn": depends,
        "role": role,
        "paths": [],
        "acceptance": ["ok"],
        "write": false
    })
}

fn write_task(id: &str, role: &str, paths: &[&str]) -> Value {
    json!({
        "id": id,
        "title": format!("Task {id}"),
        "dependsOn": [],
        "role": role,
        "paths": paths,
        "acceptance": ["ok"],
        "write": true
    })
}

#[allow(clippy::needless_pass_by_value)] // Tests pass temporary JSON fixtures directly.
fn create_team(tasks: Value, now: u64) -> TeamBoard {
    let mut board = TeamBoard::default();
    board
        .apply(
            C,
            json!({"op": "create", "members": base_members(), "tasks": tasks}),
            now,
        )
        .unwrap();
    board
}

fn board_task(board: &TeamBoard, id: &str) -> Value {
    board.public_board()["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|task| task["id"] == id)
        .cloned()
        .unwrap()
}

fn apply(board: &mut TeamBoard, actor: &str, request: Value, now: u64) -> Result<Value, String> {
    board.apply(actor, request, now)
}

#[test]
fn empty_until_create_and_coordinator_only() {
    let mut board = TeamBoard::default();
    assert_eq!(
        board.public_board(),
        json!({"tasks": [], "members": [], "pending": {}})
    );
    assert!(
        apply(
            &mut board,
            "a",
            json!({"op": "create", "members": base_members(), "tasks": []}),
            0
        )
        .is_err()
    );
    let created = apply(
        &mut board,
        C,
        json!({
            "op": "create",
            "members": base_members(),
            "tasks": [task("t", "dev", &[])]
        }),
        10,
    )
    .unwrap();
    assert_eq!(created["tasks"][0]["state"], "ready");
    assert_eq!(created["tasks"][0]["version"], 0);
    assert_eq!(created["tasks"][0]["fence"], 0);
    assert_eq!(created["tasks"][0]["attempt"], 0);
    assert!(created["tasks"][0]["owner"].is_null());
    assert!(
        apply(
            &mut board,
            C,
            json!({
                "op": "create",
                "members": base_members(),
                "tasks": [task("t", "dev", &[])]
            }),
            11
        )
        .is_err()
    );
    assert_eq!(
        board.public_board()["pending"],
        json!({"a": 0, "b": 0, "r": 0})
    );
}

#[test]
fn create_validates_strict_schema_references_roles_and_cycles() {
    let mut board = TeamBoard::default();
    let bad_requests = [
        json!({"op": "create", "members": base_members(), "tasks": [], "extra": 1}),
        json!({"op": "create", "members": [], "tasks": [task("t", "dev", &[])]}),
        json!({"op": "create", "members": base_members(), "tasks": []}),
        json!({
            "op": "create",
            "members": [{"id": "a", "agentType": "dev"}, {"id": "a", "agentType": "dev"}],
            "tasks": [task("t", "dev", &[])]
        }),
        json!({
            "op": "create",
            "members": [{"id": "@coordinator", "agentType": "dev"}],
            "tasks": [task("t", "dev", &[])]
        }),
        json!({
            "op": "create",
            "members": base_members(),
            "tasks": [task("t", "dev", &["missing"])]
        }),
        json!({
            "op": "create",
            "members": base_members(),
            "tasks": [task("t", "unknown-backend", &[])]
        }),
        json!({
            "op": "create",
            "members": base_members(),
            "tasks": [task("t", "dev", &["t"])]
        }),
        json!({
            "op": "create",
            "members": base_members(),
            "tasks": [
                task("x", "dev", &["y"]),
                task("y", "dev", &["x"])
            ]
        }),
        json!({
            "op": "create",
            "members": base_members(),
            "tasks": [
                json!({
                    "id": "t", "title": "T", "dependsOn": [], "role": "dev",
                    "paths": [], "acceptance": [], "write": false, "priority": "high"
                })
            ]
        }),
        json!({
            "op": "create",
            "members": base_members(),
            "tasks": [
                json!({
                    "id": "t", "title": "T", "dependsOn": [], "role": "dev",
                    "paths": [], "acceptance": [], "write": false, "unknown": true
                })
            ]
        }),
    ];
    for request in bad_requests {
        assert!(
            apply(&mut board, C, request.clone(), 0).is_err(),
            "request should be rejected: {request}"
        );
        assert_eq!(board.public_board()["tasks"], json!([]));
    }
    assert!(apply(&mut board, C, json!("not-an-object"), 0).is_err());
    assert!(apply(&mut board, C, json!({"op": "nope"}), 0).is_err());
    assert!(apply(&mut board, C, json!({}), 0).is_err());
}

#[test]
fn ready_order_is_stable_and_only_done_unlocks_children() {
    let mut tasks = vec![
        task("b", "dev", &[]),
        task("a", "dev", &[]),
        task("c", "reviewer", &[]),
        task("child", "dev", &["a"]),
    ];
    tasks[0]["priority"] = json!(5);
    tasks[1]["priority"] = json!(5);
    tasks[2]["priority"] = json!(1);
    tasks[3]["priority"] = json!(100);
    let mut board = create_team(json!(tasks), 0);
    let public = board.public_board();
    let ids: Vec<&str> = public["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|t| t["state"] == "ready")
        .map(|t| t["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, vec!["a", "b", "c"]);
    assert_eq!(board_task(&board, "child")["state"], "blocked");
    assert_eq!(board_task(&board, "a")["state"], "ready");
    assert_eq!(board_task(&board, "c")["state"], "ready");

    let claimed = apply(
        &mut board,
        "a",
        json!({"op": "claim", "taskId": "a", "version": 0}),
        1,
    )
    .unwrap();
    let fence = claimed["fence"].as_u64().unwrap();
    let completed = apply(
        &mut board,
        "a",
        json!({
            "op": "complete",
            "taskId": "a",
            "fence": fence,
            "result": "done",
            "evidence": ["test log"]
        }),
        2,
    )
    .unwrap();
    assert_eq!(completed["state"], "verifying");
    assert_eq!(board_task(&board, "child")["state"], "blocked");
    let verified = apply(
        &mut board,
        "r",
        json!({
            "op": "verify",
            "taskId": "a",
            "fence": fence,
            "approved": true,
            "reason": "looks good"
        }),
        3,
    )
    .unwrap();
    assert_eq!(verified["state"], "done");
    assert_eq!(verified["approved"], true);
    assert_eq!(board_task(&board, "child")["state"], "ready");
}

#[test]
fn claim_is_exclusive_checks_version_role_and_fence_increases() {
    let mut board = create_team(json!([task("t", "dev", &[])]), 0);
    assert!(
        apply(
            &mut board,
            "r",
            json!({"op": "claim", "taskId": "t", "version": 0}),
            1
        )
        .is_err()
    );
    let first = apply(
        &mut board,
        "a",
        json!({"op": "claim", "taskId": "t", "version": 0}),
        1,
    )
    .unwrap();
    let fence1 = first["fence"].as_u64().unwrap();
    assert!(fence1 > 0);
    assert_eq!(first["state"], "claimed");
    assert_eq!(first["owner"], "a");
    assert_eq!(first["version"], 1);
    assert_eq!(first["attempt"], 1);
    assert!(
        apply(
            &mut board,
            "b",
            json!({"op": "claim", "taskId": "t", "version": 1}),
            1
        )
        .is_err()
    );
    assert!(
        apply(
            &mut board,
            "b",
            json!({"op": "claim", "taskId": "t", "version": 0}),
            1
        )
        .is_err()
    );
    let released = apply(
        &mut board,
        "a",
        json!({"op": "release", "taskId": "t", "fence": fence1}),
        2,
    )
    .unwrap();
    assert_eq!(released["state"], "ready");
    assert!(released["owner"].is_null());
    let version = released["version"].as_u64().unwrap();
    let second = apply(
        &mut board,
        "b",
        json!({"op": "claim", "taskId": "t", "version": version}),
        3,
    )
    .unwrap();
    assert!(second["fence"].as_u64().unwrap() > fence1);
    assert_eq!(second["attempt"], 2);
    assert!(
        apply(
            &mut board,
            "a",
            json!({"op": "heartbeat", "taskId": "t", "fence": fence1}),
            4
        )
        .is_err()
    );
    assert!(
        apply(
            &mut board,
            "a",
            json!({"op": "claim", "taskId": "t", "version": version}),
            4
        )
        .is_err()
    );
}

#[test]
fn write_conflicts_are_detected_by_components_case_and_aliases() {
    let mut board = create_team(
        json!([
            write_task("w1", "dev", &["Src\\Lib.rs"]),
            write_task("w2", "dev", &["./src//lib.rs"]),
            write_task("w3", "dev", &["src\\x\\..\\lib.rs"]),
            write_task("w4", "dev", &["src/other.rs"])
        ]),
        0,
    );
    let claimed = apply(
        &mut board,
        "a",
        json!({"op": "claim", "taskId": "w1", "version": 0}),
        1,
    )
    .unwrap();
    assert_eq!(board_task(&board, "w2")["state"], "blocked");
    assert_eq!(board_task(&board, "w3")["state"], "blocked");
    assert_eq!(board_task(&board, "w4")["state"], "ready");
    assert!(
        apply(
            &mut board,
            "b",
            json!({"op": "claim", "taskId": "w2", "version": 0}),
            1
        )
        .is_err()
    );
    assert!(
        apply(
            &mut board,
            "b",
            json!({"op": "claim", "taskId": "w4", "version": 0}),
            1
        )
        .is_ok()
    );
    let fence = claimed["fence"].as_u64().unwrap();
    apply(
        &mut board,
        "a",
        json!({
            "op": "complete", "taskId": "w1", "fence": fence,
            "result": "diff", "evidence": ["e"]
        }),
        2,
    )
    .unwrap();
    assert_eq!(board_task(&board, "w2")["state"], "blocked");
    apply(
        &mut board,
        "r",
        json!({
            "op": "verify", "taskId": "w1", "fence": fence,
            "approved": true, "reason": "ok"
        }),
        3,
    )
    .unwrap();
    assert_eq!(board_task(&board, "w2")["state"], "ready");
    assert_eq!(board_task(&board, "w3")["state"], "ready");
    assert!(
        apply(
            &mut board,
            "b",
            json!({"op": "claim", "taskId": "w2", "version": 0}),
            4
        )
        .is_ok()
    );
}

#[test]
fn lease_expires_with_host_clock_and_rejects_stale_fence() {
    let mut board = create_team(json!([task("t", "dev", &[])]), 1_000);
    let claimed = apply(
        &mut board,
        "a",
        json!({"op": "claim", "taskId": "t", "version": 0}),
        1_000,
    )
    .unwrap();
    let old_fence = claimed["fence"].as_u64().unwrap();
    let old_version = claimed["version"].as_u64().unwrap();
    // Repeated calls with a stopped clock do not expire the lease.
    for now in [1_000, 10_000, 20_000] {
        assert!(apply(&mut board, C, json!({"op": "board"}), now).is_ok());
        assert_eq!(board_task(&board, "t")["state"], "claimed");
    }
    // A backwards wall-clock jump cannot revive or extend the lease.
    assert!(apply(&mut board, C, json!({"op": "board"}), 500).is_ok());
    assert_eq!(board_task(&board, "t")["state"], "claimed");

    let expired_at = 1_000 + LEASE_TTL_MS + 1;
    apply(&mut board, C, json!({"op": "board"}), expired_at).unwrap();
    let public_task = board_task(&board, "t");
    assert_eq!(public_task["state"], "ready");
    assert!(public_task["owner"].is_null());
    assert!(public_task["fence"].as_u64().unwrap() > old_fence);
    assert!(
        apply(
            &mut board,
            "a",
            json!({
                "op": "complete", "taskId": "t", "fence": old_fence,
                "result": "late", "evidence": []
            }),
            expired_at
        )
        .is_err()
    );
    assert!(
        apply(
            &mut board,
            "b",
            json!({"op": "claim", "taskId": "t", "version": old_version}),
            expired_at
        )
        .is_err()
    );
    let version = public_task["version"].as_u64().unwrap();
    let next = apply(
        &mut board,
        "b",
        json!({"op": "claim", "taskId": "t", "version": version}),
        expired_at,
    )
    .unwrap();
    assert!(next["fence"].as_u64().unwrap() > old_fence);
}

#[test]
fn heartbeat_renews_lease_and_moves_claimed_to_running() {
    let mut board = create_team(json!([task("t", "dev", &[])]), 0);
    let claimed = apply(
        &mut board,
        "a",
        json!({"op": "claim", "taskId": "t", "version": 0}),
        0,
    )
    .unwrap();
    let fence = claimed["fence"].as_u64().unwrap();
    let running = apply(
        &mut board,
        "a",
        json!({"op": "heartbeat", "taskId": "t", "fence": fence}),
        20_000,
    )
    .unwrap();
    assert_eq!(running["state"], "running");
    assert_eq!(running["owner"], "a");
    assert!(apply(&mut board, C, json!({"op": "board"}), 45_000).is_ok());
    assert_eq!(board_task(&board, "t")["state"], "running");
    assert!(
        apply(
            &mut board,
            "b",
            json!({"op": "heartbeat", "taskId": "t", "fence": fence}),
            45_000
        )
        .is_err()
    );
    let expired_at = 20_000 + LEASE_TTL_MS + 1;
    apply(&mut board, C, json!({"op": "board"}), expired_at).unwrap();
    assert_eq!(board_task(&board, "t")["state"], "ready");
}

#[test]
fn complete_requires_owner_and_rejection_allows_one_retry() {
    let mut board = create_team(json!([task("t", "dev", &[])]), 0);
    let claimed = apply(
        &mut board,
        "a",
        json!({"op": "claim", "taskId": "t", "version": 0}),
        0,
    )
    .unwrap();
    let fence = claimed["fence"].as_u64().unwrap();
    assert!(
        apply(
            &mut board,
            "b",
            json!({
                "op": "complete", "taskId": "t", "fence": fence,
                "result": "x", "evidence": []
            }),
            1
        )
        .is_err()
    );
    let completed = apply(
        &mut board,
        "a",
        json!({
            "op": "complete", "taskId": "t", "fence": fence,
            "result": "first result", "evidence": ["unit"]
        }),
        1,
    )
    .unwrap();
    assert_eq!(completed["state"], "verifying");
    assert_eq!(completed["owner"], "a");
    assert_eq!(completed["result"], "first result");
    assert_eq!(completed["evidence"], json!(["unit"]));
    assert!(
        apply(
            &mut board,
            "a",
            json!({
                "op": "verify", "taskId": "t", "fence": fence,
                "approved": true, "reason": "self"
            }),
            2
        )
        .is_err()
    );
    let rejected = apply(
        &mut board,
        "b",
        json!({
            "op": "verify", "taskId": "t", "fence": fence,
            "approved": false, "reason": "missing test"
        }),
        2,
    )
    .unwrap();
    assert_eq!(rejected["state"], "ready");
    assert_eq!(rejected["approved"], false);
    assert_eq!(rejected["reasons"], json!(["missing test"]));
    assert!(rejected["owner"].is_null());
    assert!(
        apply(
            &mut board,
            "b",
            json!({"op": "verify", "taskId": "t", "fence": fence, "approved": true, "reason": "old"}),
            2
        )
        .is_err()
    );
    let version = rejected["version"].as_u64().unwrap();
    let again = apply(
        &mut board,
        "a",
        json!({"op": "claim", "taskId": "t", "version": version}),
        3,
    )
    .unwrap();
    assert_eq!(again["attempt"], 2);
}

#[test]
fn second_verification_rejection_fails_and_preserves_reasons() {
    let mut board = create_team(json!([task("t", "dev", &[])]), 0);
    let mut version = 0;
    for attempt in 1..=2 {
        let claimed = apply(
            &mut board,
            "a",
            json!({"op": "claim", "taskId": "t", "version": version}),
            attempt,
        )
        .unwrap();
        let fence = claimed["fence"].as_u64().unwrap();
        apply(
            &mut board,
            "a",
            json!({
                "op": "complete", "taskId": "t", "fence": fence,
                "result": format!("result {attempt}"), "evidence": ["e"]
            }),
            attempt,
        )
        .unwrap();
        let reason = format!("reason {attempt}");
        let verified = apply(
            &mut board,
            "b",
            json!({
                "op": "verify", "taskId": "t", "fence": fence,
                "approved": false, "reason": reason
            }),
            attempt,
        )
        .unwrap();
        assert_eq!(verified["approved"], false);
        assert_eq!(verified["reason"], reason);
        if attempt == 1 {
            assert_eq!(verified["state"], "ready");
            assert_eq!(verified["reasons"], json!(["reason 1"]));
        } else {
            assert_eq!(verified["state"], "failed");
            assert_eq!(verified["reasons"], json!(["reason 1", "reason 2"]));
        }
        version = verified["version"].as_u64().unwrap();
    }
    assert!(
        apply(
            &mut board,
            "a",
            json!({"op": "claim", "taskId": "t", "version": version}),
            6
        )
        .is_err()
    );
}

#[test]
fn fail_release_and_reassign_preserve_attempt_and_invalidate_fences() {
    let mut board = create_team(json!([task("t", "dev", &[]), task("u", "dev", &[])]), 0);
    let claimed = apply(
        &mut board,
        "a",
        json!({"op": "claim", "taskId": "t", "version": 0}),
        0,
    )
    .unwrap();
    let fence = claimed["fence"].as_u64().unwrap();
    let failed = apply(
        &mut board,
        "a",
        json!({"op": "fail", "taskId": "t", "fence": fence, "reason": "boom"}),
        1,
    )
    .unwrap();
    assert_eq!(failed["state"], "failed");
    assert_eq!(failed["reason"], "boom");
    assert!(failed["owner"].is_null());
    assert!(
        apply(
            &mut board,
            "a",
            json!({"op": "release", "taskId": "t", "fence": fence}),
            2
        )
        .is_err()
    );
    let version = failed["version"].as_u64().unwrap();
    assert!(
        apply(
            &mut board,
            "a",
            json!({"op": "reassign", "taskId": "t", "version": version, "memberId": "b"}),
            2
        )
        .is_err()
    );
    let reassigned = apply(
        &mut board,
        C,
        json!({"op": "reassign", "taskId": "t", "version": version, "memberId": "b"}),
        2,
    )
    .unwrap();
    assert_eq!(reassigned["state"], "claimed");
    assert_eq!(reassigned["owner"], "b");
    assert_eq!(reassigned["attempt"], 2);
    assert_eq!(reassigned["orphan"], false);
    let new_fence = reassigned["fence"].as_u64().unwrap();
    assert!(new_fence > fence);
    assert!(
        apply(
            &mut board,
            "a",
            json!({"op": "heartbeat", "taskId": "t", "fence": fence}),
            3
        )
        .is_err()
    );
    assert!(
        apply(
            &mut board,
            "b",
            json!({"op": "heartbeat", "taskId": "t", "fence": new_fence}),
            3
        )
        .is_ok()
    );
    let reassign_version = board_task(&board, "t")["version"].as_u64().unwrap();
    assert_ne!(json!(reassign_version), reassigned["version"]);
    assert!(
        apply(
            &mut board,
            "c",
            json!({"op": "reassign", "taskId": "u", "version": 0, "memberId": "b"}),
            4
        )
        .is_err()
    );
    assert!(
        apply(
            &mut board,
            C,
            json!({"op": "reassign", "taskId": "t", "version": reassign_version, "memberId": "a"}),
            4
        )
        .is_ok()
    );
}

#[test]
fn messages_are_bounded_deduplicated_and_public_board_hides_bodies() {
    let mut board = create_team(json!([task("t", "dev", &[])]), 0);
    let secret = "TOP-SECRET-BODY";
    let sent = apply(
        &mut board,
        "a",
        json!({
            "op": "send", "to": "b", "body": secret, "requestId": "req-1"
        }),
        1,
    )
    .unwrap();
    assert_eq!(sent["from"], "a");
    assert_eq!(sent["to"], "b");
    assert_eq!(sent["seq"], 1);
    assert_eq!(sent["body"], secret);
    assert_eq!(sent["acked"], false);
    let duplicate = apply(
        &mut board,
        "a",
        json!({
            "op": "send", "to": "b", "body": "different", "requestId": "req-1"
        }),
        2,
    )
    .unwrap();
    assert_eq!(duplicate["seq"], 1);
    assert_eq!(duplicate["body"], secret);
    assert_eq!(board.public_board()["pending"]["b"], 1);
    assert!(!board.public_board().to_string().contains(secret));

    let inbox = apply(&mut board, "b", json!({"op": "inbox", "after": 0}), 3).unwrap();
    let messages = inbox["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0]["from"], "a");
    assert_eq!(messages[0]["body"], secret);
    assert_eq!(inbox["cursor"], 1);
    assert_eq!(
        apply(&mut board, "a", json!({"op": "inbox", "after": 0}), 4).unwrap()["messages"],
        json!([])
    );
    let acked = apply(&mut board, "b", json!({"op": "ack", "seq": 1}), 5).unwrap();
    assert_eq!(acked["acked"], true);
    assert_eq!(board.public_board()["pending"]["b"], 0);
    assert_eq!(
        apply(&mut board, "b", json!({"op": "inbox", "after": 0}), 6).unwrap()["messages"],
        json!([])
    );
    assert!(apply(&mut board, "a", json!({"op": "ack", "seq": 1}), 7).is_err());
}

#[test]
fn messages_reject_sender_fields_oversize_and_unknown_recipients() {
    let mut board = create_team(json!([task("t", "dev", &[])]), 0);
    assert!(
        apply(
            &mut board,
            "a",
            json!({
                "op": "send", "to": "b", "body": "x", "requestId": "r2", "from": "b"
            }),
            8
        )
        .is_err()
    );
    assert!(
        apply(
            &mut board,
            "a",
            json!({
                "op": "send", "to": "b", "body": "x", "requestId": "r3", "sender": "a"
            }),
            8
        )
        .is_err()
    );
    let big = "x".repeat(MAX_MESSAGE_BYTES + 1);
    assert!(
        apply(
            &mut board,
            "a",
            json!({"op": "send", "to": "b", "body": big, "requestId": "r4"}),
            8
        )
        .is_err()
    );
    assert!(
        apply(
            &mut board,
            "a",
            json!({"op": "send", "to": "zzz", "body": "x", "requestId": "r4"}),
            8
        )
        .is_err()
    );
    // Crossed messages have independent sender resolution.
    let first = apply(
        &mut board,
        "a",
        json!({"op": "send", "to": "b", "body": "ping", "requestId": "req-1"}),
        8,
    )
    .unwrap();
    assert_eq!(first["seq"], 1);
    let cross = apply(
        &mut board,
        "b",
        json!({"op": "send", "to": "a", "body": "reply", "requestId": "req-1"}),
        9,
    )
    .unwrap();
    assert_eq!(cross["seq"], 2);
    assert_eq!(cross["from"], "b");
}

#[test]
fn inbox_backpressure_at_256_pending_keeps_messages() {
    let mut board = create_team(json!([task("t", "dev", &[])]), 0);
    for index in 0..MAX_PENDING_PER_MEMBER {
        apply(
            &mut board,
            "a",
            json!({
                "op": "send", "to": "b", "body": format!("m{index}"),
                "requestId": format!("r{index}")
            }),
            1,
        )
        .unwrap();
    }
    assert_eq!(board.public_board()["pending"]["b"], MAX_PENDING_PER_MEMBER);
    let full = apply(
        &mut board,
        "a",
        json!({"op": "send", "to": "b", "body": "overflow", "requestId": "overflow"}),
        1,
    )
    .unwrap_err();
    assert!(full.to_lowercase().contains("backpressure"));
    // A duplicate requestId still deduplicates when the recipient is full.
    let duplicate = apply(
        &mut board,
        "a",
        json!({"op": "send", "to": "b", "body": "m0", "requestId": "r0"}),
        1,
    )
    .unwrap();
    assert_eq!(duplicate["seq"], 1);
    apply(&mut board, "b", json!({"op": "ack", "seq": 1}), 1).unwrap();
    assert!(
        apply(
            &mut board,
            "a",
            json!({"op": "send", "to": "b", "body": "now", "requestId": "after-ack"}),
            1
        )
        .is_ok()
    );
    let inbox = apply(&mut board, "b", json!({"op": "inbox", "after": 0}), 2).unwrap();
    assert_eq!(
        inbox["messages"].as_array().unwrap().len(),
        MAX_PENDING_PER_MEMBER
    );
}

#[test]
fn cancel_requires_coordinator_cancels_children_and_clears_leases() {
    let mut board = create_team(
        json!([
            task("parent", "dev", &[]),
            task("child", "dev", &["parent"]),
            task("grandchild", "dev", &["child"]),
            task("other", "dev", &[])
        ]),
        0,
    );
    let claimed = apply(
        &mut board,
        "a",
        json!({"op": "claim", "taskId": "parent", "version": 0}),
        1,
    )
    .unwrap();
    let fence = claimed["fence"].as_u64().unwrap();
    assert!(
        apply(
            &mut board,
            "a",
            json!({"op": "cancel", "taskId": "parent"}),
            2
        )
        .is_err()
    );
    let result = apply(
        &mut board,
        C,
        json!({"op": "cancel", "taskId": "parent"}),
        2,
    )
    .unwrap();
    assert_eq!(
        result["cancelled"],
        json!(["parent", "child", "grandchild"])
    );
    for id in ["parent", "child", "grandchild"] {
        let task = board_task(&board, id);
        assert_eq!(task["state"], "cancelled");
        assert!(task["owner"].is_null());
    }
    assert_eq!(board_task(&board, "other")["state"], "ready");
    assert!(
        apply(
            &mut board,
            "a",
            json!({"op": "heartbeat", "taskId": "parent", "fence": fence}),
            3
        )
        .is_err()
    );
    apply(&mut board, C, json!({"op": "cancel"}), 4).unwrap();
    assert_eq!(board_task(&board, "other")["state"], "cancelled");
}

#[test]
fn recover_expires_leases_orphans_writes_and_preserves_state() {
    let mut board = create_team(
        json!([
            task("read", "dev", &[]),
            write_task("write", "dev", &["src/lib.rs"])
        ]),
        0,
    );
    let read_claim = apply(
        &mut board,
        "a",
        json!({"op": "claim", "taskId": "read", "version": 0}),
        1,
    )
    .unwrap();
    let write_claim = apply(
        &mut board,
        "a",
        json!({"op": "claim", "taskId": "write", "version": 0}),
        1,
    )
    .unwrap();
    let read_fence = read_claim["fence"].as_u64().unwrap();
    let write_fence = write_claim["fence"].as_u64().unwrap();
    apply(
        &mut board,
        "a",
        json!({"op": "send", "to": "b", "body": "keep me", "requestId": "keep"}),
        2,
    )
    .unwrap();
    let snapshot = serde_json::to_string(&board).unwrap();
    let mut restored: TeamBoard = serde_json::from_str(&snapshot).unwrap();
    assert_eq!(restored.public_board(), board.public_board());

    restored.recover();
    let write = board_task(&restored, "write");
    assert_eq!(write["state"], "blocked");
    assert_eq!(write["orphan"], true);
    assert!(write["owner"].is_null());
    let write_version = write["version"].as_u64().unwrap();
    assert!(
        apply(
            &mut restored,
            "a",
            json!({"op": "heartbeat", "taskId": "write", "fence": write_fence}),
            3
        )
        .is_err()
    );
    assert!(
        apply(
            &mut restored,
            "b",
            json!({"op": "claim", "taskId": "write", "version": write_version}),
            3
        )
        .is_err()
    );
    let read = board_task(&restored, "read");
    assert_eq!(read["state"], "ready");
    assert_eq!(read["orphan"], false);
    assert!(
        apply(
            &mut restored,
            "a",
            json!({"op": "complete", "taskId": "read", "fence": read_fence, "result": "r", "evidence": []}),
            3
        )
        .is_err()
    );
    let read_version = read["version"].as_u64().unwrap();
    let reclaim = apply(
        &mut restored,
        "b",
        json!({"op": "claim", "taskId": "read", "version": read_version}),
        3,
    )
    .unwrap();
    assert!(reclaim["fence"].as_u64().unwrap() > read_fence);
    assert_eq!(write_version, write["version"].as_u64().unwrap());
}

#[test]
fn recover_preserves_messages_and_reassign_resolves_orphan_write() {
    let mut board = create_team(json!([write_task("write", "dev", &["src/lib.rs"])]), 0);
    let claimed = apply(
        &mut board,
        "a",
        json!({"op": "claim", "taskId": "write", "version": 0}),
        1,
    )
    .unwrap();
    let old_fence = claimed["fence"].as_u64().unwrap();
    apply(
        &mut board,
        "a",
        json!({"op": "send", "to": "b", "body": "keep me", "requestId": "keep"}),
        2,
    )
    .unwrap();
    board.recover();
    let write = board_task(&board, "write");
    let version = write["version"].as_u64().unwrap();
    let reassigned = apply(
        &mut board,
        C,
        json!({"op": "reassign", "taskId": "write", "version": version, "memberId": "b"}),
        4,
    )
    .unwrap();
    assert_eq!(reassigned["state"], "claimed");
    assert_eq!(reassigned["orphan"], false);
    assert_eq!(reassigned["owner"], "b");
    assert_eq!(reassigned["attempt"], 2);
    assert!(reassigned["fence"].as_u64().unwrap() > old_fence);
    let inbox = apply(&mut board, "b", json!({"op": "inbox", "after": 0}), 5).unwrap();
    assert_eq!(inbox["messages"][0]["seq"], 1);
    assert_eq!(inbox["messages"][0]["body"], "keep me");
    let next_msg = apply(
        &mut board,
        "a",
        json!({"op": "send", "to": "b", "body": "next", "requestId": "next"}),
        5,
    )
    .unwrap();
    assert_eq!(next_msg["seq"], 2);
}

#[test]
fn recover_is_idempotent_and_does_not_touch_done_or_verifying() {
    let mut board = create_team(
        json!([
            task("done", "dev", &[]),
            task("verify", "dev", &[]),
            write_task("orphan", "dev", &["a.txt"])
        ]),
        0,
    );
    let done_claim = apply(
        &mut board,
        "a",
        json!({"op": "claim", "taskId": "done", "version": 0}),
        0,
    )
    .unwrap();
    let done_fence = done_claim["fence"].as_u64().unwrap();
    apply(
        &mut board,
        "a",
        json!({"op": "complete", "taskId": "done", "fence": done_fence, "result": "r", "evidence": []}),
        1,
    )
    .unwrap();
    apply(
        &mut board,
        "b",
        json!({"op": "verify", "taskId": "done", "fence": done_fence, "approved": true, "reason": "ok"}),
        2,
    )
    .unwrap();
    let verify_claim = apply(
        &mut board,
        "a",
        json!({"op": "claim", "taskId": "verify", "version": 0}),
        3,
    )
    .unwrap();
    let verify_fence = verify_claim["fence"].as_u64().unwrap();
    apply(
        &mut board,
        "a",
        json!({"op": "complete", "taskId": "verify", "fence": verify_fence, "result": "r", "evidence": []}),
        4,
    )
    .unwrap();
    apply(
        &mut board,
        "a",
        json!({"op": "claim", "taskId": "orphan", "version": 0}),
        5,
    )
    .unwrap();
    board.recover();
    let first = board.public_board();
    board.recover();
    assert_eq!(board.public_board(), first);
    assert_eq!(board_task(&board, "done")["state"], "done");
    assert_eq!(board_task(&board, "verify")["state"], "verifying");
    assert_eq!(board_task(&board, "orphan")["state"], "blocked");
    assert_eq!(board_task(&board, "orphan")["orphan"], true);
    let verify_fence_now = board_task(&board, "verify")["fence"].as_u64().unwrap();
    let verified = apply(
        &mut board,
        "b",
        json!({"op": "verify", "taskId": "verify", "fence": verify_fence_now, "approved": true, "reason": "ok"}),
        6,
    )
    .unwrap();
    assert_eq!(verified["state"], "done");
}

#[test]
fn unknown_actors_and_states_are_rejected() {
    let mut board = create_team(json!([task("t", "dev", &[])]), 0);
    assert!(apply(&mut board, "stranger", json!({"op": "board"}), 1).is_err());
    assert!(
        apply(
            &mut board,
            C,
            json!({"op": "claim", "taskId": "t", "version": 0}),
            1
        )
        .is_err()
    );
    assert!(
        apply(
            &mut board,
            "a",
            json!({"op": "claim", "taskId": "missing", "version": 0}),
            1
        )
        .is_err()
    );
    assert!(
        apply(
            &mut board,
            "a",
            json!({"op": "heartbeat", "taskId": "t", "fence": 99}),
            1
        )
        .is_err()
    );
    assert!(
        apply(
            &mut board,
            "b",
            json!({"op": "verify", "taskId": "t", "fence": 0, "approved": true, "reason": "x"}),
            1
        )
        .is_err()
    );
}

fn plan_for(tasks: &Value) -> Value {
    json!({
        "planVersion": 1,
        "tasks": tasks,
        "outputs": [],
        "evidence": [],
        "stop": false
    })
}

fn plan_input(mode: &str, scope: &[&str]) -> Value {
    json!({
        "goal": "audit target",
        "scope": scope,
        "constraints": [],
        "acceptance": ["report"],
        "mode": mode
    })
}

#[allow(clippy::needless_pass_by_value)] // Tests pass temporary JSON fixtures directly.
fn create_plan_board(tasks: Value, input: &Value) -> TeamBoard {
    let mut board = TeamBoard::default();
    let plan = plan_for(&tasks);
    apply(
        &mut board,
        C,
        json!({
            "op": "create",
            "members": base_members(),
            "tasks": tasks,
            "plan": plan,
            "input": input
        }),
        0,
    )
    .unwrap();
    board
}

fn done_task(board: &mut TeamBoard, id: &str) -> (u64, Value) {
    let task = board_task(board, id);
    let version = task["version"].as_u64().unwrap();
    let claimed = apply(
        board,
        "a",
        json!({"op": "claim", "taskId": id, "version": version}),
        1,
    )
    .unwrap();
    let fence = claimed["fence"].as_u64().unwrap();
    apply(
        board,
        "a",
        json!({
            "op": "complete", "taskId": id, "fence": fence,
            "result": "{\"ok\":true}", "evidence": ["e"]
        }),
        1,
    )
    .unwrap();
    apply(
        board,
        "r",
        json!({
            "op": "verify", "taskId": id, "fence": fence,
            "approved": true, "reason": "ok"
        }),
        2,
    )
    .unwrap();
    let done = board_task(board, id);
    (done["fence"].as_u64().unwrap(), done)
}

#[test]
fn plan_create_persists_history_and_resume_checks_input_hash() {
    let input = plan_input("implement", &["src"]);
    let mut board = TeamBoard::default();
    assert_eq!(
        apply(
            &mut board,
            C,
            json!({"op": "resumePlan", "input": input}),
            0
        )
        .unwrap(),
        Value::Null
    );
    let tasks = json!([
        task("a", "dev", &[]),
        write_task("w", "dev", &["src/lib.rs"])
    ]);
    let plan = plan_for(&tasks);
    let created = apply(
        &mut board,
        C,
        json!({
            "op": "create",
            "members": base_members(),
            "tasks": tasks.clone(),
            "plan": plan.clone(),
            "input": input.clone()
        }),
        0,
    )
    .unwrap();
    let history = created["planHistory"].as_array().unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0]["revision"], 1);
    assert_eq!(history[0]["inputHash"], input_hash(&input));
    assert_eq!(history[0]["inputHash"].as_str().unwrap().len(), 64);
    assert_eq!(history[0]["plan"], plan);
    assert_eq!(history[0]["reason"], "initial");
    assert_eq!(history[0]["added"], json!(["a", "w"]));
    assert_eq!(history[0]["removed"], json!([]));
    assert_eq!(history[0]["changed"], json!([]));

    let resumed = apply(
        &mut board,
        C,
        json!({"op": "resumePlan", "input": input.clone()}),
        1,
    )
    .unwrap();
    assert_eq!(resumed["planHistory"], created["planHistory"]);
    let mut mismatch = input;
    mismatch["goal"] = json!("different target");
    let error = apply(
        &mut board,
        C,
        json!({"op": "resumePlan", "input": mismatch}),
        2,
    )
    .unwrap_err();
    assert!(error.contains("hash"));
    let summary = board.summary_board();
    assert!(summary["planHistory"][0].get("plan").is_none());
    assert!(board.public_board()["planHistory"][0].get("plan").is_some());
}

#[test]
fn plan_create_validates_pairing_version_tasks_scope_and_mode() {
    let input = plan_input("implement", &["src"]);
    let tasks = json!([task("a", "dev", &[])]);
    let plan = plan_for(&tasks);
    let bad_requests = [
        json!({"op":"create","members":base_members(),"tasks":tasks.clone(),"plan":plan.clone()}),
        json!({"op":"create","members":base_members(),"tasks":tasks.clone(),"input":input.clone()}),
        json!({
            "op":"create","members":base_members(),"tasks":tasks.clone(),
            "plan":{"planVersion":2,"tasks":tasks.clone(),"outputs":[],"evidence":[],"stop":false},
            "input":input.clone()
        }),
        json!({
            "op":"create","members":base_members(),"tasks":tasks.clone(),
            "plan":{"planVersion":1,"tasks":tasks.clone(),"outputs":[],"evidence":[],"stop":false,"extra":1},
            "input":input.clone()
        }),
        json!({
            "op":"create","members":base_members(),"tasks":[task("a","dev",&[])],
            "plan":{"planVersion":1,"tasks":[task("b","dev",&[])],"outputs":[],"evidence":[],"stop":false},
            "input":input.clone()
        }),
        json!({
            "op":"create","members":base_members(),
            "tasks":[{
                "id":"a","title":"Task a","dependsOn":[],"role":"dev",
                "paths":["src/a.rs"],"acceptance":["ok"],"write":false
            }],
            "plan":plan_for(&json!([{
                "id":"a","title":"Task a","dependsOn":[],"role":"dev",
                "paths":["src/a.rs"],"acceptance":["ok"],"write":false
            }])),
            "input":plan_input("implement",&["docs"])
        }),
        json!({
            "op":"create","members":base_members(),
            "tasks":[write_task("w","dev",&["src/lib.rs"])],
            "plan":plan_for(&json!([write_task("w","dev",&["src/lib.rs"])])),
            "input":plan_input("review",&["src"])
        }),
        json!({
            "op":"create","members":base_members(),"tasks":tasks.clone(),
            "plan":plan.clone(),
            "input":{"scope":["src"],"mode":"bogus"}
        }),
        json!({
            "op":"create","members":base_members(),"tasks":tasks.clone(),
            "plan":plan.clone(),
            "input":{"scope":[],"mode":"review"}
        }),
        json!({
            "op":"create","members":base_members(),"tasks":tasks.clone(),
            "plan":plan.clone(),
            "input":{"scope":["../outside"],"mode":"implement"}
        }),
    ];
    for request in bad_requests {
        let mut board = TeamBoard::default();
        assert!(
            apply(&mut board, C, request.clone(), 0).is_err(),
            "{request}"
        );
        assert_eq!(board.public_board()["tasks"], json!([]));
    }
}

#[test]
fn revise_only_changes_pending_tasks_and_records_diff_history() {
    let input = plan_input("implement", &["src"]);
    let tasks = json!([
        task("a", "dev", &[]),
        task("b", "dev", &[]),
        task("c", "dev", &[])
    ]);
    let mut board = create_plan_board(tasks, &input);
    let (_, done_before) = done_task(&mut board, "a");
    let mut updated_b = task("b", "dev", &[]);
    updated_b["title"] = json!("Task b revised");
    updated_b["paths"] = json!(["src/b.rs"]);
    let new_tasks = json!([task("a", "dev", &[]), updated_b, task("new", "dev", &["a"])]);
    let new_plan = plan_for(&new_tasks);
    let revised = apply(
        &mut board,
        C,
        json!({"op": "revise", "plan": new_plan.clone(), "reason": "adapt remaining work"}),
        10,
    )
    .unwrap();
    let history = revised["planHistory"].as_array().unwrap();
    assert_eq!(history.len(), 2);
    assert_eq!(history[1]["revision"], 2);
    assert_eq!(history[1]["inputHash"], history[0]["inputHash"]);
    assert_eq!(history[1]["reason"], "adapt remaining work");
    assert_eq!(history[1]["plan"], new_plan);
    assert_eq!(history[1]["added"], json!(["new"]));
    assert_eq!(history[1]["removed"], json!(["c"]));
    assert_eq!(history[1]["changed"], json!(["b"]));
    assert_eq!(board_task(&board, "a"), done_before);
    assert_eq!(board_task(&board, "b")["title"], "Task b revised");
    assert_eq!(board_task(&board, "b")["paths"], json!(["src/b.rs"]));
    assert_eq!(board_task(&board, "new")["state"], "ready");
    assert!(
        revised["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .all(|t| t["id"] != "c")
    );
}

fn claim_task(board: &mut TeamBoard, id: &str, now: u64) -> Value {
    let version = board_task(board, id)["version"].clone();
    apply(
        board,
        "a",
        json!({"op":"claim","taskId":id,"version":version}),
        now,
    )
    .unwrap()
}

fn setup_revision_blocked_states() -> (TeamBoard, Value) {
    let input = plan_input("implement", &["src"]);
    let basis = json!([
        task("done", "dev", &[]),
        task("claimed", "dev", &[]),
        task("verifying", "dev", &[]),
        task("failed", "dev", &[]),
        task("cancelled", "dev", &[]),
        task("attempted", "dev", &[]),
        write_task("orphan", "dev", &["src/o.rs"])
    ]);
    let mut board = create_plan_board(basis.clone(), &input);
    done_task(&mut board, "done");
    claim_task(&mut board, "claimed", 1);
    let verify_claim = claim_task(&mut board, "verifying", 1);
    apply(
        &mut board,
        "a",
        json!({
            "op":"complete","taskId":"verifying","fence":verify_claim["fence"],
            "result":"r","evidence":[]
        }),
        1,
    )
    .unwrap();
    let failed_claim = claim_task(&mut board, "failed", 1);
    apply(
        &mut board,
        "a",
        json!({"op":"fail","taskId":"failed","fence":failed_claim["fence"],"reason":"boom"}),
        1,
    )
    .unwrap();
    apply(
        &mut board,
        C,
        json!({"op":"cancel","taskId":"cancelled"}),
        2,
    )
    .unwrap();
    let attempted_claim = claim_task(&mut board, "attempted", 2);
    apply(
        &mut board,
        "a",
        json!({"op":"release","taskId":"attempted","fence":attempted_claim["fence"]}),
        2,
    )
    .unwrap();
    claim_task(&mut board, "orphan", 3);
    board.recover();
    (board, basis)
}

#[test]
fn revise_rejects_non_pending_attempted_and_orphan_tasks() {
    let (mut board, basis) = setup_revision_blocked_states();
    let before = board.public_board();
    let ids = [
        "done",
        "claimed",
        "verifying",
        "failed",
        "cancelled",
        "attempted",
        "orphan",
    ];
    for id in ids {
        let mut changed = task(id, "dev", &[]);
        changed["title"] = json!(format!("Changed {id}"));
        let mut tasks = basis.as_array().unwrap().clone();
        for entry in &mut tasks {
            if entry["id"] == id {
                *entry = changed.clone();
            }
        }
        let error = apply(
            &mut board,
            C,
            json!({"op":"revise","plan":plan_for(&json!(tasks)),"reason":"try"}),
            5,
        )
        .unwrap_err();
        assert!(error.contains("non-pending"), "{id}: {error}");
        assert_eq!(board.public_board(), before);
    }
}

#[test]
fn revise_validates_dag_scope_mode_and_revision_limit() {
    let input = plan_input("implement", &["src"]);
    let tasks = json!([task("a", "dev", &[]), task("b", "dev", &[])]);
    let mut board = create_plan_board(tasks, &input);
    let before = board.public_board();
    let cycle = json!([task("a", "dev", &["b"]), task("b", "dev", &["a"])]);
    assert!(
        apply(
            &mut board,
            C,
            json!({"op":"revise","plan":plan_for(&cycle),"reason":"cycle"}),
            1
        )
        .is_err()
    );
    assert_eq!(board.public_board(), before);
    let outside = json!([task("a", "dev", &["b"]), task("b", "dev", &[])]);
    let mut outside_tasks = outside.clone();
    outside_tasks[0]["paths"] = json!(["docs/outside.md"]);
    assert!(
        apply(
            &mut board,
            C,
            json!({"op":"revise","plan":plan_for(&outside_tasks),"reason":"scope"}),
            2
        )
        .is_err()
    );
    let review = plan_input("review", &["src"]);
    let mut review_board = create_plan_board(json!([task("a", "dev", &[])]), &review);
    let write_revision = json!([
        task("a", "dev", &[]),
        write_task("w", "dev", &["src/lib.rs"])
    ]);
    let error = apply(
        &mut review_board,
        C,
        json!({"op":"revise","plan":plan_for(&write_revision),"reason":"write"}),
        2,
    )
    .unwrap_err();
    assert!(error.contains("review"));

    for (index, suffix) in ["b", "c", "d"].into_iter().enumerate() {
        let tasks = json!([task("a", "dev", &[]), task(suffix, "dev", &[])]);
        apply(
            &mut board,
            C,
            json!({"op":"revise","plan":plan_for(&tasks),"reason":format!("r{index}")}),
            10 + index as u64,
        )
        .unwrap();
    }
    assert_eq!(
        board.public_board()["planHistory"]
            .as_array()
            .unwrap()
            .len(),
        MAX_PLAN_REVISIONS
    );
    let final_tasks = json!([task("a", "dev", &[]), task("d", "dev", &[])]);
    let error = apply(
        &mut board,
        C,
        json!({"op":"revise","plan":plan_for(&final_tasks),"reason":"too many"}),
        20,
    )
    .unwrap_err();
    assert!(error.contains("limit"));
}

#[test]
fn plan_history_survives_snapshot_recovery() {
    let input = plan_input("implement", &["src"]);
    let tasks = json!([task("a", "dev", &[]), task("b", "dev", &[])]);
    let mut board = create_plan_board(tasks, &input);
    let revised_tasks = json!([
        task("a", "dev", &[]),
        task("b", "dev", &[]),
        task("c", "dev", &[])
    ]);
    apply(
        &mut board,
        C,
        json!({"op":"revise","plan":plan_for(&revised_tasks),"reason":"add c"}),
        1,
    )
    .unwrap();
    let claimed = board_task(&board, "a");
    apply(
        &mut board,
        "a",
        json!({"op":"claim","taskId":"a","version":claimed["version"]}),
        2,
    )
    .unwrap();
    let snapshot = serde_json::to_string(&board).unwrap();
    let mut restored: TeamBoard = serde_json::from_str(&snapshot).unwrap();
    assert_eq!(restored.public_board(), board.public_board());
    restored.recover();
    assert_eq!(
        restored.public_board()["planHistory"],
        board.public_board()["planHistory"]
    );
    let resumed = apply(
        &mut restored,
        C,
        json!({"op":"resumePlan","input":input}),
        0,
    )
    .unwrap();
    assert_eq!(resumed["planHistory"].as_array().unwrap().len(), 2);
    assert_eq!(resumed["planHistory"][1]["added"], json!(["c"]));
}

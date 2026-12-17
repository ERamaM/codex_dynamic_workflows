#![allow(clippy::unwrap_used)] // Test assertions and temporary fixtures only.
use std::{fs, io::Write};
use wf_core::{AgentEvent, AgentKey, AgentOutcome, AgentSpec, RunEvent, RunStatus, ToolStatus};
use wf_tui::{AgentState, EventReader, RunModel};

#[test]
fn resume_run_started_clears_stale_failed_agents_from_previous_attempt() {
    let mut model = RunModel::default();
    for event in fixture() {
        model.apply(&event);
    }
    model.apply(&RunEvent::AgentFinished {
        id: "agent-2".into(),
        outcome: AgentOutcome::Failed {
            reason: "old failure".into(),
            kind: wf_core::FailureKind::Generic,
            retryable: false,
        },
    });
    model.apply(&RunEvent::RunStarted {
        run_id: "run-test".into(),
        name: "audit".into(),
        phases: vec!["Scan".into()],
    });
    assert_eq!(model.agents.len(), 0);
    model.apply(&RunEvent::AgentReused {
        id: "agent-1".into(),
        key: AgentKey("key".into()),
        outcome: AgentOutcome::Completed {
            text: "ok".into(),
            value: None,
            worktree: None,
        },
    });
    assert_eq!(model.agents["agent-1"].label(), "agent-1");
    assert_eq!(
        model.agents["agent-1"].spec.prompt,
        fixture()
            .into_iter()
            .find_map(|event| {
                if let RunEvent::AgentStarted { spec, .. } = event {
                    Some(spec.prompt)
                } else {
                    None
                }
            })
            .unwrap()
    );
    assert_eq!(model.phase_counts("Scan").failed, 0);
}

#[test]
fn first_activity_delta_is_bounded_on_a_character_boundary() {
    let mut model = RunModel::default();
    model.apply(&RunEvent::AgentUpdate {
        id: "agent-1".into(),
        event: AgentEvent::ActivityDelta {
            kind: wf_core::ActivityKind::Message,
            item_id: "first".into(),
            delta: "\u{754c}".repeat(2000),
        },
    });
    let AgentEvent::ActivityDelta { delta, .. } = &model.agents["agent-1"].activity[0] else {
        unreachable!()
    };
    assert!(delta.len() <= 4096);
    assert!(delta.ends_with("[truncated]"));
}

#[test]
fn old_agent_started_event_still_replays() {
    let mut model = RunModel::default();
    for line in include_str!("fixtures/legacy-real-events.jsonl").lines() {
        assert!(!line.contains("\"defaults\""));
        let event: RunEvent = serde_json::from_str(line).unwrap();
        model.apply(&event);
    }
    assert!(!model.agents.is_empty());
    assert!(model.agents.values().all(|a| a.defaults.is_none()));
    assert!(model.agents.values().any(|a| a.outcome.is_some()));
}

#[test]
fn activity_buffer_reports_dropped_entries() {
    let mut model = RunModel::default();
    for index in 0..205 {
        model.apply(&RunEvent::AgentUpdate {
            id: "agent-1".into(),
            event: AgentEvent::Activity {
                kind: wf_core::ActivityKind::Message,
                text: index.to_string(),
                truncated: false,
            },
        });
    }
    let agent = &model.agents["agent-1"];
    assert_eq!(agent.activity.len(), 200);
    assert_eq!(agent.activity_dropped, 5);
    assert!(matches!(agent.activity.front(),Some(AgentEvent::Activity {text,..}) if text=="5"));
}

fn fixture() -> Vec<RunEvent> {
    let mut spec = AgentSpec::new("Review café");
    spec.phase = Some("Scan".into());
    vec![
        RunEvent::RunStarted {
            run_id: "run-test".into(),
            name: "audit".into(),
            phases: vec!["Scan".into(), "Review".into()],
        },
        RunEvent::Phase {
            title: "Scan".into(),
        },
        RunEvent::AgentStarted {
            id: "agent-1".into(),
            key: AgentKey("key".into()),
            spec: Box::new(spec),
            attempt: 1,
            defaults: None,
        },
        RunEvent::AgentUpdate {
            id: "agent-1".into(),
            event: AgentEvent::ToolCall {
                name: "read".into(),
                status: ToolStatus::InProgress,
                detail: None,
            },
        },
        RunEvent::AgentUpdate {
            id: "agent-1".into(),
            event: AgentEvent::ToolCall {
                name: "read".into(),
                status: ToolStatus::Completed,
                detail: None,
            },
        },
        RunEvent::AgentUpdate {
            id: "agent-1".into(),
            event: AgentEvent::Tokens {
                usage: wf_core::TokenUsage::from_counts(12, 3),
            },
        },
        RunEvent::Retry {
            id: "agent-1".into(),
            attempt: 2,
            reason: "transient".into(),
        },
        RunEvent::AgentFinished {
            id: "agent-1".into(),
            outcome: AgentOutcome::Completed {
                text: "ok".into(),
                value: None,
                worktree: None,
            },
        },
        RunEvent::RunFinished {
            status: RunStatus::Completed,
            result: Some(serde_json::json!("ok")),
        },
    ]
}

#[test]
fn reader_waits_when_file_is_missing() {
    let root = tempfile::tempdir().unwrap();
    assert_eq!(
        EventReader::open(root.path().join("missing.jsonl"))
            .poll()
            .unwrap(),
        Vec::<RunEvent>::new()
    );
}

#[test]
fn reader_keeps_partial_line_until_complete() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("events.jsonl");
    let event = RunEvent::Log {
        message: "café".into(),
    };
    let mut bytes = serde_json::to_vec(&event).unwrap();
    bytes.push(b'\n');
    let split = bytes.iter().position(|b| *b == 0xc3).unwrap() + 1;
    fs::write(&path, &bytes[..split]).unwrap();
    let mut reader = EventReader::open(&path);
    assert_eq!(reader.poll().unwrap(), Vec::<RunEvent>::new());
    fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .unwrap()
        .write_all(&bytes[split..])
        .unwrap();
    assert_eq!(reader.poll().unwrap(), vec![event]);
    assert_eq!(reader.poll().unwrap(), Vec::<RunEvent>::new());
}

#[test]
fn reopen_rebuilds_same_model() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("events.jsonl");
    let mut reader = EventReader::open(&path);
    let mut model = RunModel::default();
    for event in fixture() {
        let mut bytes = serde_json::to_vec(&event).unwrap();
        bytes.push(b'\n');
        fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .unwrap()
            .write_all(&bytes)
            .unwrap();
        for event in reader.poll().unwrap() {
            model.apply(&event);
        }
    }
    let mut replay = RunModel::default();
    for event in EventReader::open(&path).poll().unwrap() {
        replay.apply(&event);
    }
    assert_eq!(model, replay);
}

#[test]
fn model_tracks_phase_counts_tokens_tools_and_retries() {
    let mut model = RunModel::default();
    for event in fixture() {
        model.apply(&event);
    }
    let agent = &model.agents["agent-1"];
    assert_eq!(agent.state, AgentState::Completed);
    assert_eq!(agent.attempt, 2);
    assert_eq!(agent.tools.len(), 1);
    assert_eq!(agent.tools[0].status, ToolStatus::Completed);
    assert_eq!(model.tokens(), 15);
    let counts = model.phase_counts("Scan");
    assert_eq!((counts.total, counts.finished, counts.running), (1, 1, 0));
    assert_eq!(counts.tokens, 15);
    assert_eq!(model.terminal, Some(RunStatus::Completed));
}

#[test]
fn phase_distinguishes_queue_pending_usage_and_reuse() {
    let mut model = RunModel::default();
    for event in fixture() {
        model.apply(&event);
    }
    let agent = model.agents.get_mut("agent-1").unwrap();
    agent.state = AgentState::Queued;
    agent.pending_usage = Some(wf_core::TokenUsage {
        input: 500,
        cached_input: 500,
        output: 1000,
        ..Default::default()
    });
    let counts = model.phase_counts("Scan");
    assert_eq!((counts.queued, counts.running, counts.tokens), (1, 0, 1015));
    model.agents.get_mut("agent-1").unwrap().reused = true;
    assert_eq!(model.phase_counts("Scan").tokens, 0);
}

#[test]
fn unknown_phase_gets_own_group() {
    let mut events = fixture();
    let mut model = RunModel::default();
    model.apply(&events[0]);
    if let RunEvent::AgentStarted { spec, .. } = &mut events[2] {
        spec.phase = Some("Dynamic phase".into());
    }
    model.apply(&events[2]);
    assert!(model.phases.iter().any(|p| p == "Dynamic phase"));
    assert_eq!(model.phase_counts("Dynamic phase").running, 1);
    assert!(!model.phases.iter().any(|p| p == "No phase"));
}

#[test]
fn reuse_preserves_spent_tokens_and_agent_identity() {
    let mut model = RunModel::default();
    for event in fixture() {
        model.apply(&event);
    }
    model.apply(&RunEvent::AgentReused {
        id: "agent-1".into(),
        key: AgentKey("key".into()),
        outcome: AgentOutcome::Completed {
            text: "ok".into(),
            value: None,
            worktree: None,
        },
    });
    assert_eq!(model.agents.len(), 1);
    assert_eq!(model.tokens(), 15);
    assert!(model.agents["agent-1"].reused);
}

#[test]
fn reader_does_not_silently_skip_corrupt_or_truncated_logs() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("events.jsonl");
    fs::write(&path, b"not-json\n").unwrap();
    let mut reader = EventReader::open(&path);
    assert!(reader.poll().is_err());
    assert!(reader.poll().is_err());
    let event = serde_json::to_string(&RunEvent::Log {
        message: "valid".into(),
    })
    .unwrap()
        + "\n";
    fs::write(&path, event).unwrap();
    let mut reader = EventReader::open(&path);
    assert_eq!(reader.poll().unwrap().len(), 1);
    fs::write(&path, b"").unwrap();
    assert!(reader.poll().is_err());
}

#[test]
fn panel_reader_waits_for_an_in_progress_append() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("events.jsonl");
    let file = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(&path)
        .unwrap();
    file.lock().unwrap();
    let (sender, receiver) = std::sync::mpsc::channel();
    let thread = std::thread::spawn(move || sender.send(EventReader::open(path).poll()).unwrap());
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
fn event_reader_recovers_cleanly_after_crash_tail_truncation_shorter_or_longer() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("events.jsonl");
    let record = |message: &str| {
        serde_json::to_string(&RunEvent::Log {
            message: message.into(),
        })
        .unwrap()
            + "\n"
    };
    let base = record("original");
    for crash_tail in [
        "{",
        "{unfinished JSON payload crossing the new end of the file",
    ] {
        fs::write(&path, format!("{base}{crash_tail}")).unwrap();
        let mut reader = EventReader::open(&path);
        assert_eq!(reader.poll().unwrap().len(), 1);
        fs::write(&path, format!("{base}{}", record("recovered"))).unwrap();
        assert_eq!(
            reader.poll().unwrap(),
            vec![RunEvent::Log {
                message: "recovered".into()
            }]
        );
        assert_eq!(reader.poll().unwrap(), Vec::<RunEvent>::new());
    }
}

#[test]
fn resumed_run_does_not_inherit_phase_and_bounds_message_history() {
    let mut model = RunModel::default();
    model.apply(&RunEvent::Phase {
        title: "previous phase".into(),
    });
    model.apply(&RunEvent::RunStarted {
        run_id: "run".into(),
        name: "resumed".into(),
        phases: vec![],
    });
    assert!(model.current_phase.is_none());
    for index in 0..510 {
        model.apply(&RunEvent::Log {
            message: index.to_string(),
        });
        model.apply(&RunEvent::Limit {
            message: index.to_string(),
        });
    }
    assert_eq!(model.logs.len(), 500);
    assert_eq!(model.limits.len(), 500);
    assert_eq!(model.logs.last().unwrap(), "509");
}

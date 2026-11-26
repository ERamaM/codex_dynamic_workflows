use crate::{Journal, JournalEntry, RunDir, RunLock, StoreError, append_event, read_events};
use std::{fs, io::Write};
use tempfile::tempdir;
use wf_core::RunEvent;

fn entry() -> JournalEntry {
    JournalEntry::ScriptRevision {
        revision: 1,
        sha256: "hash".into(),
    }
}

#[test]
fn read_all_tolerates_truncated_last_line() {
    let temp = tempdir().unwrap();
    let path = temp.path().join("journal.jsonl");
    let mut journal = Journal::open(&path).unwrap();
    journal.append(&entry()).unwrap();
    fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .unwrap()
        .write_all(b"{\"type\":\"agent_")
        .unwrap();
    assert_eq!(journal.read_all().unwrap(), vec![entry()]);
}

#[test]
fn reopening_repairs_tail_before_append() {
    let temp = tempdir().unwrap();
    let path = temp.path().join("journal.jsonl");
    let mut journal = Journal::open(&path).unwrap();
    journal.append(&entry()).unwrap();
    drop(journal);
    fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .unwrap()
        .write_all(b"{\"type\":")
        .unwrap();
    let mut journal = Journal::open(&path).unwrap();
    journal.append(&entry()).unwrap();
    assert_eq!(journal.read_all().unwrap(), vec![entry(), entry()]);
}

#[test]
fn journal_repairs_nul_byte_crash_tail() {
    let temp = tempdir().unwrap();
    let path = temp.path().join("journal.jsonl");
    for tail in [b"\0\0".as_slice(), b"{\"type\":\0\0".as_slice()] {
        let mut journal = Journal::open(&path).unwrap();
        journal.append(&entry()).unwrap();
        drop(journal);
        fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap()
            .write_all(tail)
            .unwrap();
        let mut repaired = Journal::open(&path).unwrap();
        repaired.append(&entry()).unwrap();
        assert_eq!(repaired.read_all().unwrap(), [entry(), entry()]);
        drop(repaired);
        fs::remove_file(&path).unwrap();
    }
}

#[test]
fn run_ids_reject_windows_device_names_on_every_platform() {
    let temp = tempdir().unwrap();
    for id in ["CON", "nul", "com1", "LPT9"] {
        assert!(matches!(
            RunDir::open(temp.path(), id),
            Err(StoreError::InvalidRunId(_))
        ));
    }
}

#[test]
fn corruption_before_last_line_is_an_error() {
    let temp = tempdir().unwrap();
    let path = temp.path().join("journal.jsonl");
    let mut journal = Journal::open(&path).unwrap();
    fs::write(&path, b"not JSON\n{\"unfinished\":").unwrap();
    assert!(matches!(
        journal.read_all(),
        Err(StoreError::Corrupt { line: 1, .. })
    ));
    assert!(journal.append(&entry()).is_err());
}

#[test]
fn second_lock_fails_and_is_released_on_drop() {
    let temp = tempdir().unwrap();
    let dir = RunDir::create(temp.path(), "run-1").unwrap();
    let lock = RunLock::acquire(&dir).unwrap();
    assert!(matches!(
        RunLock::acquire(&dir),
        Err(StoreError::AlreadyRunning(_))
    ));
    drop(lock);
    let _next = RunLock::acquire(&dir).unwrap();
}

#[test]
fn run_ids_paths_work_with_spaces_and_accents() {
    let temp = tempdir().unwrap();
    let root = temp.path().join("ejecuciones músico");
    let dir = RunDir::create(&root, "run-1").unwrap();
    assert!(dir.agents_dir().is_dir());
    assert_eq!(dir.journal_path(), root.join("runs/run-1/journal.jsonl"));
    for id in ["../outside", "/absolute", "..", "a\\b", "C:other", ""] {
        assert!(RunDir::create(&root, id).is_err(), "{id}");
    }
}

#[test]
fn events_round_trip() {
    let temp = tempdir().unwrap();
    let dir = RunDir::create(temp.path(), "run-1").unwrap();
    let event = RunEvent::Log {
        message: "Quotes: \" and\nnewlines: á".into(),
    };
    append_event(&dir, &event).unwrap();
    append_event(&dir, &event).unwrap();
    assert_eq!(read_events(&dir).unwrap(), vec![event.clone(), event]);
}

#[test]
fn event_append_repairs_incomplete_tail() {
    let temp = tempdir().unwrap();
    let dir = RunDir::create(temp.path(), "run-1").unwrap();
    let event = RunEvent::Log {
        message: "ok".into(),
    };
    append_event(&dir, &event).unwrap();
    fs::OpenOptions::new()
        .append(true)
        .open(dir.events_path())
        .unwrap()
        .write_all(b"{\"type\":")
        .unwrap();
    append_event(&dir, &event).unwrap();
    assert_eq!(read_events(&dir).unwrap(), vec![event.clone(), event]);
}

#[test]
fn durable_sink_records_outcomes_and_owns_lease() {
    use wf_core::{AgentEvent, AgentOutcome, AgentSpec, EventSink, agent_key};
    let temp = tempdir().unwrap();
    let dir = RunDir::create(temp.path(), "run-1").unwrap();
    let sink = crate::RunSink::acquire(dir.clone()).unwrap();
    assert!(matches!(
        crate::RunSink::acquire(dir.clone()),
        Err(StoreError::AlreadyRunning(_))
    ));
    let spec = AgentSpec::new("review");
    let key = agent_key(&spec, 0);
    sink.emit(&RunEvent::AgentStarted {
        id: "1".into(),
        key,
        spec: Box::new(spec),
        attempt: 1,
        defaults: None,
    })
    .unwrap();
    sink.emit(&RunEvent::AgentUpdate {
        id: "1".into(),
        event: AgentEvent::Tokens {
            input: 5,
            output: 2,
        },
    })
    .unwrap();
    sink.emit(&RunEvent::AgentFinished {
        id: "1".into(),
        outcome: AgentOutcome::Completed {
            text: "OK".into(),
            value: None,
            worktree: None,
        },
    })
    .unwrap();
    let entries = crate::read_journal(dir.journal_path()).unwrap();
    assert_eq!(entries.len(), 2);
    assert!(matches!(
        entries[1],
        JournalEntry::AgentFinished {
            seq: 2,
            tokens: 7,
            ..
        }
    ));
    assert_eq!(read_events(&dir).unwrap().len(), 3);
}

#[test]
fn reopening_sink_recovers_a_journal_outcome_after_event_append_failure_once() {
    use wf_core::{AgentOutcome, AgentSpec, EventSink, agent_key};
    let temp = tempdir().unwrap();
    let dir = RunDir::create(temp.path(), "write-ahead").unwrap();
    let sink = crate::RunSink::acquire(dir.clone()).unwrap();
    let spec = AgentSpec::new("review");
    sink.emit(&RunEvent::AgentStarted {
        id: "agent-1".into(),
        key: agent_key(&spec, 0),
        spec: Box::new(spec),
        attempt: 1,
        defaults: None,
    })
    .unwrap();
    let saved = dir.path().join("saved-events.jsonl");
    fs::rename(dir.events_path(), &saved).unwrap();
    fs::create_dir(dir.events_path()).unwrap();
    let finish = RunEvent::AgentFinished {
        id: "agent-1".into(),
        outcome: AgentOutcome::Completed {
            text: "durable result".into(),
            value: None,
            worktree: None,
        },
    };
    assert!(sink.emit(&finish).is_err());
    drop(sink);
    assert!(matches!(
        crate::read_journal(dir.journal_path()).unwrap().last(),
        Some(JournalEntry::AgentFinished { .. })
    ));
    fs::remove_dir(dir.events_path()).unwrap();
    fs::rename(saved, dir.events_path()).unwrap();
    for _ in 0..2 {
        let _sink = crate::RunSink::acquire(dir.clone()).unwrap();
        let events = read_events(&dir).unwrap();
        assert_eq!(events.iter().filter(|event| **event == finish).count(), 1);
        assert_eq!(events.len(), 2);
    }
}

#[test]
fn complete_corrupt_tail_is_not_mistaken_for_truncation() {
    let temp = tempdir().unwrap();
    let path = temp.path().join("journal.jsonl");
    let journal = Journal::open(&path).unwrap();
    fs::write(
        &path,
        br#"{"type":"script_revision","revision":"wrong","sha256":"x"}"#,
    )
    .unwrap();
    assert!(matches!(
        journal.read_all(),
        Err(StoreError::Corrupt { line: 1, .. })
    ));
    assert!(Journal::open(&path).is_err());
}

#[test]
fn truncated_utf8_event_tail_is_ignored() {
    let temp = tempdir().unwrap();
    let dir = RunDir::create(temp.path(), "run-1").unwrap();
    let event = RunEvent::Log {
        message: "á".into(),
    };
    append_event(&dir, &event).unwrap();
    let encoded = serde_json::to_vec(&event).unwrap();
    let cut = encoded.iter().position(|byte| *byte == 0xc3).unwrap() + 1;
    fs::OpenOptions::new()
        .append(true)
        .open(dir.events_path())
        .unwrap()
        .write_all(&encoded[..cut])
        .unwrap();
    assert_eq!(read_events(&dir).unwrap(), vec![event]);
}

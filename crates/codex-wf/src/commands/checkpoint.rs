//! Checkpoint, restore, fork and comparison dispatch with a strict request schema.
mod compare;
mod fork;

use serde_json::{Value, json};
pub(crate) const CLI_OWNER: &str = "cli";
pub(crate) fn fallback_commands(
    run_id: &str,
    checkpoint_id: Option<&str>,
    preview_hash: Option<&str>,
) -> Value {
    let checkpoint = checkpoint_id.unwrap_or("<checkpoint>");
    let apply = preview_hash.map_or_else(
        || {
            "codex-wf rewind <run> <checkpoint> --preview, then --apply --preview-hash <hash>"
                .to_owned()
        },
        |hash| format!("codex-wf rewind {run_id} {checkpoint} --apply --preview-hash {hash}"),
    );
    json!({
        "list": format!("codex-wf checkpoint list {run_id}"),
        "preview": format!("codex-wf rewind {run_id} {checkpoint} --preview"),
        "apply": apply,
        "restoreVia": "cli",
        "fork": format!("codex-wf fork-run {run_id}"),
        "compare": format!("codex-wf compare-runs {run_id} <other-run>"),
    })
}
use std::path::Path;
use wf_store::{RunDir, RunLock};

enum Op {
    List,
    Preview {
        checkpoint_id: String,
    },
    Restore {
        checkpoint_id: String,
        preview_hash: String,
    },
    Fork {
        checkpoint_id: Option<String>,
    },
    Compare {
        other_run_id: String,
    },
}

struct Request {
    op: Op,
    run_id: String,
}

fn validate_owner(owner: &str) -> Result<(), String> {
    if owner.trim().is_empty() || owner.len() > 512 || owner.chars().any(char::is_control) {
        return Err("owner must be a nonempty printable identifier".into());
    }
    Ok(())
}

fn string_field(object: &serde_json::Map<String, Value>, name: &str) -> Result<String, String> {
    let value = object
        .get(name)
        .ok_or_else(|| format!("missing required field: {name}"))?;
    let text = value
        .as_str()
        .ok_or_else(|| format!("field must be a string: {name}"))?;
    if text.is_empty() || text.len() > 1024 || text.chars().any(char::is_control) {
        return Err(format!("field must be a bounded nonempty string: {name}"));
    }
    Ok(text.to_owned())
}

fn optional_string_field(
    object: &serde_json::Map<String, Value>,
    name: &str,
) -> Result<Option<String>, String> {
    if object.contains_key(name) {
        string_field(object, name).map(Some)
    } else {
        Ok(None)
    }
}

fn reject_unknown(
    object: &serde_json::Map<String, Value>,
    allowed: &[&str],
    op: &str,
) -> Result<(), String> {
    for key in object.keys() {
        if !allowed.contains(&key.as_str()) {
            return Err(format!("unexpected field for {op}: {key}"));
        }
    }
    Ok(())
}

fn parse_request(request: &Value) -> Result<Request, String> {
    let object = request
        .as_object()
        .ok_or("checkpoint request must be a JSON object")?;
    let op_name = string_field(object, "op")?;
    let run_id = string_field(object, "runId")?;
    let op = match op_name.as_str() {
        "list" => {
            reject_unknown(object, &["op", "runId"], &op_name)?;
            Op::List
        }
        "preview" => {
            reject_unknown(object, &["op", "runId", "checkpointId"], &op_name)?;
            Op::Preview {
                checkpoint_id: string_field(object, "checkpointId")?,
            }
        }
        "restore" => {
            reject_unknown(
                object,
                &["op", "runId", "checkpointId", "previewHash"],
                &op_name,
            )?;
            Op::Restore {
                checkpoint_id: string_field(object, "checkpointId")?,
                preview_hash: string_field(object, "previewHash")?,
            }
        }
        "fork" => {
            reject_unknown(object, &["op", "runId", "checkpointId"], &op_name)?;
            Op::Fork {
                checkpoint_id: optional_string_field(object, "checkpointId")?,
            }
        }
        "compare" => {
            reject_unknown(object, &["op", "runId", "otherRunId"], &op_name)?;
            Op::Compare {
                other_run_id: string_field(object, "otherRunId")?,
            }
        }
        _ => return Err(format!("unsupported checkpoint op: {op_name}")),
    };
    Ok(Request { op, run_id })
}

fn select_run(root: &Path, run_id: &str) -> Result<RunDir, String> {
    let dir = RunDir::open(root, run_id).map_err(|error| error.to_string())?;
    if !dir.state_path().is_file() {
        return Err(format!("run not found: {run_id}"));
    }
    Ok(dir)
}

/// Dispatch a strict checkpoint request; mutations take the source `RunLock`.
/// # Errors
/// Reports schema violations, ownership/hash conflicts, missing runs and filesystem errors.
pub fn dispatch(root: &Path, request: &Value, owner: &str) -> Result<Value, String> {
    validate_owner(owner)?;
    let request = parse_request(request)?;
    let dir = select_run(root, &request.run_id)?;
    match request.op {
        Op::List => wf_store::checkpoint::list(&dir),
        Op::Preview { checkpoint_id } => wf_store::checkpoint::preview(&dir, &checkpoint_id, owner),
        Op::Restore {
            checkpoint_id,
            preview_hash,
        } => {
            let _lease = RunLock::acquire(&dir).map_err(|error| error.to_string())?;
            wf_store::checkpoint::restore(&dir, &checkpoint_id, owner, &preview_hash)
        }
        Op::Fork { checkpoint_id } => {
            let _lease = RunLock::acquire(&dir).map_err(|error| error.to_string())?;
            fork::fork(root, &dir, checkpoint_id.as_deref(), owner)
        }
        Op::Compare { other_run_id } => {
            if other_run_id == request.run_id {
                return Err("compare requires two different run ids".into());
            }
            let other = select_run(root, &other_run_id)?;
            compare::compare(&dir, &other)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runner::RunConfig;
    use serde_json::json;
    use std::fs;
    use wf_core::{AgentKey, AgentOutcome, SandboxMode};
    use wf_store::{Journal, JournalEntry};

    fn prepared(root: &std::path::Path) -> RunDir {
        crate::commands::prepare_run(
            root,
            "export const meta={name:'cp',description:'checkpoint'}; return 1;",
            &{
                let mut cfg = RunConfig::new(root.into(), serde_json::Value::Null, None);
                cfg.invalidate_on_git_change = true;
                cfg
            },
        )
        .unwrap()
    }

    #[test]
    fn dispatch_enforces_strict_schema_and_lock_for_restore() {
        let root = tempfile::tempdir().unwrap();
        let dir = prepared(root.path());
        let run_id = crate::commands::run_id(&dir).unwrap();
        assert!(
            dispatch(
                root.path(),
                &json!({"op":"list","runId":run_id,"extra":1}),
                "o"
            )
            .is_err()
        );
        assert!(dispatch(root.path(), &json!({"op":"bogus","runId":run_id}), "o").is_err());
        let path = dir.path().join("worktrees/a/file.txt");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, b"old").unwrap();
        let id = wf_store::checkpoint::capture(
            &dir,
            "phase",
            1,
            json!({}),
            vec![wf_store::checkpoint::FileChange {
                path: "worktrees/a/file.txt".into(),
                before: Some(b"new".to_vec()),
                after: Some(b"old".to_vec()),
            }],
        )
        .unwrap();
        let preview = dispatch(
            root.path(),
            &json!({"op":"preview","runId":run_id,"checkpointId":id}),
            "owner",
        )
        .unwrap();
        let hash = preview["previewHash"].as_str().unwrap();
        let lease = RunLock::acquire(&dir).unwrap();
        let restore = dispatch(
            root.path(),
            &json!({"op":"restore","runId":run_id,"checkpointId":id,"previewHash":hash}),
            "owner",
        );
        assert!(restore.is_err());
        assert_eq!(fs::read(&path).unwrap(), b"old");
        drop(lease);
        let restored = dispatch(
            root.path(),
            &json!({"op":"restore","runId":run_id,"checkpointId":id,"previewHash":hash}),
            "owner",
        )
        .unwrap();
        assert_eq!(restored["restored"], true);
        assert_eq!(fs::read(&path).unwrap(), b"new");
    }

    #[test]
    fn fork_copies_only_read_only_records_and_never_launches() {
        let root = tempfile::tempdir().unwrap();
        let source = prepared(root.path());
        let mut journal = Journal::open(source.journal_path()).unwrap();
        for (id, sandbox) in [
            ("agent-1", SandboxMode::ReadOnly),
            ("agent-2", SandboxMode::WorkspaceWrite),
        ] {
            journal
                .append(&JournalEntry::AgentStarted {
                    seq: if id == "agent-1" { 1 } else { 3 },
                    agent_id: id.into(),
                    key: AgentKey("a".repeat(64)),
                    sandbox,
                    isolated: false,
                    phase: None,
                })
                .unwrap();
            journal
                .append(&JournalEntry::AgentFinished {
                    seq: if id == "agent-1" { 2 } else { 4 },
                    agent_id: id.into(),
                    outcome: AgentOutcome::Completed {
                        text: "ok".into(),
                        value: None,
                        worktree: None,
                    },
                    tokens: 5,
                    usage: None,
                })
                .unwrap();
        }
        drop(journal);
        let source_id = crate::commands::run_id(&source).unwrap();
        let result = dispatch(
            root.path(),
            &json!({"op":"fork","runId":source_id.clone()}),
            "owner",
        )
        .unwrap();
        let new_id = result["newRunId"].as_str().unwrap();
        assert_eq!(result["status"], "prepared");
        assert_eq!(result["launched"], false);
        assert_eq!(result["copiedCount"], 1);
        let new_dir = RunDir::open(root.path(), new_id).unwrap();
        assert_eq!(crate::runner::status(&new_dir).unwrap().status, "prepared");
        assert!(!new_dir.result_path().exists());
        let copied = wf_store::read_journal(new_dir.journal_path()).unwrap();
        assert_eq!(copied.len(), 2);
        let provenance: serde_json::Value =
            crate::runner::read_json(&new_dir.path().join("provenance.json")).unwrap();
        assert_eq!(provenance["forkedFrom"], source_id.as_str());
        assert_eq!(provenance["ancestorHash"].as_str().unwrap().len(), 64);
        let original = wf_store::read_journal(source.journal_path()).unwrap();
        assert_eq!(original.len(), 4);
        let lease = RunLock::acquire(&new_dir).unwrap();
        let options = crate::commands::CleanOptions {
            apply: true,
            older_than: std::time::Duration::ZERO,
            now: std::time::SystemTime::now(),
        };
        let report = crate::commands::clean_runs(root.path(), &options).unwrap();
        assert!(
            report
                .skipped
                .iter()
                .any(|entry| entry.reason.contains("fork ancestor"))
        );
        assert!(source.path().exists() && new_dir.path().exists());
        drop(lease);
    }

    #[test]
    fn compare_reads_actual_run_files() {
        let root = tempfile::tempdir().unwrap();
        let first = prepared(root.path());
        let second = prepared(root.path());
        let first_id = crate::commands::run_id(&first).unwrap();
        let second_id = crate::commands::run_id(&second).unwrap();
        let compared = dispatch(
            root.path(),
            &json!({"op":"compare","runId":first_id.clone(),"otherRunId":second_id.clone()}),
            "owner",
        )
        .unwrap();
        assert_eq!(compared["runId"], first_id.as_str());
        assert_eq!(compared["otherRunId"], second_id.as_str());
        assert_eq!(compared["evidence"]["runId"]["status"], "prepared");
        assert!(compared["tasks"].is_object());
        assert!(compared["models"].is_object());
        assert!(compared["cost"].is_object());
        assert!(compared["changes"].is_object());
    }
}

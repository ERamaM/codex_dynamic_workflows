//! State comparison and owner/state-bound preview hashes.

use super::manifest::{self, Manifest};
use super::paths::{self, WorkspaceRead, sha256_hex, validate_owner};
use super::restore;
use crate::RunDir;
use serde_json::{Value, json};

#[derive(Debug, Clone)]
pub(super) struct Issue {
    pub(super) path: String,
    pub(super) reason: String,
}

#[derive(Debug, Clone)]
pub(super) struct EntryState {
    pub(super) path: String,
    pub(super) action: &'static str,
    pub(super) before_sha: Option<String>,
    pub(super) after_sha: Option<String>,
    pub(super) current_sha: Option<String>,
    pub(super) current_mode: Option<u64>,
    pub(super) reason: Option<String>,
}

#[derive(Debug)]
pub(super) struct Analysis {
    pub(super) manifest: Manifest,
    pub(super) manifest_hash: String,
    pub(super) owner: String,
    pub(super) preview_hash: String,
    pub(super) entries: Vec<EntryState>,
    pub(super) conflicts: Vec<Issue>,
    pub(super) blocked: Vec<Issue>,
}

fn classify(
    before: Option<&String>,
    after: Option<&String>,
    current: Option<&String>,
) -> (&'static str, Option<&'static str>) {
    if current == after {
        return ("unchanged", None);
    }
    if current == before {
        if after.is_some() {
            let action = if before.is_none() { "create" } else { "update" };
            return (action, None);
        }
        return ("delete", None);
    }
    let reason = if before.is_none() && after.is_some() {
        "existing foreign file blocks checkpoint path"
    } else if after.is_some() && current.is_none() {
        "file was deleted after checkpoint"
    } else if before.is_some() && after.is_none() {
        "file changed after checkpoint deletion"
    } else {
        "file modified after checkpoint"
    };
    ("conflict", Some(reason))
}

fn preview_state_json(
    manifest: &Manifest,
    manifest_hash: &str,
    owner: &str,
    entries: &[EntryState],
) -> Result<Vec<u8>, String> {
    let files: Vec<Value> = entries
        .iter()
        .map(|entry| {
            json!({
                "path": entry.path,
                "action": entry.action,
                "beforeSha256": entry.before_sha,
                "afterSha256": entry.after_sha,
                "currentSha256": entry.current_sha,
                "currentMode": entry.current_mode,
                "reason": entry.reason,
            })
        })
        .collect();
    let state = json!({
        "schema": 1,
        "checkpointId": manifest.checkpoint_id,
        "runId": manifest.run_id,
        "owner": owner,
        "manifestHash": manifest_hash,
        "files": files,
    });
    serde_json::to_vec(&state).map_err(|error| format!("cannot encode preview state: {error}"))
}

pub(super) fn analyze(dir: &RunDir, id: &str, owner: &str) -> Result<Analysis, String> {
    validate_owner(owner)?;
    let (manifest, manifest_hash) = manifest::load_manifest(dir, id)?;
    let mut entries = Vec::with_capacity(manifest.files.len());
    let mut conflicts = Vec::new();
    let mut blocked = Vec::new();
    for file in &manifest.files {
        let before_sha = file.before.as_ref().map(|image| image.sha256.clone());
        let after_sha = file.after.as_ref().map(|image| image.sha256.clone());
        let (current_sha, current_mode, action, reason) =
            match paths::read_workspace_file(dir, &file.path, false) {
                Ok(WorkspaceRead::Missing) => {
                    let (action, reason) = classify(after_sha.as_ref(), before_sha.as_ref(), None);
                    (None, None, action, reason)
                }
                Ok(WorkspaceRead::Present { sha256, mode, .. }) => {
                    let current = Some(sha256.clone());
                    let (action, reason) =
                        classify(after_sha.as_ref(), before_sha.as_ref(), current.as_ref());
                    (current, Some(mode), action, reason)
                }
                Err(_) => (
                    None,
                    None,
                    "blocked",
                    Some("unsafe workspace path or file metadata"),
                ),
            };
        if action == "conflict" {
            conflicts.push(Issue {
                path: file.path.clone(),
                reason: reason.unwrap_or("conflict").to_owned(),
            });
        } else if action == "blocked" {
            blocked.push(Issue {
                path: file.path.clone(),
                reason: reason.unwrap_or("blocked").to_owned(),
            });
        }
        entries.push(EntryState {
            path: file.path.clone(),
            action,
            before_sha,
            after_sha,
            current_sha,
            current_mode,
            reason: reason.map(str::to_owned),
        });
    }
    let state_bytes = preview_state_json(&manifest, &manifest_hash, owner, &entries)?;
    let preview_hash = sha256_hex(&state_bytes);
    Ok(Analysis {
        manifest,
        manifest_hash,
        owner: owner.to_owned(),
        preview_hash,
        entries,
        conflicts,
        blocked,
    })
}

fn entry_json(entry: &EntryState) -> Value {
    json!({
        "path": entry.path,
        "action": entry.action,
        "beforeSha256": entry.before_sha,
        "afterSha256": entry.after_sha,
        "currentSha256": entry.current_sha,
        "currentMode": entry.current_mode,
        "reason": entry.reason,
    })
}

fn issue_json(issue: &Issue) -> Value {
    json!({"path": issue.path, "reason": issue.reason})
}

fn render(analysis: &Analysis) -> Value {
    let files: Vec<Value> = analysis.entries.iter().map(entry_json).collect();
    let changes: Vec<Value> = analysis
        .entries
        .iter()
        .filter(|entry| matches!(entry.action, "create" | "update" | "delete"))
        .map(entry_json)
        .collect();
    let conflicts: Vec<Value> = analysis.conflicts.iter().map(issue_json).collect();
    let blocked: Vec<Value> = analysis.blocked.iter().map(issue_json).collect();
    let conflict_paths: Vec<&str> = analysis
        .conflicts
        .iter()
        .map(|issue| issue.path.as_str())
        .collect();
    let blocked_paths: Vec<&str> = analysis
        .blocked
        .iter()
        .map(|issue| issue.path.as_str())
        .collect();
    json!({
        "checkpointId": analysis.manifest.checkpoint_id,
        "owner": analysis.owner,
        "runId": analysis.manifest.run_id,
        "partial": analysis.manifest.partial,
        "manifestHash": analysis.manifest_hash,
        "previewHash": analysis.preview_hash,
        "restorable": analysis.conflicts.is_empty() && analysis.blocked.is_empty(),
        "files": files,
        "changes": changes,
        "conflicts": conflicts,
        "conflictPaths": conflict_paths,
        "blocked": blocked,
        "blockedPaths": blocked_paths,
    })
}

pub(super) fn render_preview(dir: &RunDir, id: &str, owner: &str) -> Result<Value, String> {
    let analysis = analyze(dir, id, owner)?;
    let mut rendered = render(&analysis);
    let recovery = restore::recovery_summary(dir)?;
    rendered["recoveryRequired"] = json!(!recovery.is_empty());
    rendered["recovery"] = Value::Array(recovery);
    Ok(rendered)
}

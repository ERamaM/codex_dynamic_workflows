//! Preview-bound restores with durable intent, verified backups and rollback.

use super::paths::{
    self, MAX_FILE_BYTES, MAX_FILES, MAX_MANIFEST_BYTES, WorkspaceRead, is_hex_sha256, sha256_hex,
    validate_op_rel, validate_owner, validate_rel_path, validate_text_image,
};
use super::preview::{self, Analysis};
use crate::RunDir;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

const PROGRESS_SCHEMA: u64 = 1;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Progress {
    schema: u64,
    operation_id: String,
    checkpoint_id: String,
    owner: String,
    preview_hash: String,
    status: String,
    conflicts: Vec<String>,
    files: Vec<ProgressFile>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct ProgressFile {
    path: String,
    action: String,
    original_sha256: Option<String>,
    desired_sha256: Option<String>,
    backup: Option<String>,
    staged: Option<String>,
    applied: bool,
}

fn restores_root(dir: &RunDir) -> PathBuf {
    dir.path().join("checkpoints").join("restores")
}

fn blobs_root(dir: &RunDir) -> PathBuf {
    dir.path().join("checkpoints").join("blobs")
}

fn op_path(op_dir: &Path, rel: &str) -> PathBuf {
    let mut path = op_dir.to_path_buf();
    for component in rel.split('/') {
        path.push(component);
    }
    path
}

fn progress_file(op_dir: &Path) -> PathBuf {
    op_dir.join("progress.json")
}

fn save_progress(op_dir: &Path, progress: &Progress) -> Result<(), String> {
    let bytes = serde_json::to_vec_pretty(progress)
        .map_err(|error| format!("cannot serialize restore progress: {error}"))?;
    if bytes.len() > MAX_MANIFEST_BYTES {
        return Err("restore progress exceeds its byte budget".into());
    }
    paths::write_private_atomic_replace(&progress_file(op_dir), &bytes)
}

fn validate_progress_file(file: &ProgressFile) -> Result<(), String> {
    validate_rel_path(&file.path)?;
    let valid = match file.action.as_str() {
        "create" => {
            file.original_sha256.is_none()
                && file.desired_sha256.is_some()
                && file.backup.is_none()
                && file.staged.is_some()
        }
        "update" => {
            file.original_sha256.is_some()
                && file.desired_sha256.is_some()
                && file.backup.is_some()
                && file.staged.is_some()
        }
        "delete" => {
            file.original_sha256.is_some()
                && file.desired_sha256.is_none()
                && file.backup.is_some()
                && file.staged.is_none()
        }
        _ => false,
    };
    if !valid {
        return Err("restore progress file entry is inconsistent".into());
    }
    for hash in [file.original_sha256.as_ref(), file.desired_sha256.as_ref()]
        .into_iter()
        .flatten()
    {
        if !is_hex_sha256(hash) {
            return Err("restore progress hash is invalid".into());
        }
    }
    if let Some(backup) = &file.backup {
        validate_op_rel(backup)?;
        if !backup.starts_with("backup/") {
            return Err("restore backup reference escapes its directory".into());
        }
    }
    if let Some(staged) = &file.staged {
        validate_op_rel(staged)?;
        if !staged.starts_with("staged/") {
            return Err("restore staged reference escapes its directory".into());
        }
    }
    Ok(())
}

fn validate_progress(progress: &Progress, dir_name: &str) -> Result<(), String> {
    if progress.schema != PROGRESS_SCHEMA {
        return Err("unsupported restore progress schema".into());
    }
    if progress.operation_id != dir_name || !paths::is_valid_checkpoint_id(dir_name) {
        return Err("restore progress operation id mismatch".into());
    }
    if !paths::is_valid_checkpoint_id(&progress.checkpoint_id) {
        return Err("restore progress checkpoint id is invalid".into());
    }
    validate_owner(&progress.owner)?;
    if !is_hex_sha256(&progress.preview_hash) {
        return Err("restore progress preview hash is invalid".into());
    }
    if !matches!(
        progress.status.as_str(),
        "in_progress" | "completed" | "rolled_back" | "recovery_required"
    ) {
        return Err("restore progress status is invalid".into());
    }
    if progress.files.len() > MAX_FILES || progress.conflicts.len() > MAX_FILES {
        return Err("restore progress exceeds its record budget".into());
    }
    let mut seen = BTreeSet::new();
    for file in &progress.files {
        validate_progress_file(file)?;
        if !seen.insert(file.path.clone()) {
            return Err("restore progress contains duplicate paths".into());
        }
    }
    Ok(())
}

fn load_progress(op_dir: &Path, dir_name: &str) -> Result<Progress, String> {
    let bytes = paths::read_private_bounded(&progress_file(op_dir), MAX_MANIFEST_BYTES)?;
    let progress: Progress = serde_json::from_slice(&bytes)
        .map_err(|error| format!("invalid restore progress: {error}"))?;
    validate_progress(&progress, dir_name)?;
    Ok(progress)
}

fn load_pending_ops(dir: &RunDir) -> Result<Vec<(PathBuf, Progress)>, String> {
    let root = restores_root(dir);
    if !paths::existing_private_dir(&root)? {
        return Ok(Vec::new());
    }
    let read =
        fs::read_dir(&root).map_err(|error| format!("cannot list restore operations: {error}"))?;
    let mut names = Vec::new();
    for entry in read {
        let entry = entry.map_err(|error| format!("cannot list restore operations: {error}"))?;
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| "restore operation name is not UTF-8".to_owned())?;
        names.push(name);
    }
    names.sort();
    let mut operations = Vec::new();
    for name in names {
        let op_dir = root.join(&name);
        let metadata = fs::symlink_metadata(&op_dir)
            .map_err(|error| format!("cannot inspect restore operation: {error}"))?;
        if wf_core::is_symlink_metadata(&metadata) || !metadata.is_dir() {
            return Err("restore store contains an unsafe entry".into());
        }
        if !paths::is_valid_checkpoint_id(&name) {
            return Err("restore operation directory name is invalid".into());
        }
        let progress = load_progress(&op_dir, &name)?;
        operations.push((op_dir, progress));
    }
    Ok(operations)
}

pub(super) fn recovery_summary(dir: &RunDir) -> Result<Vec<Value>, String> {
    let operations = load_pending_ops(dir)?;
    let mut summary = Vec::with_capacity(operations.len());
    for (_, progress) in operations {
        if progress.status == "completed" {
            continue;
        }
        let applied = progress.files.iter().filter(|file| file.applied).count();
        summary.push(json!({
            "operationId": progress.operation_id,
            "checkpointId": progress.checkpoint_id,
            "status": progress.status,
            "fileCount": progress.files.len(),
            "appliedCount": applied,
            "conflicts": progress.conflicts,
        }));
    }
    Ok(summary)
}

fn current_sha(dir: &RunDir, rel: &str, allow_binary: bool) -> Result<Option<String>, String> {
    match paths::read_workspace_file(dir, rel, allow_binary)? {
        WorkspaceRead::Missing => Ok(None),
        WorkspaceRead::Present { sha256, .. } => Ok(Some(sha256)),
    }
}

fn rollback_one(dir: &RunDir, op_dir: &Path, entry: &ProgressFile) -> Result<(), String> {
    let state = current_sha(dir, &entry.path, true)
        .map_err(|reason| format!("cannot safely inspect path ({reason})"))?;
    if state == entry.original_sha256 {
        return Ok(());
    }
    if state != entry.desired_sha256 {
        return Err("file changed after restore; preserved".into());
    }
    if let Some(original) = &entry.original_sha256 {
        let backup_rel = entry
            .backup
            .as_ref()
            .ok_or_else(|| "missing restore backup reference".to_owned())?;
        validate_op_rel(backup_rel)?;
        if !backup_rel.starts_with("backup/") {
            return Err("restore backup reference is invalid".into());
        }
        let bytes = paths::read_private_bounded(&op_path(op_dir, backup_rel), MAX_FILE_BYTES)?;
        if sha256_hex(&bytes) != *original {
            return Err("backup hash mismatch; preserved".into());
        }
        validate_text_image(&bytes)?;
        let target = paths::check_workspace_parents_existing(dir, &entry.path)?;
        let parent = target
            .parent()
            .ok_or_else(|| "workspace target has no parent".to_owned())?;
        let permissions = fs::metadata(&target).ok().map(|meta| meta.permissions());
        let temp = paths::new_temp_file(parent, &bytes, permissions)?;
        let again = current_sha(dir, &entry.path, true)
            .map_err(|reason| format!("cannot safely inspect path ({reason})"))?;
        if again != entry.desired_sha256 {
            return Err("file changed during rollback; preserved".into());
        }
        paths::persist_temp_file(temp, &target, entry.desired_sha256.is_none())
    } else {
        let target = paths::check_workspace_parents_existing(dir, &entry.path)?;
        let again = current_sha(dir, &entry.path, true)
            .map_err(|reason| format!("cannot safely inspect path ({reason})"))?;
        if again != entry.desired_sha256 {
            return Err("file changed during rollback; preserved".into());
        }
        paths::remove_target(&target)
    }
}

fn rollback_operation(
    dir: &RunDir,
    op_dir: &Path,
    progress: &mut Progress,
) -> Result<Vec<String>, String> {
    let mut conflicts = Vec::new();
    for index in (0..progress.files.len()).rev() {
        if !progress.files[index].applied {
            continue;
        }
        let entry = progress.files[index].clone();
        if let Err(reason) = rollback_one(dir, op_dir, &entry) {
            conflicts.push(format!("{path}: {reason}", path = entry.path));
        }
    }
    progress.status = if conflicts.is_empty() {
        "rolled_back".to_owned()
    } else {
        "recovery_required".to_owned()
    };
    progress.conflicts.clone_from(&conflicts);
    save_progress(op_dir, progress)?;
    Ok(conflicts)
}

fn recover_before_restore(dir: &RunDir, owner: &str, id: &str) -> Result<(), String> {
    let operations = load_pending_ops(dir)?;
    let mut recovered = 0_usize;
    let mut blocked = Vec::new();
    for (op_dir, mut progress) in operations {
        match progress.status.as_str() {
            "in_progress" => {
                if progress.owner != owner || progress.checkpoint_id != id {
                    return Err(
                        "interrupted restore requires its original owner and checkpoint".into(),
                    );
                }
                let conflicts = rollback_operation(dir, &op_dir, &mut progress)?;
                if conflicts.is_empty() {
                    recovered += 1;
                } else {
                    blocked.extend(conflicts);
                }
            }
            "recovery_required" => {
                if progress.conflicts.is_empty() {
                    blocked.push(format!(
                        "{}: manual recovery required",
                        progress.operation_id
                    ));
                } else {
                    blocked.extend(progress.conflicts.clone());
                }
            }
            _ => {}
        }
    }
    if !blocked.is_empty() {
        return Err(format!(
            "incomplete restore requires diagnosis: {}",
            blocked.join("; ")
        ));
    }
    if recovered > 0 {
        return Err("recovered incomplete restore; run preview again".into());
    }
    Ok(())
}

fn apply_write(dir: &RunDir, op_dir: &Path, entry: &ProgressFile) -> Result<(), String> {
    let staged_rel = entry
        .staged
        .as_ref()
        .ok_or_else(|| "missing staged restore image".to_owned())?;
    validate_op_rel(staged_rel)?;
    if !staged_rel.starts_with("staged/") {
        return Err("restore staged reference is invalid".into());
    }
    let bytes = paths::read_private_bounded(&op_path(op_dir, staged_rel), MAX_FILE_BYTES)?;
    validate_text_image(&bytes)?;
    let desired = entry
        .desired_sha256
        .as_ref()
        .ok_or_else(|| "missing desired restore hash".to_owned())?;
    if sha256_hex(&bytes) != *desired {
        return Err("staged restore image hash mismatch".into());
    }
    let current = current_sha(dir, &entry.path, false)
        .map_err(|reason| format!("restore blocked: {reason}"))?;
    if current != entry.original_sha256 {
        return Err("file changed during restore".into());
    }
    let target = paths::ensure_workspace_parents(dir, &entry.path)?;
    let parent = target
        .parent()
        .ok_or_else(|| "workspace target has no parent".to_owned())?;
    let permissions = if entry.original_sha256.is_some() {
        Some(
            fs::metadata(&target)
                .map_err(|error| format!("cannot read target permissions: {error}"))?
                .permissions(),
        )
    } else {
        None
    };
    let temp = paths::new_temp_file(parent, &bytes, permissions)?;
    let again = current_sha(dir, &entry.path, false)
        .map_err(|reason| format!("restore blocked: {reason}"))?;
    if again != entry.original_sha256 {
        return Err("file changed during restore".into());
    }
    paths::persist_temp_file(temp, &target, entry.original_sha256.is_none())
}

fn apply_delete(dir: &RunDir, entry: &ProgressFile) -> Result<(), String> {
    let current = current_sha(dir, &entry.path, false)
        .map_err(|reason| format!("restore blocked: {reason}"))?;
    if current != entry.original_sha256 {
        return Err("file changed during restore".into());
    }
    let target = paths::workspace_target(dir, &entry.path)?;
    let again = current_sha(dir, &entry.path, false)
        .map_err(|reason| format!("restore blocked: {reason}"))?;
    if again != entry.original_sha256 {
        return Err("file changed during restore".into());
    }
    paths::remove_target(&target)
}

fn apply_one(dir: &RunDir, op_dir: &Path, entry: &ProgressFile) -> Result<(), String> {
    match entry.action.as_str() {
        "create" | "update" => apply_write(dir, op_dir, entry),
        "delete" => apply_delete(dir, entry),
        _ => Err("unknown restore action".into()),
    }
}

fn apply_operation(dir: &RunDir, op_dir: &Path, progress: &mut Progress) -> Result<(), String> {
    for index in 0..progress.files.len() {
        progress.files[index].applied = true;
        save_progress(op_dir, progress)?;
        let entry = progress.files[index].clone();
        apply_one(dir, op_dir, &entry)?;
    }
    "completed".clone_into(&mut progress.status);
    save_progress(op_dir, progress)
}

fn prepare_operation_files(
    dir: &RunDir,
    analysis: &Analysis,
    op_dir: &Path,
    blobs: &Path,
) -> Result<Progress, String> {
    let operation_id = op_dir
        .file_name()
        .and_then(|name| name.to_str())
        .map(str::to_owned)
        .ok_or_else(|| "restore operation directory is invalid".to_owned())?;
    let backup_dir = op_dir.join("backup");
    let staged_dir = op_dir.join("staged");
    paths::ensure_private_dir(&backup_dir)?;
    paths::ensure_private_dir(&staged_dir)?;
    let mut files = Vec::new();
    for entry in &analysis.entries {
        if !matches!(entry.action, "create" | "update" | "delete") {
            continue;
        }
        let index = files.len();
        let original = if entry.action == "create" {
            None
        } else {
            entry.current_sha.clone()
        };
        let desired = if entry.action == "delete" {
            None
        } else {
            entry.before_sha.clone()
        };
        let backup = if let Some(original) = &original {
            let backup_rel = format!("backup/{index:04}.bin");
            match paths::read_workspace_file(dir, &entry.path, false)? {
                WorkspaceRead::Present { bytes, sha256, .. } => {
                    if sha256 != *original {
                        return Err("file changed during restore preparation".into());
                    }
                    paths::write_private_atomic_new(&op_path(op_dir, &backup_rel), &bytes)?;
                    Some(backup_rel)
                }
                WorkspaceRead::Missing => {
                    return Err("file disappeared during restore preparation".into());
                }
            }
        } else {
            None
        };
        let staged = if let Some(desired) = &desired {
            let staged_rel = format!("staged/{index:04}.bin");
            let blob_path = blobs.join(desired);
            let bytes = paths::read_private_bounded(&blob_path, MAX_FILE_BYTES)?;
            if sha256_hex(&bytes) != *desired {
                return Err("checkpoint blob changed before restore".into());
            }
            validate_text_image(&bytes)?;
            paths::write_private_atomic_new(&op_path(op_dir, &staged_rel), &bytes)?;
            Some(staged_rel)
        } else {
            None
        };
        files.push(ProgressFile {
            path: entry.path.clone(),
            action: entry.action.to_owned(),
            original_sha256: original,
            desired_sha256: desired,
            backup,
            staged,
            applied: false,
        });
    }
    let progress = Progress {
        schema: PROGRESS_SCHEMA,
        operation_id,
        checkpoint_id: analysis.manifest.checkpoint_id.clone(),
        owner: analysis.owner.clone(),
        preview_hash: analysis.preview_hash.clone(),
        status: "in_progress".to_owned(),
        conflicts: Vec::new(),
        files,
    };
    validate_progress(&progress, &progress.operation_id)?;
    save_progress(op_dir, &progress)?;
    Ok(progress)
}

fn prepare_operation(dir: &RunDir, analysis: &Analysis) -> Result<(PathBuf, Progress), String> {
    let root = dir.path().join("checkpoints");
    paths::ensure_private_dir(&root)?;
    let restores = root.join("restores");
    paths::ensure_private_dir(&restores)?;
    let temp = tempfile::Builder::new()
        .prefix("restore-")
        .tempdir_in(&restores)
        .map_err(|error| format!("cannot create restore operation directory: {error}"))?;
    paths::set_private_dir_mode(temp.path())?;
    let op_dir = temp.keep();
    paths::ensure_private_dir(&op_dir)?;
    let blobs = blobs_root(dir);
    match prepare_operation_files(dir, analysis, &op_dir, &blobs) {
        Ok(progress) => Ok((op_dir, progress)),
        Err(error) => {
            let _ = fs::remove_dir_all(&op_dir);
            Err(error)
        }
    }
}

fn apply_restore(dir: &RunDir, analysis: &Analysis) -> Result<(PathBuf, Progress), String> {
    let (op_dir, mut progress) = prepare_operation(dir, analysis)?;
    match apply_operation(dir, &op_dir, &mut progress) {
        Ok(()) => Ok((op_dir, progress)),
        Err(error) => {
            let backup_ref = format!(
                "checkpoints/restores/{operation}",
                operation = progress.operation_id
            );
            match rollback_operation(dir, &op_dir, &mut progress) {
                Ok(conflicts) => {
                    let note = if conflicts.is_empty() {
                        "none".to_owned()
                    } else {
                        conflicts.join("; ")
                    };
                    Err(format!(
                        "restore failed: {error}; rolled back intact own writes; backup retained at {backup_ref}; conflicts: {note}"
                    ))
                }
                Err(rollback_error) => Err(format!(
                    "restore failed: {error}; rollback diagnostic error: {rollback_error}; backup retained at {backup_ref}"
                )),
            }
        }
    }
}

pub(super) fn apply_previewed(
    dir: &RunDir,
    id: &str,
    owner: &str,
    hash: &str,
) -> Result<Value, String> {
    validate_owner(owner)?;
    if !is_hex_sha256(hash) {
        return Err("invalid preview hash".into());
    }
    let analysis = preview::analyze(dir, id, owner)?;
    if analysis.preview_hash != hash {
        return Err("preview hash is stale or does not match owner and current state".into());
    }
    recover_before_restore(dir, owner, id)?;
    if !analysis.conflicts.is_empty() || !analysis.blocked.is_empty() {
        let mut issues: Vec<String> = analysis
            .conflicts
            .iter()
            .chain(analysis.blocked.iter())
            .map(|issue| format!("{path}: {reason}", path = issue.path, reason = issue.reason))
            .collect();
        issues.sort();
        return Err(format!("checkpoint restore refused: {}", issues.join("; ")));
    }
    let changed = analysis
        .entries
        .iter()
        .filter(|entry| matches!(entry.action, "create" | "update" | "delete"))
        .count();
    if changed == 0 {
        return Ok(json!({
            "checkpointId": id,
            "owner": owner,
            "previewHash": hash,
            "restored": false,
            "changed": 0,
            "files": [],
            "backup": null,
        }));
    }
    let (op_dir, progress) = apply_restore(dir, &analysis)?;
    let files: Vec<Value> = progress
        .files
        .iter()
        .map(|file| {
            json!({
                "path": file.path,
                "action": file.action,
                "applied": file.applied,
            })
        })
        .collect();
    let _ = fs::remove_dir_all(&op_dir);
    Ok(json!({
        "checkpointId": id,
        "owner": owner,
        "previewHash": hash,
        "restored": true,
        "changed": files.len(),
        "files": files,
        "backup": null,
    }))
}

#[cfg(test)]
#[test]
#[allow(clippy::unwrap_used)] // Test-only crash simulation with disposable files.
fn recovery_after_two_writes_preserves_later_user_edits() {
    use super::{FileChange, capture, restore};
    let temp = tempfile::tempdir().unwrap();
    let dir = RunDir::create(temp.path(), "interrupted").unwrap();
    let root = dir.path().join("worktrees/isolated");
    fs::create_dir_all(&root).unwrap();
    let files = ["a", "b", "c"]
        .into_iter()
        .map(|name| {
            fs::write(root.join(name), b"post").unwrap();
            FileChange {
                path: format!("worktrees/isolated/{name}"),
                before: Some(b"pre".to_vec()),
                after: Some(b"post".to_vec()),
            }
        })
        .collect();
    let id = capture(&dir, "apply", 1, json!({}), files).unwrap();
    let state = preview::analyze(&dir, &id, "owner").unwrap();
    let (op, mut progress) = prepare_operation(&dir, &state).unwrap();
    for i in 0..2 {
        progress.files[i].applied = true;
        save_progress(&op, &progress).unwrap();
        apply_one(&dir, &op, &progress.files[i]).unwrap();
    }
    fs::write(root.join("b"), b"user").unwrap();
    assert!(restore(&dir, &id, "owner", &state.preview_hash).is_err());
    assert_eq!(fs::read(root.join("a")).unwrap(), b"pre");
    let changed = preview::analyze(&dir, &id, "owner").unwrap();
    assert!(restore(&dir, &id, "owner", &changed.preview_hash).is_err());
    assert_eq!(fs::read(root.join("a")).unwrap(), b"post");
    assert_eq!(fs::read(root.join("b")).unwrap(), b"user");
    assert_eq!(fs::read(root.join("c")).unwrap(), b"post");
    assert!(super::recovery_pending(&dir).unwrap());
}

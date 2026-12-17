//! Checkpoint manifest persistence, strict validation and public listing.

use super::paths::{
    self, MAX_CONTEXT_BYTES, MAX_FILE_BYTES, MAX_FILES, MAX_MANIFEST_BYTES, MAX_TOTAL_BYTES,
    is_hex_sha256, run_id, sha256_hex, validate_kind, validate_rel_path, validate_text_image,
};
use super::restore;
use crate::RunDir;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

const SCHEMA: u64 = 1;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Manifest {
    pub(super) schema: u64,
    #[serde(rename = "checkpointId")]
    pub(super) checkpoint_id: String,
    pub(super) parent: Option<String>,
    #[serde(rename = "runId")]
    pub(super) run_id: String,
    pub(super) attempt: u64,
    pub(super) kind: String,
    pub(super) cursor: u64,
    #[serde(rename = "planVersion")]
    pub(super) plan_version: Value,
    pub(super) sources: Value,
    pub(super) entries: Value,
    pub(super) dependencies: Value,
    #[serde(rename = "effectiveConfig")]
    pub(super) effective_config: Value,
    #[serde(rename = "patchReferences")]
    pub(super) patch_references: Value,
    pub(super) fingerprints: Fingerprints,
    pub(super) context: Value,
    pub(super) partial: bool,
    pub(super) files: Vec<FileEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct Fingerprints {
    pub(super) before: BTreeMap<String, String>,
    pub(super) after: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct FileEntry {
    pub(super) path: String,
    pub(super) before: Option<ImageHash>,
    pub(super) after: Option<ImageHash>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct ImageHash {
    pub(super) sha256: String,
    pub(super) size: u64,
    pub(super) oid: String,
}

struct PreparedFile {
    entry: FileEntry,
    before: Option<(ImageHash, Vec<u8>)>,
    after: Option<(ImageHash, Vec<u8>)>,
}

fn checkpoints_root(dir: &RunDir) -> PathBuf {
    dir.path().join("checkpoints")
}

fn manifest_path(root: &Path, id: &str) -> PathBuf {
    root.join(format!("{id}.json"))
}

fn context_partial(context: &Value) -> Result<bool, String> {
    match context.get("partial") {
        Some(Value::Bool(value)) => Ok(*value),
        Some(_) => Err("context partial must be a boolean".into()),
        None => Ok(false),
    }
}

fn context_attempt(context: &Value) -> Result<u64, String> {
    match context.get("attempt") {
        Some(Value::Number(number)) => number
            .as_u64()
            .filter(|attempt| *attempt > 0)
            .ok_or_else(|| "context attempt must be a positive integer".into()),
        Some(_) => Err("context attempt must be a positive integer".into()),
        None => Ok(1),
    }
}

fn image_hash(bytes: &[u8]) -> ImageHash {
    let sha256 = sha256_hex(bytes);
    ImageHash {
        oid: format!("sha256:{sha256}"),
        sha256,
        size: bytes.len() as u64,
    }
}

fn manifest_digest(manifest: &Manifest) -> Result<String, String> {
    let bytes = serde_json::to_vec(manifest)
        .map_err(|error| format!("cannot serialize checkpoint manifest: {error}"))?;
    Ok(sha256_hex(&bytes))
}

fn validate_image(blobs: &Path, image: &ImageHash, total: &mut u64) -> Result<(), String> {
    if !is_hex_sha256(&image.sha256) {
        return Err("manifest image hash is not SHA-256 hex".into());
    }
    if image.size > MAX_FILE_BYTES as u64 {
        return Err("manifest image exceeds the size bound".into());
    }
    let sha = &image.sha256;
    if image.oid != format!("sha256:{sha}") {
        return Err("manifest image OID does not match SHA-256".into());
    }
    let next_total = total
        .checked_add(image.size)
        .ok_or_else(|| "manifest image total overflows".to_owned())?;
    if next_total > MAX_TOTAL_BYTES {
        return Err("manifest image total exceeds the byte budget".into());
    }
    let blob_path = blobs.join(&image.sha256);
    let bytes = paths::read_private_bounded(&blob_path, MAX_FILE_BYTES)?;
    if bytes.len() as u64 != image.size {
        return Err("checkpoint blob size does not match its manifest".into());
    }
    if sha256_hex(&bytes) != image.sha256 {
        return Err("checkpoint blob hash does not match its manifest".into());
    }
    validate_text_image(&bytes)?;
    *total = next_total;
    Ok(())
}

fn validate_manifest(dir: &RunDir, id: &str, manifest: &Manifest) -> Result<(), String> {
    if manifest.schema != SCHEMA {
        return Err("unsupported checkpoint manifest schema".into());
    }
    if manifest.checkpoint_id != id || !paths::is_valid_checkpoint_id(id) {
        return Err("checkpoint manifest id does not match its filename".into());
    }
    if let Some(parent) = &manifest.parent
        && (!paths::is_valid_checkpoint_id(parent) || parent == id)
    {
        return Err("checkpoint manifest parent is invalid".into());
    }
    if manifest.run_id != run_id(dir)? {
        return Err("checkpoint manifest belongs to another run".into());
    }
    validate_kind(&manifest.kind)?;
    if manifest.attempt == 0 {
        return Err("checkpoint attempt must be positive".into());
    }
    let context_bytes = serde_json::to_vec(&manifest.context)
        .map_err(|error| format!("cannot encode checkpoint context: {error}"))?;
    if context_bytes.len() > MAX_CONTEXT_BYTES {
        return Err("checkpoint context exceeds its byte budget".into());
    }
    if context_partial(&manifest.context)? != manifest.partial {
        return Err("checkpoint partial flag does not match context".into());
    }
    if manifest.files.len() > MAX_FILES
        || manifest.fingerprints.before.len() > MAX_FILES
        || manifest.fingerprints.after.len() > MAX_FILES
    {
        return Err("checkpoint manifest exceeds its file budget".into());
    }
    let root = checkpoints_root(dir);
    let blobs = root.join("blobs");
    let has_images = manifest
        .files
        .iter()
        .any(|file| file.before.is_some() || file.after.is_some());
    if has_images && !paths::existing_private_dir(&blobs)? {
        return Err("checkpoint blob directory is missing".into());
    }
    let mut seen = BTreeSet::new();
    let mut before_fp = BTreeMap::new();
    let mut after_fp = BTreeMap::new();
    let mut total = 0_u64;
    for file in &manifest.files {
        validate_rel_path(&file.path)?;
        if !seen.insert(file.path.clone()) {
            return Err("checkpoint manifest has duplicate or invalid paths".into());
        }
        if file.before.is_none() && file.after.is_none() {
            return Err("checkpoint file entry has no before or after image".into());
        }
        if let Some(image) = &file.before {
            validate_image(&blobs, image, &mut total)?;
            before_fp.insert(file.path.clone(), image.sha256.clone());
        }
        if let Some(image) = &file.after {
            validate_image(&blobs, image, &mut total)?;
            after_fp.insert(file.path.clone(), image.sha256.clone());
        }
    }
    if before_fp != manifest.fingerprints.before || after_fp != manifest.fingerprints.after {
        return Err("checkpoint fingerprints do not match file entries".into());
    }
    Ok(())
}

fn parse_manifest_path(dir: &RunDir, id: &str, path: &Path) -> Result<(Manifest, String), String> {
    let bytes = paths::read_private_bounded(path, MAX_MANIFEST_BYTES)?;
    let manifest: Manifest = serde_json::from_slice(&bytes)
        .map_err(|error| format!("invalid checkpoint manifest: {error}"))?;
    validate_manifest(dir, id, &manifest)?;
    let digest = manifest_digest(&manifest)?;
    Ok((manifest, digest))
}

pub(super) fn load_manifest(dir: &RunDir, id: &str) -> Result<(Manifest, String), String> {
    if !paths::is_valid_checkpoint_id(id) {
        return Err("invalid checkpoint id".into());
    }
    let root = checkpoints_root(dir);
    if !paths::existing_private_dir(&root)? {
        return Err(format!("checkpoint not found: {id}"));
    }
    let mut seen = BTreeSet::new();
    let mut current = id.to_owned();
    let mut result = None;
    loop {
        if !seen.insert(current.clone()) || seen.len() > MAX_FILES {
            return Err("checkpoint parent chain is too deep or cyclic".into());
        }
        let path = manifest_path(&root, &current);
        match fs::symlink_metadata(&path) {
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Err(format!("checkpoint not found: {current}"));
            }
            Err(error) => {
                return Err(format!("cannot inspect checkpoint manifest: {error}"));
            }
        }
        let loaded = parse_manifest_path(dir, &current, &path)?;
        let parent = loaded.0.parent.clone();
        if result.is_none() {
            result = Some(loaded);
        }
        match parent {
            Some(parent) => current = parent,
            None => break,
        }
    }
    result.ok_or_else(|| "checkpoint not found".to_owned())
}

fn load_all(dir: &RunDir) -> Result<Vec<(Manifest, String)>, String> {
    let root = checkpoints_root(dir);
    if !paths::existing_private_dir(&root)? {
        return Ok(Vec::new());
    }
    let read = fs::read_dir(&root).map_err(|error| format!("cannot list checkpoints: {error}"))?;
    let mut names = Vec::new();
    for entry in read {
        let entry = entry.map_err(|error| format!("cannot list checkpoints: {error}"))?;
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| "checkpoint filename is not UTF-8".to_owned())?;
        names.push(name);
    }
    names.sort();
    let mut manifests = Vec::new();
    for name in names {
        let path = root.join(&name);
        let metadata = fs::symlink_metadata(&path)
            .map_err(|error| format!("cannot inspect checkpoint entry: {error}"))?;
        if wf_core::is_symlink_metadata(&metadata) {
            return Err("checkpoint store contains a symbolic link".into());
        }
        if metadata.is_dir() {
            if matches!(name.as_str(), "blobs" | "restores") {
                let _ = paths::existing_private_dir(&path)?;
            } else if !name.starts_with(".tmp") {
                return Err("unexpected directory in checkpoint store".into());
            }
            continue;
        }
        if !metadata.is_file() {
            return Err("checkpoint store contains an unsupported entry".into());
        }
        if name.starts_with(".tmp") {
            continue;
        }
        let id = name
            .strip_suffix(".json")
            .ok_or_else(|| "unexpected file in checkpoint store".to_owned())?;
        if !paths::is_valid_checkpoint_id(id) {
            return Err("invalid checkpoint manifest filename".into());
        }
        manifests.push(parse_manifest_path(dir, id, &path)?);
    }
    let parents: BTreeMap<String, Option<String>> = manifests
        .iter()
        .map(|(manifest, _)| (manifest.checkpoint_id.clone(), manifest.parent.clone()))
        .collect();
    for (manifest, _) in &manifests {
        if let Some(parent) = &manifest.parent
            && !parents.contains_key(parent)
        {
            return Err("checkpoint parent manifest is missing".into());
        }
        let mut seen = BTreeSet::new();
        let mut cursor = Some(manifest.checkpoint_id.clone());
        while let Some(id) = cursor {
            if !seen.insert(id.clone()) {
                return Err("checkpoint parent chain contains a cycle".into());
            }
            cursor = parents.get(&id).cloned().flatten();
        }
    }
    manifests.sort_by(|left, right| left.0.checkpoint_id.cmp(&right.0.checkpoint_id));
    Ok(manifests)
}

fn store_blob(blobs: &Path, bytes: &[u8], image: &ImageHash) -> Result<(), String> {
    let path = blobs.join(&image.sha256);
    match fs::symlink_metadata(&path) {
        Ok(_) => {
            let existing = paths::read_private_bounded(&path, MAX_FILE_BYTES)?;
            if existing.len() as u64 != image.size
                || sha256_hex(&existing) != image.sha256
                || validate_text_image(&existing).is_err()
            {
                return Err("existing checkpoint blob is corrupt".into());
            }
            Ok(())
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            paths::write_private_atomic_new(&path, bytes)
        }
        Err(error) => Err(format!("cannot inspect checkpoint blob: {error}")),
    }
}

fn validate_changes(
    dir: &RunDir,
    files: &[super::FileChange],
) -> Result<Vec<PreparedFile>, String> {
    let mut prepared = Vec::with_capacity(files.len());
    let mut seen = BTreeSet::new();
    for change in files {
        validate_rel_path(&change.path)?;
        if !seen.insert(change.path.clone()) {
            return Err("checkpoint contains duplicate paths".into());
        }
        paths::validate_existing_workspace_target(dir, &change.path)?;
        if change.before.is_none() && change.after.is_none() {
            return Err("file change must include before or after image".into());
        }
        let before = match &change.before {
            Some(bytes) => {
                validate_text_image(bytes)?;
                let image = image_hash(bytes);
                Some((image, bytes.clone()))
            }
            None => None,
        };
        let after = match &change.after {
            Some(bytes) => {
                validate_text_image(bytes)?;
                let image = image_hash(bytes);
                Some((image, bytes.clone()))
            }
            None => None,
        };
        prepared.push(PreparedFile {
            entry: FileEntry {
                path: change.path.clone(),
                before: before.as_ref().map(|(image, _)| image.clone()),
                after: after.as_ref().map(|(image, _)| image.clone()),
            },
            before,
            after,
        });
    }
    prepared.sort_by(|left, right| left.entry.path.cmp(&right.entry.path));
    Ok(prepared)
}

fn next_checkpoint(
    root: &Path,
    existing: &[(Manifest, String)],
) -> Result<(String, Option<String>), String> {
    let max_sequence = existing
        .iter()
        .filter_map(|(manifest, _)| {
            manifest
                .checkpoint_id
                .strip_prefix("cp-")
                .and_then(|digits| digits.parse::<u64>().ok())
        })
        .max()
        .unwrap_or(0);
    let mut sequence = max_sequence
        .checked_add(1)
        .ok_or_else(|| "checkpoint sequence overflow".to_owned())?;
    loop {
        let candidate = format!("cp-{sequence:08}");
        if !manifest_path(root, &candidate).exists() {
            let parent = existing
                .last()
                .map(|(manifest, _)| manifest.checkpoint_id.clone());
            return Ok((candidate, parent));
        }
        sequence = sequence
            .checked_add(1)
            .ok_or_else(|| "checkpoint sequence overflow".to_owned())?;
    }
}

pub(super) fn capture(
    dir: &RunDir,
    kind: &str,
    cursor: u64,
    context: Value,
    files: &[super::FileChange],
) -> Result<String, String> {
    validate_kind(kind)?;
    let run_id = run_id(dir)?;
    let partial = context_partial(&context)?;
    let attempt = context_attempt(&context)?;
    let context_bytes = serde_json::to_vec(&context)
        .map_err(|error| format!("cannot encode checkpoint context: {error}"))?;
    if context_bytes.len() > MAX_CONTEXT_BYTES {
        return Err("checkpoint context exceeds its byte budget".into());
    }
    if files.len() > MAX_FILES {
        return Err("checkpoint exceeds its file budget".into());
    }
    paths::refuse_links(dir.path())?;
    let prepared = validate_changes(dir, files)?;
    let root = checkpoints_root(dir);
    let existing = load_all(dir)?;
    let (checkpoint_id, parent) = next_checkpoint(&root, &existing)?;
    paths::ensure_private_dir(&root)?;
    let blobs = root.join("blobs");
    paths::ensure_private_dir(&blobs)?;
    for file in &prepared {
        if let Some((image, bytes)) = &file.before {
            store_blob(&blobs, bytes, image)?;
        }
        if let Some((image, bytes)) = &file.after {
            store_blob(&blobs, bytes, image)?;
        }
    }
    let mut entries = Vec::with_capacity(prepared.len());
    let mut before_fp = BTreeMap::new();
    let mut after_fp = BTreeMap::new();
    for file in prepared {
        if let Some(image) = &file.entry.before {
            before_fp.insert(file.entry.path.clone(), image.sha256.clone());
        }
        if let Some(image) = &file.entry.after {
            after_fp.insert(file.entry.path.clone(), image.sha256.clone());
        }
        entries.push(file.entry);
    }
    let manifest = Manifest {
        schema: SCHEMA,
        checkpoint_id: checkpoint_id.clone(),
        parent,
        run_id,
        attempt,
        kind: kind.to_owned(),
        cursor,
        plan_version: context.get("planVersion").cloned().unwrap_or(Value::Null),
        sources: context
            .get("sources")
            .cloned()
            .unwrap_or(Value::Array(Vec::new())),
        entries: context
            .get("inputs")
            .cloned()
            .unwrap_or(Value::Array(Vec::new())),
        dependencies: context
            .get("dependencies")
            .cloned()
            .unwrap_or(Value::Array(Vec::new())),
        effective_config: context.get("config").cloned().unwrap_or(Value::Null),
        patch_references: context
            .get("patchReferences")
            .cloned()
            .unwrap_or(Value::Array(Vec::new())),
        fingerprints: Fingerprints {
            before: before_fp,
            after: after_fp,
        },
        context,
        partial,
        files: entries,
    };
    validate_manifest(dir, &checkpoint_id, &manifest)?;
    let bytes = serde_json::to_vec_pretty(&manifest)
        .map_err(|error| format!("cannot serialize checkpoint manifest: {error}"))?;
    if bytes.len() > MAX_MANIFEST_BYTES {
        return Err("checkpoint manifest exceeds its byte budget".into());
    }
    let path = manifest_path(&root, &checkpoint_id);
    paths::write_private_atomic_new(&path, &bytes)?;
    Ok(checkpoint_id)
}

fn image_summary(image: Option<&ImageHash>) -> Value {
    image.map_or(Value::Null, |image| {
        json!({
            "sha256": image.sha256,
            "size": image.size,
            "oid": image.oid,
        })
    })
}

pub(super) fn list(dir: &RunDir) -> Result<Value, String> {
    let run_id = run_id(dir)?;
    let existing = load_all(dir)?;
    let mut checkpoints = Vec::with_capacity(existing.len());
    for (manifest, digest) in existing {
        let files: Vec<Value> = manifest
            .files
            .iter()
            .map(|file| {
                json!({
                    "path": file.path,
                    "before": image_summary(file.before.as_ref()),
                    "after": image_summary(file.after.as_ref()),
                })
            })
            .collect();
        checkpoints.push(json!({
            "checkpointId": manifest.checkpoint_id,
            "parent": manifest.parent,
            "runId": manifest.run_id,
            "attempt": manifest.attempt,
            "kind": manifest.kind,
            "cursor": manifest.cursor,
            "planVersion": manifest.plan_version,
            "partial": manifest.partial,
            "fingerprints": manifest.fingerprints,
            "files": files,
            "manifestHash": digest,
        }));
    }
    let recovery = restore::recovery_summary(dir)?;
    Ok(json!({
        "runId": run_id,
        "checkpoints": checkpoints,
        "recovery": recovery,
    }))
}

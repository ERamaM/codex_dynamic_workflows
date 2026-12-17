//! Check or apply the patch from a recorded, preserved local worktree.
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsStr,
    fs,
    io::Write,
    path::{Path, PathBuf},
};
use wf_core::{AgentOutcome, RunEvent};
use wf_store::{
    JournalEntry, RunDir, RunLock,
    checkpoint::{self, FileChange},
};

const MAX_PATCH_BYTES: usize = 64 * 1024 * 1024;
const MAX_CAPTURE_FILES: usize = 4096;
const MAX_CONTEXT_BYTES: u64 = 16 * 1024 * 1024;

pub(crate) fn apply(
    root: &Path,
    run_id: &str,
    agent_id: &str,
    check: bool,
    force: bool,
) -> Result<String, String> {
    let dir = super::select_run(root, Some(run_id))?;
    let _lease = RunLock::acquire(&dir).map_err(|e| e.to_string())?;
    let entries = wf_store::read_journal(dir.journal_path()).map_err(|e| e.to_string())?;
    let tree = entries
        .iter()
        .rev()
        .find_map(|entry| match entry {
            JournalEntry::AgentFinished {
                agent_id: id,
                outcome: AgentOutcome::Completed { worktree, .. },
                ..
            } if id == agent_id => worktree.clone(),
            _ => None,
        })
        .filter(|tree| tree.changed)
        .ok_or("agent has no preserved changed worktree")?;
    let config = crate::runner::RunConfig::load(&dir)?;
    let destination = crate::repo::git::apply_destination(&config.cwd, force)?;
    let patch = crate::repo::git::preserved_patch(
        &config.cwd,
        &dir.path().join("worktrees"),
        &tree,
        MAX_PATCH_BYTES,
        false,
    )?;
    if patch.truncated {
        return Err("worktree patch exceeds 64 MiB".into());
    }
    if patch.bytes.is_empty() {
        return Ok("No worktree changes to apply.".into());
    }
    let mut file = tempfile::NamedTempFile::new().map_err(|e| e.to_string())?;
    file.write_all(&patch.bytes).map_err(|e| e.to_string())?;
    file.flush().map_err(|e| e.to_string())?;
    wf_codex::git_output(
        &destination,
        &[
            OsStr::new("apply"),
            OsStr::new("--check"),
            OsStr::new("--"),
            file.path().as_os_str(),
        ],
    )?;
    if check {
        return Ok(format!("Patch applies cleanly. {}", patch.stat));
    }
    capture_apply_checkpoint(&dir, &config.cwd, &tree, &entries, &patch.stat)?;
    wf_codex::git_output(
        &destination,
        &[
            OsStr::new("apply"),
            OsStr::new("--"),
            file.path().as_os_str(),
        ],
    )?;
    Ok(format!("Applied worktree patch. {}", patch.stat))
}

fn capture_apply_checkpoint(
    dir: &RunDir,
    repository: &Path,
    tree: &wf_core::WorktreeInfo,
    entries: &[JournalEntry],
    stat: &str,
) -> Result<String, String> {
    let (tree_path, prefix) = owned_tree(dir, tree)?;
    let base = verified_base(&tree_path, repository, tree)?;
    let (changed, ignored) = changed_paths(&tree_path, &base)?;
    let repo = git2::Repository::discover(&tree_path)
        .map_err(|error| format!("worktree repository: {error}"))?;
    let mut files = Vec::new();
    let mut excluded = Vec::new();
    let mut before_hashes = BTreeMap::new();
    let mut after_hashes = BTreeMap::new();
    let mut partial = !ignored.is_empty();
    for path in &changed {
        let capture = capture_path(&tree_path, &repo, &base, &prefix, path, &ignored)?;
        before_hashes.insert(path.clone(), capture.before_hash);
        after_hashes.insert(path.clone(), capture.after_hash);
        if let Some(change) = capture.change {
            files.push(change);
        }
        if let Some(entry) = capture.excluded {
            excluded.push(entry);
            partial = true;
        }
    }
    let mut context = apply_context(dir, entries, tree, &base, &prefix, stat);
    let metadata_partial = context["partial"].as_bool().unwrap_or(true);
    context["partial"] = json!(partial || metadata_partial);
    context["excluded"] = Value::Array(excluded);
    context["fingerprints"] = json!({
        "before": digest_hex(&serialized(&json!({"base": base, "files": before_hashes}))),
        "after": digest_hex(&serialized(&json!({"base": base, "files": after_hashes}))),
    });
    checkpoint::capture(dir, "apply", cursor(entries), context, files)
}

struct PathCapture {
    change: Option<FileChange>,
    excluded: Option<Value>,
    before_hash: Option<String>,
    after_hash: Option<String>,
}

fn capture_path(
    tree_path: &Path,
    repo: &git2::Repository,
    base: &str,
    prefix: &str,
    path: &str,
    ignored: &BTreeSet<String>,
) -> Result<PathCapture, String> {
    if is_secret_path(path)
        || ignored.contains(path)
        || repo
            .status_should_ignore(Path::new(path))
            .map_err(|e| e.to_string())?
    {
        return Ok(PathCapture {
            change: None,
            excluded: Some(json!({"reason":"protected"})),
            before_hash: None,
            after_hash: None,
        });
    }
    reject_links_in_path(tree_path, path)?;
    let before = base_blob(tree_path, base, path)?;
    let after = read_worktree_file(&tree_path.join(path), path)?;
    let before_hash = before.as_deref().map(digest_hex);
    let after_hash = after.as_deref().map(digest_hex);
    let reason = (!is_text_capture(before.as_deref(), after.as_deref())).then_some("binary");
    if let Some(reason) = reason {
        return Ok(PathCapture {
            change: None,
            excluded: Some(json!({
                "path": path,
                "reason": reason,
                "sha256Before": before_hash,
                "sha256After": after_hash,
            })),
            before_hash,
            after_hash,
        });
    }
    Ok(PathCapture {
        change: Some(FileChange {
            path: format!("{prefix}/{path}"),
            before,
            after,
        }),
        excluded: None,
        before_hash,
        after_hash,
    })
}

fn owned_tree(dir: &RunDir, tree: &wf_core::WorktreeInfo) -> Result<(PathBuf, String), String> {
    let root = dir.path().join("worktrees");
    wf_store::refuse_links(&root).map_err(|error| error.to_string())?;
    wf_store::refuse_links(&tree.path).map_err(|error| error.to_string())?;
    let canonical_root = root.canonicalize().map_err(|error| error.to_string())?;
    let canonical = tree
        .path
        .canonicalize()
        .map_err(|error| error.to_string())?;
    if canonical.parent() != Some(canonical_root.as_path()) {
        return Err("preserved worktree is outside the run worktree directory".into());
    }
    let name = canonical
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .ok_or("preserved worktree has an invalid name")?
        .to_owned();
    Ok((canonical, format!("worktrees/{name}")))
}

fn verified_base(
    tree_path: &Path,
    repository: &Path,
    tree: &wf_core::WorktreeInfo,
) -> Result<String, String> {
    let base = tree
        .base_commit
        .as_deref()
        .ok_or("preserved worktree has no recorded base commit")?;
    if !matches!(base.len(), 40 | 64) || !base.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("worktree base commit must be an exact full object id".into());
    }
    for cwd in [tree_path, repository] {
        let output = wf_codex::git_output(
            cwd,
            &[OsStr::new("cat-file"), OsStr::new("-t"), OsStr::new(base)],
        )?;
        let kind = String::from_utf8(output).map_err(|error| error.to_string())?;
        if kind.trim() != "commit" {
            return Err(format!("base object {base} is not a commit"));
        }
    }
    Ok(base.to_owned())
}

fn changed_paths(
    tree_path: &Path,
    base: &str,
) -> Result<(BTreeSet<String>, BTreeSet<String>), String> {
    let diff = wf_codex::git_output(
        tree_path,
        &[
            OsStr::new("diff"),
            OsStr::new("--name-only"),
            OsStr::new("-z"),
            OsStr::new("--no-renames"),
            OsStr::new(base),
            OsStr::new("--"),
        ],
    )?;
    let untracked = wf_codex::git_output(
        tree_path,
        &[
            OsStr::new("ls-files"),
            OsStr::new("--others"),
            OsStr::new("--exclude-standard"),
            OsStr::new("-z"),
        ],
    )?;
    let ignored = wf_codex::git_output(
        tree_path,
        &[
            OsStr::new("ls-files"),
            OsStr::new("--others"),
            OsStr::new("--ignored"),
            OsStr::new("--exclude-standard"),
            OsStr::new("-z"),
        ],
    )?;
    let mut changed = BTreeSet::new();
    for raw in nul_paths(&diff)?.into_iter().chain(nul_paths(&untracked)?) {
        let normalized = normalize_changed_path(&raw)?;
        changed.insert(normalized);
        if changed.len() > MAX_CAPTURE_FILES {
            return Err("worktree checkpoint exceeds 4096 changed paths".into());
        }
    }
    let ignored = nul_paths(&ignored)?
        .into_iter()
        .map(|raw| normalize_changed_path(&raw))
        .collect::<Result<BTreeSet<_>, _>>()?;
    // Ignored files never enter the candidate set.
    if changed.len() > MAX_CAPTURE_FILES {
        return Err("worktree checkpoint exceeds 4096 changed paths".into());
    }
    Ok((changed, ignored))
}

fn nul_paths(bytes: &[u8]) -> Result<Vec<String>, String> {
    bytes
        .split(|byte| *byte == 0)
        .filter(|entry| !entry.is_empty())
        .map(|entry| {
            std::str::from_utf8(entry)
                .map(str::to_owned)
                .map_err(|_| "Git path is not valid UTF-8".to_owned())
        })
        .collect()
}

fn normalize_changed_path(raw: &str) -> Result<String, String> {
    if raw.is_empty() || raw.len() > 4096 || raw.contains('\0') {
        return Err("path is empty or too long".into());
    }
    let replaced = raw.replace('\\', "/");
    if replaced.starts_with('/') {
        return Err("path must be relative".into());
    }
    let mut parts = Vec::new();
    for segment in replaced.split('/') {
        if segment.is_empty() || segment == "." {
            continue;
        }
        if segment == ".." {
            return Err("path traversal is not allowed".into());
        }
        if !safe_component(segment) {
            return Err("path contains a prohibited component".into());
        }
        parts.push(segment.to_owned());
    }
    if parts.is_empty() {
        return Err("path has no components".into());
    }
    Ok(parts.join("/"))
}

fn safe_component(name: &str) -> bool {
    !(name.eq_ignore_ascii_case(".git")
        || name.ends_with(['.', ' '])
        || name.contains([':', '\\', '/', '\0'])
        || windows_reserved(name))
}

fn windows_reserved(name: &str) -> bool {
    let base = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    base.starts_with("GIT~")
        || matches!(
            base.as_str(),
            "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
        )
        || base
            .strip_prefix("COM")
            .or_else(|| base.strip_prefix("LPT"))
            .is_some_and(|suffix| {
                matches!(
                    suffix,
                    "0" | "1"
                        | "2"
                        | "3"
                        | "4"
                        | "5"
                        | "6"
                        | "7"
                        | "8"
                        | "9"
                        | "\u{b9}"
                        | "\u{b2}"
                        | "\u{b3}"
                )
            })
}

fn is_secret_path(path: &str) -> bool {
    let lowered = path.replace('\\', "/").to_ascii_lowercase();
    lowered.split('/').any(|component| {
        matches!(
            component,
            ".ssh"
                | ".gnupg"
                | ".aws"
                | ".azure"
                | ".kube"
                | ".codex"
                | ".codex-wf"
                | "codex-home"
                | ".netrc"
                | ".npmrc"
                | ".pypirc"
                | ".git-credentials"
                | "credentials"
                | "credentials.json"
                | "auth.json"
                | "oauth.json"
                | "secret.txt"
                | "secrets.txt"
                | "secrets.json"
                | "secrets.yaml"
                | "secrets.yml"
                | "token.txt"
                | ".envrc"
                | "id_rsa"
                | "id_dsa"
                | "id_ecdsa"
                | "id_ed25519"
                | "known_hosts"
        ) || component.starts_with(".env")
            || component.as_bytes().ends_with(b".pem")
            || component.as_bytes().ends_with(b".key")
            || component.as_bytes().ends_with(b".p12")
            || component.as_bytes().ends_with(b".pfx")
            || component.as_bytes().ends_with(b".jks")
            || component.as_bytes().ends_with(b".keystore")
    })
}

fn reject_links_in_path(tree_path: &Path, path: &str) -> Result<(), String> {
    let mut current = tree_path.to_path_buf();
    for segment in path.split('/') {
        current.push(segment);
        match fs::symlink_metadata(&current) {
            Ok(metadata) if wf_core::is_symlink_metadata(&metadata) => {
                return Err(format!("linked path rejected in worktree: {path}"));
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => break,
            Err(error) => return Err(format!("{}: {error}", current.display())),
        }
    }
    Ok(())
}

fn base_blob(tree_path: &Path, base: &str, path: &str) -> Result<Option<Vec<u8>>, String> {
    let literal = format!(":(literal){path}");
    let output = wf_codex::git_output(
        tree_path,
        &[
            OsStr::new("ls-tree"),
            OsStr::new("-z"),
            OsStr::new(base),
            OsStr::new("--"),
            OsStr::new(&literal),
        ],
    )?;
    if output.is_empty() {
        return Ok(None);
    }
    let text = std::str::from_utf8(&output).map_err(|error| error.to_string())?;
    let record = text.split('\0').next().ok_or("invalid Git tree output")?;
    let (metadata, listed) = record.split_once('\t').ok_or("invalid Git tree output")?;
    if listed != path {
        return Err(format!("unexpected Git tree entry for path {path}"));
    }
    let mut fields = metadata.split(' ');
    let mode = fields.next().ok_or("invalid Git tree mode")?;
    let kind = fields.next().ok_or("invalid Git tree type")?;
    let oid = fields.next().ok_or("invalid Git tree object id")?;
    if mode == "120000" {
        return Err(format!("link entry rejected in base tree: {path}"));
    }
    if kind != "blob" || !matches!(mode, "100644" | "100755") {
        return Err(format!("unsupported base entry type for path {path}"));
    }
    let bytes = wf_codex::git_output(
        tree_path,
        &[OsStr::new("cat-file"), OsStr::new("blob"), OsStr::new(oid)],
    )?;
    Ok(Some(bytes))
}

fn read_worktree_file(path: &Path, display: &str) -> Result<Option<Vec<u8>>, String> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("{}: {error}", path.display())),
    };
    if wf_core::is_symlink_metadata(&metadata) {
        return Err(format!("linked path rejected in worktree: {display}"));
    }
    if !metadata.is_file() {
        return Err(format!("unsupported entry type in worktree: {display}"));
    }
    if metadata.len() > MAX_PATCH_BYTES as u64 {
        return Err(format!("worktree file exceeds 64 MiB: {display}"));
    }
    fs::read(path)
        .map(Some)
        .map_err(|error| format!("{}: {error}", path.display()))
}

fn is_text_capture(before: Option<&[u8]>, after: Option<&[u8]>) -> bool {
    fn valid(bytes: &[u8]) -> bool {
        !bytes.contains(&0) && std::str::from_utf8(bytes).is_ok()
    }
    before.is_none_or(valid) && after.is_none_or(valid)
}

fn apply_context(
    dir: &RunDir,
    entries: &[JournalEntry],
    tree: &wf_core::WorktreeInfo,
    base: &str,
    prefix: &str,
    stat: &str,
) -> Value {
    let path = dir.path();
    let run_id = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default()
        .to_owned();
    let revision = entries.iter().rev().find_map(|entry| match entry {
        JournalEntry::ScriptRevision { revision, sha256 } => Some((*revision, sha256.clone())),
        _ => None,
    });
    let source_path = revision
        .as_ref()
        .map(|(value, _)| path.join(format!("script-{value}.js")))
        .filter(|candidate| candidate.is_file())
        .unwrap_or_else(|| dir.script_path());
    let source_hash = optional_file_hash(&source_path)
        .or_else(|| revision.as_ref().map(|(_, sha256)| sha256.clone()));
    let config_hash = optional_file_hash(&path.join("run.json"));
    let input_hash = optional_file_hash(&path.join("args.json"));
    let meta_hash = optional_file_hash(&path.join("meta.json"));
    let revision_number = revision.map(|(value, _)| value);
    let (plan_version, plan_sha, dependencies) =
        plan_metadata(entries, revision_number, source_hash.clone());
    let attempt = observed_attempt(dir);
    let partial = source_hash.is_none() || config_hash.is_none() || input_hash.is_none();
    json!({
        "runId": run_id,
        "attempt": attempt,
        "cursor": cursor(entries),
        "scriptRevision": revision_number,
        "planVersion": plan_version,
        "planSha256": plan_sha,
        "sourceHash": source_hash,
        "configHash": config_hash,
        "inputHash": input_hash,
        "metaHash": meta_hash,
        "dependencies": dependencies,
        "sources": [{"kind": "script", "path": "script.js", "sha256": source_hash}],
        "inputs": [
            {"kind": "args", "path": "args.json", "sha256": input_hash},
            {"kind": "meta", "path": "meta.json", "sha256": meta_hash}
        ],
        "config": {"path": "run.json", "sha256": config_hash},
        "patchReferences": [{"path":prefix, "branch":tree.branch, "baseCommit":base, "statHash":digest_hex(stat.as_bytes())}],
        "partial": partial,
    })
}

fn plan_metadata(
    entries: &[JournalEntry],
    revision: Option<u32>,
    fallback_sha: Option<String>,
) -> (Value, Option<String>, Vec<String>) {
    let mut version = revision.map_or_else(
        || {
            if fallback_sha.is_some() {
                json!(1)
            } else {
                Value::Null
            }
        },
        |value| json!(value),
    );
    let mut sha = fallback_sha;
    let mut dependencies = BTreeSet::new();
    for entry in entries.iter().rev() {
        let JournalEntry::HostRead { read, .. } = entry else {
            continue;
        };
        let Ok(value) = &read.result else {
            continue;
        };
        if value.get("type").and_then(Value::as_str) != Some("team_snapshot") {
            continue;
        }
        let Some(plan) = value.get("plan") else {
            continue;
        };
        if let Some(plan_version) = plan.get("planVersion") {
            version.clone_from(plan_version);
        }
        sha = serde_json::to_vec(plan)
            .ok()
            .map(|bytes| digest_hex(&bytes));
        if let Some(tasks) = plan.get("tasks").and_then(Value::as_array) {
            for task in tasks {
                let Some(deps) = task.get("dependsOn").and_then(Value::as_array) else {
                    continue;
                };
                for dep in deps.iter().filter_map(Value::as_str) {
                    dependencies.insert(dep.to_owned());
                }
            }
        }
        break;
    }
    (version, sha, dependencies.into_iter().collect())
}

fn observed_attempt(dir: &RunDir) -> u32 {
    let mut attempt = 1;
    for event in wf_store::read_events(dir).unwrap_or_default() {
        match event {
            RunEvent::AgentStarted {
                attempt: observed, ..
            }
            | RunEvent::Retry {
                attempt: observed, ..
            } => attempt = attempt.max(observed),
            _ => {}
        }
    }
    attempt
}

fn cursor(entries: &[JournalEntry]) -> u64 {
    entries
        .iter()
        .filter_map(JournalEntry::seq)
        .max()
        .unwrap_or(0)
}

fn optional_file_hash(path: &Path) -> Option<String> {
    let metadata = fs::symlink_metadata(path).ok()?;
    if !metadata.is_file() || wf_core::is_symlink_metadata(&metadata) {
        return None;
    }
    if metadata.len() > MAX_CONTEXT_BYTES {
        return None;
    }
    fs::read(path).ok().map(|bytes| digest_hex(&bytes))
}

fn serialized(value: &Value) -> Vec<u8> {
    serde_json::to_vec(value).unwrap_or_default()
}

fn digest_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut encoded = String::with_capacity(64);
    for byte in Sha256::digest(bytes) {
        encoded.push(char::from(HEX[usize::from(byte >> 4)]));
        encoded.push(char::from(HEX[usize::from(byte & 0x0f)]));
    }
    encoded
}

#[cfg(test)]
mod tests;

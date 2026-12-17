//! Detection of running runs that still reference an installed catalog package.

use super::model;
use serde_json::Value;
use std::fs::{self, OpenOptions, TryLockError};
use std::path::Path;

const MAX_RUN_FILE_BYTES: u64 = 2 * 1024 * 1024;

pub(super) fn check_references(root: &Path, id: &str, entry: &Path) -> Result<(), String> {
    let runs = root.join("runs");
    match fs::symlink_metadata(&runs) {
        Ok(metadata) => {
            if wf_core::is_symlink_metadata(&metadata) {
                return Err("catalog cannot inspect runs through links".into());
            }
            if !metadata.is_dir() {
                return Ok(());
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(format!("cannot inspect runs directory: {error}")),
    }
    let mut paths = Vec::new();
    for entry in
        fs::read_dir(&runs).map_err(|error| format!("cannot list runs directory: {error}"))?
    {
        let entry = entry.map_err(|error| format!("cannot list runs directory: {error}"))?;
        paths.push(entry.path());
    }
    paths.sort();
    for path in paths {
        let metadata = fs::symlink_metadata(&path)
            .map_err(|error| format!("cannot inspect run directory: {error}"))?;
        if wf_core::is_symlink_metadata(&metadata) || !metadata.is_dir() {
            continue;
        }
        if !is_running(&path)? {
            continue;
        }
        if references(&path, id, entry)? {
            let run_id = path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("unknown");
            return Err(format!(
                "cannot uninstall {id}: referenced by running run {run_id}"
            ));
        }
    }
    Ok(())
}

fn is_running(run_dir: &Path) -> Result<bool, String> {
    let lock_path = run_dir.join("runner.lock");
    match fs::symlink_metadata(&lock_path) {
        Ok(metadata) => {
            if wf_core::is_symlink_metadata(&metadata) {
                return Err("run lock path contains links".into());
            }
            let file = OpenOptions::new()
                .read(true)
                .write(true)
                .open(&lock_path)
                .map_err(|error| format!("cannot inspect run lock: {error}"))?;
            match file.try_lock() {
                Ok(()) => {
                    let _ = file.unlock();
                }
                Err(TryLockError::WouldBlock) => return Ok(true),
                Err(TryLockError::Error(error)) => {
                    return Err(format!("cannot inspect run lock: {error}"));
                }
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(format!("cannot inspect run lock: {error}")),
    }
    state_is_running(&run_dir.join("state.json"))
}

fn state_is_running(path: &Path) -> Result<bool, String> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => {
            if wf_core::is_symlink_metadata(&metadata) {
                return Err("run state path contains links".into());
            }
            if !metadata.is_file() || metadata.len() > MAX_RUN_FILE_BYTES {
                return Ok(false);
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(format!("cannot inspect run state: {error}")),
    }
    let bytes = fs::read(path).map_err(|error| format!("cannot read run state: {error}"))?;
    let Ok(value) = serde_json::from_slice::<Value>(&bytes) else {
        return Ok(false);
    };
    let status = value.get("status").and_then(Value::as_str);
    Ok(matches!(
        status,
        Some("running" | "pending" | "paused" | "started" | "in-progress" | "in_progress")
    ))
}

fn references(run_dir: &Path, id: &str, entry: &Path) -> Result<bool, String> {
    let Ok((namespace, name)) = model::parse_id(id) else {
        return Ok(false);
    };
    let entry_text = entry.to_string_lossy();
    for file in ["meta.json", "run.json", "state.json"] {
        let path = run_dir.join(file);
        match fs::symlink_metadata(&path) {
            Ok(metadata) => {
                if wf_core::is_symlink_metadata(&metadata) {
                    return Err("run metadata path contains links".into());
                }
                if !metadata.is_file() || metadata.len() > MAX_RUN_FILE_BYTES {
                    continue;
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(format!("cannot inspect run metadata: {error}")),
        }
        let bytes =
            fs::read(&path).map_err(|error| format!("cannot read run metadata: {error}"))?;
        if let Ok(value) = serde_json::from_slice::<Value>(&bytes)
            && value_references(&value, id, &entry_text, namespace, name)
        {
            return Ok(true);
        }
    }
    for file in ["journal.jsonl", "events.jsonl"] {
        let path = run_dir.join(file);
        let Ok(metadata) = fs::symlink_metadata(&path) else {
            continue;
        };
        if wf_core::is_symlink_metadata(&metadata)
            || !metadata.is_file()
            || metadata.len() > MAX_RUN_FILE_BYTES
        {
            continue;
        }
        let bytes = fs::read(&path).map_err(|error| format!("cannot read run log: {error}"))?;
        let text = String::from_utf8_lossy(&bytes);
        if text.contains(id) || text.contains(entry_text.as_ref()) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn value_references(
    value: &Value,
    id: &str,
    entry_text: &str,
    namespace: &str,
    name: &str,
) -> bool {
    match value {
        Value::String(text) => {
            text == id || text.contains(id) || text == entry_text || text.contains(entry_text)
        }
        Value::Array(items) => items
            .iter()
            .any(|item| value_references(item, id, entry_text, namespace, name)),
        Value::Object(map) => {
            let same_identity = map.get("namespace").and_then(Value::as_str) == Some(namespace)
                && map.get("name").and_then(Value::as_str) == Some(name);
            if same_identity {
                return true;
            }
            for key in ["package", "catalogId", "workflowId", "source"] {
                if let Some(Value::String(text)) = map.get(key)
                    && (text == id || text.contains(id))
                {
                    return true;
                }
            }
            map.values()
                .any(|item| value_references(item, id, entry_text, namespace, name))
        }
        Value::Null | Value::Bool(_) | Value::Number(_) => false,
    }
}

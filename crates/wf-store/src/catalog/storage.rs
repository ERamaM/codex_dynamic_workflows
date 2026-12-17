//! Catalog filesystem layout, locking, staging, atomic pointers and verified reads.

use super::model::{self, PreparedPackage};
use crate::package::{self, Manifest, Package};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

const PACKAGE_FILE: &str = "package.wfpkg";
const MAX_ARTIFACT_BYTES: usize = 128 * 1024 * 1024;
const MAX_POINTER_BYTES: usize = 1024 * 1024;
const POINTER_SCHEMA: u32 = 1;
static NEXT_STAGE: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Pointer {
    pub(super) schema: u32,
    pub(super) id: String,
    pub(super) namespace: String,
    pub(super) name: String,
    pub(super) version: String,
    pub(super) digest: String,
    pub(super) history: Vec<PointerVersion>,
    pub(super) dependencies: BTreeMap<String, String>,
    pub(super) provenance: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct PointerVersion {
    pub(super) version: String,
    pub(super) digest: String,
}

#[derive(Debug)]
pub(super) struct ActivePackage {
    pub(super) pointer: Pointer,
    pub(super) manifest: Manifest,
    pub(super) entry: PathBuf,
}

#[derive(Debug)]
pub(super) struct VerifiedVersion {
    pub(super) manifest: Manifest,
    pub(super) entry: PathBuf,
}

#[derive(Debug)]
pub(super) struct ExclusiveLock {
    file: File,
}

impl Drop for ExclusiveLock {
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}

pub(super) fn catalog_root(root: &Path) -> PathBuf {
    root.join("catalog")
}

fn installed_dir(root: &Path) -> PathBuf {
    catalog_root(root).join("installed")
}

fn packages_dir(root: &Path) -> PathBuf {
    catalog_root(root).join("packages")
}

fn staging_dir(root: &Path) -> PathBuf {
    catalog_root(root).join("staging")
}

pub(super) fn version_dir(root: &Path, namespace: &str, name: &str, version: &str) -> PathBuf {
    packages_dir(root).join(namespace).join(name).join(version)
}

pub(super) fn acquire_lock(root: &Path) -> Result<ExclusiveLock, String> {
    let catalog = catalog_root(root);
    ensure_dir(&catalog)?;
    let path = catalog.join(".lock");
    refuse_links(&path)?;
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&path)
        .map_err(|error| format!("cannot open catalog lock: {error}"))?;
    refuse_links(&path)?;
    file.lock()
        .map_err(|error| format!("cannot acquire catalog lock: {error}"))?;
    Ok(ExclusiveLock { file })
}

fn refuse_links(path: &Path) -> Result<(), String> {
    crate::refuse_links(path).map_err(|error| error.to_string())
}

fn ensure_dir(path: &Path) -> Result<(), String> {
    refuse_links(path)?;
    match fs::symlink_metadata(path) {
        Ok(metadata) => {
            if wf_core::is_symlink_metadata(&metadata) || !metadata.is_dir() {
                return Err(format!(
                    "catalog path is not an unlinked directory: {}",
                    path.display()
                ));
            }
            Ok(())
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            fs::create_dir_all(path)
                .map_err(|error| format!("cannot create {}: {error}", path.display()))?;
            refuse_links(path)
        }
        Err(error) => Err(format!("cannot inspect {}: {error}", path.display())),
    }
}

fn require_dir(path: &Path, label: &str) -> Result<(), String> {
    refuse_links(path)?;
    let metadata =
        fs::symlink_metadata(path).map_err(|error| format!("cannot inspect {label}: {error}"))?;
    if wf_core::is_symlink_metadata(&metadata) || !metadata.is_dir() {
        return Err(format!("{label} must be an unlinked directory"));
    }
    Ok(())
}

fn write_new_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    refuse_links(path)?;
    let parent = path
        .parent()
        .ok_or_else(|| "catalog file has no parent".to_owned())?;
    let mut temp = tempfile::NamedTempFile::new_in(parent)
        .map_err(|error| format!("cannot create catalog temp file: {error}"))?;
    temp.write_all(bytes)
        .map_err(|error| format!("cannot write catalog temp file: {error}"))?;
    temp.flush()
        .map_err(|error| format!("cannot flush catalog temp file: {error}"))?;
    temp.as_file()
        .sync_all()
        .map_err(|error| format!("cannot sync catalog temp file: {error}"))?;
    temp.persist_noclobber(path).map_err(|error| {
        format!(
            "cannot persist catalog file {}: {}",
            path.display(),
            error.error
        )
    })?;
    Ok(())
}

fn write_replace_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    refuse_links(path)?;
    let parent = path
        .parent()
        .ok_or_else(|| "catalog file has no parent".to_owned())?;
    let mut temp = tempfile::NamedTempFile::new_in(parent)
        .map_err(|error| format!("cannot create catalog temp file: {error}"))?;
    temp.write_all(bytes)
        .map_err(|error| format!("cannot write catalog temp file: {error}"))?;
    temp.flush()
        .map_err(|error| format!("cannot flush catalog temp file: {error}"))?;
    temp.as_file()
        .sync_all()
        .map_err(|error| format!("cannot sync catalog temp file: {error}"))?;
    temp.persist(path).map_err(|error| {
        format!(
            "cannot persist catalog pointer {}: {}",
            path.display(),
            error.error
        )
    })?;
    Ok(())
}

fn read_bounded(path: &Path, max: usize, label: &str) -> Result<Vec<u8>, String> {
    refuse_links(path)?;
    let metadata = fs::symlink_metadata(path)
        .map_err(|error| format!("cannot inspect catalog {label}: {error}"))?;
    if wf_core::is_symlink_metadata(&metadata) || !metadata.is_file() {
        return Err(format!("catalog {label} must be an unlinked regular file"));
    }
    let max_u64 = u64::try_from(max).unwrap_or(u64::MAX);
    if metadata.len() > max_u64 {
        return Err(format!("catalog {label} exceeds its size bound"));
    }
    let bytes = fs::read(path).map_err(|error| format!("cannot read catalog {label}: {error}"))?;
    if bytes.len() > max {
        return Err(format!("catalog {label} exceeds its size bound"));
    }
    Ok(bytes)
}

pub(super) fn cleanup_staging(root: &Path) -> Result<(), String> {
    let staging = staging_dir(root);
    match fs::symlink_metadata(&staging) {
        Ok(metadata) => {
            if wf_core::is_symlink_metadata(&metadata) || !metadata.is_dir() {
                return Err("catalog staging path is not an unlinked directory".into());
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(format!("cannot inspect catalog staging: {error}")),
    }
    refuse_links(&staging)?;
    for path in read_sorted_paths(&staging)? {
        let metadata = fs::symlink_metadata(&path)
            .map_err(|error| format!("cannot inspect staged entry: {error}"))?;
        if wf_core::is_symlink_metadata(&metadata) {
            return Err("catalog staging contains links".into());
        }
        if metadata.is_dir() {
            fs::remove_dir_all(&path)
                .map_err(|error| format!("cannot remove stale staging directory: {error}"))?;
        } else if metadata.is_file() {
            fs::remove_file(&path)
                .map_err(|error| format!("cannot remove stale staging file: {error}"))?;
        } else {
            return Err("catalog staging contains an unsupported entry".into());
        }
    }
    Ok(())
}

fn cleanup_stage_path(root: &Path, stage: &Path) {
    let staging = staging_dir(root);
    let Ok(relative) = stage.strip_prefix(&staging) else {
        return;
    };
    if relative.components().count() != 1 {
        return;
    }
    let Ok(metadata) = fs::symlink_metadata(stage) else {
        return;
    };
    if wf_core::is_symlink_metadata(&metadata) {
        return;
    }
    if metadata.is_dir() {
        let _ = fs::remove_dir_all(stage);
    } else if metadata.is_file() {
        let _ = fs::remove_file(stage);
    }
}

fn create_stage_dir(root: &Path, id: &str, version: &str) -> Result<PathBuf, String> {
    let staging = staging_dir(root);
    ensure_dir(&staging)?;
    for _ in 0..1024 {
        let sequence = NEXT_STAGE.fetch_add(1, Ordering::Relaxed);
        let name = format!(
            "stage-{}-{}-{}-{sequence}",
            sanitize(id),
            sanitize(version),
            std::process::id()
        );
        let path = staging.join(name);
        match fs::create_dir(&path) {
            Ok(()) => {
                refuse_links(&path)?;
                return Ok(path);
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(format!("cannot create catalog staging: {error}")),
        }
    }
    Err("cannot allocate a unique catalog staging directory".into())
}

fn sanitize(value: &str) -> String {
    value
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.') {
                ch
            } else {
                '-'
            }
        })
        .collect()
}

pub(super) fn materialize_stage(
    stage: &Path,
    package: &Package,
    encoded: &[u8],
) -> Result<(), String> {
    write_new_atomic(&stage.join(PACKAGE_FILE), encoded)?;
    let files_root = stage.join("files");
    ensure_dir(&files_root)?;
    for (relative, bytes) in &package.files {
        model::validate_rel_path(relative)?;
        write_relative_file(&files_root, relative, bytes)?;
    }
    Ok(())
}

fn write_relative_file(root: &Path, relative: &str, bytes: &[u8]) -> Result<(), String> {
    let mut parts = relative.split('/').peekable();
    let mut current = root.to_path_buf();
    while let Some(component) = parts.next() {
        current.push(component);
        if parts.peek().is_some() {
            ensure_dir(&current)?;
        } else {
            refuse_links(&current)?;
            write_new_atomic(&current, bytes)?;
        }
    }
    Ok(())
}

fn join_relative(base: &Path, relative: &str) -> PathBuf {
    let mut path = base.to_path_buf();
    for component in relative.split('/') {
        path.push(component);
    }
    path
}

fn canonical_dir(path: &Path) -> Result<PathBuf, String> {
    crate::canonicalize_display(path)
        .map_err(|error| format!("cannot resolve {}: {error}", path.display()))
}

pub(super) fn verify_version_dir(
    version_dir: &Path,
    expected_id: &str,
    expected_version: &str,
    expected_digest: &str,
) -> Result<VerifiedVersion, String> {
    refuse_links(version_dir)?;
    let dir = canonical_dir(version_dir)?;
    let artifact = read_bounded(
        &dir.join(PACKAGE_FILE),
        MAX_ARTIFACT_BYTES,
        "package artifact",
    )?;
    let actual = package::digest(&artifact);
    if actual.as_str() != expected_digest {
        return Err(format!(
            "corrupt package digest mismatch: expected {expected_digest}, got {actual}"
        ));
    }
    let package =
        package::decode(&artifact).map_err(|error| format!("corrupt package artifact: {error}"))?;
    package::verify(&package).map_err(|error| format!("corrupt package: {error}"))?;
    let canonical =
        package::encode(&package).map_err(|error| format!("corrupt package artifact: {error}"))?;
    if canonical != artifact {
        return Err("corrupt package artifact: non-canonical encoding".into());
    }
    model::validate_catalog(&package)
        .map_err(|error| format!("corrupt package manifest: {error}"))?;
    let Package { manifest, files } = package;
    let id = model::qualified_id(&manifest);
    if id != expected_id {
        return Err(format!(
            "corrupt catalog package id mismatch: expected {expected_id}, found {id}"
        ));
    }
    if manifest.version != expected_version {
        return Err(format!(
            "corrupt catalog package version mismatch: expected {expected_version}, found {}",
            manifest.version
        ));
    }
    let entry = verify_files_tree(&dir, &manifest, &files)?;
    Ok(VerifiedVersion { manifest, entry })
}

fn verify_files_tree(
    version_dir: &Path,
    manifest: &Manifest,
    files: &BTreeMap<String, Vec<u8>>,
) -> Result<PathBuf, String> {
    let files_root = version_dir.join("files");
    require_dir(&files_root, "catalog content directory")?;
    let mut found = BTreeMap::new();
    let mut dirs = BTreeSet::new();
    walk_content(&files_root, &files_root, &mut found, &mut dirs)?;
    if found.len() != manifest.files.len()
        || found
            .keys()
            .any(|relative| !manifest.files.contains_key(relative))
    {
        return Err("corrupt catalog content: file set mismatch".into());
    }
    let mut expected_dirs = BTreeSet::new();
    for relative in manifest.files.keys() {
        let parts: Vec<&str> = relative.split('/').collect();
        let mut prefix = String::new();
        for part in &parts[..parts.len().saturating_sub(1)] {
            if !prefix.is_empty() {
                prefix.push('/');
            }
            prefix.push_str(part);
            expected_dirs.insert(prefix.clone());
        }
    }
    if dirs != expected_dirs {
        return Err("corrupt catalog content: directory set mismatch".into());
    }
    for (relative, expected_hash) in &manifest.files {
        let path = found
            .get(relative)
            .ok_or_else(|| format!("corrupt catalog content: missing file {relative}"))?;
        let bytes = fs::read(path)
            .map_err(|error| format!("cannot read catalog file {relative}: {error}"))?;
        let expected = files
            .get(relative)
            .ok_or_else(|| format!("corrupt package file map: missing {relative}"))?;
        let actual_hash = package::digest(&bytes);
        if bytes.as_slice() != expected.as_slice() || actual_hash.as_str() != expected_hash.as_str()
        {
            return Err(format!("corrupt catalog content hash mismatch: {relative}"));
        }
    }
    Ok(join_relative(&files_root, &manifest.entry))
}

fn walk_content(
    root: &Path,
    current: &Path,
    found: &mut BTreeMap<String, PathBuf>,
    dirs: &mut BTreeSet<String>,
) -> Result<(), String> {
    for path in read_sorted_paths(current)? {
        let metadata = fs::symlink_metadata(&path)
            .map_err(|error| format!("cannot inspect catalog content: {error}"))?;
        if wf_core::is_symlink_metadata(&metadata) {
            return Err("catalog content contains a link".into());
        }
        let relative = relative_utf8(root, &path)?;
        if metadata.is_dir() {
            dirs.insert(relative);
            walk_content(root, &path, found, dirs)?;
        } else if metadata.is_file() {
            found.insert(relative, path);
        } else {
            return Err("catalog content contains an unsupported entry".into());
        }
    }
    Ok(())
}

fn relative_utf8(root: &Path, path: &Path) -> Result<String, String> {
    let relative = path
        .strip_prefix(root)
        .map_err(|_| "catalog content path is outside its root".to_owned())?;
    let mut parts = Vec::new();
    for component in relative.components() {
        let std::path::Component::Normal(value) = component else {
            return Err("invalid catalog content path".into());
        };
        let value = value
            .to_str()
            .ok_or_else(|| "catalog content path is not UTF-8".to_owned())?;
        parts.push(value);
    }
    Ok(parts.join("/"))
}

fn read_sorted_paths(dir: &Path) -> Result<Vec<PathBuf>, String> {
    let entries =
        fs::read_dir(dir).map_err(|error| format!("cannot list {}: {error}", dir.display()))?;
    let mut paths = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|error| format!("cannot list {}: {error}", dir.display()))?;
        paths.push(entry.path());
    }
    paths.sort();
    Ok(paths)
}

fn file_name_utf8(path: &Path) -> Result<&str, String> {
    path.file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| format!("catalog entry has a non-UTF-8 name: {}", path.display()))
}

fn validate_pointer(pointer: &Pointer, namespace: &str, name: &str) -> Result<(), String> {
    if pointer.schema != POINTER_SCHEMA {
        return Err("corrupt catalog pointer: unsupported schema".into());
    }
    if pointer.namespace != namespace || pointer.name != name {
        return Err("corrupt catalog pointer: namespace or name mismatch".into());
    }
    let expected_id = format!("{namespace}/{name}");
    if pointer.id != expected_id {
        return Err("corrupt catalog pointer: id mismatch".into());
    }
    model::parse_id(&pointer.id).map_err(|error| format!("corrupt catalog pointer: {error}"))?;
    model::validate_version(&pointer.version)
        .map_err(|error| format!("corrupt catalog pointer: {error}"))?;
    if !model::is_hex_sha256(&pointer.digest) {
        return Err("corrupt catalog pointer: invalid digest".into());
    }
    validate_history(pointer)?;
    if pointer.provenance.trim().is_empty()
        || pointer.provenance.len() > 512
        || pointer.provenance.chars().any(char::is_control)
    {
        return Err("corrupt catalog pointer: invalid provenance".into());
    }
    for (id, version) in &pointer.dependencies {
        model::parse_id(id).map_err(|error| format!("corrupt catalog pointer: {error}"))?;
        model::validate_version(version)
            .map_err(|error| format!("corrupt catalog pointer: {error}"))?;
    }
    Ok(())
}

fn validate_history(pointer: &Pointer) -> Result<(), String> {
    if pointer.history.len() > 4096 {
        return Err("corrupt catalog pointer: history is too long".into());
    }
    let mut seen = BTreeSet::new();
    seen.insert(pointer.version.clone());
    for entry in &pointer.history {
        model::validate_version(&entry.version)
            .map_err(|error| format!("corrupt catalog pointer history: {error}"))?;
        if !model::is_hex_sha256(&entry.digest) {
            return Err("corrupt catalog pointer history: invalid digest".into());
        }
        if !seen.insert(entry.version.clone()) {
            return Err("corrupt catalog pointer history: duplicate version".into());
        }
    }
    Ok(())
}

fn read_pointer_file(path: &Path, namespace: &str, name: &str) -> Result<Pointer, String> {
    let bytes = read_bounded(path, MAX_POINTER_BYTES, "pointer")?;
    let pointer: Pointer = serde_json::from_slice(&bytes)
        .map_err(|error| format!("corrupt catalog pointer {}: {error}", path.display()))?;
    validate_pointer(&pointer, namespace, name)?;
    Ok(pointer)
}

pub(super) fn load_pointers(root: &Path) -> Result<Vec<(Pointer, PathBuf)>, String> {
    let installed = installed_dir(root);
    match fs::symlink_metadata(&installed) {
        Ok(metadata) => {
            if wf_core::is_symlink_metadata(&metadata) || !metadata.is_dir() {
                return Err("catalog installed path is not an unlinked directory".into());
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(format!("cannot inspect catalog installed path: {error}")),
    }
    refuse_links(&installed)?;
    let mut pointers = Vec::new();
    let mut seen = BTreeSet::new();
    for namespace_path in read_sorted_paths(&installed)? {
        let metadata = fs::symlink_metadata(&namespace_path)
            .map_err(|error| format!("cannot inspect catalog namespace: {error}"))?;
        if wf_core::is_symlink_metadata(&metadata) || !metadata.is_dir() {
            return Err("corrupt catalog installed entry: namespace is not a directory".into());
        }
        let namespace = file_name_utf8(&namespace_path)?;
        model::validate_component("namespace", namespace)
            .map_err(|error| format!("corrupt catalog namespace: {error}"))?;
        for path in read_sorted_paths(&namespace_path)? {
            let metadata = fs::symlink_metadata(&path)
                .map_err(|error| format!("cannot inspect catalog pointer: {error}"))?;
            if wf_core::is_symlink_metadata(&metadata) || !metadata.is_file() {
                return Err(
                    "corrupt catalog installed entry: pointer must be a regular file".into(),
                );
            }
            let file_name = file_name_utf8(&path)?;
            let name = file_name
                .strip_suffix(".json")
                .ok_or_else(|| "corrupt catalog installed entry: unexpected filename".to_owned())?;
            model::validate_component("name", name)
                .map_err(|error| format!("corrupt catalog pointer filename: {error}"))?;
            let pointer = read_pointer_file(&path, namespace, name)?;
            if !seen.insert(pointer.id.to_ascii_lowercase()) {
                return Err(format!("corrupt catalog: case collision at {}", pointer.id));
            }
            pointers.push((pointer, path));
        }
    }
    pointers.sort_by(|left, right| left.0.id.cmp(&right.0.id));
    Ok(pointers)
}

pub(super) fn load_active(root: &Path) -> Result<Vec<ActivePackage>, String> {
    let pointers = load_pointers(root)?;
    let mut active = Vec::with_capacity(pointers.len());
    for (pointer, _) in pointers {
        let dir = version_dir(root, &pointer.namespace, &pointer.name, &pointer.version);
        let verified = verify_version_dir(&dir, &pointer.id, &pointer.version, &pointer.digest)
            .map_err(|error| {
                format!(
                    "corrupt installed package {}@{}: {error}",
                    pointer.id, pointer.version
                )
            })?;
        if verified.manifest.dependencies != pointer.dependencies
            || verified.manifest.provenance != pointer.provenance
        {
            return Err(format!(
                "corrupt catalog pointer for {}: manifest metadata mismatch",
                pointer.id
            ));
        }
        active.push(ActivePackage {
            pointer,
            manifest: verified.manifest,
            entry: verified.entry,
        });
    }
    Ok(active)
}

pub(super) fn write_pointer_atomic(root: &Path, pointer: &Pointer) -> Result<(), String> {
    let installed = installed_dir(root);
    let namespace_dir = installed.join(&pointer.namespace);
    ensure_dir(&namespace_dir)?;
    let path = namespace_dir.join(format!("{}.json", pointer.name));
    refuse_links(&path)?;
    let bytes = serde_json::to_vec_pretty(pointer)
        .map_err(|error| format!("cannot encode catalog pointer: {error}"))?;
    write_replace_atomic(&path, &bytes)
}

pub(super) fn remove_pointer(root: &Path, id: &str) -> Result<(), String> {
    let (namespace, name) = model::parse_id(id)?;
    let path = installed_dir(root)
        .join(namespace)
        .join(format!("{name}.json"));
    refuse_links(&path)?;
    match fs::remove_file(&path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            Err(format!("workflow is not installed: {id}"))
        }
        Err(error) => Err(format!("cannot remove catalog pointer: {error}")),
    }
}

pub(super) fn path_exists(path: &Path) -> Result<bool, String> {
    refuse_links(path)?;
    match fs::symlink_metadata(path) {
        Ok(metadata) => {
            if wf_core::is_symlink_metadata(&metadata) {
                return Err(format!("catalog path contains links: {}", path.display()));
            }
            Ok(true)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(format!("cannot inspect {}: {error}", path.display())),
    }
}

pub(super) fn ensure_version_installed(
    root: &Path,
    prepared: &PreparedPackage,
) -> Result<(PathBuf, bool), String> {
    let manifest = &prepared.package.manifest;
    let id = model::qualified_id(manifest);
    let dest = version_dir(root, &manifest.namespace, &manifest.name, &manifest.version);
    if path_exists(&dest)? {
        verify_version_dir(&dest, &id, &manifest.version, &prepared.digest)?;
        return Ok((dest, true));
    }
    let stage = create_stage_dir(root, &id, &manifest.version)?;
    let outcome = materialize_and_promote(
        root,
        &id,
        &manifest.version,
        &stage,
        &prepared.package,
        &prepared.bytes,
        &prepared.digest,
    );
    match outcome {
        Ok(dest) => Ok((dest, false)),
        Err(error) => {
            cleanup_stage_path(root, &stage);
            Err(error)
        }
    }
}

fn materialize_and_promote(
    root: &Path,
    id: &str,
    version: &str,
    stage: &Path,
    package: &Package,
    encoded: &[u8],
    digest: &str,
) -> Result<PathBuf, String> {
    materialize_stage(stage, package, encoded)?;
    verify_version_dir(stage, id, version, digest)?;
    let manifest = &package.manifest;
    let parent = version_dir(root, &manifest.namespace, &manifest.name, version);
    let parent = parent
        .parent()
        .ok_or_else(|| "catalog version path has no parent".to_owned())?;
    ensure_dir(parent)?;
    let dest = parent.join(version);
    refuse_links(&dest)?;
    if path_exists(&dest)? {
        return Err(format!(
            "catalog version appeared during staging: {id}@{version}"
        ));
    }
    fs::rename(stage, &dest).map_err(|error| format!("cannot activate staged version: {error}"))?;
    Ok(dest)
}

pub(super) fn retained_versions(
    root: &Path,
    namespace: &str,
    name: &str,
) -> Result<Vec<String>, String> {
    let dir = packages_dir(root).join(namespace).join(name);
    match fs::symlink_metadata(&dir) {
        Ok(metadata) => {
            if wf_core::is_symlink_metadata(&metadata) || !metadata.is_dir() {
                return Err("catalog package store entry is not an unlinked directory".into());
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(format!("cannot inspect catalog package store: {error}")),
    }
    refuse_links(&dir)?;
    let mut versions = Vec::new();
    for path in read_sorted_paths(&dir)? {
        let metadata = fs::symlink_metadata(&path)
            .map_err(|error| format!("cannot inspect retained version: {error}"))?;
        if wf_core::is_symlink_metadata(&metadata) {
            return Err("catalog package store contains links".into());
        }
        if !metadata.is_dir() {
            return Err("catalog package store contains an unexpected entry".into());
        }
        let version = file_name_utf8(&path)?;
        model::validate_version(version)
            .map_err(|error| format!("corrupt retained version: {error}"))?;
        versions.push(version.to_owned());
    }
    Ok(versions)
}

pub(super) fn canonical_entry(version_dir: &Path, entry: &str) -> Result<PathBuf, String> {
    let dir = canonical_dir(version_dir)?;
    Ok(join_relative(&dir.join("files"), entry))
}

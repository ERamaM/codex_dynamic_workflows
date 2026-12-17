//! Catalog inspection, install, rollback and uninstall operations.

use super::storage::{ActivePackage, Pointer, PointerVersion};
use super::{model, running, storage};
use crate::package::{Manifest, Package};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::Path;

pub(super) fn inspect(root: &Path, package: &Package) -> Result<Value, String> {
    let prepared = model::prepare_package(package)?;
    let active = storage::load_active(root)?;
    let manifest = &prepared.package.manifest;
    let id = model::qualified_id(manifest);
    let current = active.iter().find(|item| item.pointer.id == id);
    let mut reasons = model::policy_violations(current.map(|item| &item.manifest), manifest);
    if let Some(item) = current
        && item.pointer.version == manifest.version
        && item.pointer.digest != prepared.digest
    {
        reasons.push(format!(
            "version {} is already installed with a different digest",
            manifest.version
        ));
    }
    let graph = graph_with(&active, &id, manifest);
    if let Err(error) = model::check_dependencies(&graph) {
        reasons.push(error);
    }
    let allowed = reasons.is_empty();
    Ok(json!({
        "id": id,
        "namespace": &manifest.namespace,
        "name": &manifest.name,
        "version": &manifest.version,
        "digest": &prepared.digest,
        "installed": current.is_some(),
        "currentVersion": current.map(|item| &item.pointer.version),
        "allowed": allowed,
        "installable": allowed,
        "blocked": !allowed,
        "reasons": &reasons,
        "changes": model::diff_value(current.map(|item| &item.manifest), manifest),
        "manifest": model::manifest_json(manifest),
    }))
}

pub(super) fn install(
    root: &Path,
    package: &Package,
    expected_sha256: &str,
) -> Result<Value, String> {
    let prepared = model::prepare_package(package)?;
    let _lock = storage::acquire_lock(root)?;
    storage::cleanup_staging(root)?;
    model::check_pin(&prepared.digest, expected_sha256)?;
    let active = storage::load_active(root)?;
    let manifest = &prepared.package.manifest;
    let id = model::qualified_id(manifest);
    let current = active.iter().find(|item| item.pointer.id == id);
    if let Some(item) = current
        && item.pointer.version == manifest.version
        && item.pointer.digest != prepared.digest
    {
        return Err(format!(
            "version {} is already installed with a different digest",
            manifest.version
        ));
    }
    let reasons = model::policy_violations(current.map(|item| &item.manifest), manifest);
    if !reasons.is_empty() {
        return Err(format!("update refused: {}", reasons.join("; ")));
    }
    let graph = graph_with(&active, &id, manifest);
    model::check_dependencies(&graph).map_err(|error| format!("install refused: {error}"))?;
    if let Some(item) = current
        && item.pointer.version == manifest.version
    {
        return Ok(install_value(
            &item.manifest,
            &item.pointer.digest,
            &item.entry,
            None,
            false,
            true,
        ));
    }
    let (dest, reused) = storage::ensure_version_installed(root, &prepared)?;
    let pointer = next_pointer(manifest, &prepared.digest, current);
    storage::write_pointer_atomic(root, &pointer)?;
    let entry = storage::canonical_entry(&dest, &manifest.entry)?;
    let previous = current.map(|item| item.pointer.version.as_str());
    Ok(install_value(
        manifest,
        &prepared.digest,
        &entry,
        previous,
        previous.is_some(),
        reused,
    ))
}

fn next_pointer(manifest: &Manifest, digest: &str, current: Option<&ActivePackage>) -> Pointer {
    let mut history = current.map_or_else(Vec::new, |item| item.pointer.history.clone());
    history.retain(|entry| entry.version != manifest.version);
    if let Some(item) = current
        && item.pointer.version != manifest.version
    {
        history.push(PointerVersion {
            version: item.pointer.version.clone(),
            digest: item.pointer.digest.clone(),
        });
    }
    Pointer {
        schema: 1,
        id: model::qualified_id(manifest),
        namespace: manifest.namespace.clone(),
        name: manifest.name.clone(),
        version: manifest.version.clone(),
        digest: digest.to_owned(),
        history,
        dependencies: manifest.dependencies.clone(),
        provenance: manifest.provenance.clone(),
    }
}

fn install_value(
    manifest: &Manifest,
    digest: &str,
    entry: &Path,
    previous: Option<&str>,
    updated: bool,
    reused: bool,
) -> Value {
    json!({
        "id": model::qualified_id(manifest),
        "namespace": &manifest.namespace,
        "name": &manifest.name,
        "version": &manifest.version,
        "digest": digest,
        "previousVersion": previous,
        "updated": updated,
        "installed": true,
        "reused": reused,
        "entry": entry.display().to_string(),
        "manifest": model::manifest_json(manifest),
    })
}

fn graph_with(
    active: &[ActivePackage],
    exclude_id: &str,
    candidate: &Manifest,
) -> BTreeMap<String, model::GraphNode> {
    let manifests = active
        .iter()
        .filter(|item| item.pointer.id != exclude_id)
        .map(|item| &item.manifest)
        .chain(std::iter::once(candidate));
    model::build_graph(manifests)
}

pub(super) fn rollback(root: &Path, id: &str) -> Result<Value, String> {
    model::validate_qualified_id(id)?;
    let _lock = storage::acquire_lock(root)?;
    storage::cleanup_staging(root)?;
    let active = storage::load_active(root)?;
    let current = active
        .iter()
        .find(|item| item.pointer.id == id)
        .ok_or_else(|| format!("workflow is not installed: {id}"))?;
    let previous = current
        .pointer
        .history
        .last()
        .ok_or_else(|| format!("no previous version to roll back to: {id}"))?;
    let (namespace, name) = model::parse_id(id)?;
    let target_dir = storage::version_dir(root, namespace, name, &previous.version);
    let target = storage::verify_version_dir(&target_dir, id, &previous.version, &previous.digest)
        .map_err(|error| format!("cannot roll back to {}: {error}", previous.version))?;
    let reasons = model::policy_violations(Some(&current.manifest), &target.manifest);
    if !reasons.is_empty() {
        return Err(format!("rollback refused: {}", reasons.join("; ")));
    }
    let graph = graph_with(&active, id, &target.manifest);
    model::check_dependencies(&graph).map_err(|error| format!("rollback refused: {error}"))?;
    let mut history = current.pointer.history.clone();
    history.pop();
    let pointer = Pointer {
        schema: 1,
        id: id.to_owned(),
        namespace: target.manifest.namespace.clone(),
        name: target.manifest.name.clone(),
        version: target.manifest.version.clone(),
        digest: previous.digest.clone(),
        history,
        dependencies: target.manifest.dependencies.clone(),
        provenance: target.manifest.provenance.clone(),
    };
    storage::write_pointer_atomic(root, &pointer)?;
    Ok(json!({
        "id": id,
        "namespace": &target.manifest.namespace,
        "name": &target.manifest.name,
        "version": &target.manifest.version,
        "digest": &previous.digest,
        "previousVersion": &current.pointer.version,
        "rolledBack": true,
        "entry": target.entry.display().to_string(),
        "manifest": model::manifest_json(&target.manifest),
    }))
}

pub(super) fn uninstall(root: &Path, id: &str) -> Result<Value, String> {
    model::validate_qualified_id(id)?;
    let _lock = storage::acquire_lock(root)?;
    storage::cleanup_staging(root)?;
    let active = storage::load_active(root)?;
    let current = active
        .iter()
        .find(|item| item.pointer.id == id)
        .ok_or_else(|| format!("workflow is not installed: {id}"))?;
    let dependents: Vec<&str> = active
        .iter()
        .filter(|item| item.pointer.id != id && item.manifest.dependencies.contains_key(id))
        .map(|item| item.pointer.id.as_str())
        .collect();
    if !dependents.is_empty() {
        return Err(format!(
            "cannot uninstall {id}: required by dependents {}",
            dependents.join(", ")
        ));
    }
    running::check_references(root, id, &current.entry)?;
    let (namespace, name) = model::parse_id(id)?;
    let retained = storage::retained_versions(root, namespace, name)?;
    storage::remove_pointer(root, id)?;
    Ok(json!({
        "id": id,
        "namespace": &current.manifest.namespace,
        "name": &current.manifest.name,
        "version": &current.pointer.version,
        "uninstalled": true,
        "retainedVersions": retained,
        "manifest": model::manifest_json(&current.manifest),
    }))
}

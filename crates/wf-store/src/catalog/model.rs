//! Package validation, update policy, dependency graphs and inspection diffs.

use crate::package::{self, Manifest, Package};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

pub(super) const MAX_PACKAGE_FILES: usize = 512;
pub(super) const MAX_PACKAGE_BYTES: usize = 32 * 1024 * 1024;
const MAX_CAPABILITIES: usize = 256;

#[derive(Debug)]
pub(super) struct PreparedPackage {
    pub(super) package: Package,
    pub(super) bytes: Vec<u8>,
    pub(super) digest: String,
}

#[derive(Debug)]
pub(super) struct GraphNode {
    pub(super) version: String,
    pub(super) dependencies: BTreeMap<String, String>,
}

pub(super) fn prepare_package(package: &Package) -> Result<PreparedPackage, String> {
    package::verify(package).map_err(|error| format!("invalid package: {error}"))?;
    validate_catalog(package)?;
    let bytes =
        package::encode(package).map_err(|error| format!("cannot encode package: {error}"))?;
    let decoded =
        package::decode(&bytes).map_err(|error| format!("cannot decode package: {error}"))?;
    package::verify(&decoded).map_err(|error| format!("invalid package: {error}"))?;
    validate_catalog(&decoded)?;
    let reencoded =
        package::encode(&decoded).map_err(|error| format!("cannot encode package: {error}"))?;
    if reencoded != bytes {
        return Err("package canonical encoding is not stable".into());
    }
    let digest = package::digest(&bytes);
    Ok(PreparedPackage {
        package: decoded,
        bytes,
        digest,
    })
}

pub(super) fn check_pin(actual: &str, expected: &str) -> Result<(), String> {
    if !is_hex_sha256(expected) {
        return Err("pinned digest must be 64 lowercase hexadecimal characters".into());
    }
    if actual != expected {
        return Err(format!(
            "package digest mismatch: expected {expected}, got {actual}"
        ));
    }
    Ok(())
}

pub(super) fn validate_catalog(package: &Package) -> Result<(), String> {
    let manifest = &package.manifest;
    if manifest.manifest_version != 1 {
        return Err(format!(
            "unsupported manifest version: {}",
            manifest.manifest_version
        ));
    }
    validate_component("namespace", &manifest.namespace)?;
    validate_component("name", &manifest.name)?;
    validate_version(&manifest.version)?;
    if manifest.min_engine.trim().is_empty() {
        return Err("manifest minEngine is required".into());
    }
    validate_min_engine(&manifest.min_engine)?;
    validate_capabilities(&manifest.capabilities)?;
    validate_sandbox(&manifest.sandbox)?;
    validate_origin(&manifest.provenance)?;
    validate_text("license", &manifest.license)?;
    validate_text("description", &manifest.description)?;
    validate_dependencies(&manifest.dependencies)?;
    validate_files(package)?;
    Ok(())
}

fn validate_files(package: &Package) -> Result<(), String> {
    let manifest = &package.manifest;
    if manifest.files.len() > MAX_PACKAGE_FILES || package.files.len() > MAX_PACKAGE_FILES {
        return Err(format!("package exceeds {MAX_PACKAGE_FILES} files"));
    }
    if package.files.len() != manifest.files.len() {
        return Err("manifest files and package files differ".into());
    }
    let mut seen = BTreeSet::new();
    let mut total = 0_usize;
    for (path, bytes) in &package.files {
        validate_rel_path(path)?;
        if !seen.insert(path.to_ascii_lowercase()) {
            return Err(format!("package has a case-colliding path: {path}"));
        }
        total = total
            .checked_add(bytes.len())
            .ok_or_else(|| "package size overflows".to_owned())?;
        if total > MAX_PACKAGE_BYTES {
            return Err(format!("package content exceeds {MAX_PACKAGE_BYTES} bytes"));
        }
        let expected = manifest
            .files
            .get(path)
            .ok_or_else(|| format!("package file is missing from manifest: {path}"))?;
        let actual = package::digest(bytes);
        if !is_hex_sha256(expected) || expected.as_str() != actual.as_str() {
            return Err(format!("package file hash mismatch: {path}"));
        }
    }
    for path in manifest.files.keys() {
        if !package.files.contains_key(path) {
            return Err(format!("manifest file is missing from package: {path}"));
        }
    }
    validate_rel_path(&manifest.entry)?;
    if !manifest.files.contains_key(&manifest.entry) {
        return Err("manifest entry is not listed in files".into());
    }
    Ok(())
}

fn validate_min_engine(min_engine: &str) -> Result<(), String> {
    let current = semver::Version::parse(env!("CARGO_PKG_VERSION"))
        .map_err(|error| format!("invalid engine version: {error}"))?;
    if let Ok(minimum) = semver::Version::parse(min_engine) {
        if current < minimum {
            return Err(format!(
                "package requires engine {min_engine}, current engine is {current}"
            ));
        }
        return Ok(());
    }
    let requirement = semver::VersionReq::parse(min_engine)
        .map_err(|error| format!("invalid minEngine {min_engine}: {error}"))?;
    if requirement.matches(&current) {
        Ok(())
    } else {
        Err(format!(
            "package requires engine {min_engine}, current engine is {current}"
        ))
    }
}

fn validate_capabilities(capabilities: &[String]) -> Result<(), String> {
    if capabilities.len() > MAX_CAPABILITIES {
        return Err(format!("manifest exceeds {MAX_CAPABILITIES} capabilities"));
    }
    let mut seen = BTreeSet::new();
    for capability in capabilities {
        if capability.is_empty()
            || capability.len() > 128
            || capability.chars().any(char::is_control)
        {
            return Err(format!("invalid capability: {capability}"));
        }
        if !seen.insert(capability.to_ascii_lowercase()) {
            return Err(format!("duplicate capability: {capability}"));
        }
    }
    Ok(())
}

fn validate_dependencies(dependencies: &BTreeMap<String, String>) -> Result<(), String> {
    for (id, version) in dependencies {
        parse_id(id)?;
        validate_version(version)
            .map_err(|error| format!("dependency {id} requires exact semver: {error}"))?;
    }
    Ok(())
}

fn validate_origin(origin: &str) -> Result<(), String> {
    if origin.trim().is_empty() || origin.len() > 512 || origin.chars().any(char::is_control) {
        return Err("manifest provenance is invalid".into());
    }
    Ok(())
}

fn validate_text(label: &str, value: &str) -> Result<(), String> {
    if value.len() > 4096
        || value
            .chars()
            .any(|ch| ch.is_control() && ch != '\n' && ch != '\r' && ch != '\t')
    {
        return Err(format!("manifest {label} is invalid"));
    }
    Ok(())
}

pub(super) fn validate_sandbox(sandbox: &str) -> Result<(), String> {
    if matches!(sandbox, "read-only" | "workspace-write") {
        Ok(())
    } else {
        Err(format!("unsupported sandbox mode: {sandbox}"))
    }
}

pub(super) fn sandbox_rank(sandbox: &str) -> Result<u8, String> {
    match sandbox {
        "read-only" => Ok(0),
        "workspace-write" => Ok(1),
        _ => Err(format!("unsupported sandbox mode: {sandbox}")),
    }
}

pub(super) fn validate_version(value: &str) -> Result<(), String> {
    if value.trim() != value || value.is_empty() {
        return Err(format!("invalid exact semver: {value}"));
    }
    semver::Version::parse(value)
        .map(|_| ())
        .map_err(|error| format!("invalid exact semver {value}: {error}"))
}

pub(super) fn validate_component(label: &str, value: &str) -> Result<(), String> {
    let valid = !value.is_empty()
        && value.len() <= 120
        && value != "."
        && value != ".."
        && !value.contains("..")
        && !value.ends_with('.')
        && !value.ends_with(' ')
        && !value.starts_with(' ')
        && !value.chars().any(char::is_control)
        && value
            .chars()
            .all(|ch| ch.is_alphanumeric() || matches!(ch, '-' | '_' | '.'));
    let stem = value.split('.').next().unwrap_or(value);
    if valid && !crate::workflows::is_device_name(value) && !crate::workflows::is_device_name(stem)
    {
        Ok(())
    } else {
        Err(format!("invalid catalog {label}: {value}"))
    }
}

pub(super) fn parse_id(id: &str) -> Result<(&str, &str), String> {
    let mut parts = id.split('/');
    let Some(namespace) = parts.next() else {
        return Err("qualified id must be namespace/name".into());
    };
    let Some(name) = parts.next() else {
        return Err("qualified id must be namespace/name".into());
    };
    if parts.next().is_some() {
        return Err("qualified id must be namespace/name".into());
    }
    validate_component("namespace", namespace)?;
    validate_component("name", name)?;
    Ok((namespace, name))
}

pub(super) fn validate_qualified_id(id: &str) -> Result<(), String> {
    parse_id(id).map(|_| ())
}

pub(super) fn validate_rel_path(path: &str) -> Result<(), String> {
    if path.is_empty() || path.len() > 1024 {
        return Err(format!("invalid catalog file path: {path}"));
    }
    if path.contains('\\') || path.contains(':') || path.starts_with('/') || path.ends_with('/') {
        return Err(format!("invalid catalog file path: {path}"));
    }
    for component in path.split('/') {
        if component.is_empty()
            || component == "."
            || component == ".."
            || component.ends_with('.')
            || component.ends_with(' ')
            || component.starts_with(' ')
            || component
                .chars()
                .any(|ch| ch.is_control() || matches!(ch, '<' | '>' | '"' | '|' | '?' | '*'))
        {
            return Err(format!("invalid catalog file path: {path}"));
        }
        let stem = component.split('.').next().unwrap_or(component);
        if crate::workflows::is_device_name(component) || crate::workflows::is_device_name(stem) {
            return Err(format!("invalid catalog file path: {path}"));
        }
    }
    Ok(())
}

pub(super) fn is_hex_sha256(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

pub(super) fn qualified_id(manifest: &Manifest) -> String {
    format!("{}/{}", manifest.namespace, manifest.name)
}

pub(super) fn manifest_json(manifest: &Manifest) -> Value {
    json!({
        "manifestVersion": manifest.manifest_version,
        "namespace": &manifest.namespace,
        "name": &manifest.name,
        "version": &manifest.version,
        "minEngine": &manifest.min_engine,
        "entry": &manifest.entry,
        "files": &manifest.files,
        "argsSchema": &manifest.args_schema,
        "capabilities": &manifest.capabilities,
        "sandbox": &manifest.sandbox,
        "provenance": &manifest.provenance,
        "dependencies": &manifest.dependencies,
        "license": &manifest.license,
        "description": &manifest.description,
        "tags": &manifest.tags,
        "example": &manifest.example,
    })
}

pub(super) fn policy_violations(current: Option<&Manifest>, candidate: &Manifest) -> Vec<String> {
    let Some(current) = current else {
        return Vec::new();
    };
    let mut reasons = Vec::new();
    let old_caps: BTreeSet<String> = current
        .capabilities
        .iter()
        .map(|capability| capability.to_ascii_lowercase())
        .collect();
    for capability in &candidate.capabilities {
        if !old_caps.contains(&capability.to_ascii_lowercase()) {
            reasons.push(format!("capability increase: {capability}"));
        }
    }
    match (
        sandbox_rank(&current.sandbox),
        sandbox_rank(&candidate.sandbox),
    ) {
        (Ok(old), Ok(new)) if new > old => reasons.push(format!(
            "sandbox permission increase: {} -> {}",
            current.sandbox, candidate.sandbox
        )),
        (Err(error), _) | (_, Err(error)) => reasons.push(error),
        (Ok(_), Ok(_)) => {}
    }
    if current.provenance != candidate.provenance {
        reasons.push(format!(
            "origin switch: {} -> {}",
            current.provenance, candidate.provenance
        ));
    }
    reasons
}

pub(super) fn diff_value(current: Option<&Manifest>, candidate: &Manifest) -> Value {
    let empty = BTreeMap::new();
    let old_files = current.map_or(&empty, |manifest| &manifest.files);
    let (added, removed, changed) = file_changes(old_files, &candidate.files);
    let old_entry = current.map(|manifest| manifest.entry.as_str());
    let old_entry_hash = old_entry.and_then(|entry| old_files.get(entry).map(String::as_str));
    let new_entry_hash = candidate.files.get(&candidate.entry).map(String::as_str);
    let script_changed = current.is_some_and(|_| {
        old_entry != Some(candidate.entry.as_str()) || old_entry_hash != new_entry_hash
    });
    let capabilities_added = added_capabilities(current, candidate, true);
    let capability_increase = !capabilities_added.is_empty();
    let broadened = sandbox_broadened(current, candidate);
    let origin_changed =
        current.is_some_and(|manifest| manifest.provenance != candidate.provenance);
    json!({
        "version": {"from": current.map(|manifest| &manifest.version), "to": &candidate.version},
        "capabilitiesAdded": capabilities_added,
        "capabilitiesRemoved": added_capabilities(current, candidate, false),
        "capabilityIncrease": capability_increase,
        "sandbox": {
            "from": current.map(|manifest| &manifest.sandbox),
            "to": &candidate.sandbox,
            "changed": current.is_some_and(|manifest| manifest.sandbox != candidate.sandbox),
            "broadened": broadened,
        },
        "sandboxBroadened": broadened,
        "origin": {
            "from": current.map(|manifest| &manifest.provenance),
            "to": &candidate.provenance,
            "changed": origin_changed,
        },
        "provenance": {
            "from": current.map(|manifest| &manifest.provenance),
            "to": &candidate.provenance,
            "changed": origin_changed,
        },
        "originChanged": origin_changed,
        "scripts": {
            "entryFrom": old_entry,
            "entryTo": &candidate.entry,
            "changed": script_changed,
        },
        "scriptChanged": script_changed,
        "files": {"added": added, "removed": removed, "changed": changed},
        "dependencies": dependency_changes(current, candidate),
        "argsSchemaChanged": current.is_some_and(|manifest| manifest.args_schema != candidate.args_schema),
        "descriptionChanged": current.is_some_and(|manifest| manifest.description != candidate.description),
        "licenseChanged": current.is_some_and(|manifest| manifest.license != candidate.license),
        "tagsChanged": current.is_some_and(|manifest| manifest.tags != candidate.tags),
        "minEngineChanged": current.is_some_and(|manifest| manifest.min_engine != candidate.min_engine),
    })
}

fn added_capabilities(
    current: Option<&Manifest>,
    candidate: &Manifest,
    added: bool,
) -> Vec<String> {
    let old: BTreeSet<String> = current.map_or_else(BTreeSet::new, |manifest| {
        manifest
            .capabilities
            .iter()
            .map(|capability| capability.to_ascii_lowercase())
            .collect()
    });
    let new: BTreeSet<String> = candidate
        .capabilities
        .iter()
        .map(|capability| capability.to_ascii_lowercase())
        .collect();
    if added {
        candidate
            .capabilities
            .iter()
            .filter(|capability| !old.contains(&capability.to_ascii_lowercase()))
            .cloned()
            .collect()
    } else {
        current.map_or_else(Vec::new, |manifest| {
            manifest
                .capabilities
                .iter()
                .filter(|capability| !new.contains(&capability.to_ascii_lowercase()))
                .cloned()
                .collect()
        })
    }
}

fn sandbox_broadened(current: Option<&Manifest>, candidate: &Manifest) -> bool {
    let Some(current) = current else {
        return false;
    };
    match (
        sandbox_rank(&current.sandbox),
        sandbox_rank(&candidate.sandbox),
    ) {
        (Ok(old), Ok(new)) => new > old,
        (Err(_), _) | (_, Err(_)) => true,
    }
}

fn file_changes(
    old: &BTreeMap<String, String>,
    new: &BTreeMap<String, String>,
) -> (Vec<String>, Vec<String>, Vec<String>) {
    let mut added = Vec::new();
    let mut changed = Vec::new();
    for (path, hash) in new {
        match old.get(path) {
            None => added.push(path.clone()),
            Some(previous) if previous != hash => changed.push(path.clone()),
            Some(_) => {}
        }
    }
    let removed = old
        .keys()
        .filter(|path| !new.contains_key(*path))
        .cloned()
        .collect();
    (added, removed, changed)
}

fn dependency_changes(current: Option<&Manifest>, candidate: &Manifest) -> Value {
    let empty: BTreeMap<String, String> = BTreeMap::new();
    let old = current.map_or(&empty, |manifest| &manifest.dependencies);
    let mut added = BTreeMap::new();
    let mut changed = BTreeMap::new();
    for (id, version) in &candidate.dependencies {
        match old.get(id) {
            None => {
                added.insert(id.clone(), version.clone());
            }
            Some(previous) if previous != version => {
                changed.insert(id.clone(), json!({"from": previous, "to": version}));
            }
            Some(_) => {}
        }
    }
    let mut removed = BTreeMap::new();
    for (id, version) in old {
        if !candidate.dependencies.contains_key(id) {
            removed.insert(id.clone(), version.clone());
        }
    }
    json!({"added": added, "removed": removed, "changed": changed})
}

pub(super) fn build_graph<'a>(
    manifests: impl IntoIterator<Item = &'a Manifest>,
) -> BTreeMap<String, GraphNode> {
    manifests
        .into_iter()
        .map(|manifest| {
            (
                qualified_id(manifest),
                GraphNode {
                    version: manifest.version.clone(),
                    dependencies: manifest.dependencies.clone(),
                },
            )
        })
        .collect()
}

pub(super) fn check_dependencies(graph: &BTreeMap<String, GraphNode>) -> Result<(), String> {
    for (id, node) in graph {
        for (dependency, required) in &node.dependencies {
            if !graph.contains_key(dependency) {
                return Err(format!(
                    "missing dependency: {id} requires {dependency}@{required}"
                ));
            }
        }
    }
    let mut marks = BTreeMap::new();
    for id in graph.keys() {
        let mut stack = Vec::new();
        visit(id, graph, &mut marks, &mut stack)?;
    }
    for (id, node) in graph {
        for (dependency, required) in &node.dependencies {
            let target = graph
                .get(dependency)
                .ok_or_else(|| format!("missing dependency: {dependency}"))?;
            if target.version != *required {
                return Err(format!(
                    "dependency version mismatch: {id} requires {dependency}@{required}, active is {}",
                    target.version
                ));
            }
        }
    }
    Ok(())
}

fn visit(
    id: &str,
    graph: &BTreeMap<String, GraphNode>,
    marks: &mut BTreeMap<String, u8>,
    stack: &mut Vec<String>,
) -> Result<(), String> {
    match marks.get(id).copied() {
        Some(2) => return Ok(()),
        Some(1) => {
            let start = stack
                .iter()
                .position(|entry| entry.as_str() == id)
                .unwrap_or(0);
            let mut cycle = stack[start..].to_vec();
            cycle.push(id.to_owned());
            return Err(format!("dependency cycle: {}", cycle.join(" -> ")));
        }
        _ => {}
    }
    marks.insert(id.to_owned(), 1);
    stack.push(id.to_owned());
    if let Some(node) = graph.get(id) {
        for dependency in node.dependencies.keys() {
            visit(dependency, graph, marks, stack)?;
        }
    }
    stack.pop();
    marks.insert(id.to_owned(), 2);
    Ok(())
}

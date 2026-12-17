use super::limits::{MAX_FILES, MAX_TOTAL_BYTES};
use super::{Manifest, Package};
use crate::package::canonical::sha256_hex;
use semver::Version;
use std::collections::{BTreeMap, BTreeSet};

const MAX_IDENTIFIER_LEN: usize = 120;
const MAX_PATH_LEN: usize = 240;
const MAX_TEXT_LEN: usize = 4096;
const MAX_LICENSE_LEN: usize = 256;
const MAX_TAG_LEN: usize = 64;
const MAX_CAPABILITIES: usize = 128;
const MAX_TAGS: usize = 128;
const MAX_DEPENDENCIES: usize = 128;

pub(crate) fn verify_package(pkg: &Package) -> Result<(), String> {
    validate_manifest(&pkg.manifest)?;
    validate_manifest_files(&pkg.manifest)?;
    validate_payloads(pkg)
}

pub(crate) fn validate_manifest_structure(manifest: &Manifest) -> Result<(), String> {
    validate_manifest(manifest)?;
    validate_manifest_files(manifest)
}

fn validate_manifest(manifest: &Manifest) -> Result<(), String> {
    if manifest.manifest_version != 1 {
        return Err(format!(
            "unsupported manifestVersion {}; expected 1",
            manifest.manifest_version
        ));
    }
    validate_identifier("namespace", &manifest.namespace)?;
    validate_identifier("name", &manifest.name)?;
    validate_semver("version", &manifest.version)?;
    validate_engine(&manifest.min_engine)?;
    validate_text("provenance", &manifest.provenance, MAX_TEXT_LEN)?;
    validate_sandbox(&manifest.sandbox)?;
    validate_text("license", &manifest.license, MAX_LICENSE_LEN)?;
    validate_text("description", &manifest.description, MAX_TEXT_LEN)?;
    validate_capabilities(&manifest.capabilities)?;
    validate_tags(&manifest.tags)?;
    validate_dependencies(&manifest.dependencies)
}

fn validate_engine(raw: &str) -> Result<(), String> {
    let minimum = Version::parse(raw)
        .map_err(|error| format!("minEngine must be an exact semver version: {error}"))?;
    let current = Version::parse(env!("CARGO_PKG_VERSION"))
        .map_err(|error| format!("cannot parse current engine version: {error}"))?;
    if current < minimum {
        return Err(format!(
            "package minEngine {minimum} is incompatible with engine {current}"
        ));
    }
    Ok(())
}

fn validate_semver(label: &str, raw: &str) -> Result<(), String> {
    Version::parse(raw)
        .map_err(|error| format!("{label} must be an exact semver version: {error}"))?;
    Ok(())
}

fn validate_identifier(label: &str, value: &str) -> Result<(), String> {
    if value.is_empty() || value.len() > MAX_IDENTIFIER_LEN {
        return Err(format!(
            "{label} must be between 1 and {MAX_IDENTIFIER_LEN} bytes"
        ));
    }
    if value.contains("..")
        || value.starts_with('.')
        || value.ends_with('.')
        || is_reserved_device_name(value)
    {
        return Err(format!(
            "{label} is not a portable package identifier: {value}"
        ));
    }
    if !value
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
    {
        return Err(format!("{label} contains invalid characters: {value}"));
    }
    Ok(())
}

fn validate_sandbox(sandbox: &str) -> Result<(), String> {
    if matches!(sandbox, "read-only" | "workspace-write") {
        Ok(())
    } else {
        Err(format!(
            "unsupported sandbox {sandbox}; supported: read-only, workspace-write"
        ))
    }
}

fn validate_text(label: &str, value: &str, max: usize) -> Result<(), String> {
    if value.len() > max {
        return Err(format!("{label} exceeds {max} bytes"));
    }
    if value
        .chars()
        .any(|character| character.is_control() && !matches!(character, '\n' | '\r' | '\t'))
    {
        return Err(format!("{label} contains control characters"));
    }
    Ok(())
}

fn validate_capabilities(capabilities: &[String]) -> Result<(), String> {
    if capabilities.len() > MAX_CAPABILITIES {
        return Err(format!(
            "capabilities exceed the {MAX_CAPABILITIES} entry limit"
        ));
    }
    for capability in capabilities {
        if capability.is_empty()
            || capability.len() > MAX_IDENTIFIER_LEN
            || capability
                .chars()
                .any(|character| character.is_control() || character.is_whitespace())
        {
            return Err(format!("invalid capability: {capability:?}"));
        }
    }
    Ok(())
}

fn validate_tags(tags: &[String]) -> Result<(), String> {
    if tags.len() > MAX_TAGS {
        return Err(format!("tags exceed the {MAX_TAGS} entry limit"));
    }
    for tag in tags {
        if tag.is_empty() || tag.len() > MAX_TAG_LEN || tag.chars().any(char::is_control) {
            return Err(format!("invalid package tag: {tag:?}"));
        }
    }
    Ok(())
}

fn validate_dependencies(dependencies: &BTreeMap<String, String>) -> Result<(), String> {
    if dependencies.len() > MAX_DEPENDENCIES {
        return Err(format!(
            "dependencies exceed the {MAX_DEPENDENCIES} entry limit"
        ));
    }
    let mut folded_keys = BTreeSet::new();
    for (key, version) in dependencies {
        validate_dependency_key(key)?;
        if !folded_keys.insert(key.to_lowercase()) {
            return Err(format!("case-colliding dependency key: {key}"));
        }
        validate_semver(&format!("dependency {key}"), version)?;
    }
    Ok(())
}

fn validate_dependency_key(key: &str) -> Result<(), String> {
    let mut parts = key.split('/');
    let Some(namespace) = parts.next() else {
        return Err(format!("invalid dependency key: {key}"));
    };
    let Some(name) = parts.next() else {
        return Err(format!("invalid dependency key: {key}"));
    };
    if parts.next().is_some() {
        return Err(format!("invalid dependency key: {key}"));
    }
    validate_identifier("dependency namespace", namespace)?;
    validate_identifier("dependency name", name)
}

fn validate_manifest_files(manifest: &Manifest) -> Result<(), String> {
    if manifest.files.len() > MAX_FILES {
        return Err("package exceeds 512 file entries".into());
    }
    validate_relative_path(&manifest.entry).map_err(|error| format!("invalid entry: {error}"))?;
    for (path, hash) in &manifest.files {
        validate_relative_path(path)?;
        if !is_sha256_hex(hash) {
            return Err(format!("invalid SHA-256 hash for package file {path}"));
        }
    }
    if !manifest.files.contains_key(&manifest.entry) {
        return Err(format!(
            "entry {} is missing from manifest files",
            manifest.entry
        ));
    }
    validate_case_collisions(&manifest.files)
}

fn validate_relative_path(path: &str) -> Result<(), String> {
    if path.is_empty() || path.len() > MAX_PATH_LEN {
        return Err(format!("invalid package path length: {path:?}"));
    }
    if path.starts_with('/') || path.ends_with('/') || path.contains('\\') || path.contains('\0') {
        return Err(format!(
            "package path must be relative with '/' separators: {path}"
        ));
    }
    for segment in path.split('/') {
        validate_path_segment(path, segment)?;
    }
    if path.eq_ignore_ascii_case("manifest.json") {
        return Err("package path uses reserved manifest.json".into());
    }
    Ok(())
}

fn validate_path_segment(path: &str, segment: &str) -> Result<(), String> {
    if segment.is_empty() || segment == "." || segment == ".." {
        return Err(format!(
            "package path contains traversal or an empty component: {path}"
        ));
    }
    if segment.len() > 255 || segment.ends_with('.') || segment.ends_with(' ') {
        return Err(format!("package path has an invalid component: {path}"));
    }
    if is_reserved_device_name(segment) {
        return Err(format!("package path uses a reserved name: {path}"));
    }
    if segment.chars().any(|character| {
        character.is_control() || matches!(character, '<' | '>' | ':' | '"' | '|' | '?' | '*')
    }) {
        return Err(format!(
            "package path contains unsupported characters: {path}"
        ));
    }
    Ok(())
}

fn is_reserved_device_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name).to_ascii_uppercase();
    matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || stem
            .strip_prefix("COM")
            .or_else(|| stem.strip_prefix("LPT"))
            .is_some_and(|suffix| {
                matches!(suffix, "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9")
            })
}

fn validate_case_collisions(files: &BTreeMap<String, String>) -> Result<(), String> {
    let mut file_paths = BTreeSet::new();
    let mut directory_paths: BTreeMap<String, String> = BTreeMap::new();
    for path in files.keys() {
        let folded = path.to_lowercase();
        if !file_paths.insert(folded.clone()) {
            return Err(format!("case-colliding package paths: {path}"));
        }
        if directory_paths.contains_key(&folded) {
            return Err(format!("package path conflicts with a directory: {path}"));
        }
        let components: Vec<&str> = path.split('/').collect();
        let mut prefix = String::new();
        let mut original_prefix = String::new();
        for (index, component) in components.iter().enumerate() {
            if index > 0 {
                prefix.push('/');
                original_prefix.push('/');
            }
            prefix.push_str(&component.to_lowercase());
            original_prefix.push_str(component);
            if index + 1 < components.len() {
                if file_paths.contains(&prefix) {
                    return Err(format!("package path conflicts with a file: {path}"));
                }
                if let Some(existing) = directory_paths.get(&prefix) {
                    if existing != &original_prefix {
                        return Err(format!("case-colliding package directory paths: {path}"));
                    }
                } else {
                    directory_paths.insert(prefix.clone(), original_prefix.clone());
                }
            }
        }
    }
    Ok(())
}

fn is_sha256_hex(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

fn validate_payloads(pkg: &Package) -> Result<(), String> {
    if pkg.files.len() != pkg.manifest.files.len() {
        return Err("package files do not match manifest files".into());
    }
    let mut total = 0usize;
    for (path, bytes) in &pkg.files {
        let Some(expected) = pkg.manifest.files.get(path) else {
            return Err(format!("package file is not declared in manifest: {path}"));
        };
        total = total
            .checked_add(bytes.len())
            .ok_or_else(|| "package size overflow".to_owned())?;
        if total > MAX_TOTAL_BYTES {
            return Err("package expands beyond 32 MiB limit".into());
        }
        if sha256_hex(bytes).as_str() != expected.as_str() {
            return Err(format!("SHA-256 mismatch for package file {path}"));
        }
    }
    for path in pkg.manifest.files.keys() {
        if !pkg.files.contains_key(path) {
            return Err(format!("missing package payload for {path}"));
        }
    }
    Ok(())
}

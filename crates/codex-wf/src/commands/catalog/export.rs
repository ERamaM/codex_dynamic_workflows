use super::{MAX_PACKAGE_BYTES, parse_dependencies, parse_json_arg, read_small_file, write_file};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};
use wf_store::package::{Manifest, Package};

#[derive(Debug)]
pub(super) struct ExportOptions {
    pub namespace: Option<String>,
    pub name: Option<String>,
    pub version: Option<String>,
    pub min_engine: Option<String>,
    pub entry: Option<String>,
    pub args_schema: Option<String>,
    pub capabilities: Vec<String>,
    pub sandbox: Option<String>,
    pub provenance: Option<String>,
    pub dependencies: Vec<String>,
    pub license: Option<String>,
    pub description: Option<String>,
    pub tags: Vec<String>,
    pub example: Option<String>,
}

/// Build and write a canonical deterministic `.wfpkg` from a local source.
/// # Errors
/// Rejects unsafe paths, oversized sources, invalid metadata and encode/verify failures.
pub(super) fn export_package(
    source: &Path,
    output: &Path,
    options: &ExportOptions,
) -> Result<Value, String> {
    let (files, entry) = collect_source(source, options.entry.as_deref())?;
    let entry_bytes = files
        .get(&entry)
        .ok_or_else(|| format!("entry not found in source: {entry}"))?;
    let entry_text = std::str::from_utf8(entry_bytes)
        .map_err(|error| format!("entry is not valid UTF-8: {error}"))?;
    let typescript = is_typescript(&entry);
    let parsed = wf_engine::parse_script_with_hint(entry_text, typescript)
        .map_err(|error| format!("cannot export invalid workflow entry: {error}"))?;
    let actual_sandbox = serde_json::to_value(parsed.meta.sandbox)
        .map_err(|error| error.to_string())?
        .as_str()
        .ok_or("entry sandbox metadata is not a string")?
        .to_owned();
    let actual_schema = parsed.meta.args_schema.clone().unwrap_or(Value::Null);
    let manifest = build_manifest(
        options,
        &entry,
        &files,
        &parsed.meta.name,
        &parsed.meta.description,
        &actual_sandbox,
        &actual_schema,
    )?;
    let package = Package { manifest, files };
    wf_store::package::verify(&package)?;
    let bytes = wf_store::package::encode(&package)?;
    write_file(output, &bytes)?;
    let sha256 = wf_store::package::digest(&bytes);
    Ok(json!({
        "kind": "package",
        "path": output.display().to_string(),
        "sha256": sha256,
        "id": format!("{}/{}", package.manifest.namespace, package.manifest.name),
        "version": package.manifest.version,
        "manifest": package.manifest,
    }))
}

fn build_manifest(
    options: &ExportOptions,
    entry: &str,
    files: &BTreeMap<String, Vec<u8>>,
    parsed_name: &str,
    parsed_description: &str,
    actual_sandbox: &str,
    actual_schema: &Value,
) -> Result<Manifest, String> {
    let name = options.name.as_deref().unwrap_or(parsed_name);
    if name != parsed_name {
        return Err(format!(
            "package name {name} does not match entry meta.name {parsed_name}"
        ));
    }
    let namespace = options.namespace.as_deref().unwrap_or("local");
    validate_identifier(namespace, "namespace")?;
    validate_identifier(name, "name")?;
    let version = options.version.as_deref().unwrap_or("0.1.0");
    semver::Version::parse(version).map_err(|error| format!("invalid version: {error}"))?;
    let min_engine = options
        .min_engine
        .as_deref()
        .unwrap_or(env!("CARGO_PKG_VERSION"));
    semver::Version::parse(min_engine).map_err(|error| format!("invalid minEngine: {error}"))?;
    if let Some(sandbox) = options.sandbox.as_deref()
        && sandbox != actual_sandbox
    {
        return Err(format!(
            "declared sandbox {sandbox} does not match entry meta.sandbox {actual_sandbox}"
        ));
    }
    if !matches!(actual_sandbox, "read-only" | "workspace-write") {
        return Err(format!("unsupported sandbox: {actual_sandbox}"));
    }
    let args_schema = parse_json_arg(options.args_schema.as_deref(), actual_schema.clone())?;
    if &args_schema != actual_schema {
        return Err("declared argsSchema does not match entry meta.argsSchema".into());
    }
    for capability in &options.capabilities {
        if capability.trim().is_empty() || capability.to_ascii_lowercase().contains("danger") {
            return Err("invalid or unsafe capability".into());
        }
    }
    let dependencies = parse_dependencies(&options.dependencies)?;
    let example = parse_json_arg(options.example.as_deref(), Value::Null)?;
    let files = files
        .iter()
        .map(|(path, bytes)| (path.clone(), wf_store::package::digest(bytes)))
        .collect();
    Ok(Manifest {
        manifest_version: 1,
        namespace: namespace.to_owned(),
        name: name.to_owned(),
        version: version.to_owned(),
        min_engine: min_engine.to_owned(),
        entry: entry.to_owned(),
        files,
        args_schema,
        capabilities: options.capabilities.clone(),
        sandbox: actual_sandbox.to_owned(),
        provenance: options.provenance.clone().unwrap_or_else(|| "local".into()),
        dependencies,
        license: options
            .license
            .clone()
            .unwrap_or_else(|| "NOASSERTION".into()),
        description: options
            .description
            .clone()
            .unwrap_or_else(|| parsed_description.to_owned()),
        tags: options.tags.clone(),
        example,
    })
}

fn collect_source(
    source: &Path,
    explicit_entry: Option<&str>,
) -> Result<(BTreeMap<String, Vec<u8>>, String), String> {
    wf_store::refuse_links(source).map_err(|error| error.to_string())?;
    let metadata = fs::symlink_metadata(source)
        .map_err(|error| format!("cannot read source {}: {error}", source.display()))?;
    if wf_core::is_symlink_metadata(&metadata) {
        return Err(format!("source cannot be a link: {}", source.display()));
    }
    if metadata.is_file() {
        return collect_file(source, explicit_entry);
    }
    if !metadata.is_dir() {
        return Err(format!(
            "source must be a file or directory: {}",
            source.display()
        ));
    }
    collect_directory(source, explicit_entry)
}

fn collect_file(
    source: &Path,
    explicit_entry: Option<&str>,
) -> Result<(BTreeMap<String, Vec<u8>>, String), String> {
    let name = source
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or("source file name must be valid Unicode")?;
    validate_relative(name)?;
    let entry = match explicit_entry {
        Some(entry) => {
            validate_relative(entry)?;
            if entry != name {
                return Err(format!(
                    "explicit entry {entry} does not match source file {name}"
                ));
            }
            entry.to_owned()
        }
        None => name.to_owned(),
    };
    let bytes = read_small_file(source)?;
    let mut files = BTreeMap::new();
    files.insert(name.to_owned(), bytes);
    Ok((files, entry))
}

fn collect_directory(
    source: &Path,
    explicit_entry: Option<&str>,
) -> Result<(BTreeMap<String, Vec<u8>>, String), String> {
    let mut files = BTreeMap::new();
    let mut seen = BTreeSet::new();
    let mut total = 0_u64;
    collect_tree(source, "", &mut files, &mut seen, &mut total)?;
    if files.is_empty() {
        return Err("source directory contains no files".into());
    }
    let entry = match explicit_entry {
        Some(entry) => {
            validate_relative(entry)?;
            if !files.contains_key(entry) {
                return Err(format!("explicit entry not found in source: {entry}"));
            }
            entry.to_owned()
        }
        None => default_entry(&files)?,
    };
    Ok((files, entry))
}

fn collect_tree(
    dir: &Path,
    prefix: &str,
    files: &mut BTreeMap<String, Vec<u8>>,
    seen: &mut BTreeSet<String>,
    total: &mut u64,
) -> Result<(), String> {
    wf_store::refuse_links(dir).map_err(|error| error.to_string())?;
    let mut entries = fs::read_dir(dir)
        .map_err(|error| error.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())?;
    entries.sort_by_key(std::fs::DirEntry::file_name);
    for entry in entries {
        let path = entry.path();
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| "source file name must be valid Unicode")?;
        let relative = if prefix.is_empty() {
            name
        } else {
            format!("{prefix}/{name}")
        };
        validate_relative(&relative)?;
        if !seen.insert(relative.to_ascii_lowercase()) {
            return Err(format!("case-insensitive path collision: {relative}"));
        }
        if seen.len() > 512 {
            return Err("package source exceeds 512 entries".into());
        }
        let metadata = fs::symlink_metadata(&path).map_err(|error| error.to_string())?;
        if wf_core::is_symlink_metadata(&metadata) {
            return Err(format!("source cannot contain links: {relative}"));
        }
        if metadata.is_dir() {
            collect_tree(&path, &relative, files, seen, total)?;
        } else if metadata.is_file() {
            let bytes = read_small_file(&path)?;
            *total = total
                .checked_add(bytes.len() as u64)
                .ok_or("source size overflow")?;
            if *total > MAX_PACKAGE_BYTES {
                return Err("package source exceeds 32 MiB".into());
            }
            files.insert(relative, bytes);
        } else {
            return Err(format!("unsupported source file type: {relative}"));
        }
    }
    Ok(())
}

fn default_entry(files: &BTreeMap<String, Vec<u8>>) -> Result<String, String> {
    for candidate in ["workflow.js", "workflow.ts"] {
        if files.contains_key(candidate) {
            return Ok(candidate.to_owned());
        }
    }
    let candidates = files
        .keys()
        .filter(|path| !path.contains('/') && is_script(path))
        .collect::<Vec<_>>();
    match candidates.as_slice() {
        [only] => Ok((*only).clone()),
        _ => Err("source directory requires an explicit --entry".into()),
    }
}

fn is_script(path: &str) -> bool {
    Path::new(path)
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            extension.eq_ignore_ascii_case("js") || extension.eq_ignore_ascii_case("ts")
        })
}

fn is_typescript(entry: &str) -> bool {
    Path::new(entry)
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            extension.eq_ignore_ascii_case("ts") || extension.eq_ignore_ascii_case("tsx")
        })
}

fn validate_identifier(value: &str, field: &str) -> Result<(), String> {
    if value.is_empty()
        || value.len() > 120
        || value.contains("..")
        || !value.chars().all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '-' | '_' | '.')
        })
    {
        return Err(format!(
            "{field} must be portable letters, digits, -, _ or ."
        ));
    }
    let upper = value.to_ascii_uppercase();
    let reserved = matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || upper
            .strip_prefix("COM")
            .or_else(|| upper.strip_prefix("LPT"))
            .is_some_and(|suffix| {
                matches!(suffix, "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9")
            });
    if reserved {
        return Err(format!("{field} cannot be a reserved device name"));
    }
    Ok(())
}

fn validate_relative(relative: &str) -> Result<(), String> {
    if relative.is_empty()
        || relative.starts_with('/')
        || relative.contains('\\')
        || relative.contains(':')
        || relative.contains('\0')
    {
        return Err(format!("unsafe package path: {relative}"));
    }
    for segment in relative.split('/') {
        let lower = segment.to_ascii_lowercase();
        if lower.starts_with('.')
            || matches!(
                lower.as_str(),
                "credentials.json" | "auth.json" | "id_rsa" | "id_ed25519"
            )
            || [".pem", ".key", ".p12", ".pfx"]
                .iter()
                .any(|suffix| lower.ends_with(suffix))
        {
            return Err("refusing to export hidden files or credential material".into());
        }
        if segment.is_empty() || matches!(segment, "." | "..") || segment.ends_with([' ', '.']) {
            return Err(format!("unsafe package path: {relative}"));
        }
        if segment.chars().any(|character| {
            character.is_control() || matches!(character, '<' | '>' | '"' | '|' | '?' | '*')
        }) {
            return Err(format!("unsafe package path: {relative}"));
        }
        let stem = segment.split('.').next().unwrap_or(segment);
        let upper = stem.to_ascii_uppercase();
        let reserved = matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
            || upper
                .strip_prefix("COM")
                .or_else(|| upper.strip_prefix("LPT"))
                .is_some_and(|suffix| {
                    matches!(suffix, "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9")
                });
        if reserved {
            return Err(format!("unsafe reserved package path: {relative}"));
        }
    }
    Ok(())
}

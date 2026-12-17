//! Offline-first workflow catalog CLI, deterministic export and local distribution.
mod distribution;
mod export;
mod remote;
mod validation;

use crate::cli::{CatalogCommand, CatalogExportKind};
use serde_json::{Map, Value};
use std::{
    collections::BTreeMap,
    fs,
    io::Read,
    path::{Path, PathBuf},
};
use wf_store::package::{Manifest, Package};

pub(super) const MAX_PACKAGE_BYTES: u64 = 32 * 1024 * 1024;

/// Execute one catalog command against an explicit state root.
/// # Errors
/// Reports validation, remote policy, checksum, signature, filesystem or store failures.
pub fn execute(root: &Path, command: &CatalogCommand) -> Result<Value, String> {
    match command {
        CatalogCommand::Search {
            query,
            query_text,
            tag,
            origin,
            sandbox,
            cwd,
            json: _,
        } => {
            let query = query.as_deref().or(query_text.as_deref());
            search(
                root,
                query,
                tag,
                origin.as_deref(),
                sandbox.as_deref(),
                cwd.as_deref(),
            )
        }
        CatalogCommand::Export { .. } => execute_export(root, command),
        CatalogCommand::Inspect { .. } => execute_load(root, command, LoadMode::Inspect),
        CatalogCommand::Install { .. } => execute_load(root, command, LoadMode::Install),
        CatalogCommand::Update { .. } => execute_update(root, command),
        CatalogCommand::Rollback { id } => wf_store::catalog::rollback(root, id),
        CatalogCommand::Uninstall { id } => wf_store::catalog::uninstall(root, id),
    }
}

/// Check that an update does not expand sandbox or capabilities or downgrade.
/// # Errors
/// Reports invalid versions, a non-newer version or expanded permissions.
pub fn check_update_compatibility(active: &Manifest, candidate: &Package) -> Result<(), String> {
    let old_version = semver::Version::parse(&active.version)
        .map_err(|error| format!("invalid active version: {error}"))?;
    let new_version = semver::Version::parse(&candidate.manifest.version)
        .map_err(|error| format!("invalid update version: {error}"))?;
    if new_version <= old_version {
        return Err(format!(
            "update version {} must be greater than active version {}",
            candidate.manifest.version, active.version
        ));
    }
    if sandbox_rank(&candidate.manifest.sandbox)? > sandbox_rank(&active.sandbox)? {
        return Err(format!(
            "update would expand sandbox from {} to {}",
            active.sandbox, candidate.manifest.sandbox
        ));
    }
    for capability in &candidate.manifest.capabilities {
        if !active.capabilities.contains(capability) {
            return Err(format!(
                "update cannot expand capabilities with {capability}"
            ));
        }
    }
    Ok(())
}

fn sandbox_rank(sandbox: &str) -> Result<u8, String> {
    match sandbox {
        "read-only" => Ok(0),
        "workspace-write" => Ok(1),
        other => Err(format!("unsupported sandbox permission: {other}")),
    }
}

fn search(
    root: &Path,
    query: Option<&str>,
    tags: &[String],
    origin: Option<&str>,
    sandbox: Option<&str>,
    cwd: Option<&Path>,
) -> Result<Value, String> {
    let cwd = resolve_cwd(cwd)?;
    let mut filter = Map::new();
    if let Some(query) = query.filter(|text| !text.trim().is_empty()) {
        filter.insert("query".into(), Value::String(query.to_owned()));
    }
    if let Some(tag) = tags.first() {
        let value = if tags.len() == 1 {
            Value::String(tag.clone())
        } else {
            Value::Array(tags.iter().cloned().map(Value::String).collect())
        };
        filter.insert("tag".into(), value);
    }
    if let Some(origin) = origin.filter(|text| !text.trim().is_empty()) {
        filter.insert("origin".into(), Value::String(origin.to_owned()));
    }
    if let Some(sandbox) = sandbox.filter(|text| !text.trim().is_empty()) {
        if !matches!(sandbox, "read-only" | "workspace-write") {
            return Err(format!("unsupported sandbox filter: {sandbox}"));
        }
        filter.insert("sandbox".into(), Value::String(sandbox.to_owned()));
    }
    wf_store::discovery::search(root, &cwd, &Value::Object(filter))
}

fn resolve_cwd(cwd: Option<&Path>) -> Result<PathBuf, String> {
    let path = match cwd {
        Some(path) if path.is_absolute() => path.to_path_buf(),
        Some(path) => std::env::current_dir()
            .map_err(|error| error.to_string())?
            .join(path),
        None => std::env::current_dir().map_err(|error| error.to_string())?,
    };
    wf_store::refuse_links(&path).map_err(|error| error.to_string())?;
    let canonical = path.canonicalize().map_err(|error| error.to_string())?;
    if !canonical.is_dir() {
        return Err("catalog search cwd must be a directory".into());
    }
    Ok(canonical)
}

fn execute_export(root: &Path, command: &CatalogCommand) -> Result<Value, String> {
    let CatalogCommand::Export {
        source,
        kind,
        output,
        namespace,
        name,
        version,
        min_engine,
        entry,
        args_schema,
        capability,
        sandbox,
        provenance,
        dependency,
        license,
        description,
        tag,
        example,
        origin,
        codex_home,
        state_root,
    } = command
    else {
        return Err("catalog export command expected".into());
    };
    let source = source.first();
    match kind {
        CatalogExportKind::Package => export::export_package(
            source.ok_or("catalog export requires a workflow source")?,
            output,
            &export::ExportOptions {
                namespace: namespace.clone(),
                name: name.clone(),
                version: version.clone(),
                min_engine: min_engine.clone(),
                entry: entry.clone(),
                args_schema: args_schema.clone(),
                capabilities: capability.clone(),
                sandbox: sandbox.clone(),
                provenance: provenance.clone(),
                dependencies: dependency.clone(),
                license: license.clone(),
                description: description.clone(),
                tags: tag.clone(),
                example: example.clone(),
            },
        ),
        CatalogExportKind::Plugin => {
            distribution::export_plugin(root, output, codex_home.as_deref(), state_root.as_deref())
        }
        CatalogExportKind::Platform => distribution::export_platform(
            root,
            output,
            codex_home.as_deref(),
            state_root.as_deref(),
        ),
        CatalogExportKind::Index => distribution::export_index(
            source.ok_or("catalog index export requires a source directory")?,
            output,
            origin.as_deref().unwrap_or("local"),
        ),
    }
}

#[derive(Clone, Copy)]
enum LoadMode {
    Inspect,
    Install,
}

fn execute_load(root: &Path, command: &CatalogCommand, mode: LoadMode) -> Result<Value, String> {
    let options = LoadOptions::from_command(command)?;
    let loaded = load_package(&options, !matches!(mode, LoadMode::Inspect))?;
    let validation = validation::validate_entry(&loaded.package)?;
    let mut value = match mode {
        LoadMode::Inspect => wf_store::catalog::inspect(root, &loaded.package)?,
        LoadMode::Install => {
            wf_store::catalog::install(root, &loaded.package, &loaded.expected_sha256)?
        }
    };
    attach(&mut value, "sha256", Value::String(loaded.expected_sha256));
    attach(&mut value, "entryValidation", validation);
    Ok(value)
}

fn execute_update(root: &Path, command: &CatalogCommand) -> Result<Value, String> {
    let options = LoadOptions::from_command(command)?;
    let loaded = load_package(&options, true)?;
    let validation = validation::validate_entry(&loaded.package)?;
    let id = format!(
        "{}/{}",
        loaded.package.manifest.namespace, loaded.package.manifest.name
    );
    let active = wf_store::catalog::active(root)?;
    let previous = active
        .into_iter()
        .find(|(manifest, _)| format!("{}/{}", manifest.namespace, manifest.name) == id)
        .map(|(manifest, _)| manifest)
        .ok_or_else(|| format!("workflow {id} is not active; use catalog install"))?;
    check_update_compatibility(&previous, &loaded.package)?;
    let mut value = wf_store::catalog::install(root, &loaded.package, &loaded.expected_sha256)?;
    attach(&mut value, "sha256", Value::String(loaded.expected_sha256));
    attach(&mut value, "entryValidation", validation);
    attach(
        &mut value,
        "previousVersion",
        Value::String(previous.version),
    );
    Ok(value)
}

fn attach(value: &mut Value, key: &str, field: Value) {
    if let Value::Object(object) = value {
        object.insert(key.into(), field);
    }
}

struct LoadOptions {
    source: String,
    sha256: Option<String>,
    remote: bool,
    key_hex: Option<String>,
    signature_hex: Option<String>,
    allow_host: Vec<String>,
}

impl LoadOptions {
    fn from_command(command: &CatalogCommand) -> Result<Self, String> {
        let (source, sha256, remote, key_hex, signature_hex, allow_host) = match command {
            CatalogCommand::Inspect {
                source,
                sha256,
                remote,
                key_hex,
                signature_hex,
                allow_host,
                json: _,
            }
            | CatalogCommand::Install {
                source,
                sha256,
                remote,
                key_hex,
                signature_hex,
                allow_host,
                json: _,
            }
            | CatalogCommand::Update {
                source,
                sha256,
                remote,
                key_hex,
                signature_hex,
                allow_host,
                json: _,
            } => (source, sha256, *remote, key_hex, signature_hex, allow_host),
            _ => return Err("catalog load command expected".into()),
        };
        if source.len() != 1 {
            return Err("provide exactly one package source".into());
        }
        Ok(Self {
            source: source[0].clone(),
            sha256: sha256.clone(),
            remote,
            key_hex: key_hex.clone(),
            signature_hex: signature_hex.clone(),
            allow_host: allow_host.clone(),
        })
    }
}

struct Loaded {
    package: Package,
    expected_sha256: String,
}

fn load_package(options: &LoadOptions, require_external_sha: bool) -> Result<Loaded, String> {
    if options.source.contains("://") {
        return load_remote(options);
    }
    let path = PathBuf::from(&options.source);
    wf_store::refuse_links(&path).map_err(|e| e.to_string())?;
    let bytes = if path.is_dir() {
        wf_store::package::encode(&wf_store::package::read(&path)?)?
    } else {
        read_local(&path)?
    };
    let computed = wf_store::package::digest(&bytes);
    let expected = match options.sha256.as_deref() {
        Some(value) => normalize_sha256(value)?,
        None if require_external_sha => {
            return Err("package installation requires an external --sha256".into());
        }
        None => computed.clone(),
    };
    if !expected.eq_ignore_ascii_case(&computed) {
        return Err(format!(
            "sha256 checksum mismatch: expected {expected}, got {computed}"
        ));
    }
    if options.key_hex.is_some() || options.signature_hex.is_some() {
        let key = options
            .key_hex
            .as_deref()
            .ok_or("local signature verification requires --key-hex")?;
        let signature = options
            .signature_hex
            .as_deref()
            .ok_or("local signature verification requires --signature-hex")?;
        wf_store::package::verify_signature(&bytes, key, signature)
            .map_err(|error| format!("signature verification failed: {error}"))?;
    }
    decode_loaded(&bytes, expected)
}

fn load_remote(options: &LoadOptions) -> Result<Loaded, String> {
    if !options.remote {
        return Err(
            "remote package fetch requires explicit --remote opt-in and an allowlisted https origin"
                .into(),
        );
    }
    let expected = options
        .sha256
        .as_deref()
        .ok_or("remote package fetch requires an external --sha256")?;
    let expected = normalize_sha256(expected)?;
    let key = options
        .key_hex
        .as_deref()
        .filter(|value| !value.trim().is_empty())
        .ok_or("remote package requires an ed25519 --key-hex")?;
    let signature = options
        .signature_hex
        .as_deref()
        .filter(|value| !value.trim().is_empty())
        .ok_or("remote package requires an ed25519 --signature-hex")?;
    let bytes = remote::fetch_verified(
        &options.source,
        &expected,
        key,
        signature,
        &options.allow_host,
    )?;
    decode_loaded(&bytes, expected)
}

fn decode_loaded(bytes: &[u8], expected_sha256: String) -> Result<Loaded, String> {
    let package = wf_store::package::decode(bytes)?;
    wf_store::package::verify(&package)?;
    Ok(Loaded {
        package,
        expected_sha256,
    })
}

fn normalize_sha256(raw: &str) -> Result<String, String> {
    let value = raw.trim();
    if value.len() != 64 || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("sha256 must be exactly 64 hexadecimal characters".into());
    }
    Ok(value.to_ascii_lowercase())
}

fn read_local(path: &Path) -> Result<Vec<u8>, String> {
    wf_store::refuse_links(path).map_err(|error| error.to_string())?;
    let metadata = fs::symlink_metadata(path)
        .map_err(|error| format!("cannot read package {}: {error}", path.display()))?;
    if !metadata.is_file() || wf_core::is_symlink_metadata(&metadata) {
        return Err(format!(
            "package source must be a regular non-linked file: {}",
            path.display()
        ));
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .map_err(|error| error.to_string())?
        .take(MAX_PACKAGE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    if bytes.len() as u64 > MAX_PACKAGE_BYTES {
        return Err("package exceeds 32 MiB".into());
    }
    Ok(bytes)
}

/// Atomically write an explicit export output without following links.
/// # Errors
/// Reports linked outputs, invalid parents or filesystem failures.
pub(super) fn write_file(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let target = absolutize(path)?;
    wf_store::refuse_links(&target).map_err(|error| error.to_string())?;
    let parent = target
        .parent()
        .ok_or("output file has no parent directory")?;
    if !parent.exists() {
        fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    wf_store::refuse_links(&target).map_err(|error| error.to_string())?;
    crate::commands::install::atomic(parent, &target, bytes)
}

/// Resolve a path against the current directory when it is relative.
/// # Errors
/// Reports failure to read the current directory.
pub(super) fn absolutize(path: &Path) -> Result<PathBuf, String> {
    if path.is_absolute() {
        Ok(path.to_path_buf())
    } else {
        Ok(std::env::current_dir()
            .map_err(|error| error.to_string())?
            .join(path))
    }
}

/// Parse inline JSON or `@FILE` JSON with an explicit default.
/// # Errors
/// Reports unreadable files or invalid JSON.
pub(super) fn parse_json_arg(raw: Option<&str>, default: Value) -> Result<Value, String> {
    let Some(raw) = raw else {
        return Ok(default);
    };
    if let Some(file) = raw.strip_prefix('@') {
        let path = Path::new(file);
        let bytes = read_small_file(path)?;
        serde_json::from_slice(&bytes)
            .map_err(|error| format!("invalid JSON in {}: {error}", path.display()))
    } else {
        serde_json::from_str(raw).map_err(|error| format!("invalid JSON value: {error}"))
    }
}

/// Read a bounded regular non-linked file.
/// # Errors
/// Reports linked, missing, non-regular, oversized or unreadable files.
pub(super) fn read_small_file(path: &Path) -> Result<Vec<u8>, String> {
    read_local(path)
}

/// Parse exact `namespace/name=version` dependency declarations.
/// # Errors
/// Reports malformed ids, non-semver versions or duplicate dependencies.
pub(super) fn parse_dependencies(items: &[String]) -> Result<BTreeMap<String, String>, String> {
    let mut values = BTreeMap::new();
    for item in items {
        let (id, version) = item
            .split_once('=')
            .or_else(|| item.rsplit_once('@'))
            .ok_or_else(|| format!("dependency must be namespace/name=version: {item}"))?;
        let mut parts = id.split('/');
        let (Some(namespace), Some(name), None) = (parts.next(), parts.next(), parts.next()) else {
            return Err(format!("dependency id must be namespace/name: {id}"));
        };
        if namespace.is_empty() || name.is_empty() {
            return Err(format!("dependency id must be namespace/name: {id}"));
        }
        semver::Version::parse(version)
            .map_err(|error| format!("dependency {id} must pin an exact semver: {error}"))?;
        if values.insert(id.to_owned(), version.to_owned()).is_some() {
            return Err(format!("duplicate dependency: {id}"));
        }
    }
    Ok(values)
}

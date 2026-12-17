use super::{absolutize, write_file};
use crate::commands::install::{self, ENV_VARS, InstallPaths, PLUGIN_MANIFEST, PLUGIN_MCP, SKILLS};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Read,
    path::Path,
};

const MAX_BINARY_BYTES: u64 = 512 * 1024 * 1024;
const MAX_INDEX_FILES: usize = 512;

/// Export an M15-compatible local plugin directory without touching any home.
/// # Errors
/// Reports invalid output locations, embedded metadata rendering or filesystem failures.
pub(super) fn export_plugin(
    root: &Path,
    output: &Path,
    codex_home: Option<&Path>,
    state_root: Option<&Path>,
) -> Result<Value, String> {
    let _paths = resolve_paths(root, codex_home, state_root)?;
    let files = plugin_files()?;
    let hashes = write_plugin_files(output, &files)?;
    Ok(json!({
        "kind": "plugin",
        "path": output.display().to_string(),
        "version": env!("CARGO_PKG_VERSION"),
        "sha256": tree_digest(&hashes),
        "files": hashes,
    }))
}

/// Export an M15 plugin plus the native binary and a platform manifest.
/// # Errors
/// Reports missing binary, link/traversal violations, size limits or filesystem failures.
pub(super) fn export_platform(
    root: &Path,
    output: &Path,
    codex_home: Option<&Path>,
    state_root: Option<&Path>,
) -> Result<Value, String> {
    let paths = resolve_paths(root, codex_home, state_root)?;
    let files = plugin_files()?;
    let binary_name = if cfg!(windows) {
        "codex-wf.exe"
    } else {
        "codex-wf"
    };
    let binary_relative = format!("bin/{binary_name}");
    let binary = read_binary(&paths.executable)?;
    let binary_sha = wf_store::package::digest(&binary);
    let mut hashes = files
        .iter()
        .map(|(relative, bytes)| (relative.clone(), wf_store::package::digest(bytes)))
        .collect::<BTreeMap<_, _>>();
    hashes.insert(binary_relative.clone(), binary_sha.clone());
    let platform = format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH);
    let platform_manifest = pretty_json(&json!({
        "manifestVersion": 1,
        "name": "codex-wf",
        "version": env!("CARGO_PKG_VERSION"),
        "platform": platform,
        "binary": binary_relative,
        "binarySha256": binary_sha,
        "files": hashes,
    }))?;
    let output_root = absolutize(output)?;
    install::safe_dir(&output_root, &output_root)?;
    let mut report_hashes = write_plugin_files(output, &files)?;
    install::atomic(&output_root, &output_root.join(&binary_relative), &binary)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(
            output_root.join(&binary_relative),
            fs::Permissions::from_mode(0o755),
        )
        .map_err(|error| error.to_string())?;
    }
    report_hashes.insert(binary_relative.clone(), binary_sha.clone());
    install::atomic(
        &output_root,
        &output_root.join("platform.json"),
        &platform_manifest,
    )?;
    report_hashes.insert(
        "platform.json".into(),
        wf_store::package::digest(&platform_manifest),
    );
    Ok(json!({
        "kind": "platform",
        "path": output.display().to_string(),
        "platform": platform,
        "version": env!("CARGO_PKG_VERSION"),
        "binary": binary_relative,
        "binarySha256": binary_sha,
        "sha256": tree_digest(&report_hashes),
        "files": report_hashes,
    }))
}

/// Write a reproducible local index of packages, plugins and platform bundles.
/// # Errors
/// Reports unsafe source paths, invalid artifacts, size limits or filesystem failures.
pub(super) fn export_index(source: &Path, output: &Path, origin: &str) -> Result<Value, String> {
    let source = absolutize(source)?;
    wf_store::refuse_links(&source).map_err(|error| error.to_string())?;
    let metadata = fs::symlink_metadata(&source)
        .map_err(|error| format!("cannot read index source {}: {error}", source.display()))?;
    let mut entries = BTreeMap::new();
    if metadata.is_file() {
        collect_index_file(&source, "", origin, &mut entries)?;
    } else if metadata.is_dir() {
        collect_index_dir(&source, "", origin, &mut entries)?;
    } else {
        return Err("index source must be a file or directory".into());
    }
    let index = json!({
        "indexVersion": 1,
        "origin": origin,
        "entries": entries.into_values().collect::<Vec<_>>(),
    });
    let mut bytes = serde_json::to_vec_pretty(&index).map_err(|error| error.to_string())?;
    bytes.push(b'\n');
    let is_json = output
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("json"));
    let output_file = if is_json {
        output.to_path_buf()
    } else {
        output.join("index.json")
    };
    write_file(&output_file, &bytes)?;
    Ok(json!({
        "kind": "index",
        "path": output_file.display().to_string(),
        "sha256": wf_store::package::digest(&bytes),
        "index": index,
    }))
}

fn resolve_paths(
    root: &Path,
    codex_home: Option<&Path>,
    state_root: Option<&Path>,
) -> Result<InstallPaths, String> {
    let executable = std::env::current_exe().map_err(|error| error.to_string())?;
    if let (Some(codex_home), Some(state_root)) = (codex_home, state_root) {
        return Ok(InstallPaths {
            codex_home: absolutize(codex_home)?,
            state_root: absolutize(state_root)?,
            executable,
        });
    }
    let mut paths = InstallPaths::current(root.to_path_buf())?;
    if let Some(codex_home) = codex_home {
        paths.codex_home = absolutize(codex_home)?;
    }
    if let Some(state_root) = state_root {
        paths.state_root = absolutize(state_root)?;
    }
    paths.executable = executable;
    Ok(paths)
}

fn plugin_files() -> Result<Vec<(String, Vec<u8>)>, String> {
    let manifest = pretty_json(&json!({
        "name": "codex-wf",
        "version": env!("CARGO_PKG_VERSION"),
        "description": "Dynamic JavaScript workflows for Codex",
        "skills": "./skills/",
        "mcpServers": "./.mcp.json"
    }))?;
    let env_vars: Vec<&str> = ENV_VARS.to_vec();
    let mcp = pretty_json(&json!({
        "mcpServers": {
            "codex-wf": {
                "command": "codex-wf",
                "args": ["mcp"],
                "env_vars": env_vars
            }
        }
    }))?;
    let mut files = vec![
        (PLUGIN_MANIFEST.to_owned(), manifest),
        (PLUGIN_MCP.to_owned(), mcp),
    ];
    for &(relative, contents) in SKILLS {
        files.push((relative.to_owned(), contents.as_bytes().to_vec()));
    }
    Ok(files)
}

fn pretty_json(value: &Value) -> Result<Vec<u8>, String> {
    let mut bytes = serde_json::to_vec_pretty(value).map_err(|error| error.to_string())?;
    bytes.push(b'\n');
    Ok(bytes)
}

fn write_plugin_files(
    output: &Path,
    files: &[(String, Vec<u8>)],
) -> Result<BTreeMap<String, String>, String> {
    let output_root = absolutize(output)?;
    install::safe_dir(&output_root, &output_root)?;
    let mut hashes = BTreeMap::new();
    for (relative, bytes) in files {
        if !install::allowed_plugin_relative(relative) {
            return Err(format!("non-owned plugin asset path: {relative}"));
        }
        install::atomic(&output_root, &output_root.join(relative), bytes)?;
        hashes.insert(relative.clone(), wf_store::package::digest(bytes));
    }
    Ok(hashes)
}

fn read_binary(path: &Path) -> Result<Vec<u8>, String> {
    wf_store::refuse_links(path).map_err(|error| error.to_string())?;
    let metadata = fs::symlink_metadata(path)
        .map_err(|error| format!("cannot read binary {}: {error}", path.display()))?;
    if !metadata.is_file() || wf_core::is_symlink_metadata(&metadata) {
        return Err("native binary must be a regular non-linked file".into());
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .map_err(|error| error.to_string())?
        .take(MAX_BINARY_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    if bytes.len() as u64 > MAX_BINARY_BYTES {
        return Err("native binary exceeds 512 MiB".into());
    }
    Ok(bytes)
}

fn tree_digest(files: &BTreeMap<String, String>) -> String {
    let mut canonical = Vec::new();
    for (relative, hash) in files {
        canonical.extend_from_slice(relative.as_bytes());
        canonical.push(0);
        canonical.extend_from_slice(hash.as_bytes());
        canonical.push(b'\n');
    }
    wf_store::package::digest(&canonical)
}

fn collect_index_dir(
    dir: &Path,
    prefix: &str,
    origin: &str,
    entries: &mut BTreeMap<String, Value>,
) -> Result<(), String> {
    wf_store::refuse_links(dir).map_err(|error| error.to_string())?;
    if has_regular_file(&dir.join("platform.json"))? {
        let entry = platform_index_entry(dir, prefix, origin)?;
        let key = format!(
            "platform:{}:{}",
            entry["id"].as_str().unwrap_or("unknown"),
            prefix
        );
        entries.insert(key, entry);
        return Ok(());
    }
    if has_regular_file(&dir.join(PLUGIN_MANIFEST))? {
        let entry = plugin_index_entry(dir, prefix, origin)?;
        let key = format!(
            "plugin:{}:{}",
            entry["id"].as_str().unwrap_or("unknown"),
            prefix
        );
        entries.insert(key, entry);
        return Ok(());
    }
    let mut children = fs::read_dir(dir)
        .map_err(|error| error.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())?;
    children.sort_by_key(std::fs::DirEntry::file_name);
    for child in children {
        let name = child
            .file_name()
            .into_string()
            .map_err(|_| "index source name must be valid Unicode")?;
        let relative = if prefix.is_empty() {
            name
        } else {
            format!("{prefix}/{name}")
        };
        let metadata = fs::symlink_metadata(child.path()).map_err(|error| error.to_string())?;
        if wf_core::is_symlink_metadata(&metadata) {
            return Err(format!("index source cannot contain links: {relative}"));
        }
        if metadata.is_dir() {
            collect_index_dir(&child.path(), &relative, origin, entries)?;
        } else if metadata.is_file() {
            collect_index_file(&child.path(), &relative, origin, entries)?;
        }
    }
    Ok(())
}

fn collect_index_file(
    path: &Path,
    relative: &str,
    origin: &str,
    entries: &mut BTreeMap<String, Value>,
) -> Result<(), String> {
    if path
        .extension()
        .and_then(|extension| extension.to_str())
        .is_none_or(|extension| !extension.eq_ignore_ascii_case("wfpkg"))
    {
        return Ok(());
    }
    let bytes = super::read_small_file(path)?;
    let package = wf_store::package::decode(&bytes)?;
    wf_store::package::verify(&package)?;
    let manifest = &package.manifest;
    let id = format!("{}/{}", manifest.namespace, manifest.name);
    let file = if relative.is_empty() {
        path.file_name()
            .and_then(|name| name.to_str())
            .ok_or("package file name must be valid Unicode")?
            .to_owned()
    } else {
        relative.to_owned()
    };
    let entry = json!({
        "kind": "workflow",
        "id": id,
        "namespace": manifest.namespace,
        "name": manifest.name,
        "version": manifest.version,
        "file": file,
        "entry": manifest.entry,
        "sha256": wf_store::package::digest(&bytes),
        "origin": origin,
        "provenance": manifest.provenance,
        "minEngine": manifest.min_engine,
        "sandbox": manifest.sandbox,
        "capabilities": manifest.capabilities,
        "dependencies": manifest.dependencies,
        "description": manifest.description,
        "tags": manifest.tags,
        "license": manifest.license,
    });
    entries.insert(
        format!("workflow:{id}:{}:{}", manifest.version, file),
        entry,
    );
    Ok(())
}

fn has_regular_file(path: &Path) -> Result<bool, String> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if wf_core::is_symlink_metadata(&metadata) => Err(format!(
            "index source cannot contain links: {}",
            path.display()
        )),
        Ok(metadata) => Ok(metadata.is_file()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error.to_string()),
    }
}

fn read_index_file(path: &Path) -> Result<Vec<u8>, String> {
    if !has_regular_file(path)? {
        return Err(format!(
            "index artifact is missing or not a file: {}",
            path.display()
        ));
    }
    wf_store::refuse_links(path).map_err(|error| error.to_string())?;
    fs::read(path).map_err(|error| error.to_string())
}

fn plugin_index_entry(dir: &Path, prefix: &str, origin: &str) -> Result<Value, String> {
    let manifest_bytes = read_index_file(&dir.join(PLUGIN_MANIFEST))?;
    let manifest: Value =
        serde_json::from_slice(&manifest_bytes).map_err(|error| error.to_string())?;
    let version = manifest["version"].as_str().unwrap_or("0.1.0");
    let files = hash_tree(dir, "")?;
    Ok(json!({
        "kind": "plugin",
        "id": format!("codex-wf-plugin-{version}"),
        "name": "codex-wf",
        "version": version,
        "path": prefix,
        "sha256": tree_digest(&files),
        "files": files,
        "origin": origin,
    }))
}

fn platform_index_entry(dir: &Path, prefix: &str, origin: &str) -> Result<Value, String> {
    let manifest_bytes = read_index_file(&dir.join("platform.json"))?;
    let manifest: Value =
        serde_json::from_slice(&manifest_bytes).map_err(|error| error.to_string())?;
    let version = manifest["version"].as_str().unwrap_or("0.1.0");
    let platform = manifest["platform"].as_str().unwrap_or("unknown");
    let binary = manifest["binary"]
        .as_str()
        .ok_or("platform manifest is missing binary")?;
    validate_index_relative(binary)?;
    let binary_bytes = read_index_file(&dir.join(binary))?;
    let binary_sha = wf_store::package::digest(&binary_bytes);
    if manifest["binarySha256"].as_str() != Some(binary_sha.as_str()) {
        return Err(format!("platform binary hash mismatch in {prefix}"));
    }
    let files = hash_tree(dir, "")?;
    Ok(json!({
        "kind": "platform",
        "id": format!("codex-wf-{version}-{platform}"),
        "name": "codex-wf",
        "version": version,
        "platform": platform,
        "path": prefix,
        "binary": binary,
        "binarySha256": binary_sha,
        "sha256": tree_digest(&files),
        "files": files,
        "origin": origin,
    }))
}

fn hash_tree(dir: &Path, prefix: &str) -> Result<BTreeMap<String, String>, String> {
    let mut hashes = BTreeMap::new();
    let mut seen = BTreeSet::new();
    hash_tree_into(dir, prefix, &mut hashes, &mut seen)?;
    Ok(hashes)
}

fn hash_tree_into(
    dir: &Path,
    prefix: &str,
    hashes: &mut BTreeMap<String, String>,
    seen: &mut BTreeSet<String>,
) -> Result<(), String> {
    let mut children = fs::read_dir(dir)
        .map_err(|error| error.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())?;
    children.sort_by_key(std::fs::DirEntry::file_name);
    for child in children {
        let name = child
            .file_name()
            .into_string()
            .map_err(|_| "artifact name must be valid Unicode")?;
        let relative = if prefix.is_empty() {
            name
        } else {
            format!("{prefix}/{name}")
        };
        validate_index_relative(&relative)?;
        if hashes.len() >= MAX_INDEX_FILES || !seen.insert(relative.to_ascii_lowercase()) {
            return Err(format!("artifact exceeds limits or collides: {relative}"));
        }
        let metadata = fs::symlink_metadata(child.path()).map_err(|error| error.to_string())?;
        if wf_core::is_symlink_metadata(&metadata) {
            return Err(format!("artifact cannot contain links: {relative}"));
        }
        if metadata.is_dir() {
            hash_tree_into(&child.path(), &relative, hashes, seen)?;
        } else if metadata.is_file() {
            let bytes = fs::read(child.path()).map_err(|error| error.to_string())?;
            hashes.insert(relative, wf_store::package::digest(&bytes));
        }
    }
    Ok(())
}

fn validate_index_relative(relative: &str) -> Result<(), String> {
    if relative.is_empty()
        || relative.starts_with('/')
        || relative.contains('\\')
        || relative.contains(':')
        || relative
            .split('/')
            .any(|segment| segment.is_empty() || matches!(segment, "." | ".."))
    {
        return Err(format!("unsafe artifact path: {relative}"));
    }
    Ok(())
}

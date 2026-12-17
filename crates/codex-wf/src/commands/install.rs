use crate::{
    commands::digest,
    embedded::{
        CODE_REVIEW_POLICY, CODE_REVIEW_SKILL, LOOP_SKILL, MONITOR_SKILL, ULTRACODE_POLICY,
        ULTRACODE_SKILL, WORKFLOW_API, WORKFLOW_SKILL,
    },
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    io::Write,
    path::{Path, PathBuf},
};
use toml_edit::{DocumentMut, Item, Table, value};
use wf_core::{BackendRequest, HostAdminBackend};
mod binary;
mod plugin;
pub(super) use plugin::{
    PLUGIN_MANIFEST, PLUGIN_MCP, is_allowed_relative as allowed_plugin_relative,
};

pub(super) const SKILLS: &[(&str, &str)] = &[
    ("skills/workflow/SKILL.md", WORKFLOW_SKILL),
    ("skills/workflow/references/api.md", WORKFLOW_API),
    ("skills/monitor/SKILL.md", MONITOR_SKILL),
    ("skills/loop/SKILL.md", LOOP_SKILL),
    ("skills/code-review/SKILL.md", CODE_REVIEW_SKILL),
    ("skills/code-review/agents/openai.yaml", CODE_REVIEW_POLICY),
    ("skills/ultracode/SKILL.md", ULTRACODE_SKILL),
    ("skills/ultracode/agents/openai.yaml", ULTRACODE_POLICY),
];
pub(super) const ENV_VARS: &[&str] = &[
    "WT_SESSION",
    "WSL_DISTRO_NAME",
    "TMUX",
    "TMUX_PANE",
    "WEZTERM_PANE",
    "KITTY_WINDOW_ID",
    "KITTY_LISTEN_ON",
    "ZELLIJ",
    "TERM_PROGRAM",
    "VSCODE_PID",
    "CODEX_WF_CODEX",
    // The MCP server selects watch tools only for a matching live host.
    "CODEX_WF_SESSION_HOST",
];
#[derive(Debug, Clone)]
pub struct InstallPaths {
    pub codex_home: PathBuf,
    pub state_root: PathBuf,
    pub executable: PathBuf,
}
impl InstallPaths {
    #[must_use]
    pub fn installed_binary(&self) -> PathBuf {
        self.state_root.join("bin").join(if cfg!(windows) {
            "codex-wf.exe"
        } else {
            "codex-wf"
        })
    }
    /// # Errors
    /// Reports missing home or unavailable executable/current directory.
    pub fn current(state_root: PathBuf) -> Result<Self, String> {
        let home = std::env::var_os("CODEX_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                if cfg!(windows) {
                    std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))
                } else {
                    std::env::var_os("HOME")
                }
                .map(|h| PathBuf::from(h).join(".codex"))
            })
            .ok_or("CODEX_HOME or user home is required")?;
        let codex_home = if home.is_absolute() {
            home
        } else {
            std::env::current_dir()
                .map_err(|e| e.to_string())?
                .join(home)
        };
        Ok(Self {
            codex_home,
            state_root,
            executable: std::env::current_exe().map_err(|e| e.to_string())?,
        })
    }
}
#[derive(Debug, Default, Serialize)]
pub struct InstallReport {
    pub changed: bool,
    pub backup: Option<PathBuf>,
    pub warnings: Vec<String>,
    pub binary: Option<PathBuf>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plugin: Option<PathBuf>,
}
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum InstallMode {
    #[default]
    Direct,
    Plugin,
}
#[derive(Debug, Serialize, Deserialize)]
pub(super) struct Manifest {
    pub home: PathBuf,
    pub executable: PathBuf,
    pub server: String,
    pub files: BTreeMap<String, String>,
    pub config_existed: bool,
    #[serde(default)]
    pub binary_hash: Option<String>,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub mode: InstallMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugin: Option<PathBuf>,
    #[serde(default)]
    pub plugin_files: BTreeMap<String, String>,
}
const PREVIOUS_SERVER_RELOAD: &str = "Existing codex-wf MCP server detected; restart or reload Codex to reconnect the updated registration. Running processes were not terminated.";
fn warn_previous_server(report: &mut InstallReport, previous: bool) {
    if previous {
        report.warnings.push(PREVIOUS_SERVER_RELOAD.into());
    }
}
pub(super) use wf_core::is_symlink_metadata as linked;
pub(super) fn safe_dir(root: &Path, path: &Path) -> Result<(), String> {
    reject_links(root, path)?;
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() && !linked(&meta) => Ok(()),
        Ok(_) => Err(format!(
            "refusing linked or non-directory path: {}",
            path.display()
        )),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            if let Some(parent) = path.parent() {
                if path == root {
                    fs::create_dir_all(parent).map_err(|error| error.to_string())?;
                } else {
                    safe_dir(root, parent)?;
                }
            }
            let builder = fs::DirBuilder::new();
            #[cfg(unix)]
            let builder = {
                use std::os::unix::fs::DirBuilderExt;
                let mut builder = builder;
                builder.mode(0o700);
                builder
            };
            match builder.create(path) {
                Ok(()) => Ok(()),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                    let meta = fs::symlink_metadata(path).map_err(|error| error.to_string())?;
                    if meta.is_dir() && !linked(&meta) {
                        Ok(())
                    } else {
                        Err(format!(
                            "refusing linked or non-directory path: {}",
                            path.display()
                        ))
                    }
                }
                Err(error) => Err(error.to_string()),
            }
        }
        Err(e) => Err(e.to_string()),
    }
}
pub(super) fn read_file(root: &Path, path: &Path) -> Result<Option<Vec<u8>>, String> {
    reject_links(root, path)?;
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() && !linked(&meta) => {
            fs::read(path).map(Some).map_err(|e| e.to_string())
        }
        Ok(_) => Err(format!(
            "refusing linked or non-file path: {}",
            path.display()
        )),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.to_string()),
    }
}
fn reject_links(root: &Path, path: &Path) -> Result<(), String> {
    let suffix = path
        .strip_prefix(root)
        .map_err(|_| "installation path escaped its root")?;
    if !root.is_absolute()
        || suffix
            .components()
            .any(|part| !matches!(part, std::path::Component::Normal(_)))
    {
        return Err("installation path must be absolute and contained in its root".into());
    }
    for ancestor in path
        .ancestors()
        .take_while(|candidate| candidate.starts_with(root))
    {
        match fs::symlink_metadata(ancestor) {
            Ok(meta) if linked(&meta) => {
                return Err(format!(
                    "linked installation path is not allowed: {}",
                    ancestor.display()
                ));
            }
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.to_string()),
            _ => {}
        }
    }
    Ok(())
}
pub(super) fn atomic(root: &Path, path: &Path, bytes: &[u8]) -> Result<(), String> {
    let parent = path.parent().ok_or("file has no parent")?;
    safe_dir(root, parent)?;
    read_file(root, path)?;
    let mut temp = tempfile::NamedTempFile::new_in(parent).map_err(|e| e.to_string())?;
    temp.write_all(bytes).map_err(|e| e.to_string())?;
    temp.as_file().sync_all().map_err(|e| e.to_string())?;
    temp.persist(path).map_err(|e| e.to_string())?;
    Ok(())
}
pub(super) fn lock(paths: &InstallPaths) -> Result<fs::File, String> {
    safe_dir(&paths.state_root, &paths.state_root)?;
    let path = paths.state_root.join("install.lock");
    read_file(&paths.state_root, &path)?;
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
        .map_err(|e| e.to_string())?;
    file.try_lock()
        .map_err(|e| format!("another installation operation is active: {e}"))?;
    Ok(file)
}
fn read_manifest(paths: &InstallPaths, name: &str) -> Result<Option<Manifest>, String> {
    read_file(&paths.state_root, &paths.state_root.join(name))?
        .map(|bytes| serde_json::from_slice(&bytes).map_err(|e| e.to_string()))
        .transpose()
}
pub(super) fn manifest(paths: &InstallPaths) -> Result<Option<Manifest>, String> {
    read_manifest(paths, "install.json")
}

pub(super) fn pending_manifest(paths: &InstallPaths) -> Result<Option<Manifest>, String> {
    read_manifest(paths, "install.pending.json")
}

pub(super) fn same_server(saved: &str, current: &Item) -> bool {
    fn semantic(value: &str) -> Option<serde_json::Value> {
        if value.trim_start().starts_with('{') {
            return toml_edit::de::from_str::<serde_json::Value>(&format!("server = {value}"))
                .ok()?
                .get("server")
                .cloned();
        }
        toml_edit::de::from_str(value).ok()
    }
    let current = if saved.trim_start().starts_with('{') {
        let Ok(value) = current.clone().into_value() else {
            return false;
        };
        value.to_string()
    } else {
        current.to_string()
    };
    semantic(saved).is_some_and(|saved| semantic(&current).as_ref() == Some(&saved))
}

pub(super) fn owned_server(paths: &InstallPaths, manifest: &Manifest, item: &Item) -> bool {
    if !same_server(&manifest.server, item) {
        return false;
    }
    let Ok(serialized) = item.clone().into_value() else {
        return false;
    };
    Item::Value(serialized)
        .as_table_like()
        .and_then(|server| server.get("env"))
        .and_then(Item::as_table_like)
        .is_some_and(|env| {
            env.len() == 2
                && [
                    ("CODEX_HOME", &paths.codex_home),
                    ("CODEX_WF_HOME", &paths.state_root),
                ]
                .into_iter()
                .all(|(key, path)| {
                    env.get(key).and_then(Item::as_str).map(Path::new) == Some(path.as_path())
                })
        })
}
pub(super) fn config(paths: &InstallPaths) -> Result<(Option<Vec<u8>>, DocumentMut), String> {
    let bytes = read_file(&paths.codex_home, &paths.codex_home.join("config.toml"))?;
    let text =
        std::str::from_utf8(bytes.as_deref().unwrap_or_default()).map_err(|e| e.to_string())?;
    Ok((
        bytes.clone(),
        text.parse::<DocumentMut>().map_err(|e| e.to_string())?,
    ))
}
pub(super) fn backup(
    paths: &InstallPaths,
    bytes: Option<&[u8]>,
) -> Result<Option<PathBuf>, String> {
    bytes
        .map(|bytes| {
            let path = paths
                .state_root
                .join("backups")
                .join(format!("config-{}.toml", uuid::Uuid::new_v4()));
            atomic(&paths.state_root, &path, bytes)?;
            Ok(path)
        })
        .transpose()
}
pub(super) fn minimum_version(text: &str) -> Result<semver::Version, String> {
    let version = text
        .trim()
        .strip_prefix("codex-cli ")
        .ok_or("unrecognized Codex --version output")?
        .parse::<semver::Version>()
        .map_err(|e| e.to_string())?;
    if version < semver::Version::new(0, 166, 0) || !version.pre.is_empty() {
        return Err(format!(
            "Codex {version} is below the tested minimum 0.166.0 or is prerelease"
        ));
    }
    Ok(version)
}
/// Register only this environment, preserving unrelated configuration and assets.
/// # Errors
/// Rejects collisions, user edits, links, concurrent operations and failed backend registration.
pub async fn install(
    paths: &InstallPaths,
    backend: &dyn HostAdminBackend,
) -> Result<InstallReport, String> {
    validate_paths(paths)?;
    let _lock = lock(paths)?;
    safe_dir(&paths.codex_home, &paths.codex_home)?;
    let old = manifest(paths)?;
    let pending = pending_manifest(paths)?;
    binary::ensure_inactive(&paths.state_root)?;
    let known = [old.as_ref(), pending.as_ref()]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>();
    validate_manifests(paths, &known)?;
    if known
        .iter()
        .any(|manifest| manifest.mode == InstallMode::Plugin)
    {
        return Err(
            "a local plugin installation is already tracked in this state root; uninstall it before installing directly"
                .into(),
        );
    }
    let previous_server = !known.is_empty();
    let (before, mut doc) = config(paths)?;
    let existing = doc.get("mcp_servers").and_then(|m| m.get("codex-wf"));
    if let Some(server) = existing
        && !known
            .iter()
            .any(|manifest| owned_server(paths, manifest, server))
    {
        return Err(
            "reserved MCP name codex-wf is already configured or was modified; preserving it"
                .into(),
        );
    }
    let (files, writes) = plan_assets(paths, &known)?;
    let server = registered_server(paths, backend).await?;
    let server_text = server
        .clone()
        .into_value()
        .map_err(|_| "MCP registration must be a TOML value")?
        .to_string();
    if !existing.is_some_and(|current| same_server(&server_text, current)) {
        let servers = table_entry(doc.as_table_mut(), "mcp_servers")?;
        servers.insert("codex-wf", server);
    }
    let after = doc.to_string();
    let changed = before.as_deref() != Some(after.as_bytes());
    let mut report = InstallReport {
        changed,
        ..InstallReport::default()
    };
    warn_previous_server(&mut report, previous_server);
    // Detect a separate Codex/editor write while the disposable CLI was running.
    if read_file(&paths.codex_home, &paths.codex_home.join("config.toml"))? != before {
        return Err("config.toml changed during installation; preserving the newer file".into());
    }
    let source = read_file(&paths.executable, &paths.executable)?.ok_or("source binary missing")?;
    let binary_hash = digest(&source);
    let manifest = Manifest {
        home: paths.codex_home.clone(),
        executable: paths.installed_binary(),
        binary_hash: Some(binary_hash),
        version: Some(env!("CARGO_PKG_VERSION").into()),
        server: server_text,
        files,
        config_existed: known.first().map_or(before.is_some(), |m| m.config_existed),
        mode: InstallMode::Direct,
        plugin: None,
        plugin_files: BTreeMap::new(),
    };
    let pending_path = paths.state_root.join("install.pending.json");
    let encoded = serde_json::to_vec_pretty(&manifest).map_err(|error| error.to_string())?;
    binary::verify_target(paths, &source, &known)?;
    atomic(&paths.state_root, &pending_path, &encoded)?;
    let binary_changed = binary::copy(paths, &source, &known)?;
    report.changed |= binary_changed;
    report.binary = Some(paths.installed_binary());
    if changed {
        report.backup = backup(paths, before.as_deref())?;
        atomic(
            &paths.codex_home,
            &paths.codex_home.join("config.toml"),
            after.as_bytes(),
        )?;
    }
    for (relative, content) in writes {
        atomic(
            &paths.codex_home,
            &paths.codex_home.join(relative),
            content.as_bytes(),
        )?;
        report.changed = true;
    }
    atomic(
        &paths.state_root,
        &paths.state_root.join("install.json"),
        &encoded,
    )?;
    fs::remove_file(pending_path).map_err(|error| error.to_string())?;
    Ok(report)
}

/// Install a generated local Codex plugin bundle in an explicit directory.
///
/// The bundle carries its own skills and MCP registration and never edits
/// `config.toml`. Existing owned files are replaced atomically and restored if
/// a later write fails; unrelated files are preserved.
/// # Errors
/// Rejects collisions, user edits, links, concurrent operations, invalid Codex
/// versions, another installation mode and filesystem failures.
#[allow(clippy::too_many_lines)] // Keeps validation, rollback ordering and manifest commit together.
pub async fn install_plugin(
    paths: &InstallPaths,
    plugin_dir: &Path,
    backend: &dyn HostAdminBackend,
) -> Result<InstallReport, String> {
    validate_paths(paths)?;
    if !plugin_dir.is_absolute()
        || plugin_dir
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err("absolute plugin directory without parent traversal required".into());
    }
    if plugin_dir == paths.codex_home
        || plugin_dir == paths.state_root
        || plugin_dir.file_name().is_none()
    {
        return Err(
            "plugin installation path must be a dedicated directory, not a root, CODEX_HOME or the state root"
                .into(),
        );
    }
    if plugin_dir.starts_with(&paths.state_root) {
        return Err("plugin installation path cannot be inside the workflow state root".into());
    }
    wf_store::refuse_links(plugin_dir).map_err(|error| error.to_string())?;
    let _lock = lock(paths)?;
    safe_dir(&paths.codex_home, &paths.codex_home)?;
    match fs::symlink_metadata(plugin_dir) {
        Ok(metadata) if !metadata.is_dir() || linked(&metadata) => {
            return Err(format!(
                "refusing linked or non-directory plugin path: {}",
                plugin_dir.display()
            ));
        }
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.to_string()),
    }
    let old = manifest(paths)?;
    let pending = pending_manifest(paths)?;
    binary::ensure_inactive(&paths.state_root)?;
    let known = [old.as_ref(), pending.as_ref()]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>();
    validate_manifests(paths, &known)?;
    for existing in &known {
        match existing.mode {
            InstallMode::Direct => {
                return Err(
                    "a direct installation already exists; uninstall it before installing the local plugin"
                        .into(),
                );
            }
            InstallMode::Plugin => {
                if existing.plugin.as_deref() != Some(plugin_dir) {
                    return Err(
                        "state root belongs to a different plugin path; uninstall it first".into(),
                    );
                }
            }
        }
    }
    let previous_server = !known.is_empty();
    minimum_version(&backend.manage(BackendRequest::Version).await?)?;
    let (plugin_files, writes) = plugin::plan(paths, plugin_dir, &known)?;
    let source = read_file(&paths.executable, &paths.executable)?.ok_or("source binary missing")?;
    let binary_hash = digest(&source);
    let manifest = Manifest {
        home: paths.codex_home.clone(),
        executable: paths.installed_binary(),
        binary_hash: Some(binary_hash),
        version: Some(env!("CARGO_PKG_VERSION").into()),
        server: String::new(),
        files: BTreeMap::new(),
        config_existed: false,
        mode: InstallMode::Plugin,
        plugin: Some(plugin_dir.to_path_buf()),
        plugin_files,
    };
    let pending_path = paths.state_root.join("install.pending.json");
    let encoded = serde_json::to_vec_pretty(&manifest).map_err(|error| error.to_string())?;
    binary::verify_target(paths, &source, &known)?;
    atomic(&paths.state_root, &pending_path, &encoded)?;
    let binary_changed = binary::copy(paths, &source, &known)?;
    plugin::apply_writes(plugin_dir, &writes)?;
    let mut report = InstallReport {
        changed: binary_changed || !writes.is_empty(),
        binary: Some(paths.installed_binary()),
        plugin: Some(plugin_dir.to_path_buf()),
        ..InstallReport::default()
    };
    warn_previous_server(&mut report, previous_server);
    atomic(
        &paths.state_root,
        &paths.state_root.join("install.json"),
        &encoded,
    )?;
    fs::remove_file(pending_path).map_err(|error| error.to_string())?;
    Ok(report)
}

pub(super) fn validate_manifests(
    paths: &InstallPaths,
    manifests: &[&Manifest],
) -> Result<(), String> {
    for manifest in manifests {
        if manifest.home != paths.codex_home || manifest.executable != paths.installed_binary() {
            return Err("state root belongs to a different installation".into());
        }
        if manifest.mode == InstallMode::Plugin {
            let Some(plugin) = manifest.plugin.as_deref() else {
                return Err("plugin installation manifest is missing its absolute path".into());
            };
            if !plugin.is_absolute()
                || plugin.file_name().is_none()
                || plugin == paths.codex_home
                || plugin == paths.state_root
                || plugin.starts_with(&paths.state_root)
            {
                return Err("plugin installation manifest has an invalid path".into());
            }
        }
        if let Some(version) = manifest.version.as_deref()
            && semver::Version::parse(version).map_err(|error| error.to_string())?
                > semver::Version::parse(env!("CARGO_PKG_VERSION"))
                    .map_err(|error| error.to_string())?
        {
            return Err("refusing an installation downgrade".into());
        }
    }
    Ok(())
}

fn table_entry<'a>(
    parent: &'a mut dyn toml_edit::TableLike,
    key: &str,
) -> Result<&'a mut dyn toml_edit::TableLike, String> {
    if parent.get(key).is_none() {
        let mut table = Table::new();
        table.set_implicit(true);
        parent.insert(key, Item::Table(table));
    }
    parent
        .get_mut(key)
        .and_then(Item::as_table_like_mut)
        .ok_or_else(|| format!("{key} must be a TOML table"))
}

async fn registered_server(
    paths: &InstallPaths,
    backend: &dyn HostAdminBackend,
) -> Result<Item, String> {
    minimum_version(&backend.manage(BackendRequest::Version).await?)?;
    let registration = backend
        .manage(BackendRequest::RegisterMcp {
            executable: paths.installed_binary(),
        })
        .await?
        .parse::<DocumentMut>()
        .map_err(|e| e.to_string())?;
    let mut server = registration
        .get("mcp_servers")
        .and_then(|m| m.get("codex-wf"))
        .cloned()
        .ok_or("Codex did not return its MCP registration")?;
    if server.get("command").and_then(Item::as_str) != paths.installed_binary().to_str()
        || server.get("args").and_then(Item::as_array).is_none_or(|a| {
            a.len() != 1 || a.get(0).and_then(toml_edit::Value::as_str) != Some("mcp")
        })
    {
        return Err("unexpected Codex MCP registration".into());
    }
    let defaults = crate::embedded::MCP_CONFIG
        .parse::<DocumentMut>()
        .map_err(|e| e.to_string())?;
    let args = defaults
        .get("mcp_servers")
        .and_then(|item| item.get("codex-wf"))
        .and_then(|item| item.get("args"))
        .cloned()
        .ok_or("embedded MCP args missing")?;
    let server_table = server
        .as_table_like_mut()
        .ok_or("MCP registration must be a TOML table")?;
    server_table.insert("args", args);
    let mut variables = toml_edit::Array::new();
    for name in ENV_VARS {
        variables.push(*name);
    }
    server_table.insert("env_vars", value(variables));
    let env = table_entry(server_table, "env")?;
    env.insert(
        "CODEX_HOME",
        value(
            paths
                .codex_home
                .to_str()
                .ok_or("CODEX_HOME is not Unicode")?,
        ),
    );
    env.insert(
        "CODEX_WF_HOME",
        value(
            paths
                .state_root
                .to_str()
                .ok_or("state root is not Unicode")?,
        ),
    );
    Ok(server)
}

pub(super) fn ensure_inactive(root: &Path) -> Result<(), String> {
    binary::ensure_inactive(root)
}
pub(super) fn remove_binary(
    paths: &InstallPaths,
    manifest: &Manifest,
) -> Result<(bool, Option<String>), String> {
    binary::remove(paths, manifest)
}

type AssetPlan = (BTreeMap<String, String>, Vec<(&'static str, &'static str)>);

fn plan_assets(paths: &InstallPaths, known: &[&Manifest]) -> Result<AssetPlan, String> {
    let mut files = BTreeMap::new();
    let mut writes = Vec::new();
    for &(relative, contents) in SKILLS {
        let target = paths.codex_home.join(relative);
        let current = read_file(&paths.codex_home, &target)?;
        let desired = Some(contents.as_bytes());
        let owned = current.as_ref().is_some_and(|bytes| {
            let hash = digest(bytes);
            known
                .iter()
                .any(|manifest| manifest.files.get(relative) == Some(&hash))
        });
        if current.is_some() && current.as_deref() != desired && !owned {
            return Err(format!(
                "skill file has user changes; preserving {}",
                target.display()
            ));
        }
        if owned || current.as_deref() != desired {
            files.insert(relative.into(), digest(contents.as_bytes()));
        }
        if current.as_deref() != desired {
            writes.push((relative, contents));
        }
    }
    Ok((files, writes))
}

fn validate_paths(paths: &InstallPaths) -> Result<(), String> {
    if !paths.codex_home.is_absolute()
        || !paths.state_root.is_absolute()
        || !paths.executable.is_absolute()
    {
        return Err("installation paths must be absolute".into());
    }
    if !paths.executable.is_file() {
        return Err("installation executable is missing".into());
    }
    Ok(())
}

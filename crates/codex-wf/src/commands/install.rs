use crate::{
    commands::digest,
    embedded::{
        CODE_REVIEW_POLICY, CODE_REVIEW_SKILL, LOOP_SKILL, MONITOR_SKILL, WORKFLOW_API,
        WORKFLOW_SKILL,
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
use wf_core::{AgentBackend, BackendRequest};
mod binary;

pub(super) const SKILLS: &[(&str, &str)] = &[
    ("skills/workflow/SKILL.md", WORKFLOW_SKILL),
    ("skills/workflow/references/api.md", WORKFLOW_API),
    ("skills/monitor/SKILL.md", MONITOR_SKILL),
    ("skills/loop/SKILL.md", LOOP_SKILL),
    ("skills/code-review/SKILL.md", CODE_REVIEW_SKILL),
    ("skills/code-review/agents/openai.yaml", CODE_REVIEW_POLICY),
];
pub(super) const ENV_VARS: &[&str] = &[
    "WT_SESSION",
    "WSL_DISTRO_NAME",
    "TMUX",
    "TMUX_PANE",
    "CODEX_WF_CODEX",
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
}
pub(super) fn linked(meta: &fs::Metadata) -> bool {
    let result = meta.file_type().is_symlink();
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        result || meta.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        result
    }
}
pub(super) fn safe_dir(path: &Path) -> Result<(), String> {
    reject_links(path)?;
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() && !linked(&meta) => Ok(()),
        Ok(_) => Err(format!(
            "refusing linked or non-directory path: {}",
            path.display()
        )),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            if let Some(parent) = path.parent() {
                safe_dir(parent)?;
            }
            let builder = fs::DirBuilder::new();
            #[cfg(unix)]
            let builder = {
                use std::os::unix::fs::DirBuilderExt;
                let mut builder = builder;
                builder.mode(0o700);
                builder
            };
            builder.create(path).map_err(|e| e.to_string())
        }
        Err(e) => Err(e.to_string()),
    }
}
pub(super) fn read_file(path: &Path) -> Result<Option<Vec<u8>>, String> {
    reject_links(path)?;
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
fn reject_links(path: &Path) -> Result<(), String> {
    for ancestor in path.ancestors() {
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
pub(super) fn atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let parent = path.parent().ok_or("file has no parent")?;
    safe_dir(parent)?;
    read_file(path)?;
    let mut temp = tempfile::NamedTempFile::new_in(parent).map_err(|e| e.to_string())?;
    temp.write_all(bytes).map_err(|e| e.to_string())?;
    temp.as_file().sync_all().map_err(|e| e.to_string())?;
    temp.persist(path).map_err(|e| e.to_string())?;
    Ok(())
}
pub(super) fn lock(paths: &InstallPaths) -> Result<fs::File, String> {
    safe_dir(&paths.state_root)?;
    let path = paths.state_root.join("install.lock");
    read_file(&path)?;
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
pub(super) fn manifest(paths: &InstallPaths) -> Result<Option<Manifest>, String> {
    read_file(&paths.state_root.join("install.json"))?
        .map(|bytes| serde_json::from_slice(&bytes).map_err(|e| e.to_string()))
        .transpose()
}
pub(super) fn config(paths: &InstallPaths) -> Result<(Option<Vec<u8>>, DocumentMut), String> {
    let bytes = read_file(&paths.codex_home.join("config.toml"))?;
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
            atomic(&path, bytes)?;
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
    backend: &dyn AgentBackend,
) -> Result<InstallReport, String> {
    if !paths.codex_home.is_absolute()
        || !paths.state_root.is_absolute()
        || !paths.executable.is_absolute()
    {
        return Err("installation paths must be absolute".into());
    }
    if !paths.executable.is_file() {
        return Err("installation executable is missing".into());
    }
    let _lock = lock(paths)?;
    safe_dir(&paths.codex_home)?;
    let old = manifest(paths)?;
    binary::ensure_inactive(&paths.state_root)?;
    if let Some(version) = old.as_ref().and_then(|m| m.version.as_deref())
        && semver::Version::parse(version).map_err(|e| e.to_string())?
            > semver::Version::parse(env!("CARGO_PKG_VERSION")).map_err(|e| e.to_string())?
    {
        return Err("refusing an installation downgrade".into());
    }
    if old.as_ref().is_some_and(|m| m.home != paths.codex_home) {
        return Err("state root belongs to a different CODEX_HOME".into());
    }
    let (before, mut doc) = config(paths)?;
    let existing = doc.get("mcp_servers").and_then(|m| m.get("codex-wf"));
    if let Some(server) = existing
        && old.as_ref().is_none_or(|m| m.server != server.to_string())
    {
        return Err(
            "reserved MCP name codex-wf is already configured or was modified; preserving it"
                .into(),
        );
    }
    validate_assets(paths, old.as_ref())?;
    let server = registered_server(paths, backend).await?;
    if doc.get("mcp_servers").is_none() {
        let mut table = Table::new();
        table.set_implicit(true);
        doc["mcp_servers"] = Item::Table(table);
    }
    doc["mcp_servers"]["codex-wf"] = server;
    let after = doc.to_string();
    let changed = before.as_deref() != Some(after.as_bytes());
    let mut report = InstallReport {
        changed,
        ..InstallReport::default()
    };
    let mut files = old.as_ref().map(|m| m.files.clone()).unwrap_or_default();
    // Detect a separate Codex/editor write while the disposable CLI was running.
    if read_file(&paths.codex_home.join("config.toml"))? != before {
        return Err("config.toml changed during installation; preserving the newer file".into());
    }
    let (binary_hash, binary_changed) = binary::copy(paths, old.as_ref())?;
    report.changed |= binary_changed;
    report.binary = Some(paths.installed_binary());
    if changed {
        report.backup = backup(paths, before.as_deref())?;
        atomic(&paths.codex_home.join("config.toml"), after.as_bytes())?;
    }
    install_assets(paths, &mut files, &mut report)?;
    let manifest = Manifest {
        home: paths.codex_home.clone(),
        executable: paths.installed_binary(),
        binary_hash: Some(binary_hash),
        version: Some(env!("CARGO_PKG_VERSION").into()),
        server: doc["mcp_servers"]["codex-wf"].to_string(),
        files,
        config_existed: old.as_ref().map_or(before.is_some(), |m| m.config_existed),
    };
    atomic(
        &paths.state_root.join("install.json"),
        &serde_json::to_vec_pretty(&manifest).map_err(|e| e.to_string())?,
    )?;
    Ok(report)
}

async fn registered_server(
    paths: &InstallPaths,
    backend: &dyn AgentBackend,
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
    server["args"] = defaults["mcp_servers"]["codex-wf"]["args"].clone();
    let mut variables = toml_edit::Array::new();
    for name in ENV_VARS {
        variables.push(*name);
    }
    server["env_vars"] = value(variables);
    server["env"]["CODEX_HOME"] = value(
        paths
            .codex_home
            .to_str()
            .ok_or("CODEX_HOME is not Unicode")?,
    );
    server["env"]["CODEX_WF_HOME"] = value(
        paths
            .state_root
            .to_str()
            .ok_or("state root is not Unicode")?,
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

fn validate_assets(paths: &InstallPaths, old: Option<&Manifest>) -> Result<(), String> {
    for (relative, contents) in SKILLS {
        let target = paths.codex_home.join(relative);
        if let Some(bytes) = read_file(&target)? {
            let unchanged = old
                .and_then(|m| m.files.get(*relative))
                .is_some_and(|hash| *hash == digest(&bytes));
            if !unchanged && bytes != contents.as_bytes() {
                return Err(format!(
                    "skill file has user changes; preserving {}",
                    target.display()
                ));
            }
        }
    }
    Ok(())
}

fn install_assets(
    paths: &InstallPaths,
    files: &mut BTreeMap<String, String>,
    report: &mut InstallReport,
) -> Result<(), String> {
    for (relative, contents) in SKILLS {
        let path = paths.codex_home.join(relative);
        let current = read_file(&path)?;
        if current.as_deref() != Some(contents.as_bytes()) {
            atomic(&path, contents.as_bytes())?;
            files.insert((*relative).into(), digest(contents.as_bytes()));
            report.changed = true;
        } else if files.contains_key(*relative) {
            files.insert((*relative).into(), digest(contents.as_bytes()));
        }
    }
    Ok(())
}

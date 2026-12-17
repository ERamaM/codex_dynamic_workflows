use super::{ENV_VARS, InstallMode, InstallPaths, Manifest, SKILLS, atomic, digest, read_file};
use serde_json::json;
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

pub(crate) const PLUGIN_MANIFEST: &str = ".codex-plugin/plugin.json";
pub(crate) const PLUGIN_MCP: &str = ".mcp.json";

fn pretty_json(value: &serde_json::Value) -> Result<Vec<u8>, String> {
    let mut bytes = serde_json::to_vec_pretty(value).map_err(|error| error.to_string())?;
    bytes.push(b'\n');
    Ok(bytes)
}

pub(super) fn manifest_bytes() -> Result<Vec<u8>, String> {
    pretty_json(&json!({
        "name": "codex-wf",
        "version": env!("CARGO_PKG_VERSION"),
        "description": "Dynamic JavaScript workflows for Codex",
        "skills": "./skills/",
        "mcpServers": "./.mcp.json"
    }))
}

pub(super) fn mcp_bytes(paths: &InstallPaths) -> Result<Vec<u8>, String> {
    let command = paths
        .installed_binary()
        .to_str()
        .ok_or("installed binary path is not Unicode")?
        .to_owned();
    let codex_home = paths
        .codex_home
        .to_str()
        .ok_or("CODEX_HOME is not Unicode")?;
    let state_root = paths
        .state_root
        .to_str()
        .ok_or("state root is not Unicode")?;
    let env_vars: Vec<&str> = ENV_VARS.to_vec();
    pretty_json(&json!({
        "mcpServers": {
            "codex-wf": {
                "command": command,
                "args": ["mcp"],
                "env": {
                    "CODEX_HOME": codex_home,
                    "CODEX_WF_HOME": state_root
                },
                "env_vars": env_vars
            }
        }
    }))
}

pub(super) fn desired_files(paths: &InstallPaths) -> Result<Vec<(String, Vec<u8>)>, String> {
    let mut files = Vec::with_capacity(SKILLS.len() + 2);
    files.push((PLUGIN_MANIFEST.to_owned(), manifest_bytes()?));
    files.push((PLUGIN_MCP.to_owned(), mcp_bytes(paths)?));
    for &(relative, contents) in SKILLS {
        files.push((relative.to_owned(), contents.as_bytes().to_vec()));
    }
    Ok(files)
}

pub(crate) fn is_allowed_relative(relative: &str) -> bool {
    relative == PLUGIN_MANIFEST
        || relative == PLUGIN_MCP
        || SKILLS.iter().any(|(name, _)| *name == relative)
}

pub(super) type PluginAssetPlan = (BTreeMap<String, String>, Vec<(String, Vec<u8>)>);

pub(super) fn plan(
    paths: &InstallPaths,
    plugin_dir: &Path,
    known: &[&Manifest],
) -> Result<PluginAssetPlan, String> {
    let mut files = BTreeMap::new();
    let mut writes = Vec::new();
    for (relative, contents) in desired_files(paths)? {
        let target = plugin_dir.join(&relative);
        let current = read_file(plugin_dir, &target)?;
        let desired = Some(contents.as_slice());
        let owned = current.as_ref().is_some_and(|bytes| {
            let hash = digest(bytes);
            known.iter().any(|manifest| {
                manifest.mode == InstallMode::Plugin
                    && manifest.plugin.as_deref() == Some(plugin_dir)
                    && manifest.plugin_files.get(&relative) == Some(&hash)
            })
        });
        if current.is_some() && current.as_deref() != desired && !owned {
            return Err(format!(
                "plugin file has user changes; preserving {}",
                target.display()
            ));
        }
        if owned || current.as_deref() != desired {
            files.insert(relative.clone(), digest(&contents));
        }
        if current.as_deref() != desired {
            writes.push((relative, contents));
        }
    }
    Ok((files, writes))
}

pub(super) fn apply_writes(plugin_dir: &Path, writes: &[(String, Vec<u8>)]) -> Result<(), String> {
    let mut applied: Vec<(PathBuf, Option<Vec<u8>>)> = Vec::new();
    for (relative, bytes) in writes {
        let target = plugin_dir.join(relative);
        let previous = match read_file(plugin_dir, &target) {
            Ok(previous) => previous,
            Err(error) => {
                rollback(plugin_dir, &applied);
                return Err(error);
            }
        };
        if let Err(error) = atomic(plugin_dir, &target, bytes) {
            rollback(plugin_dir, &applied);
            return Err(error);
        }
        applied.push((target, previous));
    }
    Ok(())
}

fn rollback(plugin_dir: &Path, applied: &[(PathBuf, Option<Vec<u8>>)]) {
    for (path, previous) in applied.iter().rev() {
        match previous {
            Some(bytes) => {
                let _ = atomic(plugin_dir, path, bytes);
            }
            None => {
                if fs::remove_file(path).is_ok() {
                    remove_empty_parents(plugin_dir, path);
                }
            }
        }
    }
}

fn remove_empty_parents(plugin_dir: &Path, file: &Path) {
    let mut current = file.parent();
    while let Some(directory) = current {
        if fs::remove_dir(directory).is_err() {
            break;
        }
        if directory == plugin_dir {
            break;
        }
        current = directory.parent();
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)] // Disposable plugin directory fixtures only.
    use super::apply_writes;
    use std::fs;

    #[test]
    fn apply_writes_rolls_back_when_a_later_file_fails() {
        let root = tempfile::tempdir().unwrap();
        let plugin = root.path().join("plugin");
        fs::create_dir_all(&plugin).unwrap();
        fs::write(plugin.join("blocked"), b"not a directory").unwrap();
        let writes = vec![
            ("first.txt".to_owned(), b"first".to_vec()),
            ("blocked/second.txt".to_owned(), b"second".to_vec()),
        ];
        assert!(apply_writes(&plugin, &writes).is_err());
        assert!(!plugin.join("first.txt").exists());
        assert_eq!(
            fs::read(plugin.join("blocked")).unwrap(),
            b"not a directory"
        );
    }
}

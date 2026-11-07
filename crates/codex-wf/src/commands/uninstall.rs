use super::install::{self, InstallPaths, InstallReport};
use std::fs;

/// Remove unchanged files and configuration owned by the installation manifest.
/// # Errors
/// Reports invalid ownership/configuration and filesystem failures; preserves user edits.
pub fn uninstall(paths: &InstallPaths) -> Result<InstallReport, String> {
    let _lock = install::lock(paths)?;
    let Some(manifest) = install::manifest(paths)? else {
        return Ok(InstallReport::default());
    };
    if manifest.home != paths.codex_home {
        return Err("installation manifest belongs to another CODEX_HOME".into());
    }
    let (before, mut doc) = install::config(paths)?;
    let mut report = InstallReport::default();
    if let Some(server) = doc.get("mcp_servers").and_then(|m| m.get("codex-wf")) {
        if server.to_string() == manifest.server {
            if let Some(table) = doc
                .get_mut("mcp_servers")
                .and_then(toml_edit::Item::as_table_mut)
            {
                table.remove("codex-wf");
            }
            let after = doc.to_string();
            report.backup = install::backup(paths, before.as_deref())?;
            install::atomic(&paths.codex_home.join("config.toml"), after.as_bytes())?;
            report.changed = true;
        } else {
            report
                .warnings
                .push("MCP codex-wf was modified; its configuration was preserved".into());
        }
    }
    for (relative, hash) in &manifest.files {
        if !install::SKILLS.iter().any(|(name, _)| name == relative) {
            return Err("manifest contains a non-owned asset path".into());
        }
        let path = paths.codex_home.join(relative);
        if let Some(bytes) = install::read_file(&path)? {
            if super::digest(&bytes) == *hash {
                fs::remove_file(&path).map_err(|e| e.to_string())?;
                report.changed = true;
            } else {
                report
                    .warnings
                    .push(format!("User changes preserved: {}", path.display()));
            }
        }
    }
    // Nonrecursive removal keeps any user-added files and subdirectories.
    for relative in [
        "skills/workflow/references",
        "skills/workflow",
        "skills/monitor",
        "skills/loop",
    ] {
        let _ = fs::remove_dir(paths.codex_home.join(relative));
    }
    if report.warnings.is_empty() {
        fs::remove_file(paths.state_root.join("install.json")).map_err(|e| e.to_string())?;
    }
    Ok(report)
}

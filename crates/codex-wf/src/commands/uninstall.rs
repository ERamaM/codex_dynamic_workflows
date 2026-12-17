use super::install::{self, InstallPaths, InstallReport};
use std::fs;

/// Remove unchanged files and configuration owned by the installation manifest.
/// # Errors
/// Reports invalid ownership/configuration and filesystem failures; preserves user edits.
pub fn uninstall(paths: &InstallPaths) -> Result<InstallReport, String> {
    uninstall_with_purge(paths, false)
}
/// # Errors
/// Removes owned installation assets; purge uses the guarded run cleaner and preserves worktrees.
pub fn uninstall_with_purge(paths: &InstallPaths, purge: bool) -> Result<InstallReport, String> {
    let _lock = install::lock(paths)?;
    install::ensure_inactive(&paths.state_root)?;
    let committed = install::manifest(paths)?;
    let manifest_name = if committed.is_some() {
        "install.json"
    } else {
        "install.pending.json"
    };
    let Some(manifest) = (match committed {
        Some(manifest) => Some(manifest),
        None => install::pending_manifest(paths)?,
    }) else {
        let mut report = InstallReport::default();
        purge_runs(paths, purge, &mut report)?;
        return Ok(report);
    };
    install::validate_manifests(paths, &[&manifest])?;
    if manifest.mode == install::InstallMode::Plugin {
        let mut report = InstallReport::default();
        remove_plugin_assets(&manifest, &mut report)?;
        let mut preserve_installation = !report.warnings.is_empty();
        purge_runs(paths, purge, &mut report)?;
        if !preserve_installation {
            let (removed, warning) = install::remove_binary(paths, &manifest)?;
            report.changed |= removed;
            if let Some(warning) = warning {
                report.warnings.push(warning);
                preserve_installation = true;
            }
        }
        if !preserve_installation {
            fs::remove_file(paths.state_root.join(manifest_name)).map_err(|e| e.to_string())?;
            report.changed = true;
        }
        return Ok(report);
    }
    let (before, mut doc) = install::config(paths)?;
    let mut report = InstallReport::default();
    if let Some(server) = doc.get("mcp_servers").and_then(|m| m.get("codex-wf")) {
        if install::owned_server(paths, &manifest, server) {
            if let Some(table) = doc
                .get_mut("mcp_servers")
                .and_then(toml_edit::Item::as_table_like_mut)
            {
                table.remove("codex-wf");
            }
            let after = doc.to_string();
            report.backup = install::backup(paths, before.as_deref())?;
            if !manifest.config_existed && after.trim().is_empty() {
                fs::remove_file(paths.codex_home.join("config.toml")).map_err(|e| e.to_string())?;
            } else {
                install::atomic(
                    &paths.codex_home,
                    &paths.codex_home.join("config.toml"),
                    after.as_bytes(),
                )?;
            }
            report.changed = true;
        } else {
            report
                .warnings
                .push("MCP codex-wf was modified; its configuration was preserved".into());
        }
    }
    remove_assets(paths, &manifest, &mut report)?;
    let mut preserve_installation = !report.warnings.is_empty();
    purge_runs(paths, purge, &mut report)?;
    if !preserve_installation {
        let (removed, warning) = install::remove_binary(paths, &manifest)?;
        report.changed |= removed;
        if let Some(warning) = warning {
            report.warnings.push(warning);
            preserve_installation = true;
        }
    }
    if !preserve_installation {
        fs::remove_file(paths.state_root.join(manifest_name)).map_err(|e| e.to_string())?;
        report.changed = true;
    }
    Ok(report)
}

fn purge_runs(paths: &InstallPaths, purge: bool, report: &mut InstallReport) -> Result<(), String> {
    if purge {
        let clean = super::clean_runs(
            &paths.state_root,
            &super::CleanOptions {
                older_than: std::time::Duration::ZERO,
                apply: true,
                now: std::time::SystemTime::now(),
            },
        )?;
        report.changed |= !clean.removed.is_empty();
        for kept in clean.skipped {
            report.warnings.push(format!(
                "Purge preserved {}: {}",
                kept.path.display(),
                kept.reason
            ));
        }
    }
    Ok(())
}

fn remove_plugin_assets(
    manifest: &install::Manifest,
    report: &mut InstallReport,
) -> Result<(), String> {
    let plugin_dir = manifest
        .plugin
        .as_deref()
        .ok_or("plugin installation manifest is missing its path")?;
    if !plugin_dir.is_absolute() {
        return Err("plugin installation path must be absolute".into());
    }
    if manifest
        .plugin_files
        .keys()
        .any(|relative| !install::allowed_plugin_relative(relative))
    {
        return Err("manifest contains a non-owned plugin asset path".into());
    }
    wf_store::refuse_links(plugin_dir).map_err(|e| e.to_string())?;
    for (relative, hash) in &manifest.plugin_files {
        let path = plugin_dir.join(relative);
        if let Some(bytes) = install::read_file(plugin_dir, &path)? {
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
    for relative in [
        "skills/workflow/references",
        "skills/workflow",
        "skills/monitor",
        "skills/loop",
        "skills/code-review/agents",
        "skills/code-review",
        "skills/ultracode/agents",
        "skills/ultracode",
        "skills",
        ".codex-plugin",
    ] {
        let _ = fs::remove_dir(plugin_dir.join(relative));
    }
    // Nonrecursive removal preserves user-added files in the plugin directory.
    let _ = fs::remove_dir(plugin_dir);
    Ok(())
}

fn remove_assets(
    paths: &InstallPaths,
    manifest: &install::Manifest,
    report: &mut InstallReport,
) -> Result<(), String> {
    for (relative, hash) in &manifest.files {
        if !install::SKILLS.iter().any(|(name, _)| name == relative) {
            return Err("manifest contains a non-owned asset path".into());
        }
        let path = paths.codex_home.join(relative);
        if let Some(bytes) = install::read_file(&paths.codex_home, &path)? {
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
        "skills/code-review/agents",
        "skills/code-review",
        "skills/ultracode/agents",
        "skills/ultracode",
    ] {
        let _ = fs::remove_dir(paths.codex_home.join(relative));
    }
    Ok(())
}

use super::install::{self, InstallPaths};
use serde::Serialize;
use std::path::Path;
use wf_core::{BackendRequest, HostAdminBackend};

#[derive(Debug, Serialize)]
pub struct DoctorCheck {
    pub name: String,
    pub level: String,
    pub message: String,
}
#[derive(Debug, Default, Serialize)]
pub struct DoctorReport {
    pub checks: Vec<DoctorCheck>,
}
impl DoctorReport {
    #[must_use]
    pub fn ok(&self) -> bool {
        !self.checks.iter().any(|c| c.level == "error")
    }
    fn add(&mut self, name: &str, level: &str, message: impl Into<String>) {
        self.checks.push(DoctorCheck {
            name: name.into(),
            level: level.into(),
            message: message.into(),
        });
    }
}
/// Build the offline integration inventory with optional synthetic tools/list data.
///
/// # Errors
/// Reports invalid or oversized synthetic inventory input.
pub fn integration_inventory(
    paths: &InstallPaths,
    observation: Option<&[u8]>,
) -> Result<crate::integration::inventory::IntegrationInventory, String> {
    crate::integration::inventory::build_inventory(paths, observation)
}

/// Read an optional bounded synthetic tools/list file and compare it offline.
///
/// # Errors
/// Reports unreadable, linked, oversized or invalid synthetic inventory files.
pub fn integration_inventory_file(
    paths: &InstallPaths,
    input: Option<&Path>,
) -> Result<crate::integration::inventory::IntegrationInventory, String> {
    let bytes = input
        .map(crate::integration::inventory::read_observation_file)
        .transpose()?;
    integration_inventory(paths, bytes.as_deref())
}

/// Inspect the selected environment without changing configuration or logging in.
pub async fn doctor(
    paths: &InstallPaths,
    backend: &dyn HostAdminBackend,
    codex_path: &Path,
    wsl: bool,
    cwd: &Path,
) -> DoctorReport {
    inspect(
        paths,
        backend.manage(BackendRequest::Version).await,
        Ok(codex_path),
        wsl,
        cwd,
    )
}
/// Diagnose remaining configuration even when native Codex resolution fails.
pub async fn doctor_current(paths: &InstallPaths, cwd: &Path) -> DoctorReport {
    let env = wf_codex::Env::current();
    match wf_codex::resolve_codex(&env) {
        Ok(program) => {
            let backend = wf_codex::CodexBackend {
                program: program.clone(),
                cwd: cwd.into(),
                run_dir: paths.state_root.clone(),
            };
            doctor(paths, &backend, &program, env.wsl, cwd).await
        }
        Err(error) => inspect(paths, Err(error.clone()), Err(&error), env.wsl, cwd),
    }
}
fn inspect(
    paths: &InstallPaths,
    version: Result<String, String>,
    codex_path: Result<&Path, &str>,
    wsl: bool,
    cwd: &Path,
) -> DoctorReport {
    let mut report = DoctorReport::default();
    let panel = check_workflow_config(&mut report, paths, cwd);
    let app_server = version
        .as_ref()
        .map_err(Clone::clone)
        .and_then(|text| wf_codex::app_server_compatible(text));
    match app_server {
        Ok(()) => report.add(
            "app_server",
            "ok",
            "Codex version supports app-server; handshake checked at workflow startup",
        ),
        Err(error) => report.add("app_server", "warning", error),
    }
    match version.and_then(|s| install::minimum_version(&s)) {
        Ok(version) => report.add(
            "version",
            "ok",
            format!("Codex {version}; tested minimum 0.166.0"),
        ),
        Err(error) => report.add("version", "error", error),
    }
    if let Err(error) = codex_path {
        report.add("native_codex", "error", error);
    } else if let Ok(codex_path) = codex_path
        && wsl
        && codex_path.starts_with("/mnt")
    {
        report.add(
            "native_codex",
            "error",
            "WSL requires native Linux Codex outside /mnt/",
        );
    } else if let Ok(codex_path) = codex_path {
        report.add("native_codex", "ok", codex_path.display().to_string());
    }
    report.add(
        "codex_home",
        if paths.codex_home.is_dir() && wf_store::refuse_links(&paths.codex_home).is_ok() {
            "ok"
        } else {
            "error"
        },
        paths.codex_home.display().to_string(),
    );
    inspect_config(paths, &mut report);
    inspect_previous_server(paths, &mut report);
    let old = paths.codex_home.join("skills/codex-dynamic-workflows");
    if old.exists() {
        report.add("old_skill","warning","codex-dynamic-workflows is installed and may compete with workflow; preserved unchanged");
    }
    if cwd
        .to_string_lossy()
        .to_ascii_lowercase()
        .contains("onedrive")
    {
        report.add(
            "onedrive",
            "warning",
            "Repository is inside OneDrive; concurrent writes can conflict",
        );
    }
    match crate::terminal::TerminalEnv::current(paths.state_root.clone()) {
        Ok(env) => {
            use crate::terminal::PanelPlan;
            let (level, message) =
                match crate::terminal::plan_configured_panel(&env, "doctor", cwd, &panel) {
                    PanelPlan::Tmux(_) => ("ok", "tmux split".into()),
                    PanelPlan::WindowsTerminal(_) => ("ok", "Windows Terminal split".into()),
                    PanelPlan::NativeSplit { terminal, .. } => ("ok", terminal.into()),
                    PanelPlan::NewWindow(_) => ("ok", "Separate native console".into()),
                    PanelPlan::Manual { reason, .. } => ("warning", reason),
                };
            report.add("terminal", level, message);
        }
        Err(error) => report.add("terminal", "warning", error),
    }
    report.add(
        "authentication",
        "warning",
        "Stored login and live token refresh are not validated by doctor; no model call was made",
    );
    report
}

fn inspect_previous_server(paths: &InstallPaths, report: &mut DoctorReport) {
    let installed = match install::manifest(paths) {
        Ok(manifest) => manifest,
        Err(error) => {
            report.add(
                "server_reload",
                "warning",
                format!("Could not inspect the previous codex-wf installation: {error}"),
            );
            return;
        }
    };
    if installed.is_none() {
        return;
    }
    match crate::commands::activity::ActivityLease::has_active(&paths.state_root) {
        Ok(true) => report.add(
            "server_reload",
            "warning",
            "Existing codex-wf MCP server process is active; restart or reload Codex to use the updated installation. The process was not terminated and is still running.",
        ),
        Ok(false) => report.add(
            "server_reload",
            "ok",
            "If Codex still has a previous codex-wf MCP server loaded, restart or reload it to pick up changes; no process was terminated.",
        ),
        Err(error) => report.add(
            "server_reload",
            "warning",
            format!("Could not inspect previous codex-wf MCP server leases: {error}"),
        ),
    }
}

fn inspect_config(paths: &InstallPaths, report: &mut DoctorReport) {
    let manifest = match install::manifest(paths) {
        Ok(manifest) => manifest,
        Err(error) => {
            report.add(
                "installation",
                "error",
                format!("installation manifest is unreadable: {error}"),
            );
            None
        }
    };
    if let Some(manifest) = &manifest
        && manifest.mode == install::InstallMode::Plugin
    {
        inspect_plugin(paths, manifest, report);
        if let Ok((_, doc)) = install::config(paths) {
            inspect_approval(&doc, report);
        }
        return;
    }
    match install::config(paths) {
        Ok((_, doc)) => {
            if let Some(server) = doc.get("mcp_servers").and_then(|m| m.get("codex-wf")) {
                if server.get("url").is_some() {
                    report.add(
                        "mcp",
                        "error",
                        "Reserved codex-wf name belongs to an HTTP server",
                    );
                } else if server.get("enabled").and_then(toml_edit::Item::as_bool) == Some(false)
                    || server
                        .get("args")
                        .and_then(toml_edit::Item::as_array)
                        .is_none_or(|a| {
                            a.len() != 1
                                || a.get(0).and_then(toml_edit::Value::as_str) != Some("mcp")
                        })
                    || ![
                        ("CODEX_HOME", &paths.codex_home),
                        ("CODEX_WF_HOME", &paths.state_root),
                    ]
                    .into_iter()
                    .all(|(key, path)| {
                        server
                            .get("env")
                            .and_then(|env| env.get(key))
                            .and_then(toml_edit::Item::as_str)
                            .map(Path::new)
                            == Some(path.as_path())
                    })
                    || server
                        .get("env_vars")
                        .and_then(toml_edit::Item::as_array)
                        .is_none_or(|a| {
                            !install::ENV_VARS
                                .iter()
                                .all(|name| a.iter().any(|v| v.as_str() == Some(*name)))
                        })
                {
                    report.add("mcp","error","MCP codex-wf is disabled or has incomplete arguments/environment forwarding");
                } else if server
                    .get("command")
                    .and_then(toml_edit::Item::as_str)
                    .is_some_and(|p| Path::new(p).is_absolute() && Path::new(p).is_file())
                {
                    report.add(
                        "mcp",
                        "ok",
                        "MCP command is registered with an existing absolute executable",
                    );
                } else {
                    report.add(
                        "mcp",
                        "error",
                        "MCP codex-wf command is absent, relative or missing on disk",
                    );
                }
            } else {
                report.add(
                    "mcp",
                    "error",
                    "MCP codex-wf is not registered; run install",
                );
            }
            inspect_approval(&doc, report);
        }
        Err(error) => report.add("mcp", "error", error),
    }
    for (relative, _) in install::SKILLS {
        let skill = paths.codex_home.join(relative);
        report.add(
            "skill",
            if skill.is_file() && wf_store::refuse_links(&skill).is_ok() {
                "ok"
            } else {
                "error"
            },
            skill.display().to_string(),
        );
    }
}

fn inspect_approval(doc: &toml_edit::DocumentMut, report: &mut DoctorReport) {
    if doc.get("approval_policy").and_then(toml_edit::Item::as_str) == Some("never") {
        report.add("approval","ok","approval_policy=never: tool approvals may be automatic; requested workflows start directly without elicitation. Sandbox policies still apply.");
    } else {
        report.add("approval","ok","Requested workflows start without a second confirmation; Codex tool and organization/project policies remain external.");
    }
}

#[allow(clippy::too_many_lines)] // Manifest, MCP and skills checks form one diagnostic block.
fn inspect_plugin(paths: &InstallPaths, manifest: &install::Manifest, report: &mut DoctorReport) {
    let Some(plugin_dir) = manifest.plugin.as_deref() else {
        report.add(
            "plugin",
            "error",
            "plugin installation manifest is missing its path",
        );
        return;
    };
    if !plugin_dir.is_absolute()
        || !plugin_dir.is_dir()
        || wf_store::refuse_links(plugin_dir).is_err()
    {
        report.add(
            "plugin",
            "error",
            "Local plugin directory is missing, relative or linked",
        );
        return;
    }
    let manifest_path = plugin_dir.join(install::PLUGIN_MANIFEST);
    let valid_manifest = install::read_file(plugin_dir, &manifest_path)
        .and_then(|bytes| bytes.ok_or_else(|| "local plugin manifest is missing".to_owned()))
        .and_then(|bytes| {
            serde_json::from_slice::<serde_json::Value>(&bytes).map_err(|e| e.to_string())
        })
        .is_ok_and(|value| {
            value.get("name").and_then(serde_json::Value::as_str) == Some("codex-wf")
                && value.get("version").and_then(serde_json::Value::as_str)
                    == Some(env!("CARGO_PKG_VERSION"))
                && value.get("skills").and_then(serde_json::Value::as_str) == Some("./skills/")
                && value.get("mcpServers").and_then(serde_json::Value::as_str)
                    == Some("./.mcp.json")
        });
    if valid_manifest {
        report.add(
            "plugin",
            "ok",
            "Local plugin manifest refers to ./skills/ and .mcp.json",
        );
    } else {
        report.add(
            "plugin",
            "error",
            "Local plugin manifest is missing, linked or has an unexpected contract",
        );
    }
    let mcp_path = plugin_dir.join(install::PLUGIN_MCP);
    let valid_mcp = install::read_file(plugin_dir, &mcp_path)
        .and_then(|bytes| bytes.ok_or_else(|| "local plugin MCP config is missing".to_owned()))
        .and_then(|bytes| {
            serde_json::from_slice::<serde_json::Value>(&bytes).map_err(|e| e.to_string())
        })
        .is_ok_and(|value| {
            let Some(server) = value
                .get("mcpServers")
                .and_then(|servers| servers.get("codex-wf"))
            else {
                return false;
            };
            let Some(command) = server.get("command").and_then(serde_json::Value::as_str) else {
                return false;
            };
            let args_ok = server
                .get("args")
                .and_then(serde_json::Value::as_array)
                .is_some_and(|args| args.len() == 1 && args[0].as_str() == Some("mcp"));
            let env_ok = [
                ("CODEX_HOME", &paths.codex_home),
                ("CODEX_WF_HOME", &paths.state_root),
            ]
            .into_iter()
            .all(|(key, path)| {
                server
                    .get("env")
                    .and_then(|env| env.get(key))
                    .and_then(serde_json::Value::as_str)
                    .map(Path::new)
                    == Some(path.as_path())
            });
            let env_vars_ok = server
                .get("env_vars")
                .and_then(serde_json::Value::as_array)
                .is_some_and(|vars| {
                    install::ENV_VARS
                        .iter()
                        .all(|name| vars.iter().any(|value| value.as_str() == Some(*name)))
                });
            Path::new(command).is_absolute()
                && Path::new(command).is_file()
                && args_ok
                && env_ok
                && env_vars_ok
        });
    if valid_mcp {
        report.add(
            "mcp",
            "ok",
            "Local plugin MCP command is registered with an existing absolute executable",
        );
    } else {
        report.add(
            "mcp",
            "error",
            "Local plugin MCP codex-wf command is absent, relative, missing or incomplete",
        );
    }
    for (relative, _) in install::SKILLS {
        let skill = plugin_dir.join(relative);
        report.add(
            "skill",
            if skill.is_file() && wf_store::refuse_links(&skill).is_ok() {
                "ok"
            } else {
                "error"
            },
            skill.display().to_string(),
        );
    }
}

fn check_workflow_config(
    report: &mut DoctorReport,
    paths: &InstallPaths,
    cwd: &Path,
) -> wf_core::config::PanelConfig {
    match wf_store::config::load(&paths.state_root, cwd) {
        Ok(config) => {
            report.add(
                "workflow_config",
                "ok",
                format!(
                    "concurrency {}, backend {:?}, panel {:?}",
                    config.limits.max_concurrent, config.backend.mode, config.panel.preferred
                ),
            );
            if let Ok(global) = wf_store::config::load_global(&paths.state_root)
                && let Some(seconds) = global
                    .retention
                    .clean_days()
                    .and_then(|days| days.checked_mul(86_400))
                && let Ok(cleanup) = super::clean_runs(
                    &paths.state_root,
                    &super::CleanOptions {
                        older_than: std::time::Duration::from_secs(seconds),
                        apply: false,
                        now: std::time::SystemTime::now(),
                    },
                )
            {
                report.add(
                    "workflow_retention",
                    "ok",
                    format!("{} eligible runs", cleanup.candidates.len()),
                );
            }
            config.panel
        }
        Err(error) => {
            report.add("workflow_config", "error", error);
            wf_core::config::PanelConfig::default()
        }
    }
}

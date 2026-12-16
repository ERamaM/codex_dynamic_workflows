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

fn inspect_config(paths: &InstallPaths, report: &mut DoctorReport) {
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
            if doc.get("approval_policy").and_then(toml_edit::Item::as_str) == Some("never") {
                report.add("approval","ok","approval_policy=never: tool approvals may be automatic; requested workflows start directly without elicitation. Sandbox policies still apply.");
            } else {
                report.add("approval","ok","Requested workflows start without a second confirmation; Codex tool and organization/project policies remain external.");
            }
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

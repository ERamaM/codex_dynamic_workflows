#![allow(clippy::unwrap_used)] // All configuration and executable fixtures are temporary.
use codex_wf::commands::{InstallPaths, doctor, install, uninstall};
use std::{future::Future, path::Path, pin::Pin};
use wf_core::{BackendRequest, HostAdminBackend};

#[derive(Debug)]
struct AdminFixture;
impl HostAdminBackend for AdminFixture {
    fn manage(
        &self,
        request: BackendRequest,
    ) -> Pin<Box<dyn Future<Output = Result<String, String>> + Send + '_>> {
        Box::pin(async move {
            match request {
                BackendRequest::Version => Ok("codex-cli 0.167.0\n".into()),
                BackendRequest::RegisterMcp { executable } => Ok(format!(
                    "[mcp_servers.codex-wf]\ncommand = {}\nargs = [\"mcp\"]\n",
                    serde_json::to_string(&executable).unwrap()
                )),
            }
        })
    }
}
#[tokio::test]
async fn install_preserves_existing_user_hooks_and_uninstall_removes_only_own_assets() {
    let root = tempfile::tempdir().unwrap();
    let paths = paths(root.path());
    std::fs::create_dir_all(&paths.codex_home).unwrap();
    let hooks = b"{\"foreign\":\"do not rewrite even whitespace\"}\n";
    std::fs::write(paths.codex_home.join("hooks.json"), hooks).unwrap();
    let original = "# foreign hook settings\n[hooks]\nenabled=true # retained\n";
    std::fs::write(paths.codex_home.join("config.toml"), original).unwrap();
    install(&paths, &AdminFixture).await.unwrap();
    assert!(
        std::fs::read_to_string(paths.codex_home.join("config.toml"))
            .unwrap()
            .contains(original)
    );
    uninstall(&paths).unwrap();
    assert_eq!(
        std::fs::read(paths.codex_home.join("hooks.json")).unwrap(),
        hooks
    );
    assert!(
        std::fs::read_to_string(paths.codex_home.join("config.toml"))
            .unwrap()
            .contains(original)
    );
    assert!(!paths.codex_home.join("skills/loop/SKILL.md").exists());
}
fn paths(root: &Path) -> InstallPaths {
    let binary = root.join("bin café spaces").join(if cfg!(windows) {
        "codex-wf.exe"
    } else {
        "codex-wf"
    });
    std::fs::create_dir_all(binary.parent().unwrap()).unwrap();
    std::fs::write(&binary, b"fixture executable; not invoked").unwrap();
    InstallPaths {
        codex_home: root.join("temporary-codex-home"),
        state_root: root.join("workflow-state"),
        executable: binary,
    }
}

#[tokio::test]
async fn install_handles_inline_mcp_servers_without_panic_and_ignores_trailing_comments() {
    let root = tempfile::tempdir().unwrap();
    let paths = paths(root.path());
    std::fs::create_dir_all(&paths.codex_home).unwrap();
    let config = paths.codex_home.join("config.toml");
    std::fs::write(
        &config,
        "mcp_servers = { other = { command = 'foreign' } } # retained\n",
    )
    .unwrap();
    install(&paths, &AdminFixture).await.unwrap();
    let after = std::fs::read_to_string(&config).unwrap();
    assert!(after.contains("foreign") && after.contains("# retained"));
    let edited = after.replace("# retained", "# edited comment");
    std::fs::write(&config, &edited).unwrap();
    install(&paths, &AdminFixture).await.unwrap();
    assert_eq!(std::fs::read_to_string(&config).unwrap(), edited);
    uninstall(&paths).unwrap();
    let remaining = std::fs::read_to_string(config).unwrap();
    assert!(remaining.contains("foreign") && remaining.contains("# edited comment"));
}

#[test]
fn concurrent_activity_leases_succeed_and_clean_up_on_drop() {
    use codex_wf::commands::activity::ActivityLease;
    let root = tempfile::tempdir().unwrap();
    let gate_file = root.path().join("install.lock");
    let gate = std::fs::File::create(&gate_file).unwrap();
    gate.lock_shared().unwrap();
    let first = ActivityLease::claim(root.path()).unwrap();
    let second = ActivityLease::claim(root.path()).unwrap();
    assert!(ActivityLease::has_active(root.path()).unwrap());
    drop(first);
    assert!(ActivityLease::has_active(root.path()).unwrap());
    drop(second);
    assert!(!ActivityLease::has_active(root.path()).unwrap());
    assert!(
        std::fs::read_dir(root.path().join("processes"))
            .unwrap()
            .next()
            .is_none()
    );
}

#[tokio::test]
async fn interrupted_clean_tombstone_does_not_block_install_uninstall_or_retry_clean() {
    let root = tempfile::tempdir().unwrap();
    let paths = paths(root.path());
    let original = codex_wf::commands::prepare_run(
        &paths.state_root,
        "export const meta={name:'old',description:'interrupted cleanup'}; return 1;",
        &codex_wf::runner::RunConfig::new(root.path().into(), serde_json::Value::Null, None),
    )
    .unwrap();
    std::fs::write(original.path().join(".cleaning"), []).unwrap();
    let tombstone = original
        .path()
        .with_file_name(format!("cleaning-{}", uuid::Uuid::new_v4().simple()));
    std::fs::rename(original.path(), &tombstone).unwrap();
    install(&paths, &AdminFixture).await.unwrap();
    uninstall(&paths).unwrap();
    codex_wf::commands::clean_runs(
        &paths.state_root,
        &codex_wf::commands::CleanOptions {
            older_than: std::time::Duration::ZERO,
            apply: true,
            now: std::time::SystemTime::now(),
        },
    )
    .unwrap();
    assert!(!tombstone.exists());
}

#[tokio::test]
async fn install_and_uninstall_handle_code_review_skill() {
    let root = tempfile::tempdir().unwrap();
    let paths = paths(root.path());
    install(&paths, &AdminFixture).await.unwrap();
    for relative in [
        "skills/code-review/SKILL.md",
        "skills/code-review/agents/openai.yaml",
    ] {
        assert!(paths.codex_home.join(relative).is_file());
    }
    uninstall(&paths).unwrap();
    assert!(!paths.codex_home.join("skills/code-review").exists());
}

#[tokio::test]
async fn code_review_skill_disables_implicit_invocation() {
    let root = tempfile::tempdir().unwrap();
    let paths = paths(root.path());
    install(&paths, &AdminFixture).await.unwrap();
    let yaml = std::fs::read_to_string(
        paths
            .codex_home
            .join("skills/code-review/agents/openai.yaml"),
    )
    .unwrap();
    assert!(yaml.contains("allow_implicit_invocation: false"));
}
#[tokio::test]
async fn install_is_idempotent_and_preserves_comments_and_other_servers() {
    let root = tempfile::tempdir().unwrap();
    let paths = paths(root.path());
    std::fs::create_dir_all(&paths.codex_home).unwrap();
    let config = paths.codex_home.join("config.toml");
    let original = "# top comment\nmodel = \"example\" # inline\n\n[mcp_servers.other]\ncommand = \"foreign\" # retained comment\n";
    std::fs::write(&config, original).unwrap();
    install(&paths, &AdminFixture).await.unwrap();
    let first = std::fs::read_to_string(&config).unwrap();
    assert!(first.contains(original));
    assert!(first.contains("WT_SESSION") && first.contains("TMUX_PANE"));
    assert!(first.contains("codex-wf"));
    assert!(paths.codex_home.join("skills/workflow/SKILL.md").is_file());
    assert!(paths.codex_home.join("skills/monitor/SKILL.md").is_file());
    assert!(paths.codex_home.join("skills/loop/SKILL.md").is_file());
    assert!(first.contains("CODEX_WF_SESSION_HOST"));
    install(&paths, &AdminFixture).await.unwrap();
    assert_eq!(std::fs::read_to_string(config).unwrap(), first);
    assert!(
        std::fs::read_dir(paths.state_root.join("backups"))
            .unwrap()
            .next()
            .is_some()
    );
}
#[test]
fn embedded_skills_and_config_match_repo_files() {
    assert_eq!(
        codex_wf::embedded::MONITOR_SKILL,
        include_str!("../../../skills/monitor/SKILL.md")
    );
    assert_eq!(
        codex_wf::embedded::LOOP_SKILL,
        include_str!("../../../skills/loop/SKILL.md")
    );
    assert_eq!(
        codex_wf::embedded::MCP_CONFIG,
        include_str!("../../../assets/mcp-server.toml")
    );
}
#[tokio::test]
async fn install_copies_binary_and_registers_absolute_path_from_spaces_and_accents() {
    let root = tempfile::tempdir().unwrap();
    let paths = paths(root.path());
    install(&paths, &AdminFixture).await.unwrap();
    let binary = paths.installed_binary();
    assert!(binary.is_absolute());
    assert_eq!(
        std::fs::read(&binary).unwrap(),
        std::fs::read(&paths.executable).unwrap()
    );
    let config = std::fs::read_to_string(paths.codex_home.join("config.toml"))
        .unwrap()
        .parse::<toml_edit::DocumentMut>()
        .unwrap();
    assert_eq!(
        config["mcp_servers"]["codex-wf"]["command"].as_str(),
        binary.to_str()
    );
    assert!(
        doctor(
            &paths,
            &AdminFixture,
            &root.path().join("codex"),
            false,
            root.path()
        )
        .await
        .ok()
    );
}
#[tokio::test]
async fn install_refuses_replacing_binary_with_active_runs() {
    let root = tempfile::tempdir().unwrap();
    let paths = paths(root.path());
    install(&paths, &AdminFixture).await.unwrap();
    let before = std::fs::read(paths.installed_binary()).unwrap();
    let config = std::fs::read(paths.codex_home.join("config.toml")).unwrap();
    std::fs::write(&paths.executable, b"new executable fixture").unwrap();
    let dir = codex_wf::commands::prepare_run(
        &paths.state_root,
        "export const meta={name:'active',description:'lease'}; return 1;",
        &codex_wf::runner::RunConfig::new(root.path().into(), serde_json::Value::Null, None),
    )
    .unwrap();
    let lease = wf_store::RunLock::acquire(&dir).unwrap();
    assert!(install(&paths, &AdminFixture).await.is_err());
    assert_eq!(std::fs::read(paths.installed_binary()).unwrap(), before);
    assert_eq!(
        std::fs::read(paths.codex_home.join("config.toml")).unwrap(),
        config
    );
    drop(lease);
    install(&paths, &AdminFixture).await.unwrap();
    assert_eq!(
        std::fs::read(paths.installed_binary()).unwrap(),
        b"new executable fixture"
    );
}
#[tokio::test]
async fn active_mcp_and_hosted_sessions_prevent_install_and_uninstall() {
    let root = tempfile::tempdir().unwrap();
    let paths = paths(root.path());
    install(&paths, &AdminFixture).await.unwrap();
    let host = wf_watch::SessionHost::claim(
        &paths.state_root,
        "host",
        &paths.codex_home,
        &root.path().join("sock"),
    )
    .unwrap();
    let mcp = codex_wf::commands::activity::ActivityLease::claim(&paths.state_root).unwrap();
    assert!(install(&paths, &AdminFixture).await.is_err());
    assert!(uninstall(&paths).is_err());
    drop(mcp);
    assert!(install(&paths, &AdminFixture).await.is_err());
    assert!(uninstall(&paths).is_err());
    drop(host);
    uninstall(&paths).unwrap();
    assert!(!paths.installed_binary().exists());
}
#[tokio::test]
async fn uninstall_keeps_runs_unless_purge() {
    let root = tempfile::tempdir().unwrap();
    let paths = paths(root.path());
    install(&paths, &AdminFixture).await.unwrap();
    let dir = codex_wf::commands::prepare_run(
        &paths.state_root,
        "export const meta={name:'kept',description:'own run'}; return 1;",
        &codex_wf::runner::RunConfig::new(root.path().into(), serde_json::Value::Null, None),
    )
    .unwrap();
    uninstall(&paths).unwrap();
    assert!(dir.path().is_dir());
    assert!(!paths.installed_binary().exists());
    install(&paths, &AdminFixture).await.unwrap();
    codex_wf::commands::uninstall_with_purge(&paths, true).unwrap();
    assert!(!dir.path().exists());
    assert!(
        paths.executable.is_file(),
        "the user's extracted package is not managed installation data"
    );
}
#[tokio::test]
async fn purge_preserves_worktree_data_and_still_removes_installation() {
    let root = tempfile::tempdir().unwrap();
    let paths = paths(root.path());
    install(&paths, &AdminFixture).await.unwrap();
    let dir = codex_wf::commands::prepare_run(
        &paths.state_root,
        "export const meta={name:'tree',description:'retained data'}; return 1;",
        &codex_wf::runner::RunConfig::new(root.path().into(), serde_json::Value::Null, None),
    )
    .unwrap();
    let data = dir.path().join("worktrees/retained/user.txt");
    std::fs::create_dir_all(data.parent().unwrap()).unwrap();
    std::fs::write(&data, "uncommitted work").unwrap();
    let report = codex_wf::commands::uninstall_with_purge(&paths, true).unwrap();
    assert!(
        report
            .warnings
            .iter()
            .any(|message| message.contains("worktree"))
    );
    assert_eq!(std::fs::read_to_string(data).unwrap(), "uncommitted work");
    assert!(!paths.installed_binary().exists());
}
#[tokio::test]
async fn uninstall_removes_only_own_entries_and_keeps_runs_and_user_files() {
    let root = tempfile::tempdir().unwrap();
    let paths = paths(root.path());
    install(&paths, &AdminFixture).await.unwrap();
    let config = paths.codex_home.join("config.toml");
    let mut source = std::fs::read_to_string(&config).unwrap();
    source.push_str("\n[mcp_servers.other]\ncommand = \"retained\"\n");
    std::fs::write(&config, source).unwrap();
    let extra = paths.codex_home.join("skills/workflow/user-note.txt");
    std::fs::write(&extra, "mine").unwrap();
    let run = paths.state_root.join("runs/retained");
    std::fs::create_dir_all(&run).unwrap();
    uninstall(&paths).unwrap();
    let after = std::fs::read_to_string(config).unwrap();
    assert!(after.contains("retained"));
    assert!(!after.contains("mcp_servers.codex-wf"));
    assert!(extra.is_file());
    assert!(run.is_dir());
    assert!(!paths.codex_home.join("skills/workflow/SKILL.md").exists());
    uninstall(&paths).unwrap();
}
#[tokio::test]
async fn install_refuses_reserved_server_collision_and_user_modified_skills() {
    let root = tempfile::tempdir().unwrap();
    let paths = paths(root.path());
    std::fs::create_dir_all(&paths.codex_home).unwrap();
    let config = paths.codex_home.join("config.toml");
    let foreign = "[mcp_servers.codex-wf]\nurl = \"https://example.invalid/mcp\"\n";
    std::fs::write(&config, foreign).unwrap();
    assert!(install(&paths, &AdminFixture).await.is_err());
    assert_eq!(std::fs::read_to_string(&config).unwrap(), foreign);
    std::fs::write(config, "").unwrap();
    install(&paths, &AdminFixture).await.unwrap();
    let skill = paths.codex_home.join("skills/workflow/SKILL.md");
    std::fs::write(&skill, "user modification").unwrap();
    assert!(install(&paths, &AdminFixture).await.is_err());
    uninstall(&paths).unwrap();
    assert_eq!(std::fs::read_to_string(skill).unwrap(), "user modification");
}
#[tokio::test]
async fn doctor_warns_about_old_skill_without_touching_it_and_flags_mnt_codex() {
    let root = tempfile::tempdir().unwrap();
    let paths = paths(root.path());
    install(&paths, &AdminFixture).await.unwrap();
    let old = paths.codex_home.join("skills/codex-dynamic-workflows");
    std::fs::create_dir_all(&old).unwrap();
    let oldfile = old.join("SKILL.md");
    std::fs::write(&oldfile, "legacy").unwrap();
    let report = doctor(
        &paths,
        &AdminFixture,
        Path::new("/mnt/c/codex.exe"),
        true,
        root.path(),
    )
    .await;
    assert!(
        report
            .checks
            .iter()
            .any(|c| c.name == "old_skill" && c.level == "warning")
    );
    assert!(
        report
            .checks
            .iter()
            .any(|c| c.name == "native_codex" && c.level == "error")
    );
    assert_eq!(std::fs::read_to_string(oldfile).unwrap(), "legacy");
}

#[cfg(unix)]
#[tokio::test]
async fn install_refuses_linked_skill_ancestor_without_writing_outside_home() {
    let root = tempfile::tempdir().unwrap();
    let paths = paths(root.path());
    let outside = root.path().join("outside");
    std::fs::create_dir_all(outside.join("workflow/references")).unwrap();
    std::fs::create_dir_all(&paths.codex_home).unwrap();
    std::os::unix::fs::symlink(&outside, paths.codex_home.join("skills")).unwrap();
    assert!(install(&paths, &AdminFixture).await.is_err());
    assert!(!outside.join("workflow/SKILL.md").exists());
}

#[tokio::test]
async fn doctor_flags_disabled_or_incomplete_mcp_registration() {
    let root = tempfile::tempdir().unwrap();
    let paths = paths(root.path());
    install(&paths, &AdminFixture).await.unwrap();
    let config = paths.codex_home.join("config.toml");
    let mut doc = std::fs::read_to_string(&config)
        .unwrap()
        .parse::<toml_edit::DocumentMut>()
        .unwrap();
    doc["mcp_servers"]["codex-wf"]["enabled"] = toml_edit::value(false);
    std::fs::write(&config, doc.to_string()).unwrap();
    let report = doctor(&paths, &AdminFixture, &paths.executable, false, root.path()).await;
    assert!(
        report
            .checks
            .iter()
            .any(|c| c.name == "mcp" && c.level == "error")
    );
}

#[tokio::test]
async fn install_recovers_ownership_when_manifest_commit_was_interrupted() {
    let root = tempfile::tempdir().unwrap();
    let paths = paths(root.path());
    install(&paths, &AdminFixture).await.unwrap();
    let committed = paths.state_root.join("install.json");
    let pending = paths.state_root.join("install.pending.json");
    std::fs::rename(&committed, &pending).unwrap();
    install(&paths, &AdminFixture).await.unwrap();
    assert!(committed.is_file());
    assert!(!pending.exists());
    uninstall(&paths).unwrap();
}

#[tokio::test]
async fn install_forwards_wezterm_kitty_zellij_and_vscode_env_vars() {
    let root = tempfile::tempdir().unwrap();
    let paths = paths(root.path());
    install(&paths, &AdminFixture).await.unwrap();
    let doc: toml_edit::DocumentMut = std::fs::read_to_string(paths.codex_home.join("config.toml"))
        .unwrap()
        .parse()
        .unwrap();
    let forwarded = doc["mcp_servers"]["codex-wf"]["env_vars"]
        .as_array()
        .unwrap();
    for name in [
        "WEZTERM_PANE",
        "KITTY_WINDOW_ID",
        "KITTY_LISTEN_ON",
        "ZELLIJ",
        "TERM_PROGRAM",
        "VSCODE_PID",
    ] {
        assert!(
            forwarded.iter().any(|entry| entry.as_str() == Some(name)),
            "missing {name}"
        );
    }
    std::fs::write(
        paths.state_root.join("config.toml"),
        "[panel]\npreferred = 'manual'\n",
    )
    .unwrap();
    let report = doctor(&paths, &AdminFixture, &paths.executable, false, root.path()).await;
    assert!(
        report.checks.iter().any(
            |check| check.name == "terminal" && check.message.contains("configured for manual")
        )
    );
}

#[tokio::test]
async fn uninstall_recovers_interrupted_first_install() {
    let root = tempfile::tempdir().unwrap();
    let paths = paths(root.path());
    install(&paths, &AdminFixture).await.unwrap();
    let pending = paths.state_root.join("install.pending.json");
    std::fs::rename(paths.state_root.join("install.json"), &pending).unwrap();
    assert!(uninstall(&paths).unwrap().changed);
    assert!(!pending.exists());
    assert!(!paths.installed_binary().exists());
    assert!(!paths.codex_home.join("skills/workflow/SKILL.md").exists());
}

#[tokio::test]
async fn doctor_reports_invalid_config_toml() {
    let root = tempfile::tempdir().unwrap();
    let paths = paths(root.path());
    install(&paths, &AdminFixture).await.unwrap();
    std::fs::write(paths.state_root.join("config.toml"), "[limits\ninvalid").unwrap();
    let report = doctor(&paths, &AdminFixture, &paths.executable, false, root.path()).await;
    assert!(report.checks.iter().any(|check| {
        check.name == "workflow_config"
            && check.level == "error"
            && check.message.contains("config.toml")
    }));
}

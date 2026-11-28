#![allow(clippy::unwrap_used)] // Pure command planning and test assertions only.
use codex_wf::terminal::{
    CommandSpec, ExtendedTerminals, PanelPlan, Platform, TerminalEnv, open_with, plan_panel,
};
use std::path::{Path, PathBuf};
fn env(platform: Platform) -> TerminalEnv {
    TerminalEnv {
        extended: ExtendedTerminals::default(),
        platform,
        tmux: None,
        tmux_pane: None,
        wt_session: None,
        distro: None,
        executable: PathBuf::from("/tools/codex-wf"),
        state_root: PathBuf::from("/private/state"),
        wt: Some("wt.exe".into()),
        tmux_program: Some("tmux".into()),
        console_host: Some("conhost.exe".into()),
    }
}
#[test]
fn tmux_uses_direct_arguments_and_keeps_the_calling_pane_focused() {
    let mut env = env(Platform::Linux);
    env.tmux = Some("session".into());
    env.tmux_pane = Some("%12".into());
    let PanelPlan::Tmux(command) = plan_panel(&env, "run-test", Path::new("/repo")) else {
        unreachable!()
    };
    assert_eq!(command.program, PathBuf::from("tmux"));
    assert!(command.args.windows(2).any(|p| p == ["-t", "%12"]));
    assert!(command.args.contains(&"-d".into()));
    assert!(
        command
            .args
            .windows(3)
            .any(|p| p == ["/tools/codex-wf", "watch", "run-test"])
    );
}
#[test]
fn wsl_terminal_gets_distro_and_cwd_from_environment_as_single_arguments() {
    let mut env = env(Platform::Linux);
    env.wt_session = Some("session".into());
    env.distro = Some("Mi distro".into());
    let cwd = Path::new("/home/test/repo café 'quoted'");
    let PanelPlan::WindowsTerminal(command) = plan_panel(&env, "run-test", cwd) else {
        unreachable!()
    };
    assert!(command.args.windows(2).any(|p| p == ["-d", "Mi distro"]));
    assert!(
        command
            .args
            .windows(2)
            .any(|p| p == ["--cd", cwd.to_str().unwrap()])
    );
    assert!(
        command
            .args
            .windows(2)
            .any(|p| p == ["--state-root", "/private/state"])
    );
    assert!(
        command
            .args
            .ends_with(&[";".into(), "move-focus".into(), "previous".into()])
    );
    assert!(command.focus.is_none());
}
#[test]
fn powershell_in_windows_terminal_splits_and_fallback_opens_a_native_window() {
    let mut env = env(Platform::Windows);
    env.wt_session = Some("session".into());
    let PanelPlan::WindowsTerminal(command) =
        plan_panel(&env, "run-test", Path::new("C:/repo café"))
    else {
        unreachable!()
    };
    assert!(command.args.windows(2).any(|p| p == ["-d", "C:/repo café"]));
    assert!(!command.args.contains(&"wsl.exe".into()));
    env.wt_session = None;
    assert!(matches!(
        plan_panel(&env, "run-test", Path::new("C:/repo")),
        PanelPlan::NewWindow(_)
    ));
}
#[test]
fn linux_without_terminal_or_missing_tmux_pane_returns_a_safe_manual_command() {
    let mut env = env(Platform::Linux);
    env.executable = "/tools/café 'quoted'/codex-wf".into();
    let PanelPlan::Manual { command, .. } = plan_panel(&env, "run-test", Path::new("/repo")) else {
        unreachable!()
    };
    assert!(
        command.contains("watch")
            && command.contains("run-test")
            && command.contains("--state-root")
    );
    env.tmux = Some("session".into());
    env.tmux_pane = None;
    assert!(matches!(
        plan_panel(&env, "run-test", Path::new("/repo")),
        PanelPlan::Manual { .. }
    ));
}
#[test]
fn spawn_failure_falls_back_to_manual_and_split_returns_focus_in_one_invocation() {
    let mut env = env(Platform::Windows);
    env.wt_session = Some("session".into());
    let result = open_with(&env, "run-test", Path::new("C:/repo"), |_| {
        Err("cannot launch".into())
    });
    assert!(!result.opened);
    assert!(result.warning.unwrap().contains("cannot launch"));
    assert!(result.command.contains("run-test"));
    let mut calls = 0;
    let result = open_with(&env, "run-test", Path::new("C:/repo"), |_: &CommandSpec| {
        calls += 1;
        Ok(())
    });
    assert!(result.opened);
    assert_eq!(calls, 1);
    assert!(result.warning.is_none());
}

#[test]
fn wt_command_escapes_semicolons_and_strips_windows_verbatim_prefix() {
    let mut env = env(Platform::Windows);
    env.wt_session = Some("session".into());
    env.executable = PathBuf::from(r"\\?\C:\Tools;bin\codex-wf.exe");
    let cwd = Path::new(r"\\?\C:\Repo;work\;child");
    let PanelPlan::WindowsTerminal(command) = plan_panel(&env, "run-test", cwd) else {
        unreachable!()
    };
    assert!(
        command
            .args
            .windows(2)
            .any(|args| args == ["-d", r"C:\Repo\;work\\;child"])
    );
    assert!(
        command
            .args
            .iter()
            .any(|arg| arg == r"C:\Tools\;bin\codex-wf.exe")
    );
    assert_eq!(command.cwd, PathBuf::from(r"C:\Repo;work\;child"));
    assert_eq!(command.args.iter().filter(|arg| *arg == ";").count(), 1);
}

#[test]
fn plan_panel_supports_wezterm_kitty_zellij_and_respects_config_preference() {
    use codex_wf::terminal::plan_configured_panel;
    use wf_core::config::{PanelConfig, PanelPreference};
    let mut env = env(Platform::Linux);
    env.extended.wezterm = Some(("/tools/wezterm".into(), "15".into()));
    env.extended.kitty = Some((
        "/tools/kitten".into(),
        "17".into(),
        "unix:/account/kitty".into(),
    ));
    env.extended.zellij = Some("/tools/zellij".into());
    let root = Path::new("/fixture root");
    for (preferred, label, switches) in [
        (
            PanelPreference::Wezterm,
            "WezTerm split",
            ["split-pane", "--percent", "37"],
        ),
        (
            PanelPreference::Kitty,
            "Kitty split",
            ["launch", "--location=vsplit", "--keep-focus"],
        ),
        (
            PanelPreference::Zellij,
            "Zellij split",
            ["new-pane", "--direction", "right"],
        ),
    ] {
        let plan = plan_configured_panel(
            &env,
            "run-test",
            root,
            &PanelConfig {
                preferred,
                split_size: 0.37,
                ..PanelConfig::default()
            },
        );
        let PanelPlan::NativeSplit { terminal, command } = plan else {
            panic!("unexpected plan: {plan:?}");
        };
        assert_eq!(terminal, label);
        for switch in switches {
            assert!(
                command.args.iter().any(|value| value == switch),
                "{command:?}"
            );
        }
        assert!(command.args.iter().any(|value| value == "run-test"));
        assert_eq!(command.cwd, root);
    }
    let config = PanelConfig {
        preferred: PanelPreference::Web,
        ..PanelConfig::default()
    };
    assert!(
        matches!(plan_configured_panel(&env,"run-test",root,&config), PanelPlan::Manual {command,..} if command.contains("'ui'"))
    );
}

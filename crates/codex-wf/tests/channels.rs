#![allow(clippy::unwrap_used, clippy::panic)] // Focused CLI fixtures and assertions only.
use clap::Parser as _;
use codex_wf::{
    cli::{ChannelsCommand, Cli, Command},
    commands::channels::{CLI_OWNER, CLI_SESSION, execute},
};
use std::path::Path;

fn parse(args: &[&str]) -> Cli {
    Cli::try_parse_from(args.iter().copied()).unwrap()
}

fn channels_command(cli: Cli) -> ChannelsCommand {
    let Command::Channels { command, .. } = cli.command else {
        panic!("expected channels command");
    };
    command
}

#[test]
fn cli_parses_explicit_channel_subcommands() {
    let cases = [
        vec![
            "codex-wf",
            "channels",
            "create",
            "--id",
            "sub",
            "--source-id",
            "file",
            "--kind",
            "file",
            "--filter",
            "docs/",
            "--expires-at",
            "2000000",
        ],
        vec!["codex-wf", "channels", "list"],
        vec!["codex-wf", "channels", "pause", "sub"],
        vec!["codex-wf", "channels", "resume", "sub"],
        vec!["codex-wf", "channels", "delete", "sub"],
        vec!["codex-wf", "channels", "pending"],
        vec!["codex-wf", "channels", "pending", "--cursor", "7"],
        vec!["codex-wf", "channels", "ack", "3"],
        vec!["codex-wf", "channels", "ack", "--cursor", "3"],
        vec!["codex-wf", "channels", "failures"],
        vec!["codex-wf", "channels", "failures", "4"],
        vec!["codex-wf", "channels", "replay", "5"],
        vec!["codex-wf", "channels", "replay", "--cursor", "5"],
        vec![
            "codex-wf",
            "channels",
            "poll-file",
            "file",
            "docs/event.txt",
        ],
        vec![
            "codex-wf",
            "channels",
            "poll-file",
            "--source-id",
            "file",
            "--relative",
            "docs/event.txt",
        ],
        vec![
            "codex-wf",
            "channels",
            "authorize-rule",
            "--id",
            "rule",
            "--source-id",
            "ci",
            "--kind",
            "ci",
            "--expires-at",
            "9999999999999",
            "--workflow",
            "review",
            "--digest",
            "abc",
            "--sandbox",
            "read-only",
            "--args",
            "{}",
        ],
        vec!["codex-wf", "channels", "trigger", "rule", "--cursor", "8"],
        vec!["codex-wf", "channels", "trigger", "rule", "8"],
    ];
    for case in cases {
        let args: Vec<&str> = case;
        assert!(
            Cli::try_parse_from(args.iter().copied()).is_ok(),
            "{args:?}"
        );
    }
    assert!(matches!(
        channels_command(parse(&["codex-wf", "channels", "list"])),
        ChannelsCommand::List
    ));
    assert_eq!(CLI_OWNER, "cli");
    assert_eq!(CLI_SESSION, "local");
}

#[test]
fn cli_refuses_arbitrary_ingest_and_retired_operations() {
    for args in [
        vec!["codex-wf", "channels", "ingest", "--event", "{}"],
        vec!["codex-wf", "channels", "sent", "1"],
        vec!["codex-wf", "channels", "fail", "1"],
        vec![
            "codex-wf",
            "channels",
            "create",
            "--id",
            "sub",
            "--source-id",
            "file",
            "--expires-at",
            "2000000",
        ],
    ] {
        assert!(
            Cli::try_parse_from(args.iter().copied()).is_err(),
            "{args:?}"
        );
    }
}

#[test]
fn create_is_strictly_notify_only_and_rejects_workflow_actions() {
    let root = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    for action in [
        r#"{"workflow":"review","digest":"abc"}"#,
        r#""workflow""#,
        "notify-all",
    ] {
        let cli = parse(&[
            "codex-wf",
            "channels",
            "create",
            "--id",
            "sub",
            "--source-id",
            "file",
            "--kind",
            "file",
            "--expires-at",
            "2000000",
            "--action",
            action,
        ]);
        let command = channels_command(cli);
        let error = execute(root.path(), Some(project.path()), &command, 1_000_000).unwrap_err();
        assert!(error.contains("notify"), "{error}");
    }
}

#[test]
fn relative_project_is_rejected_before_dispatch() {
    let root = tempfile::tempdir().unwrap();
    let cli = parse(&["codex-wf", "channels", "list"]);
    let command = channels_command(cli);
    let error = execute(
        root.path(),
        Some(Path::new("relative/repo")),
        &command,
        1_000_000,
    )
    .unwrap_err();
    assert!(error.contains("absolute"), "{error}");
}

#[test]
fn authorize_rule_rejects_invalid_args_json_before_rule_dispatch() {
    let root = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let cli = parse(&[
        "codex-wf",
        "channels",
        "authorize-rule",
        "--id",
        "rule",
        "--source-id",
        "ci",
        "--kind",
        "ci",
        "--expires-at",
        "2000000",
        "--workflow",
        "review",
        "--digest",
        "abc",
        "--sandbox",
        "read-only",
        "--args",
        "{not-json}",
    ]);
    let command = channels_command(cli);
    let error = execute(root.path(), Some(project.path()), &command, 1_000_000).unwrap_err();
    assert!(error.contains("args"), "{error}");
}

#[test]
fn channel_lifecycle_round_trips_through_cli_commands() {
    let root = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let now = 1_000_000;
    let create = channels_command(parse(&[
        "codex-wf",
        "channels",
        "create",
        "--id",
        "sub-1",
        "--source-id",
        "file",
        "--kind",
        "file",
        "--filter",
        "docs/",
        "--expires-at",
        "2000000",
    ]));
    execute(root.path(), Some(project.path()), &create, now).unwrap();
    let listed = execute(
        root.path(),
        Some(project.path()),
        &channels_command(parse(&["codex-wf", "channels", "list"])),
        now,
    )
    .unwrap();
    assert!(listed.to_string().contains("sub-1"));
    for args in [
        vec!["codex-wf", "channels", "pause", "sub-1"],
        vec!["codex-wf", "channels", "resume", "sub-1"],
        vec!["codex-wf", "channels", "pending"],
        vec!["codex-wf", "channels", "delete", "sub-1"],
    ] {
        let command = channels_command(parse(&args));
        execute(root.path(), Some(project.path()), &command, now).unwrap();
    }
}

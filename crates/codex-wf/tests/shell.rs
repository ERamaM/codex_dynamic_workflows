use clap::Parser;
use codex_wf::cli::Cli;

#[test]
fn shell_requires_an_explicit_interactive_invocation() {
    assert!(Cli::try_parse_from(["codex-wf", "shell"]).is_ok());
    assert!(Cli::try_parse_from(["codex-wf", "shell", "--resume", "bad/path"]).is_err());
    assert!(Cli::try_parse_from(["codex-wf", "shell", "--sandbox", "invalid"]).is_err());
}

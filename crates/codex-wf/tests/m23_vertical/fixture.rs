//! Synthetic Git repositories for the offline M23-T1 vertical acceptance.

use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum GitFormat {
    Sha1,
    Sha256,
}

impl GitFormat {
    pub(super) const fn name(self) -> &'static str {
        match self {
            Self::Sha1 => "sha1",
            Self::Sha256 => "sha256",
        }
    }

    pub(super) const fn hash_len(self) -> usize {
        match self {
            Self::Sha1 => 40,
            Self::Sha256 => 64,
        }
    }
}

#[derive(Debug)]
pub(super) struct RepoCase {
    _temp: tempfile::TempDir,
    pub(super) repo: PathBuf,
    pub(super) state: PathBuf,
    pub(super) head: String,
    pub(super) object_format: String,
    pub(super) identity: String,
}

pub(super) fn create(format: GitFormat) -> RepoCase {
    let temp = tempfile::tempdir().expect("temporary M23 fixture");
    let root = temp.path();
    let repo = root.join("repo");
    let state = root.join("state");
    let codex_home = root.join("codex-home");
    let empty_config = root.join("gitconfig-empty");
    fs::create_dir_all(&repo).expect("create fixture repo");
    fs::create_dir_all(&state).expect("create fixture state");
    fs::create_dir_all(&codex_home).expect("create fixture codex home");
    fs::write(&empty_config, b"").expect("create empty git config");
    fs::write(
        state.join("config.toml"),
        "auto_resume_quota = true\n\n[panel]\nauto_open = false\npreferred = 'manual'\n",
    )
    .expect("write fixture config");
    init_repository(&repo, format, &empty_config);
    let head = git_text(&repo, &["rev-parse", "HEAD"], &empty_config);
    let object_format = git_text(&repo, &["rev-parse", "--show-object-format"], &empty_config);
    let identity = git_text(&repo, &["log", "-1", "--format=%an <%ae>"], &empty_config);
    RepoCase {
        _temp: temp,
        repo,
        state,
        head,
        object_format,
        identity,
    }
}

fn init_repository(repo: &Path, format: GitFormat, empty_config: &Path) {
    let name = format.name();
    let object_format = format!("--object-format={name}");
    run_git(
        repo,
        &["init", object_format.as_str(), "--initial-branch=main"],
        empty_config,
    );
    for (key, value) in [
        ("user.name", "M23 Fixture"),
        ("user.email", "m23@example.invalid"),
        ("commit.gpgsign", "false"),
        ("tag.gpgSign", "false"),
        ("core.autocrlf", "false"),
    ] {
        run_git(repo, &["config", key, value], empty_config);
    }
    let source = repo.join("src");
    fs::create_dir_all(&source).expect("create fixture source");
    fs::write(source.join("value.txt"), "value = \"original\"\n").expect("write fixture file");
    run_git(repo, &["add", "--", "src/value.txt"], empty_config);
    run_git(
        repo,
        &["commit", "-m", "m23 synthetic fixture"],
        empty_config,
    );
}

fn run_git(repo: &Path, args: &[&str], empty_config: &Path) {
    let output = git_command(repo, args, empty_config)
        .output()
        .expect("launch git");
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn git_text(repo: &Path, args: &[&str], empty_config: &Path) -> String {
    let output = git_command(repo, args, empty_config)
        .output()
        .expect("launch git");
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout)
        .expect("git output is UTF-8")
        .trim()
        .to_owned()
}

fn git_command(repo: &Path, args: &[&str], empty_config: &Path) -> Command {
    let mut command = Command::new("git");
    for (name, _) in std::env::vars_os() {
        if name
            .to_string_lossy()
            .to_ascii_uppercase()
            .starts_with("GIT_")
        {
            command.env_remove(name);
        }
    }
    command
        .current_dir(repo)
        .args([
            "-c",
            "init.defaultBranch=main",
            "-c",
            "core.autocrlf=false",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", empty_config)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_AUTHOR_NAME", "M23 Fixture")
        .env("GIT_AUTHOR_EMAIL", "m23@example.invalid")
        .env("GIT_COMMITTER_NAME", "M23 Fixture")
        .env("GIT_COMMITTER_EMAIL", "m23@example.invalid");
    command
}

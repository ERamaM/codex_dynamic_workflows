//! Project checks that behave the same in `PowerShell` and bash.
//!
//! - `cargo xtask check`: formatting and lints.
//! - `cargo xtask ci`: `check` plus tests, docs and dependency policy.

use clap::Parser;
use std::env;
#[derive(Debug, Parser)]
#[command(version)]
struct Cli {
    #[command(subcommand)]
    task: Task,
}
#[derive(Debug, clap::Subcommand)]
enum Task {
    Check,
    Ci,
    Package(xtask::package::PackageOptions),
    Smoke(xtask::smoke::SmokeOptions),
}
use std::path::Path;
use std::process::{Command, ExitCode};

const CHECK: &[(&str, &[&str])] = &[
    ("cargo", &["fmt", "--all", "--check"]),
    (
        "cargo",
        &[
            "clippy",
            "--workspace",
            "--all-targets",
            "--all-features",
            "--locked",
            "--",
            "-D",
            "warnings",
        ],
    ),
];

const CI_EXTRA: &[(&str, &[&str])] = &[
    (
        "cargo",
        &[
            "doc",
            "--workspace",
            "--no-deps",
            "--document-private-items",
            "--locked",
        ],
    ),
    ("cargo", &["deny", "--locked", "check"]),
];

fn test_steps(windows: bool) -> [&'static [&'static str]; 2] {
    let workspace = &[
        "test",
        "--workspace",
        "--all-features",
        "--locked",
        "--exclude",
        "xtask",
    ];
    // Integration tests rebuild the xtask executable itself. Isolate only that
    // package on Windows, where the running orchestration binary is locked.
    let xtask: &'static [&'static str] = if windows {
        &[
            "test",
            "-p",
            "xtask",
            "--all-features",
            "--locked",
            "--target",
            env!("XTASK_HOST"),
        ]
    } else {
        &["test", "-p", "xtask", "--all-features", "--locked"]
    };
    [workspace, xtask]
}
fn run(program: &str, args: &[&str]) -> bool {
    println!("\n==> {program} {}", args.join(" "));
    let mut command = Command::new(program);
    command.args(args);
    if args.first() == Some(&"doc") {
        command.env("RUSTDOCFLAGS", "-D warnings");
    }
    match command.status() {
        Ok(status) => status.success(),
        Err(error) => {
            eprintln!("error: could not start {program}: {error}");
            false
        }
    }
}

fn run_all(steps: &[(&str, &[&str])]) -> bool {
    steps.iter().all(|(program, args)| run(program, args))
}

/// Build output in a synced folder is slow and can clash with file locks.
fn target_dir_is_synced(target_dir: Option<&str>, current_dir: &Path) -> bool {
    let target = target_dir.map_or_else(|| current_dir.join("target"), |dir| current_dir.join(dir));
    target
        .to_string_lossy()
        .to_ascii_lowercase()
        .contains("onedrive")
}
fn warn_if_target_dir_is_synced() {
    let target_dir = env::var("CARGO_TARGET_DIR").ok();
    let Ok(current_dir) = env::current_dir() else {
        return;
    };
    if target_dir_is_synced(target_dir.as_deref(), &current_dir) {
        eprintln!(
            "warning: build output is inside OneDrive; set CARGO_TARGET_DIR to a folder outside it"
        );
    }
}

fn main() -> ExitCode {
    let task = Cli::parse().task;
    warn_if_target_dir_is_synced();
    let passed = match task {
        Task::Check => run_all(CHECK),
        Task::Ci => {
            run_all(CHECK)
                && test_steps(cfg!(windows))
                    .iter()
                    .all(|args| run("cargo", args))
                && run_all(CI_EXTRA)
        }
        Task::Smoke(options) => {
            match workspace_root().and_then(|root| xtask::smoke::run(&root, &options)) {
                Ok(_) => return ExitCode::SUCCESS,
                Err(error) => {
                    eprintln!("{error}");
                    return ExitCode::FAILURE;
                }
            }
        }
        Task::Package(options) => {
            let result = workspace_root().and_then(|root| xtask::package::run(&root, &options));
            match result {
                Ok(path) => {
                    println!("{}", path.display());
                    return ExitCode::SUCCESS;
                }
                Err(error) => {
                    eprintln!("package failed: {error}");
                    return ExitCode::FAILURE;
                }
            }
        }
    };
    if passed {
        println!("\nAll checks passed.");
        ExitCode::SUCCESS
    } else {
        eprintln!("\nChecks failed.");
        ExitCode::FAILURE
    }
}

fn workspace_root() -> Result<std::path::PathBuf, String> {
    let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
    cwd.ancestors()
        .find(|p| p.join("Cargo.toml").is_file() && p.join("xtask/Cargo.toml").is_file())
        .map(Path::to_path_buf)
        .ok_or_else(|| "run xtask inside the codex-wf workspace".into())
}

#[cfg(test)]
mod tests {
    use super::{target_dir_is_synced, test_steps};
    use std::path::Path;

    #[test]
    fn ci_tests_do_not_replace_the_running_windows_xtask() {
        let [workspace, xtask] = test_steps(true);
        assert!(
            workspace
                .windows(2)
                .any(|pair| pair == ["--exclude", "xtask"])
        );
        assert!(!workspace.contains(&"--target"));
        assert!(
            xtask
                .windows(2)
                .any(|pair| pair == ["--target", env!("XTASK_HOST")])
        );
        assert!(!test_steps(false)[1].contains(&"--target"));
    }

    #[test]
    fn relative_target_inside_onedrive_is_flagged() {
        let repo = Path::new("/home/me/OneDrive/repo");
        assert!(target_dir_is_synced(Some("cache/target"), repo));
    }
    #[test]
    fn default_target_inside_onedrive_is_flagged() {
        let repo = Path::new("C:/Users/me/OneDrive/Desktop/repo");
        assert!(target_dir_is_synced(None, repo));
    }

    #[test]
    fn external_target_dir_is_not_flagged() {
        let (repo, target) = if cfg!(windows) {
            ("C:/Users/me/OneDrive/Desktop/repo", "C:/cache/target")
        } else {
            ("/home/me/OneDrive/Desktop/repo", "/var/cache/target")
        };
        assert!(!target_dir_is_synced(Some(target), Path::new(repo)));
    }
}

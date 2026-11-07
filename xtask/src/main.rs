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
        &["test", "--workspace", "--all-features", "--locked"],
    ),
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

// Cargo test may rebuild this binary through integration-test feature unification.
// Windows locks a running executable, so test binaries use the explicit native
// target directory while the orchestration binary remains in target/debug.
fn command_args(args: &[&str], windows: bool) -> Vec<String> {
    let mut result: Vec<_> = args.iter().map(|arg| (*arg).to_string()).collect();
    if windows && args.first() == Some(&"test") {
        result.extend([
            "--target".into(),
            format!("{}-pc-windows-msvc", std::env::consts::ARCH),
        ]);
    }
    result
}
fn run(program: &str, args: &[&str]) -> bool {
    let args = command_args(args, cfg!(windows));
    println!("\n==> {program} {}", args.join(" "));
    let mut command = Command::new(program);
    command.args(&args);
    if args.first().is_some_and(|arg| arg == "doc") {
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
    let is_synced = |path: &str| path.to_ascii_lowercase().contains("onedrive");
    match target_dir {
        Some(dir) => is_synced(dir),
        None => is_synced(&current_dir.to_string_lossy()),
    }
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
        Task::Ci => run_all(CHECK) && run_all(CI_EXTRA),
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
        .find(|p| p.join("xtask/Cargo.toml").is_file() && p.join("specs/README.md").is_file())
        .map(Path::to_path_buf)
        .ok_or_else(|| "run xtask inside the codex-wf workspace".into())
}

#[cfg(test)]
mod tests {
    use super::{command_args, target_dir_is_synced};
    use std::path::Path;

    #[test]
    fn ci_tests_do_not_replace_the_running_windows_xtask() {
        let args = command_args(&["test", "--workspace"], true);
        assert!(
            args.windows(2)
                .any(|pair| pair[0] == "--target" && pair[1].ends_with("-pc-windows-msvc"))
        );
        assert_eq!(
            command_args(&["test", "--workspace"], false),
            ["test", "--workspace"]
        );
    }
    #[test]
    fn default_target_inside_onedrive_is_flagged() {
        let repo = Path::new("C:/Users/me/OneDrive/Desktop/repo");
        assert!(target_dir_is_synced(None, repo));
    }

    #[test]
    fn external_target_dir_is_not_flagged() {
        let repo = Path::new("C:/Users/me/OneDrive/Desktop/repo");
        assert!(!target_dir_is_synced(Some("C:/cache/target"), repo));
    }
}

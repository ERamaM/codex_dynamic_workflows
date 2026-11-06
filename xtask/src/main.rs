//! Project checks that behave the same in `PowerShell` and bash.
//!
//! - `cargo xtask check`: formatting and lints.
//! - `cargo xtask ci`: `check` plus tests, docs and dependency policy.

use std::env;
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
    let task = env::args().nth(1);
    warn_if_target_dir_is_synced();
    let passed = match task.as_deref() {
        Some("check") => run_all(CHECK),
        Some("ci") => run_all(CHECK) && run_all(CI_EXTRA),
        _ => {
            eprintln!("usage: cargo xtask <check|ci>");
            return ExitCode::from(2);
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

#[cfg(test)]
mod tests {
    use super::target_dir_is_synced;
    use std::path::Path;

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

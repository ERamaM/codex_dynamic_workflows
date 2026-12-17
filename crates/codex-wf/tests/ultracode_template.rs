#![allow(clippy::unwrap_used)] // Temporary CLI homes and fixture assertions only.
use clap::Parser;
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

const SECRET: &str = "ultracode-template-test-secret";

fn cli(home: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_codex-wf"))
        .arg("ultracode-template")
        .args(args)
        .current_dir(home)
        .env("HOME", home)
        .env("USERPROFILE", home)
        .env("CODEX_HOME", home.join(".codex"))
        .env("CODEX_WF_HOME", home.join(".codex-wf"))
        .env("ULTRACODE_TEMPLATE_SECRET", SECRET)
        .output()
        .unwrap()
}

fn assert_clean_home(home: &Path) {
    assert!(
        fs::read_dir(home).unwrap().next().is_none(),
        "command created files in the temporary home"
    );
}

#[test]
fn default_template_is_sanitized_review_args_without_writing_files() {
    let home = tempfile::tempdir().unwrap();
    let output = cli(home.path(), &[]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(!text.contains(SECRET), "{text}");
    assert!(
        !text.contains(&home.path().to_string_lossy().into_owned()),
        "{text}"
    );
    let value: Value = serde_json::from_str(&text).unwrap();
    let object = value.as_object().unwrap();
    assert_eq!(object.len(), 5, "{value}");
    assert_eq!(value["mode"], "review");
    assert_eq!(value["scope"], json!(["."]));
    assert!(value["goal"].as_str().is_some_and(|goal| !goal.is_empty()));
    let acceptance = value["acceptance"].as_array().unwrap();
    assert_eq!(acceptance.len(), 1);
    assert!(acceptance[0].as_str().is_some_and(|item| !item.is_empty()));
    assert_eq!(value["constraints"], json!([]));
    assert!(value.get("distribution").is_none());
    assert!(value.get("model").is_none());
    assert!(value.get("budget").is_none());
    assert_clean_home(home.path());
}

#[test]
fn implement_flag_only_switches_the_mode() {
    let home = tempfile::tempdir().unwrap();
    let output = cli(home.path(), &["--implement"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let value: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["mode"], "implement");
    assert_eq!(value["scope"], json!(["."]));
    assert_clean_home(home.path());
}

#[test]
fn explicit_output_writes_the_printed_json_without_creating_parents() {
    let home = tempfile::tempdir().unwrap();
    let target = home.path().join("template.json");
    let output = cli(home.path(), &["--output", target.to_str().unwrap()]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let printed = String::from_utf8(output.stdout).unwrap();
    assert_eq!(fs::read_to_string(&target).unwrap(), printed);
    let value: Value = serde_json::from_str(&printed).unwrap();
    assert_eq!(value["mode"], "review");
    assert!(!home.path().join(".codex-wf").exists());
    assert!(!home.path().join(".codex").exists());

    let missing_parent = home.path().join("missing/parent/template.json");
    let rejected = cli(home.path(), &["--output", missing_parent.to_str().unwrap()]);
    assert!(!rejected.status.success());
    assert!(!home.path().join("missing").exists());
}

#[test]
fn explicit_output_never_clobbers_or_removes_previous_files() {
    let home = tempfile::tempdir().unwrap();
    let target = home.path().join("template.json");
    let keeper = home.path().join("keep.txt");
    fs::write(&target, "previous template\n").unwrap();
    fs::write(&keeper, "keep this file\n").unwrap();
    let output = cli(
        home.path(),
        &["--implement", "--output", target.to_str().unwrap()],
    );
    assert!(!output.status.success());
    assert_eq!(fs::read_to_string(&target).unwrap(), "previous template\n");
    assert_eq!(fs::read_to_string(&keeper).unwrap(), "keep this file\n");
    assert_eq!(fs::read_dir(home.path()).unwrap().count(), 2);
}

#[cfg(unix)]
#[test]
fn explicit_output_rejects_symlink_ancestors_and_symlink_targets() {
    let home = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let linked_dir = home.path().join("linked");
    std::os::unix::fs::symlink(outside.path(), &linked_dir).unwrap();
    let through_link = linked_dir.join("template.json");
    let output = cli(home.path(), &["--output", through_link.to_str().unwrap()]);
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr).to_ascii_lowercase();
    assert!(stderr.contains("link"), "{stderr}");
    assert!(!outside.path().join("template.json").exists());

    let outside_file = outside.path().join("protected.json");
    fs::write(&outside_file, "outside content\n").unwrap();
    let linked_file = home.path().join("linked-file.json");
    std::os::unix::fs::symlink(&outside_file, &linked_file).unwrap();
    let output = cli(home.path(), &["--output", linked_file.to_str().unwrap()]);
    assert!(!output.status.success());
    assert_eq!(
        fs::read_to_string(&outside_file).unwrap(),
        "outside content\n"
    );
}

#[test]
fn cli_exposes_the_template_subcommand_only_as_an_explicit_flag() {
    let parsed = codex_wf::cli::Cli::try_parse_from([
        "codex-wf",
        "ultracode-template",
        "--implement",
        "--output",
        "out.json",
    ]);
    assert!(parsed.is_ok());
}

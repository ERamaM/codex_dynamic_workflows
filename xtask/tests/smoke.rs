#![allow(clippy::unwrap_used)] // Disposable archive/PATH fixtures only; never native Codex or network.
use std::{collections::BTreeMap, ffi::OsString};
use xtask::smoke::{SmokeOptions, run, verify_path};
#[test]
fn smoke_rejects_unverified_archive_before_home_creation() {
    let temp = tempfile::tempdir().unwrap();
    let zip = temp.path().join("bad.zip");
    std::fs::write(&zip, b"not a package").unwrap();
    let root = temp.path().join("must-not-exist");
    let options = SmokeOptions {
        package: zip,
        root: Some(root.clone()),
        auth_file: None,
        codex: "unused".into(),
        model: None,
    };
    assert!(run(temp.path(), &options).is_err());
    assert!(!root.exists());
}
#[test]
fn smoke_reduced_path_detects_development_tools() {
    let temp = tempfile::tempdir().unwrap();
    let env = BTreeMap::from([(
        OsString::from("PATH"),
        temp.path().as_os_str().to_os_string(),
    )]);
    assert!(verify_path(&env).is_ok());
    std::fs::write(temp.path().join("python.exe"), b"tool fixture").unwrap();
    assert!(verify_path(&env).unwrap_err().contains("python"));
}

#[test]
fn smoke_preserves_failure_cause_without_reasoning_or_extra_fields() {
    let events = concat!(
        "{\"type\":\"agent_update\",\"text\":\"PRIVATE_REASONING\"}\n",
        "{\"type\":\"agent_finished\",\"id\":\"agent-1\",\"outcome\":{\"type\":\"failed\",\"reason\":\"refresh denied\",\"retryable\":false,\"extra\":\"PRIVATE_DATA\"}}\n"
    );
    assert_eq!(
        xtask::smoke::failure_summaries(events).unwrap(),
        vec![serde_json::json!({"id":"agent-1","reason":"refresh denied","retryable":false})]
    );
}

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

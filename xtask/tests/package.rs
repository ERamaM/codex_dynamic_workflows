#![allow(clippy::unwrap_used)] // Disposable Git/archive fixtures; no Codex or network.
use std::{collections::BTreeMap, io::Write, path::Path};
use xtask::{
    archive::{read_archive, write_archive},
    package::ensure_clean,
};
fn files() -> BTreeMap<String, Vec<u8>> {
    // These opaque fixture bytes test the archive format, never binary validation.
    [
        "LEEME.md",
        "install.cmd",
        "install.sh",
        "bin/windows-x86_64/codex-wf.exe",
        "bin/linux-x86_64/codex-wf",
    ]
    .into_iter()
    .map(|name| (name.into(), format!("fixture {name}").into_bytes()))
    .collect()
}
#[test]
fn packaged_wrappers_preserve_explicit_plugin_install_path() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let cmd = std::fs::read_to_string(root.join("packaging/install.cmd")).unwrap();
    let sh = std::fs::read_to_string(root.join("packaging/install.sh")).unwrap();
    assert!(cmd.contains(" install %*"));
    assert!(sh.contains(" install \"$@\""));
}
#[test]
fn package_rejects_dirty_tree() {
    let root = tempfile::tempdir().unwrap();
    assert!(
        std::process::Command::new("git")
            .args(["init", "--template=", "-q", "-b", "main"])
            .arg(root.path())
            .status()
            .unwrap()
            .success()
    );
    std::fs::write(root.path().join("pending.txt"), "uncommitted work").unwrap();
    assert!(
        ensure_clean(root.path())
            .unwrap_err()
            .contains("uncommitted")
    );
}
#[test]
fn zip_contains_expected_files_and_valid_checksums() {
    let root = tempfile::tempdir().unwrap();
    let zip = root.path().join("package.zip");
    let files = files();
    write_archive(&zip, "0.1.0", &"a".repeat(40), &files).unwrap();
    let package = read_archive(&zip).unwrap();
    assert_eq!(package.version, "0.1.0");
    assert_eq!(package.commit, "a".repeat(40));
    assert_eq!(package.files, files);
    let mut unsafe_files = files.clone();
    unsafe_files.insert("../auth.json".into(), b"not allowed".to_vec());
    assert!(
        write_archive(
            &root.path().join("unsafe.zip"),
            "0.1.0",
            &"a".repeat(40),
            &unsafe_files
        )
        .is_err()
    );
}
#[test]
fn zip_rejects_wrong_checksum_even_with_valid_crc() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("bad.zip");
    let mut zip = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
    let options =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    let mut sums = format!("# source-commit: {}\n", "a".repeat(40));
    for (name, bytes) in files() {
        zip.start_file(format!("codex-wf-0.1.0/{name}"), options)
            .unwrap();
        zip.write_all(&bytes).unwrap();
        sums.push_str(&"0".repeat(64));
        sums.push_str("  ");
        sums.push_str(&name);
        sums.push('\n');
    }
    zip.start_file("codex-wf-0.1.0/SHA256SUMS", options)
        .unwrap();
    zip.write_all(sums.as_bytes()).unwrap();
    zip.finish().unwrap();
    assert!(read_archive(&path).unwrap_err().contains("checksum"));
}

// Test fixtures use unwrap/expect for concise setup and assertions.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use super::{FileChange, capture, list, preview, restore};
use crate::RunDir;
use serde_json::{Value, json};
use std::fs;
use tempfile::tempdir;

fn change(path: &str, before: Option<&[u8]>, after: Option<&[u8]>) -> FileChange {
    FileChange {
        path: path.into(),
        before: before.map(<[u8]>::to_vec),
        after: after.map(<[u8]>::to_vec),
    }
}

#[test]
fn capture_persists_manifest_chain_and_list_is_public_safe() {
    let temp = tempdir().unwrap();
    let dir = RunDir::create(temp.path(), "run-1").unwrap();
    let context = json!({"partial": true, "planVersion": 2, "sources": ["phase-a"]});
    let first = capture(
        &dir,
        "phase-start",
        3,
        context.clone(),
        vec![change("worktrees/a.txt", None, Some(b"hello secret\n"))],
    )
    .unwrap();
    let second = capture(
        &dir,
        "phase-end",
        5,
        json!({"partial": false}),
        vec![change(
            "worktrees/a.txt",
            Some(b"hello secret\n"),
            Some(b"bye\r\n"),
        )],
    )
    .unwrap();
    assert_ne!(first, second);
    let manifest_path = dir.path().join("checkpoints").join(format!("{first}.json"));
    let manifest: Value = serde_json::from_slice(&fs::read(manifest_path).unwrap()).unwrap();
    assert_eq!(manifest["checkpointId"], json!(first));
    assert!(manifest["parent"].is_null());
    assert_eq!(manifest["cursor"], json!(3));
    assert_eq!(manifest["partial"], json!(true));
    assert_eq!(manifest["context"], context);
    let hash = manifest["files"][0]["after"]["sha256"].as_str().unwrap();
    assert_eq!(hash.len(), 64);
    let next_path = dir
        .path()
        .join("checkpoints")
        .join(format!("{second}.json"));
    let next: Value = serde_json::from_slice(&fs::read(next_path).unwrap()).unwrap();
    assert_eq!(next["parent"], json!(first));
    let listed = list(&dir).unwrap();
    let rendered = listed.to_string();
    assert!(!rendered.contains("hello secret"));
    assert!(!rendered.contains("bye"));
    assert!(!rendered.contains(&temp.path().display().to_string()));
    assert_eq!(listed["checkpoints"].as_array().map(Vec::len), Some(2));
}

#[test]
fn capture_rejects_unsafe_paths_credentials_binary_and_duplicates() {
    let temp = tempdir().unwrap();
    let dir = RunDir::create(temp.path(), "run-reject").unwrap();
    let bad_paths = [
        "../escape",
        "/absolute",
        "worktrees/../escape",
        "worktrees/a/../../x",
        "worktrees/.env",
        "worktrees/a/.env.local",
        "worktrees/a/.ssh/id_rsa",
        "worktrees/a/id_ed25519",
        "worktrees/a/credentials.json",
        "worktrees/a/.git/config",
        "worktrees\\a.txt",
        "C:\\temp\\x",
        "worktrees/",
    ];
    for path in bad_paths {
        let result = capture(
            &dir,
            "phase",
            1,
            json!({"partial": false}),
            vec![change(path, None, Some(b"x"))],
        );
        assert!(result.is_err(), "{path}");
    }
    for bytes in [vec![0xff, 0xfe], vec![0, 1, 2]] {
        let result = capture(
            &dir,
            "phase",
            1,
            json!({"partial": false}),
            vec![FileChange {
                path: "worktrees/bin.txt".into(),
                before: None,
                after: Some(bytes),
            }],
        );
        assert!(result.is_err());
    }
    assert!(
        capture(
            &dir,
            "phase",
            1,
            json!({}),
            vec![change("worktrees/noop.txt", None, None)],
        )
        .is_err()
    );
    let duplicate = capture(
        &dir,
        "phase",
        1,
        json!({}),
        vec![
            change("worktrees/a.txt", None, Some(b"one")),
            change("worktrees/a.txt", None, Some(b"two")),
        ],
    );
    assert!(duplicate.is_err());
}

#[test]
fn capture_rejects_hardlinks_and_symlink_components() {
    let temp = tempdir().unwrap();
    let dir = RunDir::create(temp.path(), "run-links").unwrap();
    let worktrees = dir.path().join("worktrees/w");
    fs::create_dir_all(&worktrees).unwrap();
    let external = temp.path().join("external.txt");
    fs::write(&external, b"outside").unwrap();
    let hardlink = worktrees.join("hard.txt");
    fs::hard_link(&external, &hardlink).unwrap();
    assert!(
        capture(
            &dir,
            "phase",
            1,
            json!({}),
            vec![change("worktrees/w/hard.txt", None, Some(b"content"),)],
        )
        .is_err()
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        symlink(&external, worktrees.join("link.txt")).unwrap();
        symlink(temp.path(), worktrees.join("linkdir")).unwrap();
        for path in ["worktrees/w/link.txt", "worktrees/w/linkdir/new.txt"] {
            assert!(
                capture(
                    &dir,
                    "phase",
                    1,
                    json!({}),
                    vec![change(path, None, Some(b"content"))],
                )
                .is_err(),
                "{path}"
            );
        }
    }
}

#[cfg(unix)]
#[test]
fn capture_and_preview_reject_unsafe_modes() {
    use std::os::unix::fs::PermissionsExt;
    let temp = tempdir().unwrap();
    let dir = RunDir::create(temp.path(), "run-mode").unwrap();
    let worktrees = dir.path().join("worktrees/w");
    fs::create_dir_all(&worktrees).unwrap();
    let target = worktrees.join("unsafe.txt");
    fs::write(&target, b"raw").unwrap();
    fs::set_permissions(&target, fs::Permissions::from_mode(0o666)).unwrap();
    assert!(
        capture(
            &dir,
            "phase",
            1,
            json!({}),
            vec![change("worktrees/w/unsafe.txt", None, Some(b"safe"))],
        )
        .is_err()
    );
    fs::set_permissions(&target, fs::Permissions::from_mode(0o644)).unwrap();
    let id = capture(
        &dir,
        "phase",
        1,
        json!({}),
        vec![change("worktrees/w/unsafe.txt", Some(b"raw"), Some(b"new"))],
    )
    .unwrap();
    fs::set_permissions(&target, fs::Permissions::from_mode(0o666)).unwrap();
    let rendered = preview(&dir, &id, "owner").unwrap();
    assert_ne!(rendered["blocked"].as_array().unwrap().len(), 0);
    fs::set_permissions(&target, fs::Permissions::from_mode(0o644)).unwrap();
    let ok = preview(&dir, &id, "owner").unwrap();
    assert_eq!(ok["blocked"].as_array().unwrap().len(), 0);
}

#[test]
fn preview_and_restore_roundtrip_bind_owner_and_state() {
    let temp = tempdir().unwrap();
    let dir = RunDir::create(temp.path(), "run-restore").unwrap();
    let worktrees = dir.path().join("worktrees/w");
    fs::create_dir_all(&worktrees).unwrap();
    fs::write(worktrees.join("a.txt"), b"before a").unwrap();
    fs::write(worktrees.join("delete.txt"), b"to delete").unwrap();
    let id = capture(
        &dir,
        "phase",
        2,
        json!({"partial": false}),
        vec![
            change("worktrees/w/a.txt", Some(b"after a"), Some(b"before a")),
            change("worktrees/w/delete.txt", None, Some(b"to delete")),
            change("worktrees/w/new.txt", Some(b"new file"), None),
        ],
    )
    .unwrap();
    let first = preview(&dir, &id, "owner-1").unwrap();
    let hash = first["previewHash"].as_str().unwrap().to_owned();
    assert_eq!(first["restorable"], json!(true));
    let other = preview(&dir, &id, "owner-2").unwrap();
    assert_ne!(other["previewHash"], json!(hash));
    assert!(restore(&dir, &id, "owner-1", "bad").is_err());
    assert!(restore(&dir, &id, "owner-2", &hash).is_err());
    assert_eq!(fs::read(worktrees.join("a.txt")).unwrap(), b"before a");
    let result = restore(&dir, &id, "owner-1", &hash).unwrap();
    assert_eq!(result["restored"], json!(true));
    assert_eq!(fs::read(worktrees.join("a.txt")).unwrap(), b"after a");
    assert_eq!(fs::read(worktrees.join("new.txt")).unwrap(), b"new file");
    assert!(!worktrees.join("delete.txt").exists());
    assert!(restore(&dir, &id, "owner-1", &hash).is_err());
    let again = preview(&dir, &id, "owner-1").unwrap();
    let again_hash = again["previewHash"].as_str().unwrap();
    let noop = restore(&dir, &id, "owner-1", again_hash).unwrap();
    assert_eq!(noop["restored"], json!(false));
}

#[test]
fn preview_marks_manual_edits_conflicts_and_blocks_foreign_files() {
    let temp = tempdir().unwrap();
    let dir = RunDir::create(temp.path(), "run-conflict").unwrap();
    let worktrees = dir.path().join("worktrees/w");
    fs::create_dir_all(&worktrees).unwrap();
    fs::write(worktrees.join("a.txt"), b"before").unwrap();
    let id = capture(
        &dir,
        "phase",
        1,
        json!({}),
        vec![
            change("worktrees/w/a.txt", Some(b"before"), Some(b"after")),
            change("worktrees/w/new.txt", None, Some(b"new")),
        ],
    )
    .unwrap();
    fs::write(worktrees.join("a.txt"), b"manual edit").unwrap();
    fs::write(worktrees.join("new.txt"), b"foreign").unwrap();
    let view = preview(&dir, &id, "owner").unwrap();
    assert_eq!(view["restorable"], json!(false));
    assert_eq!(view["conflicts"].as_array().map(Vec::len), Some(2));
    let hash = view["previewHash"].as_str().unwrap().to_owned();
    assert!(restore(&dir, &id, "owner", &hash).is_err());
    assert_eq!(fs::read(worktrees.join("a.txt")).unwrap(), b"manual edit");
    assert_eq!(fs::read(worktrees.join("new.txt")).unwrap(), b"foreign");
}

#[test]
fn preview_blocks_binary_symlinks_and_detects_state_changes() {
    let temp = tempdir().unwrap();
    let dir = RunDir::create(temp.path(), "run-block").unwrap();
    let worktrees = dir.path().join("worktrees/w");
    fs::create_dir_all(&worktrees).unwrap();
    fs::write(worktrees.join("a.txt"), b"before").unwrap();
    let id = capture(
        &dir,
        "phase",
        1,
        json!({}),
        vec![change("worktrees/w/a.txt", Some(b"before"), Some(b"after"))],
    )
    .unwrap();
    let before = preview(&dir, &id, "owner").unwrap();
    let before_hash = before["previewHash"].as_str().unwrap().to_owned();
    fs::write(worktrees.join("a.txt"), [0xff, 0x00]).unwrap();
    let blocked = preview(&dir, &id, "owner").unwrap();
    assert_ne!(blocked["blocked"].as_array().unwrap().len(), 0);
    assert_ne!(blocked["previewHash"], json!(before_hash));
    fs::write(worktrees.join("a.txt"), b"before").unwrap();
    let restored_hash = preview(&dir, &id, "owner").unwrap();
    assert_eq!(restored_hash["previewHash"], json!(before_hash));
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        fs::remove_file(worktrees.join("a.txt")).unwrap();
        symlink(temp.path().join("external"), worktrees.join("a.txt")).unwrap();
        let linked = preview(&dir, &id, "owner").unwrap();
        assert_ne!(linked["blocked"].as_array().unwrap().len(), 0);
    }
}

#[test]
fn strict_validation_rejects_tampered_manifests_and_blobs() {
    let temp = tempdir().unwrap();
    let dir = RunDir::create(temp.path(), "run-tamper").unwrap();
    let id = capture(
        &dir,
        "phase",
        1,
        json!({"partial": false}),
        vec![change("worktrees/w/a.txt", None, Some(b"content"))],
    )
    .unwrap();
    let manifest_path = dir.path().join("checkpoints").join(format!("{id}.json"));
    let original = fs::read(&manifest_path).unwrap();
    let mut manifest: Value = serde_json::from_slice(&original).unwrap();
    manifest["unknown"] = json!(true);
    fs::write(&manifest_path, serde_json::to_vec(&manifest).unwrap()).unwrap();
    assert!(list(&dir).is_err());
    assert!(preview(&dir, &id, "owner").is_err());
    fs::write(&manifest_path, &original).unwrap();
    let parsed: Value = serde_json::from_slice(&original).unwrap();
    let hash = parsed["files"][0]["after"]["sha256"]
        .as_str()
        .unwrap()
        .to_owned();
    let blob = dir.path().join("checkpoints/blobs").join(&hash);
    fs::write(&blob, b"tampered").unwrap();
    assert!(preview(&dir, &id, "owner").is_err());
    fs::write(&manifest_path, b"{not json").unwrap();
    assert!(list(&dir).is_err());
}

#[test]
fn list_without_checkpoints_is_empty_and_missing_id_errors() {
    let temp = tempdir().unwrap();
    let dir = RunDir::create(temp.path(), "run-empty").unwrap();
    let listed = list(&dir).unwrap();
    assert_eq!(listed["checkpoints"].as_array().map(Vec::len), Some(0));
    assert!(preview(&dir, "cp-00000001", "owner").is_err());
    assert!(restore(&dir, "cp-00000001", "owner", "hash").is_err());
}

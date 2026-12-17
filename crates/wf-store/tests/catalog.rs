// Catalog tests use unwrap/expect for concise fixtures and assertions.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use tempfile::TempDir;
use wf_store::package::{self, Manifest, Package};
use wf_store::{RunDir, RunLock, catalog};

fn manifest_for(
    namespace: &str,
    name: &str,
    version: &str,
    entry: &str,
    files: &BTreeMap<String, Vec<u8>>,
) -> Manifest {
    let hashes = files
        .iter()
        .map(|(path, bytes)| (path.clone(), package::digest(bytes)))
        .collect();
    Manifest {
        manifest_version: 1,
        namespace: namespace.into(),
        name: name.into(),
        version: version.into(),
        min_engine: "0.1.0".into(),
        entry: entry.into(),
        files: hashes,
        args_schema: json!({"type": "object"}),
        capabilities: vec!["fs.read".into()],
        sandbox: "read-only".into(),
        provenance: "local".into(),
        dependencies: BTreeMap::new(),
        license: "MIT".into(),
        description: "fixture".into(),
        tags: vec!["fixture".into()],
        example: json!({}),
    }
}

fn package_with(namespace: &str, name: &str, version: &str, entry: &str, body: &str) -> Package {
    let mut files = BTreeMap::new();
    files.insert(entry.to_owned(), body.as_bytes().to_vec());
    files.insert(
        "lib/util.js".to_owned(),
        b"export const value = 1;\n".to_vec(),
    );
    let manifest = manifest_for(namespace, name, version, entry, &files);
    Package { manifest, files }
}

fn simple(namespace: &str, name: &str, version: &str) -> Package {
    package_with(
        namespace,
        name,
        version,
        "index.js",
        &format!("return '{version}';"),
    )
}

fn pin(pkg: &Package) -> String {
    package::digest(&package::encode(pkg).unwrap())
}

fn install(root: &Path, pkg: &Package) -> Value {
    catalog::install(root, pkg, &pin(pkg)).unwrap()
}

fn active_id(root: &Path, id: &str) -> Option<(Manifest, std::path::PathBuf)> {
    catalog::active(root)
        .unwrap()
        .into_iter()
        .find(|(manifest, _)| format!("{}/{}", manifest.namespace, manifest.name) == id)
}

#[test]
fn install_rejects_wrong_pinned_digest_without_activating() {
    let root = tempfile::tempdir().unwrap();
    let pkg = simple("acme", "demo", "1.0.0");
    let wrong = "0".repeat(64);
    let error = catalog::install(root.path(), &pkg, &wrong).unwrap_err();
    assert!(error.contains("digest"), "{error}");
    assert_eq!(
        catalog::active(root.path()).unwrap(),
        [] as [(wf_store::package::Manifest, std::path::PathBuf); 0]
    );
}

#[test]
fn install_active_rollback_and_uninstall_are_reversible() {
    let root = tempfile::tempdir().unwrap();
    let v1 = simple("acme", "demo", "1.0.0");
    let v2 = simple("acme", "demo", "2.0.0");

    let first = install(root.path(), &v1);
    assert_eq!(first["version"], json!("1.0.0"));
    let (manifest, entry) = active_id(root.path(), "acme/demo").unwrap();
    assert_eq!(manifest.version, "1.0.0");
    assert!(entry.is_absolute());
    assert_eq!(fs::read_to_string(&entry).unwrap(), "return '1.0.0';");

    let second = install(root.path(), &v2);
    assert_eq!(second["previousVersion"], json!("1.0.0"));
    let (manifest, _) = active_id(root.path(), "acme/demo").unwrap();
    assert_eq!(manifest.version, "2.0.0");

    let rolled = catalog::rollback(root.path(), "acme/demo").unwrap();
    assert_eq!(rolled["version"], json!("1.0.0"));
    assert_eq!(
        active_id(root.path(), "acme/demo").unwrap().0.version,
        "1.0.0"
    );
    assert!(catalog::rollback(root.path(), "acme/demo").is_err());

    let removed = catalog::uninstall(root.path(), "acme/demo").unwrap();
    assert_eq!(removed["uninstalled"], json!(true));
    assert!(active_id(root.path(), "acme/demo").is_none());
    // Installing the retained version again works without previous state.
    install(root.path(), &v2);
    assert_eq!(
        active_id(root.path(), "acme/demo").unwrap().0.version,
        "2.0.0"
    );
}

#[test]
fn active_returns_absolute_entry_and_rejects_corrupted_content() {
    let root = tempfile::tempdir().unwrap();
    let pkg = simple("acme", "demo", "1.0.0");
    install(root.path(), &pkg);
    let (_, entry) = active_id(root.path(), "acme/demo").unwrap();
    assert!(entry.is_absolute());
    fs::write(&entry, b"return 'tampered';").unwrap();
    let error = catalog::active(root.path()).unwrap_err();
    assert!(
        error.contains("corrupt") || error.contains("hash") || error.contains("mismatch"),
        "{error}"
    );
}

#[cfg(unix)]
#[test]
fn active_rejects_symlinked_package_content() {
    let root = tempfile::tempdir().unwrap();
    let pkg = simple("acme", "demo", "1.0.0");
    install(root.path(), &pkg);
    let (_, entry) = active_id(root.path(), "acme/demo").unwrap();
    let outside = root.path().join("outside.js");
    fs::write(&outside, b"return 'outside';").unwrap();
    fs::remove_file(&entry).unwrap();
    std::os::unix::fs::symlink(&outside, &entry).unwrap();
    let error = catalog::active(root.path()).unwrap_err();
    assert!(
        error.contains("link") || error.contains("symlink"),
        "{error}"
    );
}

#[test]
fn install_rejects_path_traversal_entries() {
    let root = tempfile::tempdir().unwrap();
    let mut pkg = simple("acme", "demo", "1.0.0");
    pkg.files
        .insert("../escape.js".into(), b"return 2;".to_vec());
    pkg.manifest
        .files
        .insert("../escape.js".into(), package::digest(b"return 2;"));
    let error = catalog::install(root.path(), &pkg, &"0".repeat(64)).unwrap_err();
    assert!(
        error.contains("path") || error.contains("..") || error.contains("invalid"),
        "{error}"
    );
    assert!(!root.path().join("catalog/../escape.js").exists());
}

#[test]
fn update_refuses_capability_increase_and_allows_removal() {
    let root = tempfile::tempdir().unwrap();
    let mut v1 = simple("acme", "demo", "1.0.0");
    v1.manifest.capabilities = vec!["fs.read".into()];
    install(root.path(), &v1);

    let mut expanded = simple("acme", "demo", "2.0.0");
    expanded.manifest.capabilities = vec!["fs.read".into(), "net".into()];
    let checked = catalog::inspect(root.path(), &expanded).unwrap();
    assert_eq!(checked["allowed"], json!(false));
    assert!(
        checked["reasons"]
            .as_array()
            .unwrap()
            .iter()
            .any(|reason| reason.as_str().unwrap().contains("capability"))
    );
    let error = catalog::install(root.path(), &expanded, &pin(&expanded)).unwrap_err();
    assert!(error.contains("capability"), "{error}");
    assert_eq!(
        active_id(root.path(), "acme/demo").unwrap().0.version,
        "1.0.0"
    );

    let mut narrowed = simple("acme", "demo", "2.0.0");
    narrowed.manifest.capabilities = Vec::new();
    install(root.path(), &narrowed);
    assert_eq!(
        active_id(root.path(), "acme/demo").unwrap().0.version,
        "2.0.0"
    );
}

#[test]
fn update_refuses_sandbox_broadening_and_origin_switch() {
    let root = tempfile::tempdir().unwrap();
    let mut v1 = simple("acme", "demo", "1.0.0");
    v1.manifest.sandbox = "read-only".into();
    v1.manifest.provenance = "local".into();
    install(root.path(), &v1);

    let mut broad = simple("acme", "demo", "2.0.0");
    broad.manifest.sandbox = "workspace-write".into();
    let report = catalog::inspect(root.path(), &broad).unwrap();
    assert_eq!(report["allowed"], json!(false));
    assert_eq!(report["changes"]["sandbox"]["broadened"], json!(true));
    let error = catalog::install(root.path(), &broad, &pin(&broad)).unwrap_err();
    assert!(error.contains("sandbox"), "{error}");

    let mut switched = simple("acme", "demo", "2.0.0");
    switched.manifest.provenance = "registry.example".into();
    let report = catalog::inspect(root.path(), &switched).unwrap();
    assert_eq!(report["changes"]["origin"]["changed"], json!(true));
    let error = catalog::install(root.path(), &switched, &pin(&switched)).unwrap_err();
    assert!(error.contains("origin"), "{error}");

    let mut narrow = simple("acme", "demo", "2.0.0");
    narrow.manifest.sandbox = "read-only".into();
    install(root.path(), &narrow);
    assert_eq!(
        active_id(root.path(), "acme/demo").unwrap().0.version,
        "2.0.0"
    );
}

#[test]
fn inspect_reports_script_and_dependency_changes() {
    let root = tempfile::tempdir().unwrap();
    let base = simple("acme", "base", "1.0.0");
    install(root.path(), &base);
    let v1 = package_with("acme", "demo", "1.0.0", "index.js", "return 1;");
    install(root.path(), &v1);
    let mut v2 = package_with("acme", "demo", "2.0.0", "main.js", "return 2;");
    v2.manifest
        .dependencies
        .insert("acme/base".into(), "1.0.0".into());
    let report = catalog::inspect(root.path(), &v2).unwrap();
    assert_eq!(report["allowed"], json!(true));
    assert_eq!(report["changes"]["scripts"]["changed"], json!(true));
    assert_eq!(
        report["changes"]["dependencies"]["added"]["acme/base"],
        json!("1.0.0")
    );
    assert_eq!(report["installed"], json!(true));
    assert_eq!(report["currentVersion"], json!("1.0.0"));
}

#[test]
fn exact_dependencies_are_required_and_protected_from_uninstall() {
    let root = tempfile::tempdir().unwrap();
    let base = simple("acme", "base", "1.0.0");
    install(root.path(), &base);

    let mut missing = simple("acme", "app", "1.0.0");
    missing
        .manifest
        .dependencies
        .insert("acme/missing".into(), "1.0.0".into());
    let error = catalog::install(root.path(), &missing, &pin(&missing)).unwrap_err();
    assert!(error.contains("dependency"), "{error}");

    let mut wrong = simple("acme", "app", "1.0.0");
    wrong
        .manifest
        .dependencies
        .insert("acme/base".into(), "2.0.0".into());
    let error = catalog::install(root.path(), &wrong, &pin(&wrong)).unwrap_err();
    assert!(error.contains("dependency"), "{error}");

    let mut app = simple("acme", "app", "1.0.0");
    app.manifest
        .dependencies
        .insert("acme/base".into(), "1.0.0".into());
    install(root.path(), &app);
    let error = catalog::uninstall(root.path(), "acme/base").unwrap_err();
    assert!(error.contains("depend"), "{error}");
    catalog::uninstall(root.path(), "acme/app").unwrap();
    catalog::uninstall(root.path(), "acme/base").unwrap();
}

#[test]
fn dependency_cycles_are_detected_before_writing() {
    let root = tempfile::tempdir().unwrap();
    let a1 = simple("acme", "a", "1.0.0");
    install(root.path(), &a1);
    let mut b1 = simple("acme", "b", "1.0.0");
    b1.manifest
        .dependencies
        .insert("acme/a".into(), "1.0.0".into());
    install(root.path(), &b1);

    let mut a2 = simple("acme", "a", "2.0.0");
    a2.manifest
        .dependencies
        .insert("acme/b".into(), "1.0.0".into());
    let error = catalog::install(root.path(), &a2, &pin(&a2)).unwrap_err();
    assert!(error.contains("cycle"), "{error}");
    assert_eq!(active_id(root.path(), "acme/a").unwrap().0.version, "1.0.0");
}

#[test]
fn failed_update_leaves_active_version_untouched_and_cleans_staging() {
    let root = tempfile::tempdir().unwrap();
    let v1 = simple("acme", "demo", "1.0.0");
    install(root.path(), &v1);
    let stale = root.path().join("catalog/staging/stage-stale");
    fs::create_dir_all(&stale).unwrap();
    fs::write(stale.join("junk"), b"junk").unwrap();

    let v2 = simple("acme", "demo", "2.0.0");
    let error = catalog::install(root.path(), &v2, &"f".repeat(64)).unwrap_err();
    assert!(error.contains("digest"), "{error}");
    assert_eq!(
        active_id(root.path(), "acme/demo").unwrap().0.version,
        "1.0.0"
    );

    let mut bad = simple("acme", "demo", "2.0.0");
    bad.files
        .insert("index.js".into(), b"return 'changed';".to_vec());
    let error = catalog::install(root.path(), &bad, &"0".repeat(64)).unwrap_err();
    assert!(
        error.contains("hash")
            || error.contains("digest")
            || error.contains("verify")
            || error.contains("invalid")
            || error.contains("corrupt"),
        "{error}"
    );
    assert_eq!(
        active_id(root.path(), "acme/demo").unwrap().0.version,
        "1.0.0"
    );
    install(root.path(), &v2);
    assert_eq!(
        active_id(root.path(), "acme/demo").unwrap().0.version,
        "2.0.0"
    );
    assert!(!stale.exists());
}

#[test]
fn same_version_with_different_content_is_rejected() {
    let root = tempfile::tempdir().unwrap();
    let v1 = package_with("acme", "demo", "1.0.0", "index.js", "return 1;");
    install(root.path(), &v1);
    let changed = package_with("acme", "demo", "1.0.0", "index.js", "return 2;");
    let error = catalog::install(root.path(), &changed, &pin(&changed)).unwrap_err();
    assert!(
        error.contains("version") || error.contains("digest"),
        "{error}"
    );
    assert_eq!(
        fs::read_to_string(active_id(root.path(), "acme/demo").unwrap().1).unwrap(),
        "return 1;"
    );
}

#[test]
fn uninstall_refuses_running_references() {
    let root = tempfile::tempdir().unwrap();
    let pkg = simple("acme", "demo", "1.0.0");
    install(root.path(), &pkg);
    let run = RunDir::create(root.path(), "run-1").unwrap();
    fs::write(
        run.path().join("meta.json"),
        serde_json::to_vec(&json!({"name": "demo", "package": "acme/demo"})).unwrap(),
    )
    .unwrap();
    let lease = RunLock::acquire(&run).unwrap();
    let error = catalog::uninstall(root.path(), "acme/demo").unwrap_err();
    assert!(
        error.contains("running") || error.contains("reference"),
        "{error}"
    );
    assert!(active_id(root.path(), "acme/demo").is_some());
    drop(lease);
    catalog::uninstall(root.path(), "acme/demo").unwrap();
}

#[test]
fn corrupt_pointer_and_invalid_id_are_rejected() {
    let root = tempfile::tempdir().unwrap();
    let pkg = simple("acme", "demo", "1.0.0");
    install(root.path(), &pkg);
    assert!(catalog::uninstall(root.path(), "acme").is_err());
    assert!(catalog::uninstall(root.path(), "../escape").is_err());
    let pointers = find_pointer_files(&root.path().join("catalog/installed"));
    assert_eq!(pointers.len(), 1);
    fs::write(&pointers[0], b"{not json").unwrap();
    let error = catalog::active(root.path()).unwrap_err();
    assert!(
        error.contains("corrupt") || error.contains("parse"),
        "{error}"
    );
}

fn find_pointer_files(dir: &Path) -> Vec<std::path::PathBuf> {
    let mut found = Vec::new();
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                found.extend(find_pointer_files(&path));
            } else if path.extension().is_some_and(|ext| ext == "json") {
                found.push(path);
            }
        }
    }
    found
}

#[test]
fn install_rejects_incompatible_engine_and_dangerous_sandbox() {
    let root = tempfile::tempdir().unwrap();
    let mut future = simple("acme", "demo", "1.0.0");
    future.manifest.min_engine = "99.0.0".into();
    let error = catalog::install(root.path(), &future, &"0".repeat(64)).unwrap_err();
    assert!(error.contains("engine"), "{error}");

    let mut dangerous = simple("acme", "demo", "1.0.0");
    dangerous.manifest.sandbox = "unrestricted".into();
    let error = catalog::install(root.path(), &dangerous, &"0".repeat(64)).unwrap_err();
    assert!(error.contains("sandbox"), "{error}");
    assert_eq!(
        catalog::active(root.path()).unwrap(),
        [] as [(wf_store::package::Manifest, std::path::PathBuf); 0]
    );
}

#[test]
fn active_is_deterministic_across_multiple_packages() {
    let root: TempDir = tempfile::tempdir().unwrap();
    install(root.path(), &simple("zeta", "z", "1.0.0"));
    install(root.path(), &simple("acme", "a", "1.0.0"));
    let active = catalog::active(root.path()).unwrap();
    assert_eq!(active.len(), 2);
    assert_eq!(active[0].0.namespace, "acme");
    assert_eq!(active[1].0.namespace, "zeta");
    for (_, entry) in active {
        assert!(entry.is_absolute());
        assert!(entry.is_file());
    }
}

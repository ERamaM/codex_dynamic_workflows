#![allow(clippy::unwrap_used)] // Temporary filesystem fixtures and assertions only.

use serde_json::json;
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use wf_store::package::{
    Manifest, Package, decode, digest, encode, read, verify, verify_signature,
};

fn fixture_manifest(files: &BTreeMap<String, Vec<u8>>) -> Manifest {
    let mut hashes = BTreeMap::new();
    for (path, bytes) in files {
        hashes.insert(path.clone(), digest(bytes));
    }
    Manifest {
        manifest_version: 1,
        namespace: "acme".into(),
        name: "review".into(),
        version: "1.0.0".into(),
        min_engine: "0.1.0".into(),
        entry: "entry.js".into(),
        files: hashes,
        args_schema: json!({"type": "object"}),
        capabilities: vec!["repo.read".into()],
        sandbox: "read-only".into(),
        provenance: "local".into(),
        dependencies: BTreeMap::new(),
        license: "MIT".into(),
        description: "Fixture".into(),
        tags: vec!["test".into()],
        example: json!({}),
    }
}

fn fixture_package() -> Package {
    let mut files = BTreeMap::new();
    files.insert("entry.js".into(), b"return 1;".to_vec());
    let manifest = fixture_manifest(&files);
    Package { manifest, files }
}

fn golden_package() -> Package {
    let mut files = BTreeMap::new();
    files.insert("data.txt".into(), b"abc".to_vec());
    files.insert("entry.js".into(), Vec::new());
    let manifest = fixture_manifest(&files);
    Package { manifest, files }
}

fn write_directory(root: &Path, manifest: &Manifest, files: &BTreeMap<String, Vec<u8>>) {
    fs::write(
        root.join("manifest.json"),
        serde_json::to_vec(manifest).unwrap(),
    )
    .unwrap();
    for (path, bytes) in files {
        let target = root.join(path);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(target, bytes).unwrap();
    }
}

fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut output = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        output.push(char::from(HEX[usize::from(byte >> 4)]));
        output.push(char::from(HEX[usize::from(byte & 0x0f)]));
    }
    output
}

#[test]
fn encode_matches_canonical_golden_and_decode_roundtrips() {
    let package = golden_package();
    let bytes = encode(&package).unwrap();
    let expected = concat!(
        r#"{"files":{"data.txt":"YWJj","entry.js":""},"manifest":{"argsSchema":{"type":"object"},"#,
        r#""capabilities":["repo.read"],"dependencies":{},"description":"Fixture","entry":"entry.js","#,
        r#""example":{},"files":{"data.txt":"ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad","#,
        r#""entry.js":"e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"},"license":"MIT","#,
        r#""manifestVersion":1,"minEngine":"0.1.0","name":"review","namespace":"acme","provenance":"local","#,
        r#""sandbox":"read-only","tags":["test"],"version":"1.0.0"}}"#
    );
    assert_eq!(String::from_utf8(bytes.clone()).unwrap(), expected);
    assert_eq!(encode(&package).unwrap(), bytes);
    assert_eq!(decode(&bytes).unwrap(), package);
}

#[test]
fn decode_is_strict_about_duplicates_unknown_fields_and_base64() {
    let good = String::from_utf8(encode(&fixture_package()).unwrap()).unwrap();

    let duplicate = good.replace(r#""name":"review""#, r#""name":"review","name":"shadowed""#);
    assert_ne!(duplicate, good);
    let error = decode(duplicate.as_bytes()).unwrap_err();
    assert!(error.contains("duplicate"), "{error}");

    let unknown_manifest = good.replace(
        r#""manifestVersion":1"#,
        r#""manifestVersion":1,"unexpected":true"#,
    );
    assert!(decode(unknown_manifest.as_bytes()).is_err());

    let unknown_transport = good.replace(r#"{"files":"#, r#"{"extra":true,"files":"#);
    assert!(decode(unknown_transport.as_bytes()).is_err());

    let bad_base64 = good.replace("cmV0dXJuIDE7", "!!!!");
    assert_ne!(bad_base64, good);
    let error = decode(bad_base64.as_bytes()).unwrap_err();
    assert!(error.contains("base64"), "{error}");
}

#[test]
fn verify_enforces_semver_sandbox_paths_entry_and_hashes() {
    let base = fixture_package();

    let mut package = base.clone();
    package.manifest.manifest_version = 2;
    assert!(verify(&package).unwrap_err().contains("manifestVersion"));

    let mut package = base.clone();
    package.manifest.version = "1.0".into();
    assert!(verify(&package).unwrap_err().contains("semver"));

    let mut package = base.clone();
    package.manifest.min_engine = "99.0.0".into();
    assert!(verify(&package).unwrap_err().contains("minEngine"));

    let mut package = base.clone();
    package
        .manifest
        .dependencies
        .insert("acme/library".into(), "^1.0.0".into());
    assert!(verify(&package).unwrap_err().contains("semver"));

    let mut package = base.clone();
    package
        .manifest
        .dependencies
        .insert("acme/library".into(), "1.0.0".into());
    verify(&package).unwrap();

    let mut package = base.clone();
    package.manifest.sandbox = "danger-full-access".into();
    assert!(verify(&package).unwrap_err().contains("sandbox"));

    let mut package = base.clone();
    package.manifest.entry = "missing.js".into();
    assert!(verify(&package).unwrap_err().contains("entry"));

    let mut package = base.clone();
    package
        .files
        .insert("entry.js".into(), b"tampered".to_vec());
    assert!(verify(&package).unwrap_err().contains("mismatch"));

    let mut package = base.clone();
    let bytes = package.files.remove("entry.js").unwrap();
    package.manifest.files.remove("entry.js");
    package.files.insert("../escape.js".into(), bytes.clone());
    package
        .manifest
        .files
        .insert("../escape.js".into(), digest(&bytes));
    package.manifest.entry = "../escape.js".into();
    assert!(verify(&package).unwrap_err().contains("path"));

    let mut package = base.clone();
    let bytes = package.files.remove("entry.js").unwrap();
    package.manifest.files.remove("entry.js");
    package.files.insert("manifest.json".into(), bytes.clone());
    package
        .manifest
        .files
        .insert("manifest.json".into(), digest(&bytes));
    package.manifest.entry = "manifest.json".into();
    assert!(verify(&package).unwrap_err().contains("reserved"));

    let mut package = base.clone();
    let bytes = package.files["entry.js"].clone();
    package.files.insert("Entry.js".into(), bytes.clone());
    package
        .manifest
        .files
        .insert("Entry.js".into(), digest(&bytes));
    assert!(verify(&package).unwrap_err().contains("case"));
}

#[test]
fn limits_reject_more_than_512_entries_and_expansion_beyond_32_mib() {
    let mut files = BTreeMap::new();
    let mut hashes = BTreeMap::new();
    for index in 0..513 {
        let path = format!("file-{index:03}.js");
        hashes.insert(path.clone(), digest(&[]));
        files.insert(path, Vec::new());
    }
    let mut manifest = fixture_manifest(&files);
    manifest.files = hashes;
    manifest.entry = "file-000.js".into();
    let package = Package { manifest, files };
    assert!(verify(&package).unwrap_err().contains("512"));

    let mut files = BTreeMap::new();
    let oversized = vec![0u8; 32 * 1024 * 1024 + 1];
    let hash = digest(&oversized);
    files.insert("entry.js".into(), oversized);
    let mut manifest = fixture_manifest(&files);
    manifest.files = BTreeMap::from([("entry.js".into(), hash)]);
    let package = Package { manifest, files };
    let error = verify(&package).unwrap_err();
    assert!(error.contains("32 MiB"), "{error}");

    let payloads = (0..513)
        .map(|index| format!(r#""f{index}.js":"""#))
        .collect::<Vec<_>>()
        .join(",");
    let empty_files = BTreeMap::new();
    let manifest = serde_json::to_string(&fixture_manifest(&empty_files)).unwrap();
    let transport = format!(r#"{{"files":{{{payloads}}},"manifest":{manifest}}}"#);
    let error = decode(transport.as_bytes()).unwrap_err();
    assert!(error.contains("512"), "{error}");
}

#[test]
fn read_directory_requires_exact_entries_and_package_files_work() {
    let directory = tempfile::tempdir().unwrap();
    let package = fixture_package();
    write_directory(directory.path(), &package.manifest, &package.files);
    assert_eq!(read(directory.path()).unwrap(), package);

    let file_directory = tempfile::tempdir().unwrap();
    let encoded_path = file_directory.path().join("review.wfpkg");
    fs::write(&encoded_path, encode(&package).unwrap()).unwrap();
    assert_eq!(read(&encoded_path).unwrap(), package);

    fs::write(directory.path().join("extra.txt"), b"extra").unwrap();
    let error = read(directory.path()).unwrap_err();
    assert!(error.contains("unlisted"), "{error}");
    fs::remove_file(directory.path().join("extra.txt")).unwrap();

    fs::remove_file(directory.path().join("entry.js")).unwrap();
    let error = read(directory.path()).unwrap_err();
    assert!(error.contains("missing"), "{error}");

    fs::write(directory.path().join("entry.js"), b"tampered").unwrap();
    let error = read(directory.path()).unwrap_err();
    assert!(
        error.contains("SHA-256") || error.contains("mismatch"),
        "{error}"
    );
}

#[test]
fn read_rejects_hardlinks_and_reports_missing_inputs() {
    let external = tempfile::tempdir().unwrap();
    let external_file = external.path().join("entry.js");
    fs::write(&external_file, b"return 1;").unwrap();

    let directory = tempfile::tempdir().unwrap();
    let package = fixture_package();
    write_directory(directory.path(), &package.manifest, &package.files);
    fs::remove_file(directory.path().join("entry.js")).unwrap();
    fs::hard_link(&external_file, directory.path().join("entry.js")).unwrap();
    let error = read(directory.path()).unwrap_err();
    assert!(error.contains("hard link"), "{error}");

    let empty = tempfile::tempdir().unwrap();
    let error = read(empty.path()).unwrap_err();
    assert!(
        error.contains("manifest.json") || error.contains("cannot inspect"),
        "{error}"
    );

    let missing = empty.path().join("absent.wfpkg");
    let error = read(&missing).unwrap_err();
    assert!(error.contains("cannot inspect"), "{error}");
}

#[cfg(unix)]
#[test]
fn read_rejects_symlinked_files_and_directories() {
    use std::os::unix::fs::symlink;

    let outside = tempfile::tempdir().unwrap();
    let secret = outside.path().join("secret.js");
    fs::write(&secret, b"return 1;").unwrap();

    let directory = tempfile::tempdir().unwrap();
    let package = fixture_package();
    write_directory(directory.path(), &package.manifest, &package.files);
    fs::remove_file(directory.path().join("entry.js")).unwrap();
    symlink(&secret, directory.path().join("entry.js")).unwrap();
    let error = read(directory.path()).unwrap_err();
    assert!(
        error.contains("link") || error.contains("reparse"),
        "{error}"
    );

    let linked_directory = outside.path().join("linked-package");
    symlink(directory.path(), &linked_directory).unwrap();
    let error = read(&linked_directory).unwrap_err();
    assert!(
        error.contains("link") || error.contains("reparse"),
        "{error}"
    );
}

#[test]
fn verify_signature_checks_ed25519_with_an_independent_key() {
    use ed25519_dalek::{Signer, SigningKey};

    let signing = SigningKey::from_bytes(&[7u8; 32]);
    let key_hex = hex_encode(&signing.verifying_key().to_bytes());
    let message = encode(&fixture_package()).unwrap();
    let signature = signing.sign(&message);
    let signature_hex = hex_encode(&signature.to_bytes());

    verify_signature(&message, &key_hex, &signature_hex).unwrap();

    let mut tampered = message.clone();
    tampered[0] ^= 1;
    assert!(
        verify_signature(&tampered, &key_hex, &signature_hex)
            .unwrap_err()
            .contains("signature")
    );

    let other = SigningKey::from_bytes(&[9u8; 32]);
    let other_key = hex_encode(&other.verifying_key().to_bytes());
    assert!(verify_signature(&message, &other_key, &signature_hex).is_err());
    assert!(verify_signature(&message, "zz", &signature_hex).is_err());
    assert!(verify_signature(&message, &key_hex, "00").is_err());
}

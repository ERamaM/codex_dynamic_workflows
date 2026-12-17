// Temporary package, plugin and index fixtures only; no network or real home.
#![allow(clippy::unwrap_used, clippy::panic)]

use clap::Parser;
use codex_wf::{
    cli::{CatalogCommand, CatalogExportKind, Cli, Command},
    commands::catalog::{check_update_compatibility, execute},
};
use serde_json::{Value, json};
use std::{collections::BTreeMap, fs, path::PathBuf};
use wf_store::package::{Manifest, Package, digest, encode};

const WORKFLOW: &str = "export const meta = {\n  name: 'demo',\n  description: 'Demo workflow',\n  sandbox: 'read-only',\n  argsSchema: { type: 'object', properties: { prompt: { type: 'string' } }, required: ['prompt'], additionalProperties: false }\n};\nreturn 1;\n";

fn manifest(entry: &str, files: &BTreeMap<String, String>) -> Manifest {
    Manifest {
        manifest_version: 1,
        namespace: "local".into(),
        name: "demo".into(),
        version: "0.1.0".into(),
        min_engine: "0.1.0".into(),
        entry: entry.into(),
        files: files.clone(),
        args_schema: json!({
            "type": "object",
            "properties": {"prompt": {"type": "string"}},
            "required": ["prompt"],
            "additionalProperties": false
        }),
        capabilities: vec!["agents".into()],
        sandbox: "read-only".into(),
        provenance: "local".into(),
        dependencies: BTreeMap::new(),
        license: "MIT".into(),
        description: "Demo workflow".into(),
        tags: vec!["demo".into()],
        example: json!({"prompt": "hi"}),
    }
}

fn package() -> Package {
    let mut files = BTreeMap::new();
    files.insert("workflow.js".to_owned(), WORKFLOW.as_bytes().to_vec());
    let hashes = files
        .iter()
        .map(|(path, bytes)| (path.clone(), digest(bytes)))
        .collect();
    Package {
        manifest: manifest("workflow.js", &hashes),
        files,
    }
}

fn export_command(source: PathBuf, output: PathBuf, kind: CatalogExportKind) -> CatalogCommand {
    CatalogCommand::Export {
        source: vec![source],
        kind,
        output,
        namespace: None,
        name: None,
        version: None,
        min_engine: None,
        entry: None,
        args_schema: None,
        capability: vec![],
        sandbox: None,
        provenance: None,
        dependency: vec![],
        license: None,
        description: None,
        tag: vec![],
        example: None,
        origin: None,
        codex_home: None,
        state_root: None,
    }
}

#[test]
fn export_refuses_private_files() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("demo");
    fs::create_dir(&source).unwrap();
    fs::write(source.join("workflow.js"), WORKFLOW).unwrap();
    let output = temp.path().join("demo.wfpkg");
    let command = export_command(source.clone(), output.clone(), CatalogExportKind::Package);
    for name in [".env.local", "credentials.json", "private.pem", ".git"] {
        fs::write(source.join(name), "synthetic-canary").unwrap();
        assert!(
            execute(&temp.path().join("state"), &command).is_err(),
            "{name}"
        );
        assert!(!output.exists());
        fs::remove_file(source.join(name)).unwrap();
    }
}

#[test]
fn cli_parses_every_catalog_surface() {
    for args in [
        vec!["codex-wf", "catalog", "search", "--query", "demo"],
        vec![
            "codex-wf",
            "catalog",
            "export",
            "workflow.js",
            "--output",
            "out.wfpkg",
        ],
        vec!["codex-wf", "catalog", "inspect", "out.wfpkg"],
        vec![
            "codex-wf",
            "catalog",
            "install",
            "out.wfpkg",
            "--sha256",
            "00",
        ],
        vec![
            "codex-wf",
            "catalog",
            "update",
            "out.wfpkg",
            "--sha256",
            "00",
        ],
        vec!["codex-wf", "catalog", "rollback", "local/demo"],
        vec!["codex-wf", "catalog", "uninstall", "local/demo"],
    ] {
        let cli = Cli::try_parse_from(args).unwrap();
        assert!(matches!(cli.command, Command::Catalog { .. }));
    }
}

#[test]
fn export_is_deterministic_and_metadata_matches_actual_entry() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("workflow.js");
    fs::write(&source, WORKFLOW).unwrap();
    let root = temp.path().join("state");
    let output = temp.path().join("demo.wfpkg");
    let command = export_command(source.clone(), output.clone(), CatalogExportKind::Package);
    let first = execute(&root, &command).unwrap();
    let bytes = fs::read(&output).unwrap();
    let _ = fs::remove_file(&output);
    let second = execute(&root, &command).unwrap();
    assert_eq!(fs::read(&output).unwrap(), bytes);
    assert_eq!(first["sha256"], second["sha256"]);
    assert_eq!(first["sha256"], digest(&bytes));

    let pkg = wf_store::package::decode(&bytes).unwrap();
    wf_store::package::verify(&pkg).unwrap();
    assert_eq!(pkg.manifest.name, "demo");
    assert_eq!(pkg.manifest.sandbox, "read-only");
    assert_eq!(
        pkg.manifest.args_schema,
        json!({
            "type": "object",
            "properties": {"prompt": {"type": "string"}},
            "required": ["prompt"],
            "additionalProperties": false
        })
    );
    assert_eq!(pkg.files["workflow.js"], WORKFLOW.as_bytes());
}

#[test]
fn inspect_validates_schema_and_sandbox_against_manifest() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("state");
    let mut package = package();
    package.manifest.sandbox = "workspace-write".into();
    let bytes = encode(&package).unwrap();
    let path = temp.path().join("mismatch.wfpkg");
    fs::write(&path, &bytes).unwrap();
    let error = execute(
        &root,
        &CatalogCommand::Inspect {
            source: vec![path.display().to_string()],
            sha256: Some(digest(&bytes)),
            remote: false,
            key_hex: None,
            signature_hex: None,
            allow_host: vec![],
            json: true,
        },
    )
    .unwrap_err();
    assert!(error.contains("sandbox"), "{error}");
}

#[test]
fn incompatible_engine_and_external_schema_are_rejected_before_install() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("state");
    let mut future: Value = serde_json::from_slice(&encode(&package()).unwrap()).unwrap();
    future["manifest"]["minEngine"] = json!("99.0.0");
    let future_bytes = serde_json::to_vec(&future).unwrap();
    let future_path = temp.path().join("future.wfpkg");
    fs::write(&future_path, &future_bytes).unwrap();
    let error = execute(
        &root,
        &CatalogCommand::Install {
            source: vec![future_path.display().to_string()],
            sha256: Some(digest(&future_bytes)),
            remote: false,
            key_hex: None,
            signature_hex: None,
            allow_host: vec![],
            json: true,
        },
    )
    .unwrap_err();
    assert!(error.contains("engine"), "{error}");

    let bad_source = WORKFLOW.replace(
        "additionalProperties: false",
        "additionalProperties: false, $ref: 'https://example.invalid/schema.json'",
    );
    let mut files = BTreeMap::new();
    files.insert("workflow.js".to_owned(), bad_source.into_bytes());
    let hashes = files
        .iter()
        .map(|(path, bytes)| (path.clone(), digest(bytes)))
        .collect();
    let mut bad = Package {
        manifest: manifest("workflow.js", &hashes),
        files,
    };
    bad.manifest.args_schema["$ref"] = json!("https://example.invalid/schema.json");
    let bad_bytes = encode(&bad).unwrap();
    let bad_path = temp.path().join("schema.wfpkg");
    fs::write(&bad_path, &bad_bytes).unwrap();
    let error = execute(
        &root,
        &CatalogCommand::Install {
            source: vec![bad_path.display().to_string()],
            sha256: Some(digest(&bad_bytes)),
            remote: false,
            key_hex: None,
            signature_hex: None,
            allow_host: vec![],
            json: true,
        },
    )
    .unwrap_err();
    assert!(
        error.contains("schema") || error.contains("external"),
        "{error}"
    );
}

#[test]
fn remote_requires_opt_in_https_allowlist_checksum_and_signature() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("state");
    let command = |remote: bool, source: &str| CatalogCommand::Inspect {
        source: vec![source.into()],
        sha256: Some("a".repeat(64)),
        remote,
        key_hex: Some("00".repeat(32)),
        signature_hex: Some("00".repeat(64)),
        allow_host: vec![],
        json: true,
    };
    let error = execute(
        &root,
        &command(false, "https://raw.githubusercontent.com/a/b.wfpkg"),
    )
    .unwrap_err();
    assert!(error.contains("--remote"), "{error}");
    let error = execute(
        &root,
        &command(true, "http://raw.githubusercontent.com/a.wfpkg"),
    )
    .unwrap_err();
    assert!(error.contains("https"), "{error}");
    let error = execute(
        &root,
        &command(true, "https://evil.example.invalid/a.wfpkg"),
    )
    .unwrap_err();
    assert!(error.contains("allow"), "{error}");
}

#[test]
fn export_plugin_and_platform_use_m15_layout_without_mutating_home() {
    let temp = tempfile::tempdir().unwrap();
    let state = temp.path().join("state");
    let codex_home = temp.path().join("codex-home");
    let plugin_dir = temp.path().join("plugin");
    let platform_dir = temp.path().join("platform");
    let command = |output: PathBuf, kind: CatalogExportKind| {
        let mut command = export_command(PathBuf::new(), output, kind);
        if let CatalogCommand::Export {
            codex_home: home,
            state_root,
            ..
        } = &mut command
        {
            *home = Some(codex_home.clone());
            *state_root = Some(state.clone());
        }
        command
    };
    let first = execute(
        &temp.path().join("other-state"),
        &command(plugin_dir.clone(), CatalogExportKind::Plugin),
    )
    .unwrap();
    assert!(plugin_dir.join(".codex-plugin/plugin.json").is_file());
    let server: Value =
        serde_json::from_slice(&fs::read(plugin_dir.join(".mcp.json")).unwrap()).unwrap();
    assert_eq!(server["mcpServers"]["codex-wf"]["command"], "codex-wf");
    assert!(server["mcpServers"]["codex-wf"].get("env").is_none());
    assert!(plugin_dir.join("skills/workflow/SKILL.md").is_file());
    assert!(!codex_home.exists());
    assert!(!state.exists());
    let plugin_bytes = fs::read(plugin_dir.join(".codex-plugin/plugin.json")).unwrap();
    let _ = fs::remove_dir_all(&plugin_dir);
    let second = execute(
        &temp.path().join("other-state"),
        &command(plugin_dir.clone(), CatalogExportKind::Plugin),
    )
    .unwrap();
    assert_eq!(
        fs::read(plugin_dir.join(".codex-plugin/plugin.json")).unwrap(),
        plugin_bytes
    );
    assert_eq!(first["sha256"], second["sha256"]);

    let platform = execute(
        &temp.path().join("other-state"),
        &command(platform_dir.clone(), CatalogExportKind::Platform),
    )
    .unwrap();
    assert!(platform_dir.join(".codex-plugin/plugin.json").is_file());
    assert!(platform_dir.join("platform.json").is_file());
    let binary_name = platform["binary"].as_str().unwrap();
    let binary = fs::read(platform_dir.join(binary_name)).unwrap();
    assert_eq!(digest(&binary), platform["binarySha256"].as_str().unwrap());
    assert!(!codex_home.exists());
    assert!(!state.exists());
}

#[test]
fn reproducible_index_records_package_hashes_and_origin() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("workflow.js");
    fs::write(&source, WORKFLOW).unwrap();
    let root = temp.path().join("state");
    let output = temp.path().join("demo.wfpkg");
    execute(
        &root,
        &export_command(source, output.clone(), CatalogExportKind::Package),
    )
    .unwrap();
    let repository = temp.path().join("repo");
    fs::create_dir_all(&repository).unwrap();
    fs::copy(&output, repository.join("demo.wfpkg")).unwrap();
    let index_path = temp.path().join("index.json");
    let command = CatalogCommand::Export {
        source: vec![repository.clone()],
        kind: CatalogExportKind::Index,
        output: index_path.clone(),
        namespace: None,
        name: None,
        version: None,
        min_engine: None,
        entry: None,
        args_schema: None,
        capability: vec![],
        sandbox: None,
        provenance: None,
        dependency: vec![],
        license: None,
        description: None,
        tag: vec![],
        example: None,
        origin: Some("local-test".into()),
        codex_home: None,
        state_root: None,
    };
    let report = execute(&root, &command).unwrap();
    let first = fs::read(&index_path).unwrap();
    let _ = fs::remove_file(&index_path);
    execute(&root, &command).unwrap();
    assert_eq!(fs::read(&index_path).unwrap(), first);
    assert_eq!(report["index"]["origin"], "local-test");
    let index: Value = serde_json::from_slice(&first).unwrap();
    assert_eq!(index["origin"], "local-test");
    let entries = index["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0]["id"], "local/demo");
    assert_eq!(entries[0]["version"], "0.1.0");
    assert_eq!(
        entries[0]["sha256"],
        digest(&fs::read(repository.join("demo.wfpkg")).unwrap())
    );
    assert_eq!(entries[0]["origin"], "local-test");
}

#[test]
fn update_refuses_sandbox_and_capability_expansion_or_downgrade() {
    let old = package().manifest;
    let mut new = package();
    new.manifest.version = "0.2.0".into();
    check_update_compatibility(&old, &new).unwrap();
    new.manifest.sandbox = "workspace-write".into();
    let error = check_update_compatibility(&old, &new).unwrap_err();
    assert!(error.contains("sandbox"), "{error}");
    new.manifest.sandbox = "read-only".into();
    new.manifest.capabilities.push("team".into());
    let error = check_update_compatibility(&old, &new).unwrap_err();
    assert!(error.contains("capabilit"), "{error}");
    new.manifest.capabilities = old.capabilities.clone();
    new.manifest.version = "0.0.9".into();
    let error = check_update_compatibility(&old, &new).unwrap_err();
    assert!(error.contains("version"), "{error}");
}

#[test]
fn local_package_checksum_is_checked_against_external_value() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("state");
    let pkg = package();
    wf_store::package::verify(&pkg).unwrap();
    let bytes = encode(&pkg).unwrap();
    let path = temp.path().join("demo.wfpkg");
    fs::write(&path, &bytes).unwrap();
    let error = execute(
        &root,
        &CatalogCommand::Inspect {
            source: vec![path.display().to_string()],
            sha256: Some("0".repeat(64)),
            remote: false,
            key_hex: None,
            signature_hex: None,
            allow_host: vec![],
            json: true,
        },
    )
    .unwrap_err();
    assert!(
        error.contains("sha256") || error.contains("checksum"),
        "{error}"
    );
}

#[test]
fn export_rejects_missing_sources() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("state");
    let output = temp.path().join("out.wfpkg");
    let missing = temp.path().join("missing.js");
    let error = execute(
        &root,
        &export_command(missing, output, CatalogExportKind::Package),
    )
    .unwrap_err();
    assert!(error.contains("missing.js"), "{error}");
}

#![allow(clippy::unwrap_used)] // Temporary filesystem fixtures and assertions only.
use serde_json::json;
use std::fs;
use wf_store::discovery;

fn repo() -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    fs::create_dir(root.path().join(".git")).unwrap();
    root
}

fn write_workflow(cwd: &std::path::Path, name: &str, source: &str) {
    let dir = cwd.join(".codex-wf/workflows");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join(format!("{name}.js")), source).unwrap();
}

fn write_personal(state: &std::path::Path, name: &str, source: &str) {
    let dir = state.join("workflows");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join(format!("{name}.js")), source).unwrap();
}

#[test]
fn search_lists_builtins_with_safe_description_and_args_example() {
    let project = repo();
    let state = tempfile::tempdir().unwrap();
    let result = discovery::search(state.path(), project.path(), &json!({})).unwrap();
    let workflows = result["workflows"].as_array().unwrap();
    let review = workflows
        .iter()
        .find(|entry| entry["qualifiedName"] == "builtin:code-review")
        .unwrap();
    assert_eq!(review["name"], "code-review");
    assert_eq!(review["origin"], "builtin");
    assert_eq!(review["sandbox"], "read-only");
    assert!(review["description"].as_str().unwrap().contains("Git"));
    assert!(review["argsExample"].is_object());
    assert_eq!(result["results"], result["workflows"]);
}

#[test]
fn search_shows_collisions_and_qualified_names_follow_v2_precedence() {
    let project = repo();
    let state = tempfile::tempdir().unwrap();
    write_workflow(
        project.path(),
        "audit",
        "export const meta={name:'audit',description:'Project audit',tags:['security']}; return 1;",
    );
    write_personal(
        state.path(),
        "audit",
        "export const meta={name:'audit',description:'Personal audit',sandbox:'workspace-write'}; return 2;",
    );
    let result = discovery::search(state.path(), project.path(), &json!({})).unwrap();
    let workflows = result["workflows"].as_array().unwrap();
    let project_entry = workflows
        .iter()
        .find(|entry| entry["qualifiedName"] == "project:audit")
        .unwrap();
    let personal_entry = workflows
        .iter()
        .find(|entry| entry["qualifiedName"] == "personal:audit")
        .unwrap();
    assert_eq!(project_entry["effective"], true);
    assert_eq!(personal_entry["effective"], false);
    assert_eq!(project_entry["description"], "Project audit");
    assert_eq!(personal_entry["sandbox"], "workspace-write");
    let collision = result["collisions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|collision| collision["name"] == "audit")
        .unwrap();
    let qualified: Vec<_> = collision["qualifiedNames"]
        .as_array()
        .unwrap()
        .iter()
        .map(|value| value.as_str().unwrap().to_owned())
        .collect();
    assert!(qualified.contains(&"project:audit".to_owned()));
    assert!(qualified.contains(&"personal:audit".to_owned()));

    let resolved = discovery::resolve(state.path(), project.path(), "personal:audit")
        .unwrap()
        .unwrap();
    assert!(resolved.source.contains("Personal audit"));
    let resolved = discovery::resolve(state.path(), project.path(), "project:audit")
        .unwrap()
        .unwrap();
    assert!(resolved.source.contains("Project audit"));
    let resolved = discovery::resolve(state.path(), project.path(), "builtin:code-review")
        .unwrap()
        .unwrap();
    assert_eq!(resolved.qualified_name, "builtin:code-review");
    let resolved = discovery::resolve(state.path(), project.path(), "audit")
        .unwrap()
        .unwrap();
    assert_eq!(resolved.qualified_name, "project:audit");
}

#[test]
fn search_filters_by_query_tag_origin_and_sandbox() {
    let project = repo();
    let state = tempfile::tempdir().unwrap();
    write_workflow(
        project.path(),
        "audit",
        "export const meta={name:'audit',description:'Check secrets',sandbox:'workspace-write',tags:['security','review']}; return 1;",
    );
    write_personal(
        state.path(),
        "notes",
        "export const meta={name:'notes',description:'Write notes',tags:['docs']}; return 2;",
    );
    let by_tag = discovery::search(
        state.path(),
        project.path(),
        &json!({"tag":"security","origin":"project","sandbox":"workspace-write"}),
    )
    .unwrap();
    let names: Vec<_> = by_tag["workflows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["qualifiedName"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["project:audit"]);
    let by_query = discovery::search(
        state.path(),
        project.path(),
        &json!({"query":"notes","origin":"personal"}),
    )
    .unwrap();
    assert_eq!(by_query["workflows"].as_array().unwrap().len(), 1);
    assert!(discovery::search(state.path(), project.path(), &json!({"unknown":true})).is_err());
    assert!(discovery::search(state.path(), project.path(), &json!({"origin": 7})).is_err());
}

#[test]
fn search_sanitizes_and_bounds_descriptions() {
    let project = repo();
    let state = tempfile::tempdir().unwrap();
    let long = format!("first\nline\u{001b}[31m{}", "x".repeat(400));
    write_workflow(
        project.path(),
        "noisy",
        &format!("export const meta={{name:'noisy',description:{long:?}}}; return 1;"),
    );
    let result =
        discovery::search(state.path(), project.path(), &json!({"query":"noisy"})).unwrap();
    let entry = result["workflows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["name"] == "noisy")
        .unwrap();
    let description = entry["description"].as_str().unwrap();
    assert!(description.chars().count() <= 240);
    assert!(!description.contains('\n'));
    assert!(!description.contains('\u{001b}'));
    assert_eq!(entry["descriptionTruncated"], true);
}

#[test]
fn reserved_ultracode_cannot_be_shadowed_and_qualified_project_name_does_not_escape() {
    let project = repo();
    let state = tempfile::tempdir().unwrap();
    write_workflow(
        project.path(),
        "Ultracode",
        "export const meta={name:'ultracode',description:'shadow'}; return 1;",
    );
    write_personal(
        state.path(),
        "audit",
        "export const meta={name:'audit',description:'personal'}; return 1;",
    );
    let result =
        discovery::search(state.path(), project.path(), &json!({"query":"ultracode"})).unwrap();
    let workflows = result["workflows"].as_array().unwrap();
    assert!(workflows.iter().all(|entry| entry["origin"] == "builtin"));
    assert!(
        workflows
            .iter()
            .any(|entry| entry["qualifiedName"] == "builtin:ultracode")
    );
    assert!(
        discovery::resolve(state.path(), project.path(), "project:ultracode")
            .unwrap()
            .is_none()
    );
    assert!(discovery::resolve(state.path(), project.path(), "project:../escape").is_err());
}

#[test]
fn catalog_packages_are_searchable_by_namespace_and_lower_precedence() {
    use std::collections::BTreeMap;
    let project = repo();
    let state = tempfile::tempdir().unwrap();
    write_workflow(
        project.path(),
        "audit",
        "export const meta={name:'audit',description:'Local audit'}; return 1;",
    );
    let script = "export const meta={name:'audit',description:'Packaged audit'}; return 2;";
    let files = BTreeMap::from([("workflow.js".to_owned(), script.as_bytes().to_vec())]);
    let manifest_files = BTreeMap::from([(
        "workflow.js".to_owned(),
        wf_store::package::digest(script.as_bytes()),
    )]);
    let manifest = wf_store::package::Manifest {
        manifest_version: 1,
        namespace: "acme".into(),
        name: "audit".into(),
        version: "1.0.0".into(),
        min_engine: "0.1.0".into(),
        entry: "workflow.js".into(),
        files: manifest_files,
        args_schema: json!({"type":"object","properties":{"topic":{"type":"string"}}}),
        capabilities: vec![],
        sandbox: "read-only".into(),
        provenance: "local:test".into(),
        dependencies: BTreeMap::new(),
        license: "MIT".into(),
        description: "Packaged\taudit".into(),
        tags: vec!["packaged".into()],
        example: json!({"topic":"release"}),
    };
    let package = wf_store::package::Package { files, manifest };
    let bytes = wf_store::package::encode(&package).unwrap();
    let expected = wf_store::package::digest(&bytes);
    wf_store::catalog::install(state.path(), &package, &expected).unwrap();

    let result = discovery::search(
        state.path(),
        project.path(),
        &json!({"tag":"packaged","origin":"catalog"}),
    )
    .unwrap();
    let workflows = result["workflows"].as_array().unwrap();
    assert_eq!(workflows.len(), 1);
    let entry = &workflows[0];
    assert_eq!(entry["qualifiedName"], "acme/audit");
    assert_eq!(entry["name"], "audit");
    assert_eq!(entry["namespace"], "acme");
    assert_eq!(entry["version"], "1.0.0");
    assert_eq!(entry["argsExample"], json!({"topic":"release"}));
    assert_eq!(entry["description"], "Packaged audit");

    let resolved = discovery::resolve(state.path(), project.path(), "acme/audit")
        .unwrap()
        .unwrap();
    assert_eq!(resolved.qualified_name, "acme/audit");
    assert_eq!(resolved.source, script);
    let unqualified = discovery::resolve(state.path(), project.path(), "audit")
        .unwrap()
        .unwrap();
    assert_eq!(unqualified.qualified_name, "project:audit");
}

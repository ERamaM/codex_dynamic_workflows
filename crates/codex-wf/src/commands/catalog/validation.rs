use serde_json::{Value, json};
use std::path::Path;
use wf_store::package::Package;

/// Validate a package with the real parser and schema compiler before any install.
/// # Errors
/// Reports package integrity, engine compatibility, mismatched metadata, schema
/// restrictions or unsupported permissions/sandbox declarations.
pub(super) fn validate_entry(package: &Package) -> Result<Value, String> {
    wf_store::package::verify(package)?;
    let manifest = &package.manifest;
    validate_manifest_fields(manifest)?;
    let entry_bytes = package.files.get(&manifest.entry).ok_or_else(|| {
        format!(
            "manifest entry is missing from package files: {}",
            manifest.entry
        )
    })?;
    let source = std::str::from_utf8(entry_bytes)
        .map_err(|error| format!("entry is not valid UTF-8: {error}"))?;
    let typescript = is_typescript(&manifest.entry);
    let parsed = wf_engine::parse_script_with_hint(source, typescript)
        .map_err(|error| format!("entry metadata validation failed: {error}"))?;
    if parsed.meta.name != manifest.name {
        return Err(format!(
            "manifest name {} does not match entry meta.name {}",
            manifest.name, parsed.meta.name
        ));
    }
    let actual_sandbox = serde_json::to_value(parsed.meta.sandbox)
        .map_err(|error| error.to_string())?
        .as_str()
        .ok_or("entry sandbox metadata is not a string")?
        .to_owned();
    if manifest.sandbox != actual_sandbox {
        return Err(format!(
            "manifest sandbox {} does not match entry meta.sandbox {}",
            manifest.sandbox, actual_sandbox
        ));
    }
    validate_schema(
        manifest.args_schema.is_null(),
        &manifest.args_schema,
        parsed.meta.args_schema.as_ref(),
    )?;
    validate_dependencies(manifest)?;
    Ok(json!({
        "valid": true,
        "name": manifest.name,
        "version": manifest.version,
        "entry": manifest.entry,
        "typescript": typescript,
        "sandbox": manifest.sandbox,
        "capabilities": manifest.capabilities,
        "schemaValid": true,
        "hasArgsSchema": !manifest.args_schema.is_null(),
    }))
}

fn validate_manifest_fields(manifest: &wf_store::package::Manifest) -> Result<(), String> {
    if manifest.manifest_version != 1 {
        return Err(format!(
            "unsupported manifestVersion {}; expected 1",
            manifest.manifest_version
        ));
    }
    if manifest.namespace.trim().is_empty() || manifest.name.trim().is_empty() {
        return Err("manifest namespace and name must be nonempty".into());
    }
    let minimum = semver::Version::parse(&manifest.min_engine)
        .map_err(|error| format!("invalid minEngine: {error}"))?;
    let current = semver::Version::parse(env!("CARGO_PKG_VERSION"))
        .map_err(|error| format!("invalid engine version: {error}"))?;
    if current < minimum {
        return Err(format!(
            "package requires engine {} but this engine is {current}",
            manifest.min_engine
        ));
    }
    if !matches!(manifest.sandbox.as_str(), "read-only" | "workspace-write") {
        return Err(format!(
            "unsupported sandbox permission in package: {}",
            manifest.sandbox
        ));
    }
    if manifest.capabilities.iter().any(|capability| {
        capability.trim().is_empty()
            || capability.eq_ignore_ascii_case("danger-full-access")
            || capability
                .to_ascii_lowercase()
                .contains("dangerously-bypass")
    }) {
        return Err("package declares an invalid or unsafe capability".into());
    }
    if !Path::new(&manifest.entry)
        .components()
        .all(|part| matches!(part, std::path::Component::Normal(_)))
    {
        return Err("manifest entry must be a relative path without traversal".into());
    }
    Ok(())
}

fn is_typescript(entry: &str) -> bool {
    Path::new(entry)
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            extension.eq_ignore_ascii_case("ts") || extension.eq_ignore_ascii_case("tsx")
        })
}

fn validate_schema(
    declared_null: bool,
    declared: &Value,
    actual: Option<&Value>,
) -> Result<(), String> {
    if declared_null {
        if actual.is_none() {
            return Ok(());
        }
        return Err("manifest argsSchema is null but entry meta.argsSchema is present".into());
    }
    if !declared.is_object() {
        return Err("manifest argsSchema must be a JSON Schema object or null".into());
    }
    match actual {
        Some(schema) if schema == declared => Ok(()),
        Some(_) => Err("manifest argsSchema does not match entry meta.argsSchema".into()),
        None => Err("manifest declares argsSchema but entry meta.argsSchema is missing".into()),
    }
}

fn validate_dependencies(manifest: &wf_store::package::Manifest) -> Result<(), String> {
    for (id, version) in &manifest.dependencies {
        let mut parts = id.split('/');
        let (Some(namespace), Some(name), None) = (parts.next(), parts.next(), parts.next()) else {
            return Err(format!("dependency id must be namespace/name: {id}"));
        };
        if namespace.trim().is_empty() || name.trim().is_empty() {
            return Err(format!("dependency id must be namespace/name: {id}"));
        }
        semver::Version::parse(version)
            .map_err(|error| format!("dependency {id} must pin an exact semver: {error}"))?;
    }
    Ok(())
}

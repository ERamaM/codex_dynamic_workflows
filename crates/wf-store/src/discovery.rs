//! Read-only workflow discovery with explained precedence, collisions and safe summaries.
mod meta;

use crate::package::{Manifest, digest};
use crate::workflows::{SavedWorkflow, Scope, WorkflowSourceRef, Workflows};
use serde_json::{Map, Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

const MAX_SUMMARY_CHARS: usize = 240;

/// Resolved workflow source used by existing CLI and MCP run resolution.
#[derive(Debug, Clone)]
pub struct ResolvedWorkflow {
    pub name: String,
    pub qualified_name: String,
    pub origin: String,
    pub source: String,
    pub source_path: Option<PathBuf>,
}

#[derive(Debug, Default)]
struct Filter {
    query: Option<String>,
    tag: Option<String>,
    origin: Option<String>,
    sandbox: Option<String>,
}

#[derive(Debug)]
struct Candidate {
    name: String,
    base_key: String,
    qualified_name: String,
    origin: String,
    scope: String,
    source: String,
    namespace: Option<String>,
    description: String,
    tags: Vec<String>,
    sandbox: String,
    effective: bool,
    value: Map<String, Value>,
}

impl Candidate {
    fn value(&self) -> Value {
        let mut object = self.value.clone();
        object.insert("effective".into(), Value::Bool(self.effective));
        Value::Object(object)
    }
}

/// Resolve an unqualified, scope-qualified or catalog-qualified workflow name without running it.
///
/// # Errors
/// Reports invalid names, linked paths, ambiguous reads and catalog lookup failures.
pub fn resolve(
    root: &Path,
    cwd: &Path,
    reference: &str,
) -> Result<Option<ResolvedWorkflow>, String> {
    let reference = reference.trim();
    if reference.is_empty() {
        return Ok(None);
    }
    let workflows = Workflows::new(root.to_path_buf());
    if reference.contains(':') {
        let local = workflows
            .resolve_local(cwd, reference)
            .map_err(|error| error.to_string())?;
        return local.map(resolved_local).transpose();
    }
    if reference.contains('/') {
        return resolve_catalog_qualified(root, reference);
    }
    if let Some(local) = workflows
        .resolve_local(cwd, reference)
        .map_err(|error| error.to_string())?
    {
        return resolved_local(local).map(Some);
    }
    let matches: Vec<_> = crate::catalog::active(root)?
        .into_iter()
        .filter(|(manifest, _)| manifest.name.eq_ignore_ascii_case(reference))
        .collect();
    match matches.len() {
        0 => Ok(None),
        1 => {
            let (manifest, path) = matches
                .into_iter()
                .next()
                .ok_or_else(|| "catalog match disappeared".to_owned())?;
            resolved_catalog(&manifest, &path).map(Some)
        }
        _ => Err(format!(
            "ambiguous workflow {reference}; use its namespace/name"
        )),
    }
}

fn resolve_catalog_qualified(
    root: &Path,
    reference: &str,
) -> Result<Option<ResolvedWorkflow>, String> {
    let (namespace, name) = reference
        .split_once('/')
        .ok_or_else(|| "qualified workflow requires namespace/name".to_owned())?;
    crate::workflows::validate_name(namespace).map_err(|error| error.to_string())?;
    crate::workflows::validate_name(name).map_err(|error| error.to_string())?;
    let found = crate::catalog::active(root)?
        .into_iter()
        .find(|(manifest, _)| {
            manifest.namespace.eq_ignore_ascii_case(namespace)
                && manifest.name.eq_ignore_ascii_case(name)
        });
    let Some((manifest, path)) = found else {
        return Ok(None);
    };
    resolved_catalog(&manifest, &path).map(Some)
}

fn resolved_local(workflow: SavedWorkflow) -> Result<ResolvedWorkflow, String> {
    let source = workflow
        .source
        .read_text()
        .map_err(|error| error.to_string())?;
    let source_path = workflow.source.file_path().map(Path::to_path_buf);
    let scope = match workflow.scope {
        Scope::Project => "project",
        Scope::Personal => "personal",
        Scope::Builtin => "builtin",
    };
    let origin = match workflow.scope {
        Scope::Builtin => "builtin".to_owned(),
        Scope::Project | Scope::Personal => workflow.origin(),
    };
    Ok(ResolvedWorkflow {
        qualified_name: format!("{scope}:{}", workflow.name),
        name: workflow.name,
        origin,
        source,
        source_path,
    })
}

fn resolved_catalog(manifest: &Manifest, path: &Path) -> Result<ResolvedWorkflow, String> {
    let source = WorkflowSourceRef::File(path.to_path_buf())
        .read_text()
        .map_err(|error| error.to_string())?;
    if manifest.files.get(&manifest.entry) != Some(&digest(source.as_bytes())) {
        return Err("catalog entry changed during resolution".into());
    }
    let qualified_name = format!("{}/{}", manifest.namespace, manifest.name);
    Ok(ResolvedWorkflow {
        name: manifest.name.clone(),
        qualified_name: qualified_name.clone(),
        origin: format!("catalog: {qualified_name}"),
        source,
        source_path: Some(path.to_path_buf()),
    })
}

/// Search local workflows and active verified catalog packages without network access.
///
/// # Errors
/// Reports invalid filters, linked paths and unreadable workflow or catalog sources.
pub fn search(root: &Path, cwd: &Path, filter: &Value) -> Result<Value, String> {
    let filter = parse_filter(filter)?;
    let workflows = Workflows::new(root.to_path_buf());
    let mut candidates = Vec::new();
    for workflow in workflows.find_all(cwd).map_err(|error| error.to_string())? {
        candidates.push(local_candidate(&workflow)?);
    }
    for (manifest, path) in crate::catalog::active(root)? {
        candidates.push(catalog_candidate(&manifest, &path)?);
    }
    mark_effective(&mut candidates);
    let mut filtered: Vec<Candidate> = candidates
        .into_iter()
        .filter(|candidate| matches_filter(candidate, &filter))
        .collect();
    filtered.sort_by(|left, right| left.base_key.cmp(&right.base_key));
    let collisions = collision_values(&filtered);
    let entries: Vec<Value> = filtered.iter().map(Candidate::value).collect();
    let count = entries.len();
    Ok(json!({
        "workflows": entries.clone(),
        "results": entries,
        "collisions": collisions,
        "count": count,
        "total": count,
    }))
}

fn parse_filter(value: &Value) -> Result<Filter, String> {
    if value.is_null() {
        return Ok(Filter::default());
    }
    let object = value
        .as_object()
        .ok_or_else(|| "discovery filter must be a JSON object".to_owned())?;
    for key in object.keys() {
        if !matches!(key.as_str(), "query" | "tag" | "origin" | "sandbox") {
            return Err(format!("unknown discovery filter field: {key}"));
        }
    }
    let mut filter = Filter {
        query: optional_string(object, "query")?,
        tag: optional_string(object, "tag")?,
        origin: optional_string(object, "origin")?,
        sandbox: optional_string(object, "sandbox")?,
    };
    if let Some(sandbox) = &mut filter.sandbox {
        *sandbox = sandbox.to_ascii_lowercase();
        if !matches!(sandbox.as_str(), "read-only" | "workspace-write") {
            return Err(format!("unsupported sandbox filter: {sandbox}"));
        }
    }
    Ok(filter)
}

fn optional_string(object: &Map<String, Value>, key: &str) -> Result<Option<String>, String> {
    match object.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) => Ok(Some(value.trim().to_owned())),
        Some(_) => Err(format!("discovery filter {key} must be a string")),
    }
}

fn local_candidate(workflow: &SavedWorkflow) -> Result<Candidate, String> {
    let source = workflow
        .source
        .read_text()
        .map_err(|error| error.to_string())?;
    let metadata = meta::extract_meta(&source).unwrap_or(Value::Null);
    let description = metadata
        .get("description")
        .and_then(Value::as_str)
        .unwrap_or("");
    let (description, description_truncated) = safe_summary(description);
    let tags = sanitize_tags(metadata.get("tags"));
    let sandbox = local_sandbox(&metadata);
    let args_schema = metadata
        .get("argsSchema")
        .filter(|value| !value.is_null())
        .cloned()
        .unwrap_or(Value::Null);
    let example = meta_example(&metadata, &args_schema);
    let scope = match workflow.scope {
        Scope::Project => "project",
        Scope::Personal => "personal",
        Scope::Builtin => "builtin",
    };
    let qualified_name = format!("{scope}:{}", workflow.name);
    let source_label = match workflow.scope {
        Scope::Builtin => "builtin".to_owned(),
        Scope::Project | Scope::Personal => workflow.origin(),
    };
    let mut object = Map::new();
    object.insert("name".into(), Value::String(workflow.name.clone()));
    object.insert(
        "qualifiedName".into(),
        Value::String(qualified_name.clone()),
    );
    object.insert("origin".into(), Value::String(scope.to_owned()));
    object.insert("scope".into(), Value::String(scope.to_owned()));
    object.insert("source".into(), Value::String(source_label.clone()));
    object.insert("description".into(), Value::String(description.clone()));
    object.insert("summary".into(), Value::String(description.clone()));
    object.insert(
        "descriptionTruncated".into(),
        Value::Bool(description_truncated),
    );
    object.insert("tags".into(), json!(tags.clone()));
    object.insert("sandbox".into(), Value::String(sandbox.clone()));
    object.insert("permissions".into(), permissions_value(&sandbox));
    object.insert("argsSchema".into(), args_schema);
    object.insert("argsExample".into(), example.clone());
    object.insert("example".into(), example);
    object.insert("digest".into(), Value::String(digest(source.as_bytes())));
    Ok(Candidate {
        name: workflow.name.clone(),
        base_key: workflow.name.to_lowercase(),
        qualified_name,
        origin: scope.to_owned(),
        scope: scope.to_owned(),
        source: source_label,
        namespace: None,
        description,
        tags,
        sandbox,
        effective: false,
        value: object,
    })
}

fn catalog_candidate(manifest: &Manifest, path: &Path) -> Result<Candidate, String> {
    let source = WorkflowSourceRef::File(path.to_path_buf())
        .read_text()
        .map_err(|error| error.to_string())?;
    if manifest.files.get(&manifest.entry) != Some(&digest(source.as_bytes())) {
        return Err("catalog entry changed during resolution".into());
    }
    let (description, description_truncated) = safe_summary(&manifest.description);
    let tags = sanitize_tags(Some(&Value::Array(
        manifest.tags.iter().cloned().map(Value::String).collect(),
    )));
    let sandbox = normalize_sandbox(Some(manifest.sandbox.as_str()));
    let example = if manifest.example.is_null() {
        example_from_schema(&manifest.args_schema)
    } else {
        manifest.example.clone()
    };
    let qualified_name = format!("{}/{}", manifest.namespace, manifest.name);
    let source_label = format!("catalog: {qualified_name}");
    let mut object = Map::new();
    object.insert("name".into(), Value::String(manifest.name.clone()));
    object.insert(
        "qualifiedName".into(),
        Value::String(qualified_name.clone()),
    );
    object.insert("origin".into(), Value::String("catalog".into()));
    object.insert("scope".into(), Value::String("catalog".into()));
    object.insert("source".into(), Value::String(source_label.clone()));
    object.insert(
        "namespace".into(),
        Value::String(manifest.namespace.clone()),
    );
    object.insert("version".into(), Value::String(manifest.version.clone()));
    object.insert("manifestVersion".into(), json!(manifest.manifest_version));
    object.insert(
        "minEngine".into(),
        Value::String(manifest.min_engine.clone()),
    );
    object.insert("entry".into(), Value::String(manifest.entry.clone()));
    object.insert("description".into(), Value::String(description.clone()));
    object.insert("summary".into(), Value::String(description.clone()));
    object.insert(
        "descriptionTruncated".into(),
        Value::Bool(description_truncated),
    );
    object.insert("tags".into(), json!(tags.clone()));
    object.insert("sandbox".into(), Value::String(sandbox.clone()));
    object.insert("permissions".into(), permissions_value(&sandbox));
    object.insert("argsSchema".into(), manifest.args_schema.clone());
    object.insert("argsExample".into(), example.clone());
    object.insert("example".into(), example);
    object.insert("capabilities".into(), json!(manifest.capabilities.clone()));
    object.insert(
        "provenance".into(),
        Value::String(manifest.provenance.clone()),
    );
    object.insert("dependencies".into(), json!(manifest.dependencies.clone()));
    object.insert("license".into(), Value::String(manifest.license.clone()));
    object.insert("digest".into(), Value::String(digest(source.as_bytes())));
    Ok(Candidate {
        name: manifest.name.clone(),
        base_key: manifest.name.to_lowercase(),
        qualified_name,
        origin: "catalog".into(),
        scope: "catalog".into(),
        source: source_label,
        namespace: Some(manifest.namespace.clone()),
        description,
        tags,
        sandbox,
        effective: false,
        value: object,
    })
}

fn meta_example(metadata: &Value, args_schema: &Value) -> Value {
    metadata
        .get("example")
        .filter(|value| !value.is_null())
        .cloned()
        .unwrap_or_else(|| example_from_schema(args_schema))
}

fn local_sandbox(metadata: &Value) -> String {
    normalize_sandbox(metadata.get("sandbox").and_then(Value::as_str))
}

fn normalize_sandbox(value: Option<&str>) -> String {
    match value {
        Some(text) if text.eq_ignore_ascii_case("workspace-write") => "workspace-write".into(),
        _ => "read-only".into(),
    }
}

fn permissions_value(sandbox: &str) -> Value {
    json!({
        "sandbox": sandbox,
        "workspaceWrite": sandbox == "workspace-write",
    })
}

fn sanitize_tags(value: Option<&Value>) -> Vec<String> {
    let Some(items) = value.and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut tags = Vec::new();
    for item in items.iter().filter_map(Value::as_str) {
        let (tag, _) = safe_summary_limit(item, 64);
        if !tag.is_empty() && !tags.iter().any(|existing| existing == &tag) && tags.len() < 32 {
            tags.push(tag);
        }
    }
    tags
}

fn safe_summary(text: &str) -> (String, bool) {
    safe_summary_limit(text, MAX_SUMMARY_CHARS)
}

fn safe_summary_limit(text: &str, max: usize) -> (String, bool) {
    let mut output = String::new();
    let mut truncated = false;
    let mut pending_space = false;
    let mut count = 0_usize;
    for ch in text.chars() {
        if ch.is_control() || ch.is_whitespace() {
            pending_space = !output.is_empty();
            continue;
        }
        if pending_space {
            if count >= max {
                truncated = true;
                break;
            }
            output.push(' ');
            count += 1;
            pending_space = false;
        }
        if count >= max {
            truncated = true;
            break;
        }
        output.push(ch);
        count += 1;
    }
    (output, truncated)
}

fn mark_effective(candidates: &mut [Candidate]) {
    let mut seen = BTreeSet::new();
    for candidate in candidates {
        candidate.effective = seen.insert(candidate.base_key.clone());
    }
}

fn matches_filter(candidate: &Candidate, filter: &Filter) -> bool {
    if let Some(query) = filter.query.as_deref().filter(|text| !text.is_empty()) {
        let needle = query.to_lowercase();
        let haystack = format!(
            "{} {} {} {} {}",
            candidate.name,
            candidate.qualified_name,
            candidate.description,
            candidate.tags.join(" "),
            candidate.sandbox
        )
        .to_lowercase();
        if !haystack.contains(&needle) {
            return false;
        }
    }
    if let Some(tag) = &filter.tag
        && !candidate
            .tags
            .iter()
            .any(|item| item.eq_ignore_ascii_case(tag))
    {
        return false;
    }
    if let Some(origin) = &filter.origin
        && !matches_origin(candidate, origin)
    {
        return false;
    }
    if let Some(sandbox) = &filter.sandbox
        && !candidate.sandbox.eq_ignore_ascii_case(sandbox)
    {
        return false;
    }
    true
}

fn matches_origin(candidate: &Candidate, origin: &str) -> bool {
    let wanted = origin.to_lowercase();
    let qualified = candidate.qualified_name.to_lowercase();
    wanted == candidate.origin.to_lowercase()
        || wanted == candidate.scope.to_lowercase()
        || wanted == qualified
        || qualified.starts_with(&format!("{wanted}:"))
        || candidate
            .namespace
            .as_deref()
            .is_some_and(|namespace| namespace.eq_ignore_ascii_case(origin))
        || candidate
            .source
            .to_lowercase()
            .starts_with(&format!("{wanted}:"))
}

fn collision_values(entries: &[Candidate]) -> Vec<Value> {
    let mut groups: BTreeMap<&str, Vec<&Candidate>> = BTreeMap::new();
    for entry in entries {
        groups
            .entry(entry.base_key.as_str())
            .or_default()
            .push(entry);
    }
    groups
        .into_values()
        .filter(|group| group.len() > 1)
        .map(|group| {
            let qualified: Vec<Value> = group
                .iter()
                .map(|entry| Value::String(entry.qualified_name.clone()))
                .collect();
            let origins: Vec<Value> = group
                .iter()
                .map(|entry| Value::String(entry.origin.clone()))
                .collect();
            let details: Vec<Value> = group
                .iter()
                .map(|entry| {
                    json!({
                        "name": entry.name.as_str(),
                        "qualifiedName": entry.qualified_name.as_str(),
                        "origin": entry.origin.as_str(),
                        "scope": entry.scope.as_str(),
                        "effective": entry.effective,
                    })
                })
                .collect();
            json!({
                "name": group.first().map_or("", |entry| entry.name.as_str()),
                "qualifiedNames": qualified,
                "origins": origins,
                "count": group.len(),
                "entries": details,
            })
        })
        .collect()
}

/// Derive a deterministic, bounded example value from a declarative args schema.
#[must_use]
pub fn args_example(schema: &Value) -> Value {
    example_from_schema(schema)
}

fn example_from_schema(schema: &Value) -> Value {
    example_value(schema, 0)
}

fn example_value(schema: &Value, depth: usize) -> Value {
    if depth > 16 {
        return Value::Null;
    }
    let Some(object) = schema.as_object() else {
        return Value::Null;
    };
    for key in ["default", "example", "const"] {
        if let Some(value) = object.get(key) {
            return value.clone();
        }
    }
    for key in ["examples", "enum"] {
        if let Some(value) = object
            .get(key)
            .and_then(Value::as_array)
            .and_then(|values| values.first())
        {
            return value.clone();
        }
    }
    let kind = object
        .get("type")
        .and_then(|value| match value {
            Value::String(text) => Some(text.as_str()),
            Value::Array(values) => values
                .iter()
                .filter_map(Value::as_str)
                .find(|text| *text != "null"),
            _ => None,
        })
        .or_else(|| {
            if object.contains_key("properties") {
                Some("object")
            } else if object.contains_key("items") {
                Some("array")
            } else {
                None
            }
        });
    match kind {
        Some("object") => object
            .get("properties")
            .and_then(Value::as_object)
            .map_or_else(
                || json!({}),
                |properties| {
                    let mut result = Map::new();
                    for (key, value) in properties {
                        result.insert(key.clone(), example_value(value, depth + 1));
                    }
                    Value::Object(result)
                },
            ),
        Some("array") => object.get("items").map_or_else(
            || json!([]),
            |items| Value::Array(vec![example_value(items, depth + 1)]),
        ),
        Some("integer") => Value::Number(
            object
                .get("minimum")
                .and_then(Value::as_f64)
                .and_then(serde_json::Number::from_f64)
                .unwrap_or_else(|| serde_json::Number::from(0)),
        ),
        Some("number") => Value::Number(serde_json::Number::from(0)),
        Some("boolean") => Value::Bool(false),
        Some("string") => Value::String("string".into()),
        _ => Value::Null,
    }
}

//! Shared, network-free JSON Schema compilation for agent outputs and workflow arguments.
use serde_json::Value;
use std::sync::Arc;

#[derive(Debug)]
struct NoExternalSchemas;

fn validate_local_references(schema: &Value) -> Result<(), String> {
    let mut pending = vec![schema];
    while let Some(value) = pending.pop() {
        match value {
            Value::Object(object) => {
                for (key, value) in object {
                    if matches!(key.as_str(), "$ref" | "$dynamicRef" | "$recursiveRef")
                        && let Some(reference) = value.as_str()
                        && !reference.starts_with('#')
                    {
                        return Err("external schema retrieval is unavailable; use local fragment references".into());
                    }
                    match key.as_str() {
                        "properties" | "patternProperties" | "definitions" | "$defs"
                        | "dependentSchemas" | "dependencies" => {
                            if let Value::Object(schemas) = value {
                                pending.extend(schemas.values());
                            }
                        }
                        "allOf" | "anyOf" | "oneOf" | "prefixItems" => {
                            if let Value::Array(schemas) = value {
                                pending.extend(schemas);
                            }
                        }
                        "items"
                        | "additionalItems"
                        | "additionalProperties"
                        | "unevaluatedProperties"
                        | "unevaluatedItems"
                        | "contains"
                        | "propertyNames"
                        | "not"
                        | "if"
                        | "then"
                        | "else"
                        | "contentSchema" => pending.push(value),
                        _ => {}
                    }
                }
            }
            Value::Array(array) => pending.extend(array),
            _ => {}
        }
    }
    Ok(())
}
impl jsonschema::SchemaResolver for NoExternalSchemas {
    fn resolve(
        &self,
        _root: &Value,
        uri: &url::Url,
        _reference: &str,
    ) -> Result<Arc<Value>, jsonschema::SchemaResolverError> {
        Err(jsonschema::SchemaResolverError::msg(format!(
            "external schema retrieval is unavailable: {uri}"
        )))
    }
}

pub(crate) fn compile(schema: &Value) -> Result<jsonschema::JSONSchema, String> {
    validate_local_references(schema)?;
    jsonschema::JSONSchema::options()
        .with_resolver(NoExternalSchemas)
        .compile(schema)
        .map_err(|error| format!("invalid schema: {error}"))
}

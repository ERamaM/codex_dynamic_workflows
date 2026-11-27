//! Canonical content keys; presentation and stall timeout never change reuse.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::AgentSpec;

const HEX: &[u8; 16] = b"0123456789abcdef";

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct AgentKey(pub String);

fn canonical(value: &Value, hash: &mut Sha256) {
    match value {
        Value::Object(object) => {
            hash.update(b"{");
            let mut keys: Vec<_> = object.keys().collect();
            keys.sort_unstable();
            for key in keys {
                canonical(&Value::String(key.clone()), hash);
                canonical(&object[key], hash);
            }
            hash.update(b"}");
        }
        Value::Array(array) => {
            hash.update(b"[");
            for item in array {
                canonical(item, hash);
            }
            hash.update(b"]");
        }
        other => {
            let text = other.to_string();
            hash.update((text.len() as u64).to_le_bytes());
            hash.update(text.as_bytes());
        }
    }
}

#[must_use]
pub fn agent_key(spec: &AgentSpec, occurrence: u32) -> AgentKey {
    agent_key_with_repo(spec, occurrence, None)
}

#[must_use]
pub fn agent_key_with_repo(
    spec: &AgentSpec,
    occurrence: u32,
    repository_state: Option<&str>,
) -> AgentKey {
    agent_key_with_context(spec, occurrence, repository_state, None)
}

#[must_use]
pub fn agent_key_with_context(
    spec: &AgentSpec,
    occurrence: u32,
    repository_state: Option<&str>,
    session_turn: Option<&str>,
) -> AgentKey {
    let mut value = serde_json::json!({
        "prompt": spec.prompt,
        "schema": spec.schema,
        "model": spec.model,
        "effort": spec.effort,
        "sandbox": spec.sandbox,
        "isolation": spec.isolation,
        "occurrence": occurrence,
    });
    if let Some(resolved) = &spec.resolved_type {
        value["agent_type_digest"] = Value::String(resolved.digest.clone());
    }
    if let Some(state) = repository_state {
        value["repository_state"] = Value::String(state.into());
    }
    if let Some(turn) = session_turn {
        value["session_turn"] = Value::String(turn.into());
    }
    let mut hash = Sha256::new();
    canonical(&value, &mut hash);
    let mut encoded = String::with_capacity(64);
    for byte in hash.finalize() {
        encoded.push(char::from(HEX[usize::from(byte >> 4)]));
        encoded.push(char::from(HEX[usize::from(byte & 15)]));
    }
    AgentKey(encoded)
}

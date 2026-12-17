//! Selective provenance graph for M19-T2.
//!
//! A [`ProvenanceGraph`] records stable task identities and the proven
//! dependencies between them.  It is pure data: validation, invalidation and
//! fingerprinting never touch the filesystem, run processes or contact a
//! backend.  The JSON representation is `camelCase`, rejects unknown fields and
//! is validated while deserializing.

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use wf_core::{AgentKey, AgentSpec, HostRead, Isolation, SandboxMode};

/// Current serialized provenance graph version.
pub const PROVENANCE_VERSION: u32 = 1;
const MAX_TASKS: usize = 4096;
const MAX_TASK_ID_BYTES: usize = 256;
const MAX_PROMPT_BYTES: usize = 4 * 1024 * 1024;
const MAX_SCHEMA_BYTES: usize = 1024 * 1024;
const MAX_TEXT_BYTES: usize = 16 * 1024;
const MAX_STEERING: usize = 1024;
const MAX_STEERING_BYTES: usize = 64 * 1024;
const MAX_DEPENDENCIES: usize = 1024;
const MAX_READ_OCCURRENCE: u32 = 4096;
const MAX_READ_ENTRIES: usize = 4096;

const fn default_version() -> u32 {
    PROVENANCE_VERSION
}

fn digest_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    Sha256::digest(bytes)
        .iter()
        .flat_map(|byte| {
            [
                char::from(HEX[usize::from(byte >> 4)]),
                char::from(HEX[usize::from(byte & 0x0f)]),
            ]
        })
        .collect()
}

fn valid_digest(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn valid_task_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_TASK_ID_BYTES
        && value.trim() == value
        && !value.chars().any(char::is_control)
}

fn validate_text(name: &str, value: &str, max: usize) -> Result<(), String> {
    if value.len() > max {
        return Err(format!("{name} exceeds {max} bytes"));
    }
    Ok(())
}

fn validate_schema(schema: Option<&Value>) -> Result<(), String> {
    if let Some(schema) = schema {
        let encoded = serde_json::to_vec(schema)
            .map_err(|error| format!("invalid provenance schema: {error}"))?;
        if encoded.len() > MAX_SCHEMA_BYTES {
            return Err(format!("schema exceeds {MAX_SCHEMA_BYTES} bytes"));
        }
    }
    Ok(())
}

fn feed_canonical(value: &Value, out: &mut Vec<u8>) {
    match value {
        Value::Object(object) => {
            out.push(b'{');
            let mut keys: Vec<&String> = object.keys().collect();
            keys.sort_unstable();
            for key in keys {
                feed_canonical(&Value::String(key.clone()), out);
                feed_canonical(&object[key], out);
            }
            out.push(b'}');
        }
        Value::Array(items) => {
            out.push(b'[');
            for item in items {
                feed_canonical(item, out);
            }
            out.push(b']');
        }
        other => {
            let text = other.to_string();
            out.extend_from_slice(b"s:");
            out.extend_from_slice(&(text.len() as u64).to_le_bytes());
            out.extend_from_slice(text.as_bytes());
        }
    }
}

/// Validated fingerprint of a deterministic repository read.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProvenanceRead {
    /// SHA-256 of the canonical repository request.
    pub key: String,
    /// One-based occurrence of that request within the run.
    pub occurrence: u32,
    /// SHA-256 of the serialized read result.
    pub sha256: String,
}

impl ProvenanceRead {
    /// Validate a journal host read and retain only its fingerprint.
    /// # Errors
    /// Rejects reserved occurrences and malformed SHA-256 digests.
    pub fn from_host_read(read: &HostRead) -> Result<Self, String> {
        let fingerprint = Self {
            key: read.key.clone(),
            occurrence: read.occurrence,
            sha256: read.sha256.clone(),
        };
        fingerprint.validate()?;
        Ok(fingerprint)
    }

    /// # Errors
    /// Rejects invalid occurrences or non-SHA-256 keys and payload hashes.
    pub fn validate(&self) -> Result<(), String> {
        if self.occurrence == 0 || self.occurrence > MAX_READ_OCCURRENCE {
            return Err("provenance read occurrence is out of range".into());
        }
        if !valid_digest(&self.key) {
            return Err("provenance read key must be a SHA-256 digest".into());
        }
        if !valid_digest(&self.sha256) {
            return Err("provenance read sha256 must be a SHA-256 digest".into());
        }
        Ok(())
    }
}

/// Complete or partial read evidence for a node.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProvenanceReads {
    /// Individual validated repository read fingerprints.
    #[serde(default)]
    pub entries: Vec<ProvenanceRead>,
    /// Whether the node captured every observable read.
    #[serde(default)]
    pub complete: bool,
    /// Full reliable workspace fingerprint required when `complete` is true.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fingerprint: Option<String>,
}

impl ProvenanceReads {
    /// Build a complete read set with a full workspace fingerprint.
    /// # Errors
    /// Rejects malformed entries or fingerprints.
    pub fn complete(
        entries: Vec<ProvenanceRead>,
        fingerprint: impl Into<String>,
    ) -> Result<Self, String> {
        let reads = Self {
            entries,
            complete: true,
            fingerprint: Some(fingerprint.into()),
        };
        reads.validate()?;
        Ok(reads)
    }

    /// # Errors
    /// Rejects invalid read keys, duplicate occurrences and incomplete completeness claims.
    pub fn validate(&self) -> Result<(), String> {
        if self.entries.len() > MAX_READ_ENTRIES {
            return Err(format!(
                "provenance reads exceed {MAX_READ_ENTRIES} entries"
            ));
        }
        let mut seen = BTreeSet::new();
        for read in &self.entries {
            read.validate()?;
            if !seen.insert((read.key.as_str(), read.occurrence)) {
                return Err("duplicate provenance read fingerprint".into());
            }
        }
        match (&self.fingerprint, self.complete) {
            (Some(fingerprint), true) if valid_digest(fingerprint) => Ok(()),
            (Some(_), true) => Err("complete read fingerprint must be a SHA-256 digest".into()),
            (None, true) => Err("complete reads require a reliable fingerprint".into()),
            (Some(_), false) => Err("incomplete reads cannot claim a complete fingerprint".into()),
            (None, false) => Ok(()),
        }
    }
}

fn spec_type(spec: &AgentSpec) -> Option<&str> {
    spec.resolved_type
        .as_ref()
        .map_or(spec.agent_type.as_deref(), |resolved| {
            Some(resolved.digest.as_str())
        })
}

fn node_identity(node: &ProvenanceNode) -> Value {
    let mut read_map = Map::new();
    read_map.insert("complete".into(), Value::Bool(node.reads.complete));
    read_map.insert(
        "entries".into(),
        Value::Array(
            node.reads
                .entries
                .iter()
                .map(|read| {
                    json!({
                        "key": &read.key,
                        "occurrence": read.occurrence,
                        "sha256": &read.sha256,
                    })
                })
                .collect(),
        ),
    );
    read_map.insert(
        "fingerprint".into(),
        node.reads
            .fingerprint
            .clone()
            .map_or(Value::Null, Value::String),
    );
    let mut map = Map::new();
    map.insert("taskId".into(), Value::String(node.task_id.clone()));
    map.insert("prompt".into(), Value::String(node.prompt.clone()));
    map.insert("agentType".into(), json!(&node.agent_type));
    map.insert("model".into(), json!(&node.model));
    map.insert("effort".into(), json!(&node.effort));
    map.insert("sandbox".into(), json!(&node.sandbox));
    map.insert("isolation".into(), json!(&node.isolation));
    map.insert("steering".into(), json!(&node.steering));
    map.insert(
        "schema".into(),
        node.schema.as_ref().map_or(
            Value::Null,
            |schema| json!({"present": true, "value": schema}),
        ),
    );
    map.insert("reads".into(), Value::Object(read_map));
    map.insert("dependencies".into(), json!(&node.dependencies));
    map.insert("agentKey".into(), json!(&node.agent_key));
    map.insert("externalEffect".into(), Value::Bool(node.external_effect));
    Value::Object(map)
}

/// Identity and evidence for one stable task node.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProvenanceNode {
    /// Stable task identifier used as the graph key.
    pub task_id: String,
    /// Prompt text; part of the node identity.
    pub prompt: String,
    /// Effective agent type (resolved digest when available).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_type: Option<String>,
    /// Model override, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Reasoning effort override, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    /// Sandbox mode.
    pub sandbox: SandboxMode,
    /// Isolation mode, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub isolation: Option<Isolation>,
    /// Ordered steering messages applied to the agent.
    #[serde(default)]
    pub steering: Vec<String>,
    /// JSON schema supplied to the agent, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema: Option<Value>,
    /// Validated read evidence and completeness.
    #[serde(default)]
    pub reads: ProvenanceReads,
    /// Stable task ids this node depends on.
    #[serde(default)]
    pub dependencies: Vec<String>,
    /// Optional binding to the scheduler's content key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_key: Option<AgentKey>,
    /// True when the outcome may include an external side effect; such nodes are never reused.
    #[serde(default)]
    pub external_effect: bool,
}

impl ProvenanceNode {
    /// Create a minimal node; callers add reads, dependencies and other fields with the builders.
    #[must_use]
    pub fn new(
        task_id: impl Into<String>,
        prompt: impl Into<String>,
        sandbox: SandboxMode,
    ) -> Self {
        Self {
            task_id: task_id.into(),
            prompt: prompt.into(),
            agent_type: None,
            model: None,
            effort: None,
            sandbox,
            isolation: None,
            steering: Vec::new(),
            schema: None,
            reads: ProvenanceReads::default(),
            dependencies: Vec::new(),
            agent_key: None,
            external_effect: false,
        }
    }

    /// Build the identity fields from a scheduler spec.
    #[must_use]
    pub fn from_spec(task_id: impl Into<String>, spec: &AgentSpec) -> Self {
        Self {
            task_id: task_id.into(),
            prompt: spec.prompt.clone(),
            agent_type: spec_type(spec).map(str::to_owned),
            model: spec.model.clone(),
            effort: spec.effort.clone(),
            sandbox: spec.sandbox,
            isolation: spec.isolation,
            steering: Vec::new(),
            schema: spec.schema.clone(),
            reads: ProvenanceReads::default(),
            dependencies: Vec::new(),
            agent_key: None,
            external_effect: false,
        }
    }

    #[must_use]
    pub fn with_agent_key(mut self, key: AgentKey) -> Self {
        self.agent_key = Some(key);
        self
    }

    #[must_use]
    pub fn with_agent_type(mut self, agent_type: impl Into<String>) -> Self {
        self.agent_type = Some(agent_type.into());
        self
    }

    #[must_use]
    pub fn with_model(mut self, model: impl Into<String>) -> Self {
        self.model = Some(model.into());
        self
    }

    #[must_use]
    pub fn with_effort(mut self, effort: impl Into<String>) -> Self {
        self.effort = Some(effort.into());
        self
    }

    #[must_use]
    pub fn with_isolation(mut self, isolation: Isolation) -> Self {
        self.isolation = Some(isolation);
        self
    }

    #[must_use]
    pub fn with_steering(mut self, steering: Vec<String>) -> Self {
        self.steering = steering;
        self
    }

    #[must_use]
    pub fn with_schema(mut self, schema: Value) -> Self {
        self.schema = Some(schema);
        self
    }

    #[must_use]
    pub fn with_reads(mut self, reads: ProvenanceReads) -> Self {
        self.reads = reads;
        self
    }

    #[must_use]
    pub fn with_dependencies(mut self, dependencies: Vec<String>) -> Self {
        self.dependencies = dependencies;
        self
    }

    #[must_use]
    pub fn with_external_effect(mut self, external_effect: bool) -> Self {
        self.external_effect = external_effect;
        self
    }

    /// Hash every identity field (including evidence) deterministically.
    #[must_use]
    pub fn identity_digest(&self) -> String {
        let mut encoded = Vec::new();
        feed_canonical(&node_identity(self), &mut encoded);
        digest_hex(&encoded)
    }

    /// Whether this node is the same task with the same inputs as the scheduler request.
    #[must_use]
    pub fn matches_agent(&self, key: &AgentKey, spec: &AgentSpec) -> bool {
        if let Some(bound) = &self.agent_key
            && bound != key
        {
            return false;
        }
        self.prompt == spec.prompt
            && self.agent_type.as_deref() == spec_type(spec)
            && self.model == spec.model
            && self.effort == spec.effort
            && self.sandbox == spec.sandbox
            && self.isolation == spec.isolation
            && self.schema == spec.schema
    }

    /// # Errors
    /// Rejects malformed task ids, oversized inputs, invalid reads and duplicate dependencies.
    pub fn validate(&self) -> Result<(), String> {
        if !valid_task_id(&self.task_id) {
            return Err("invalid provenance task id".into());
        }
        validate_text("prompt", &self.prompt, MAX_PROMPT_BYTES)?;
        for (name, value) in [
            ("agent_type", self.agent_type.as_deref()),
            ("model", self.model.as_deref()),
            ("effort", self.effort.as_deref()),
        ] {
            if let Some(value) = value {
                validate_text(name, value, MAX_TEXT_BYTES)?;
            }
        }
        validate_schema(self.schema.as_ref())?;
        if self.steering.len() > MAX_STEERING {
            return Err(format!("steering exceeds {MAX_STEERING} messages"));
        }
        for message in &self.steering {
            validate_text("steering message", message, MAX_STEERING_BYTES)?;
        }
        self.reads.validate()?;
        if self.dependencies.len() > MAX_DEPENDENCIES {
            return Err(format!(
                "provenance dependencies exceed {MAX_DEPENDENCIES} entries"
            ));
        }
        let mut seen = BTreeSet::new();
        for dependency in &self.dependencies {
            if !valid_task_id(dependency) {
                return Err("invalid provenance dependency id".into());
            }
            if dependency.as_str() == self.task_id.as_str() {
                return Err("provenance task cannot depend on itself".into());
            }
            if !seen.insert(dependency.as_str()) {
                return Err("duplicate provenance dependency".into());
            }
        }
        if let Some(key) = &self.agent_key
            && !valid_digest(&key.0)
        {
            return Err("provenance agent key must be a SHA-256 digest".into());
        }
        Ok(())
    }
}

/// Serializable provenance graph. Deserialization validates all nodes, keys,
/// reads, references and acyclicity before returning the value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProvenanceGraph {
    version: u32,
    nodes: BTreeMap<String, ProvenanceNode>,
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    invalidated: BTreeSet<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct GraphWire {
    #[serde(default = "default_version")]
    version: u32,
    #[serde(default)]
    nodes: BTreeMap<String, ProvenanceNode>,
    #[serde(default)]
    invalidated: BTreeSet<String>,
}

impl<'de> Deserialize<'de> for ProvenanceGraph {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let wire = GraphWire::deserialize(deserializer)?;
        let graph = Self {
            version: wire.version,
            nodes: wire.nodes,
            invalidated: wire.invalidated,
        };
        graph
            .validate()
            .map_err(<D::Error as serde::de::Error>::custom)?;
        Ok(graph)
    }
}

impl Default for ProvenanceGraph {
    fn default() -> Self {
        Self::new()
    }
}

impl ProvenanceGraph {
    /// Create an empty versioned graph.
    #[must_use]
    pub fn new() -> Self {
        Self {
            version: PROVENANCE_VERSION,
            nodes: BTreeMap::new(),
            invalidated: BTreeSet::new(),
        }
    }

    /// Parse and validate a graph from JSON.
    /// # Errors
    /// Rejects malformed JSON, unknown fields and invalid graph evidence.
    pub fn from_json(text: &str) -> Result<Self, String> {
        serde_json::from_str(text).map_err(|error| error.to_string())
    }

    /// Validate and serialize the graph as JSON.
    /// # Errors
    /// Rejects an invalid graph or serialization failure.
    pub fn to_json(&self) -> Result<String, String> {
        self.validate()?;
        serde_json::to_string(self).map_err(|error| error.to_string())
    }

    #[must_use]
    pub const fn version(&self) -> u32 {
        self.version
    }

    #[must_use]
    pub fn nodes(&self) -> &BTreeMap<String, ProvenanceNode> {
        &self.nodes
    }

    #[must_use]
    pub fn node(&self, task_id: &str) -> Option<&ProvenanceNode> {
        self.nodes.get(task_id)
    }

    #[must_use]
    pub fn invalidated_tasks(&self) -> &BTreeSet<String> {
        &self.invalidated
    }

    /// Insert a new node. Dependency existence and cycles are checked by [`Self::validate`].
    /// # Errors
    /// Rejects duplicate ids, invalid node fields and excessive graph size.
    pub fn insert(&mut self, node: ProvenanceNode) -> Result<(), String> {
        node.validate()?;
        if self.nodes.contains_key(&node.task_id) {
            return Err(format!("duplicate provenance task: {}", node.task_id));
        }
        if self.nodes.len() >= MAX_TASKS {
            return Err(format!("provenance graph exceeds {MAX_TASKS} nodes"));
        }
        self.nodes.insert(node.task_id.clone(), node);
        Ok(())
    }

    /// Replace a node and invalidate it plus all descendants when its identity changed.
    /// # Errors
    /// Rejects invalid node fields.
    pub fn update_node(&mut self, node: ProvenanceNode) -> Result<Vec<String>, String> {
        node.validate()?;
        let task_id = node.task_id.clone();
        match self.nodes.get(&task_id) {
            Some(existing) if existing == &node => Ok(Vec::new()),
            Some(_) => {
                self.nodes.insert(task_id.clone(), node);
                self.invalidate_task(&task_id)
            }
            None => {
                if self.nodes.len() >= MAX_TASKS {
                    return Err(format!("provenance graph exceeds {MAX_TASKS} nodes"));
                }
                self.nodes.insert(task_id, node);
                Ok(Vec::new())
            }
        }
    }

    /// Mark a task and every transitive dependent as invalidated.
    /// # Errors
    /// Rejects unknown task ids.
    pub fn invalidate_task(&mut self, task_id: &str) -> Result<Vec<String>, String> {
        if !self.nodes.contains_key(task_id) {
            return Err(format!("unknown provenance task: {task_id}"));
        }
        let mut affected = BTreeSet::new();
        let mut queue = VecDeque::from([task_id.to_owned()]);
        while let Some(current) = queue.pop_front() {
            if !affected.insert(current.clone()) {
                continue;
            }
            for (candidate, node) in &self.nodes {
                if node.dependencies.contains(&current) && !affected.contains(candidate) {
                    queue.push_back(candidate.clone());
                }
            }
        }
        self.invalidated.extend(affected.iter().cloned());
        Ok(affected.into_iter().collect())
    }

    /// Validate node fields, dependency references, acyclicity and invalidation state.
    /// # Errors
    /// Reports the first invalid node, reference, cycle or stale invalidation marker.
    pub fn validate(&self) -> Result<(), String> {
        if self.version != PROVENANCE_VERSION {
            return Err(format!(
                "unsupported provenance graph version: {}",
                self.version
            ));
        }
        if self.nodes.len() > MAX_TASKS {
            return Err(format!("provenance graph exceeds {MAX_TASKS} nodes"));
        }
        for task_id in &self.invalidated {
            if !self.nodes.contains_key(task_id) {
                return Err(format!("invalidated provenance task is unknown: {task_id}"));
            }
        }
        for (task_id, node) in &self.nodes {
            if task_id.as_str() != node.task_id.as_str() {
                return Err("provenance node key does not match task id".into());
            }
            node.validate()?;
            for dependency in &node.dependencies {
                if !self.nodes.contains_key(dependency) {
                    return Err(format!("unknown provenance dependency: {dependency}"));
                }
            }
        }
        self.validate_acyclic()
    }

    fn validate_acyclic(&self) -> Result<(), String> {
        let mut indegree: BTreeMap<&str, usize> = self
            .nodes
            .values()
            .map(|node| (node.task_id.as_str(), node.dependencies.len()))
            .collect();
        let mut dependents: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for node in self.nodes.values() {
            for dependency in &node.dependencies {
                dependents
                    .entry(dependency.as_str())
                    .or_default()
                    .push(node.task_id.as_str());
            }
        }
        let mut ready: VecDeque<&str> = indegree
            .iter()
            .filter(|(_, count)| **count == 0)
            .map(|(task_id, _)| *task_id)
            .collect();
        let mut processed = 0;
        while let Some(task_id) = ready.pop_front() {
            processed += 1;
            if let Some(list) = dependents.get(task_id) {
                for &dependent in list {
                    if let Some(count) = indegree.get_mut(dependent) {
                        *count -= 1;
                        if *count == 0 {
                            ready.push_back(dependent);
                        }
                    }
                }
            }
        }
        if processed != self.nodes.len() {
            return Err("provenance dependency cycle".into());
        }
        Ok(())
    }

    /// Check that a task and all its transitive dependencies are valid and acyclic.
    #[must_use]
    pub fn is_valid(&self, task_id: &str) -> bool {
        if !self.nodes.contains_key(task_id) {
            return false;
        }
        let mut state: BTreeMap<&str, u8> = BTreeMap::new();
        let mut stack: Vec<(&str, bool)> = vec![(task_id, false)];
        while let Some((current, exiting)) = stack.pop() {
            if exiting {
                state.insert(current, 2);
                continue;
            }
            match state.get(current).copied() {
                Some(2) => continue,
                Some(_) => return false,
                None => {}
            }
            let Some(node) = self.nodes.get(current) else {
                return false;
            };
            if self.invalidated.contains(current) {
                return false;
            }
            state.insert(current, 1);
            stack.push((current, true));
            for dependency in &node.dependencies {
                if !self.nodes.contains_key(dependency) {
                    return false;
                }
                stack.push((dependency.as_str(), false));
            }
        }
        true
    }

    /// Whether the node is a valid, effect-free proof with a complete read fingerprint.
    #[must_use]
    pub fn reusable(&self, task_id: &str) -> bool {
        let Some(node) = self.nodes.get(task_id) else {
            return false;
        };
        !node.external_effect
            && node.reads.complete
            && node.reads.fingerprint.is_some()
            && self.is_valid(task_id)
    }

    /// Look up the node bound to a scheduler key, or a unique unbound node with the same spec.
    #[must_use]
    pub fn node_for_agent(&self, key: &AgentKey, spec: &AgentSpec) -> Option<&ProvenanceNode> {
        let mut bound = self
            .nodes
            .values()
            .filter(|node| node.agent_key.as_ref() == Some(key));
        if let Some(node) = bound.next() {
            if bound.next().is_some() || !node.matches_agent(key, spec) {
                return None;
            }
            return Some(node);
        }
        if let Some(label) = spec.label.as_deref()
            && let Some(node) = self.nodes.get(label)
            && node.agent_key.is_none()
            && node.matches_agent(key, spec)
        {
            return Some(node);
        }
        let mut matches = self
            .nodes
            .values()
            .filter(|node| node.agent_key.is_none() && node.matches_agent(key, spec));
        let first = matches.next()?;
        if matches.next().is_some() {
            None
        } else {
            Some(first)
        }
    }
}

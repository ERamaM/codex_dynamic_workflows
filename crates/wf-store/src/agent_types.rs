//! Scoped role discovery and immutable per-run source snapshots.
use crate::workflows::{refuse_links, validate_name};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fmt::Write as _;
use std::{
    collections::BTreeMap,
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use wf_core::{AgentTypeDef, AgentTypeRegistry, SourceIdentity};

const MAX_BYTES: usize = 256 * 1024;
const MAX_SNAPSHOT_BYTES: usize = 7 * MAX_BYTES;
type Builtins = &'static [(&'static str, &'static str)];

#[derive(Serialize, Deserialize)]
struct Snapshot {
    origin: String,
    toml: String,
}

#[derive(Debug)]
pub struct AgentTypes {
    root: PathBuf,
    cwd: PathBuf,
    builtins: Builtins,
    run: Option<PathBuf>,
    persist_snapshots: bool,
    expected: BTreeMap<String, SourceIdentity>,
    cache: Mutex<BTreeMap<String, AgentTypeSlot>>,
}
type AgentTypeSlot = Arc<Mutex<Option<AgentTypeDef>>>;

impl AgentTypes {
    #[must_use]
    pub fn new(root: PathBuf, cwd: PathBuf, builtins: Builtins) -> Self {
        Self {
            root,
            cwd,
            builtins,
            run: None,
            persist_snapshots: true,
            expected: BTreeMap::new(),
            cache: Mutex::new(BTreeMap::new()),
        }
    }
    #[must_use]
    pub fn with_run(mut self, run: PathBuf) -> Self {
        self.run = Some(run);
        self
    }
    /// Read existing run snapshots during preview, without creating new copies.
    #[must_use]
    pub fn preview_snapshots(mut self, run: PathBuf) -> Self {
        self.run = Some(run);
        self.persist_snapshots = false;
        self
    }

    #[must_use]
    pub fn with_expectations(mut self, expected: BTreeMap<String, SourceIdentity>) -> Self {
        self.expected = expected
            .into_iter()
            .map(|(name, identity)| (name.to_lowercase(), identity))
            .collect();
        self
    }

    fn verify(&self, definition: AgentTypeDef) -> Result<AgentTypeDef, String> {
        if let Some(expected) = self.expected.get(&definition.name) {
            expected.verify(&definition.source, &definition.digest)?;
        }
        Ok(definition)
    }

    fn local(&self, name: &str) -> Result<(String, String), String> {
        refuse_links(&self.cwd).map_err(|e| e.to_string())?;
        let cwd = self.cwd.canonicalize().map_err(|e| e.to_string())?;
        let boundary = cwd
            .ancestors()
            .find(|dir| dir.join(".git").exists())
            .unwrap_or(&cwd);
        for ancestor in cwd.ancestors() {
            if let Some(path) = candidate(&ancestor.join(".codex-wf/agents"), name)? {
                return Ok((read(&path)?, format!("project: {}", path.display())));
            }
            if ancestor == boundary {
                break;
            }
        }
        if let Some(path) = candidate(&self.root.join("agents"), name)? {
            return Ok((read(&path)?, format!("personal: {}", path.display())));
        }
        self.builtins
            .iter()
            .find(|(key, _)| key.to_lowercase() == name)
            .map(|(_, text)| ((*text).into(), "builtin".into()))
            .ok_or_else(|| format!("unknown agent type: {name}"))
    }
    fn load(&self, name: &str) -> Result<AgentTypeDef, String> {
        if let Some(run) = &self.run {
            let dir = run.join("agent-types");
            let snapshot = dir.join(format!("{name}.snapshot.json"));
            if exists(&snapshot)? {
                let saved: Snapshot =
                    serde_json::from_str(&read_bounded(&snapshot, MAX_SNAPSHOT_BYTES)?)
                        .map_err(|e| e.to_string())?;
                return self.verify(parse(name, &saved.toml, saved.origin)?);
            }
            let legacy = dir.join(format!("{name}.toml"));
            if exists(&legacy)? {
                return self.verify(parse(
                    name,
                    &read(&legacy)?,
                    read(&legacy.with_extension("origin"))?,
                )?);
            }
            let (text, source) = self.local(name)?;
            let definition = self.verify(parse(name, &text, source.clone())?)?;
            if !self.persist_snapshots {
                return Ok(definition);
            }
            let mut builder = fs::DirBuilder::new();
            builder.recursive(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                builder.mode(0o700);
            }
            builder.create(dir).map_err(|e| e.to_string())?;
            let bytes = serde_json::to_vec(&Snapshot {
                origin: source,
                toml: text,
            })
            .map_err(|e| e.to_string())?;
            persist(&snapshot, &bytes)?;
            Ok(definition)
        } else {
            let (text, source) = self.local(name)?;
            self.verify(parse(name, &text, source)?)
        }
    }
}

fn exists(path: &Path) -> Result<bool, String> {
    refuse_links(path).map_err(|e| e.to_string())?;
    path.try_exists().map_err(|e| e.to_string())
}
impl AgentTypes {
    fn resolve_cached(
        &self,
        name: &str,
        load: impl FnOnce(&str) -> Result<AgentTypeDef, String>,
    ) -> Result<AgentTypeDef, String> {
        validate_name(name).map_err(|e| e.to_string())?;
        let name = name.to_lowercase();
        let slot = self
            .cache
            .lock()
            .map_err(|_| "agent type cache lock poisoned")?
            .entry(name.clone())
            .or_default()
            .clone();
        let mut slot = slot.lock().map_err(|_| "agent type cache slot poisoned")?;
        if let Some(definition) = &*slot {
            return Ok(definition.clone());
        }
        let definition = load(&name)?;
        *slot = Some(definition.clone());
        Ok(definition)
    }
}

impl AgentTypeRegistry for AgentTypes {
    fn resolve(&self, name: &str) -> Result<AgentTypeDef, String> {
        self.resolve_cached(name, |name| self.load(name))
    }
}

fn candidate(dir: &Path, name: &str) -> Result<Option<PathBuf>, String> {
    refuse_links(dir).map_err(|e| e.to_string())?;
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.to_string()),
    };
    let mut found = None;
    for entry in entries {
        let entry = entry.map_err(|e| e.to_string())?;
        let path = entry.path();
        if path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("toml"))
            && path
                .file_stem()
                .and_then(|s| s.to_str())
                .is_some_and(|s| s.to_lowercase() == name)
        {
            refuse_links(&path).map_err(|e| e.to_string())?;
            if !entry.file_type().map_err(|e| e.to_string())?.is_file() {
                return Err("agent type must be a regular file".into());
            }
            if found.is_some() {
                return Err(format!("ambiguous agent type: {name}"));
            }
            found = Some(path);
        }
    }
    Ok(found)
}
fn read(path: &Path) -> Result<String, String> {
    read_bounded(path, MAX_BYTES)
}

fn read_bounded(path: &Path, max: usize) -> Result<String, String> {
    refuse_links(path).map_err(|e| e.to_string())?;
    if !path.is_file() {
        return Err(format!(
            "agent type must be a regular file: {}",
            path.display()
        ));
    }
    let file = fs::File::open(path).map_err(|e| e.to_string())?;
    let mut bytes = vec![];
    file.take((max + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > max {
        return Err(format!("agent type file exceeds {} KiB", max / 1024));
    }
    String::from_utf8(bytes).map_err(|e| e.to_string())
}
fn persist(path: &Path, bytes: &[u8]) -> Result<(), String> {
    refuse_links(path).map_err(|e| e.to_string())?;
    let mut temp = tempfile::NamedTempFile::new_in(path.parent().ok_or("snapshot parent missing")?)
        .map_err(|e| e.to_string())?;
    temp.write_all(bytes).map_err(|e| e.to_string())?;
    temp.as_file().sync_all().map_err(|e| e.to_string())?;
    temp.persist_noclobber(path).map_err(|e| e.to_string())?;
    Ok(())
}
fn parse(name: &str, text: &str, source: String) -> Result<AgentTypeDef, String> {
    if text.len() > MAX_BYTES {
        return Err("agent type exceeds 256 KiB".into());
    }
    let doc = text
        .parse::<toml_edit::DocumentMut>()
        .map_err(|e| e.to_string())?;
    for (key, _) in doc.iter() {
        if !matches!(
            key,
            "description" | "instructions" | "model" | "effort" | "sandbox"
        ) {
            return Err(format!("unknown agent type field: {key}"));
        }
    }
    let string = |key: &str| -> Result<Option<String>, String> {
        doc.get(key)
            .map(|value| {
                value
                    .as_str()
                    .map(str::to_owned)
                    .ok_or_else(|| format!("agent type {key} must be a string"))
            })
            .transpose()
    };
    let sandbox = string("sandbox")?
        .map(|s| serde_json::from_value(serde_json::Value::String(s)).map_err(|e| e.to_string()))
        .transpose()?;
    Ok(AgentTypeDef {
        name: name.into(),
        description: string("description")?.ok_or("agent type description missing")?,
        instructions: string("instructions")?.ok_or("agent type instructions missing")?,
        model: string("model")?,
        effort: string("effort")?,
        sandbox,
        source,
        digest: Sha256::digest(text.as_bytes()).iter().fold(
            String::with_capacity(64),
            |mut output, byte| {
                let _ = write!(output, "{byte:02x}");
                output
            },
        ),
    })
}

#[cfg(test)]
mod concurrent_cache_tests {
    use super::*;
    use std::{sync::mpsc, thread, time::Duration};

    #[test]
    fn agent_types_do_not_hold_global_cache_mutex_across_io() {
        let resolver = AgentTypes::new(PathBuf::new(), PathBuf::new(), &[]);
        thread::scope(|scope| {
            let (entered, in_load) = mpsc::channel();
            let (release, waiting) = mpsc::channel();
            let blocked = &resolver;
            let first = scope.spawn(move || {
                blocked.resolve_cached("first", |_| {
                    entered.send(()).unwrap();
                    waiting.recv().unwrap();
                    Err("blocked fixture released".into())
                })
            });
            in_load.recv_timeout(Duration::from_secs(2)).unwrap();
            let (done, available) = mpsc::channel();
            let second = &resolver;
            scope.spawn(move || {
                let result =
                    second.resolve_cached("second", |_| Err("other fixture loaded".into()));
                done.send(result.unwrap_err()).unwrap();
            });
            let result = available.recv_timeout(Duration::from_secs(2));
            release.send(()).unwrap();
            assert_eq!(result.unwrap(), "other fixture loaded");
            assert_eq!(
                first.join().unwrap().unwrap_err(),
                "blocked fixture released"
            );
        });
    }
}

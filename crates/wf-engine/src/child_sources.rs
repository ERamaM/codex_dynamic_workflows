//! Child source selection and content-addressed, per-reference resume snapshots.
use crate::{LoadedChild, WorkflowIdentity, WorkflowRef, WorkflowSource, parse_script_with_hint};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fmt::Write as _,
    fs,
    io::{Read, Write},
    path::{Component, Path, PathBuf},
    sync::{Arc, Mutex},
};
use wf_core::SourceIdentity;

const MAX_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ChildRecord {
    pub reference: Option<WorkflowRef>,
    pub name: String,
    pub source: String,
    pub digest: String,
}

#[derive(Debug)]
pub struct StoredWorkflows {
    root: PathBuf,
    cwd: PathBuf,
    run: Option<PathBuf>,
    persist_snapshots: bool,
    expected: Vec<(WorkflowRef, SourceIdentity)>,
    cache: Mutex<BTreeMap<String, ChildSlot>>,
    manifest: Mutex<()>,
}
type ChildSlot = Arc<Mutex<Option<LoadedChild>>>;

impl StoredWorkflows {
    #[must_use]
    pub fn new(root: PathBuf, cwd: PathBuf) -> Self {
        Self {
            root,
            cwd,
            run: None,
            persist_snapshots: true,
            expected: Vec::new(),
            cache: Mutex::new(BTreeMap::new()),
            manifest: Mutex::new(()),
        }
    }
    #[must_use]
    pub fn with_run(mut self, run: PathBuf) -> Self {
        self.run = Some(run);
        self
    }
    #[must_use]
    pub fn preview_snapshots(mut self, run: PathBuf) -> Self {
        self.run = Some(run);
        self.persist_snapshots = false;
        self
    }

    #[must_use]
    pub fn with_expectations(mut self, expected: Vec<(WorkflowRef, SourceIdentity)>) -> Self {
        self.expected = expected
            .into_iter()
            .map(|(reference, identity)| {
                (self.normalized(&reference).unwrap_or(reference), identity)
            })
            .collect();
        self
    }

    fn normalized(&self, reference: &WorkflowRef) -> Result<WorkflowRef, String> {
        match reference {
            WorkflowRef::Name(name) => Ok(WorkflowRef::Name(name.to_lowercase())),
            WorkflowRef::Path(path) => {
                let path = Path::new(path);
                let relative = if path.is_absolute() {
                    path.strip_prefix(&self.cwd)
                        .map_err(|_| "child scriptPath must remain inside cwd")?
                } else {
                    path
                };
                let mut parts = Vec::new();
                for component in relative.components() {
                    match component {
                        Component::Normal(part) => {
                            let part = part.to_str().ok_or("child scriptPath must be UTF-8")?;
                            if part.contains([':', '\\']) {
                                return Err("child scriptPath must use portable components".into());
                            }
                            parts.push(part);
                        }
                        Component::CurDir => {}
                        Component::ParentDir => {
                            // Inspect the original spelling before dropping path components.
                            wf_store::refuse_links(&self.cwd.join(path))
                                .map_err(|e| e.to_string())?;
                            parts
                                .pop()
                                .ok_or("child scriptPath must remain inside cwd")?;
                        }
                        _ => return Err("child scriptPath must remain inside cwd".into()),
                    }
                }
                if parts.is_empty() {
                    return Err("child scriptPath must name a file".into());
                }
                Ok(WorkflowRef::Path(parts.join("/")))
            }
        }
    }

    fn verify(&self, reference: &WorkflowRef, origin: &str, digest: &str) -> Result<(), String> {
        for (_, expected) in self.expected.iter().filter(|(key, _)| key == reference) {
            expected.verify(origin, digest)?;
        }
        Ok(())
    }
    fn current(&self, reference: &WorkflowRef) -> Result<(String, String), String> {
        let (path, source) = match reference {
            WorkflowRef::Name(name) => {
                let saved = wf_store::Workflows::new(self.root.clone())
                    .find(&self.cwd)
                    .map_err(|e| e.to_string())?
                    .into_iter()
                    .find(|saved| saved.name.to_lowercase() == *name)
                    .ok_or_else(|| format!("saved child workflow not found: {name}"))?;
                return Ok((
                    saved.source.read_text().map_err(|e| e.to_string())?,
                    saved.origin(),
                ));
            }
            WorkflowRef::Path(path) => {
                let cwd = self.cwd.canonicalize().map_err(|e| e.to_string())?;
                let requested = self.cwd.join(path);
                wf_store::refuse_links(&requested).map_err(|e| e.to_string())?;
                let path = requested.canonicalize().map_err(|e| e.to_string())?;
                if !path.starts_with(cwd) {
                    return Err("child scriptPath must remain inside cwd".into());
                }
                let source = format!("scriptPath: {}", path.display());
                (path, source)
            }
        };
        Ok((read(&path)?, source))
    }
    fn load_inner(&self, reference: &WorkflowRef) -> Result<LoadedChild, String> {
        let mut records = {
            let _manifest = self
                .manifest
                .lock()
                .map_err(|_| "child manifest lock poisoned")?;
            self.run
                .as_ref()
                .map(|run| child_records(run))
                .transpose()?
                .unwrap_or_default()
        };
        for record in &mut records {
            if let Some(old) = &record.reference {
                record.reference = Some(self.normalized(old)?);
            }
        }
        let mut matches = records
            .iter()
            .filter(|record| record.reference.as_ref() == Some(reference));
        if let Some(record) = matches.next() {
            if matches.any(|other| other.source != record.source || other.digest != record.digest) {
                return Err("conflicting child snapshots for the same reference".into());
            }
            let run = self.run.as_ref().ok_or("snapshot run missing")?;
            if record.digest.len() != 64 || !record.digest.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err("invalid child snapshot digest".into());
            }
            let text = read(&run.join("workflows").join(format!("{}.js", record.digest)))?;
            if digest(&text) != record.digest {
                return Err("child snapshot digest mismatch".into());
            }
            self.verify(reference, &record.source, &record.digest)?;
            return Ok(LoadedChild {
                parsed: parse_child(&text, &record.source)?,
                source: record.source.clone(),
                digest: record.digest.clone(),
            });
        }
        let (text, source) = self.current(reference)?;
        let parsed = parse_child(&text, &source)?;
        let digest = digest(&text);
        self.verify(reference, &source, &digest)?;
        let loaded = LoadedChild {
            parsed,
            digest,
            source,
        };
        if let Some(run) = &self.run
            && self.persist_snapshots
        {
            self.record_snapshot(run, reference, &text, &loaded)?;
        }
        Ok(loaded)
    }

    fn record_snapshot(
        &self,
        run: &Path,
        reference: &WorkflowRef,
        text: &str,
        loaded: &LoadedChild,
    ) -> Result<(), String> {
        let _manifest = self
            .manifest
            .lock()
            .map_err(|_| "child manifest lock poisoned")?;
        let mut records = child_records(run)?;
        let dir = run.join("workflows");
        wf_store::refuse_links(&dir).map_err(|e| e.to_string())?;
        fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let path = dir.join(format!("{}.js", loaded.digest));
        wf_store::refuse_links(&path).map_err(|e| e.to_string())?;
        if path.exists() {
            if read(&path)? != text {
                return Err("child snapshot content mismatch".into());
            }
        } else {
            persist(&path, text.as_bytes(), false)?;
        }
        records.push(ChildRecord {
            reference: Some(reference.clone()),
            name: loaded.parsed.meta.name.clone(),
            source: loaded.source.clone(),
            digest: loaded.digest.clone(),
        });
        persist(
            &dir.join("manifest.json"),
            &serde_json::to_vec_pretty(&records).map_err(|e| e.to_string())?,
            true,
        )
    }

    fn load_cached(
        &self,
        reference: &WorkflowRef,
        load: impl FnOnce(&WorkflowRef) -> Result<LoadedChild, String>,
    ) -> Result<LoadedChild, String> {
        let reference = self.normalized(reference)?;
        let key = serde_json::to_string(&reference).map_err(|e| e.to_string())?;
        let slot = self
            .cache
            .lock()
            .map_err(|_| "child source cache poisoned")?
            .entry(key)
            .or_default()
            .clone();
        let mut slot = slot
            .lock()
            .map_err(|_| "child source cache slot poisoned")?;
        if let Some(loaded) = &*slot {
            return Ok(loaded.clone());
        }
        let loaded = load(&reference)?;
        *slot = Some(loaded.clone());
        Ok(loaded)
    }
}

impl WorkflowSource for StoredWorkflows {
    fn load(&self, reference: &WorkflowRef) -> Result<LoadedChild, String> {
        self.load_cached(reference, |reference| self.load_inner(reference))
    }
}
/// # Errors
/// Reports corrupt, linked or unreadable manifests. Missing manifests mean no children.
pub fn child_records(run: &Path) -> Result<Vec<ChildRecord>, String> {
    let path = run.join("workflows/manifest.json");
    wf_store::refuse_links(&path).map_err(|e| e.to_string())?;
    if !path.exists() {
        return Ok(vec![]);
    }
    serde_json::from_str(&read(&path)?).map_err(|e| e.to_string())
}
fn read(path: &Path) -> Result<String, String> {
    wf_store::refuse_links(path).map_err(|e| e.to_string())?;
    if !path.is_file() {
        return Err(format!(
            "child source must be a regular file: {}",
            path.display()
        ));
    }
    let mut bytes = vec![];
    fs::File::open(path)
        .map_err(|e| e.to_string())?
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err("child source or manifest exceeds 64 MiB".into());
    }
    String::from_utf8(bytes).map_err(|e| e.to_string())
}
fn digest(text: &str) -> String {
    Sha256::digest(text.as_bytes())
        .iter()
        .fold(String::with_capacity(64), |mut output, byte| {
            let _ = write!(output, "{byte:02x}");
            output
        })
}
fn persist(path: &Path, bytes: &[u8], replace: bool) -> Result<(), String> {
    wf_store::refuse_links(path).map_err(|e| e.to_string())?;
    let mut temp =
        tempfile::NamedTempFile::new_in(path.parent().ok_or("child snapshot parent missing")?)
            .map_err(|e| e.to_string())?;
    temp.write_all(bytes).map_err(|e| e.to_string())?;
    temp.as_file().sync_all().map_err(|e| e.to_string())?;
    if replace {
        temp.persist(path).map_err(|e| e.to_string())?;
    } else {
        temp.persist_noclobber(path).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn parse_child(text: &str, origin: &str) -> Result<crate::ParsedScript, String> {
    let is_typescript = WorkflowIdentity::path_label(origin)
        .and_then(Path::extension)
        .is_some_and(|ext| ext.eq_ignore_ascii_case("ts"));
    parse_script_with_hint(text, is_typescript).map_err(|error| error.to_string())
}

#[cfg(test)]
mod concurrent_cache_tests {
    use super::*;
    use std::{sync::mpsc, thread, time::Duration};

    #[test]
    fn child_sources_do_not_hold_global_cache_mutex_across_io() {
        let resolver = StoredWorkflows::new(PathBuf::new(), PathBuf::new());
        thread::scope(|scope| {
            let (entered, in_load) = mpsc::channel();
            let (release, waiting) = mpsc::channel();
            let blocked = &resolver;
            let first = scope.spawn(move || {
                blocked.load_cached(&WorkflowRef::Name("first".into()), |_| {
                    entered.send(()).unwrap();
                    waiting.recv().unwrap();
                    Err("blocked fixture released".into())
                })
            });
            in_load.recv_timeout(Duration::from_secs(2)).unwrap();
            let (done, available) = mpsc::channel();
            let second = &resolver;
            scope.spawn(move || {
                let result = second.load_cached(&WorkflowRef::Name("second".into()), |_| {
                    Err("other fixture loaded".into())
                });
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

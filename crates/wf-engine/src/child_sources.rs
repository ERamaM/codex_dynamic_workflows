//! Child source selection and content-addressed, per-reference resume snapshots.
use crate::{LoadedChild, WorkflowRef, WorkflowSource, parse_script};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fmt::Write as _,
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::Mutex,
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
    cache: Mutex<BTreeMap<String, LoadedChild>>,
}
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
        self.expected = expected;
        self
    }

    fn verify(&self, reference: &WorkflowRef, origin: &str, digest: &str) -> Result<(), String> {
        if let Some((_, expected)) = self.expected.iter().find(|(key, _)| key == reference) {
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
                    .find(|saved| saved.name.eq_ignore_ascii_case(name))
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
        let mut records = self
            .run
            .as_ref()
            .map(|run| child_records(run))
            .transpose()?
            .unwrap_or_default();
        if let Some(record) = records
            .iter()
            .find(|record| record.reference.as_ref() == Some(reference))
        {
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
                parsed: parse_script(&text).map_err(|e| e.to_string())?,
                source: record.source.clone(),
                digest: record.digest.clone(),
            });
        }
        let (text, source) = self.current(reference)?;
        let parsed = parse_script(&text).map_err(|e| e.to_string())?;
        let digest = digest(&text);
        self.verify(reference, &source, &digest)?;
        if let Some(run) = &self.run
            && self.persist_snapshots
        {
            let dir = run.join("workflows");
            wf_store::refuse_links(&dir).map_err(|e| e.to_string())?;
            fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            let path = dir.join(format!("{digest}.js"));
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
                name: parsed.meta.name.clone(),
                source: source.clone(),
                digest: digest.clone(),
            });
            persist(
                &dir.join("manifest.json"),
                &serde_json::to_vec_pretty(&records).map_err(|e| e.to_string())?,
                true,
            )?;
        }
        Ok(LoadedChild {
            parsed,
            digest,
            source,
        })
    }
}
impl WorkflowSource for StoredWorkflows {
    fn load(&self, reference: &WorkflowRef) -> Result<LoadedChild, String> {
        let mut reference = reference.clone();
        if let WorkflowRef::Name(name) = &mut reference {
            *name = name.to_lowercase();
        }
        let key = serde_json::to_string(&reference).map_err(|e| e.to_string())?;
        let mut cache = self
            .cache
            .lock()
            .map_err(|_| "child source cache poisoned")?;
        if let Some(loaded) = cache.get(&key) {
            return Ok(loaded.clone());
        }
        let loaded = self.load_inner(&reference)?;
        cache.insert(key, loaded.clone());
        Ok(loaded)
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

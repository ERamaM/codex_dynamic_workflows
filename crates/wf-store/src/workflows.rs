//! Saved script selection and non-overwriting, link-refusing writes.
use crate::{RunDir, StoreError, error::io_error};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Write,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Scope {
    Project,
    Personal,
    Builtin,
}
pub const CODE_REVIEW_WORKFLOW: &str = include_str!("../../../assets/workflows/code-review.js");
const RESERVED_WORKFLOW_NAMES: &[&str] = &["ultracode"];
fn is_reserved_workflow_name(name: &str) -> bool {
    RESERVED_WORKFLOW_NAMES
        .iter()
        .any(|reserved| name.eq_ignore_ascii_case(reserved))
}
pub const BUILTIN_WORKFLOWS: &[(&str, &str)] = &[
    (
        "bug-hunt",
        include_str!("../../../assets/workflows/bug-hunt.js"),
    ),
    ("code-review", CODE_REVIEW_WORKFLOW),
    (
        "deep-research",
        include_str!("../../../assets/workflows/deep-research.js"),
    ),
    (
        "refactor-worktrees",
        include_str!("../../../assets/workflows/refactor-worktrees.js"),
    ),
    (
        "test-coverage",
        include_str!("../../../assets/workflows/test-coverage.js"),
    ),
    (
        "ultracode",
        include_str!("../../../assets/workflows/ultracode.js"),
    ),
];

#[derive(Debug, Clone)]
pub enum WorkflowSourceRef {
    File(PathBuf),
    Builtin(&'static str),
}
impl Serialize for WorkflowSourceRef {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::File(path) => {
                serde_json::json!({"kind":"file","path":path}).serialize(serializer)
            }
            Self::Builtin(_) => serde_json::json!({"kind":"builtin"}).serialize(serializer),
        }
    }
}
impl WorkflowSourceRef {
    #[must_use]
    pub fn file_path(&self) -> Option<&Path> {
        if let Self::File(path) = self {
            Some(path)
        } else {
            None
        }
    }
    /// # Errors
    /// Rejects linked paths, unreadable files and sources over the script limit.
    pub fn read_text(&self) -> Result<String, StoreError> {
        match self {
            Self::Builtin(text) => Ok((*text).into()),
            Self::File(path) => {
                use std::io::Read;
                refuse_links(path)?;
                if !path.is_file() {
                    return Err(StoreError::InvalidPath(format!(
                        "workflow source must be a regular file: {}",
                        path.display()
                    )));
                }
                let mut bytes = vec![];
                fs::File::open(path)
                    .map_err(|e| io_error(path, e))?
                    .take(64 * 1024 * 1024 + 1)
                    .read_to_end(&mut bytes)
                    .map_err(|e| io_error(path, e))?;
                if bytes.len() > 64 * 1024 * 1024 {
                    return Err(StoreError::InvalidPath(
                        "workflow source exceeds 64 MiB".into(),
                    ));
                }
                String::from_utf8(bytes).map_err(|e| StoreError::InvalidPath(e.to_string()))
            }
        }
    }
}
#[derive(Debug, Clone, Serialize)]
pub struct SavedWorkflow {
    pub name: String,
    pub source: WorkflowSourceRef,
    pub scope: Scope,
}
impl SavedWorkflow {
    #[must_use]
    pub fn origin(&self) -> String {
        match self.scope {
            Scope::Builtin => "builtin".into(),
            Scope::Project | Scope::Personal => format!(
                "{}: {}",
                if self.scope == Scope::Project {
                    "project"
                } else {
                    "personal"
                },
                self.source
                    .file_path()
                    .map_or_else(|| "unknown".into(), |path| path.display().to_string())
            ),
        }
    }
}
#[derive(Debug, Clone)]
pub struct Workflows {
    root: PathBuf,
}

pub(crate) fn is_device_name(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || upper
            .strip_prefix("COM")
            .or_else(|| upper.strip_prefix("LPT"))
            .is_some_and(|suffix| {
                matches!(
                    suffix,
                    "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                )
            })
}

pub(crate) fn validate_name(name: &str) -> Result<(), StoreError> {
    if name.is_empty()
        || name.len() > 120
        || is_device_name(name)
        || name.contains("..")
        || !name
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_'))
    {
        return Err(StoreError::InvalidPath("workflow name must be portable letters, digits, - or _; no paths, dots or device names".into()));
    }
    Ok(())
}
/// # Errors
/// Rejects symbolic links and junctions in any path component.
pub fn refuse_links(path: &Path) -> Result<(), StoreError> {
    let absolute;
    let path = if path.is_absolute() {
        path
    } else {
        absolute = std::env::current_dir()
            .map_err(|e| io_error(Path::new("."), e))?
            .join(path);
        &absolute
    };
    for ancestor in path.ancestors() {
        match fs::symlink_metadata(ancestor) {
            Ok(metadata) => {
                if wf_core::is_symlink_metadata(&metadata) {
                    return Err(StoreError::InvalidPath(format!(
                        "workflow path cannot contain links: {}",
                        ancestor.display()
                    )));
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(io_error(ancestor, e)),
        }
    }
    Ok(())
}
impl Workflows {
    #[must_use]
    pub fn new(state_root: PathBuf) -> Self {
        Self { root: state_root }
    }
    /// Effective workflows in v2 precedence order: closest project, personal, then builtin.
    ///
    /// # Errors
    /// Reports invalid cwd or unreadable directories; linked candidates are refused.
    pub fn find(&self, cwd: &Path) -> Result<Vec<SavedWorkflow>, StoreError> {
        let mut found = BTreeMap::new();
        for workflow in self.find_all(cwd)? {
            found
                .entry(workflow.name.to_lowercase())
                .or_insert(workflow);
        }
        Ok(found.into_values().collect())
    }

    /// Every visible workflow candidate, including shadowed collisions, in precedence order.
    ///
    /// # Errors
    /// Reports invalid cwd or unreadable directories; linked candidates are refused.
    pub fn find_all(&self, cwd: &Path) -> Result<Vec<SavedWorkflow>, StoreError> {
        refuse_links(cwd)?;
        let cwd = cwd.canonicalize().map_err(|e| io_error(cwd, e))?;
        let boundary = cwd
            .ancestors()
            .find(|p| p.join(".git").exists())
            .unwrap_or(&cwd);
        let mut found = Vec::new();
        for dir in cwd.ancestors() {
            found.extend(Self::scan_entries(
                &dir.join(".codex-wf/workflows"),
                Scope::Project,
            )?);
            if dir == boundary {
                break;
            }
        }
        found.extend(Self::scan_entries(
            &self.root.join("workflows"),
            Scope::Personal,
        )?);
        for &(name, source) in BUILTIN_WORKFLOWS {
            found.push(SavedWorkflow {
                name: name.into(),
                source: WorkflowSourceRef::Builtin(source),
                scope: Scope::Builtin,
            });
        }
        Ok(found)
    }

    /// Resolve an unqualified or `project:`/`personal:`/`builtin:` qualified local workflow.
    ///
    /// # Errors
    /// Reports invalid names, unknown qualifiers and unreadable directories.
    pub fn resolve_local(
        &self,
        cwd: &Path,
        reference: &str,
    ) -> Result<Option<SavedWorkflow>, StoreError> {
        if let Some((qualifier, name)) = reference.split_once(':') {
            let scope = match qualifier.to_ascii_lowercase().as_str() {
                "project" => Scope::Project,
                "personal" => Scope::Personal,
                "builtin" => Scope::Builtin,
                _ => {
                    return Err(StoreError::InvalidPath(format!(
                        "unknown workflow origin: {qualifier}"
                    )));
                }
            };
            validate_name(name)?;
            if matches!(scope, Scope::Project | Scope::Personal) && is_reserved_workflow_name(name)
            {
                return Ok(None);
            }
            return Ok(self
                .find_all(cwd)?
                .into_iter()
                .find(|w| w.scope == scope && w.name.eq_ignore_ascii_case(name)));
        }
        if reference.contains('/') {
            return Ok(None);
        }
        let wanted = reference.to_lowercase();
        Ok(self
            .find_all(cwd)?
            .into_iter()
            .find(|workflow| workflow.name.to_lowercase() == wanted))
    }

    fn scan_entries(dir: &Path, scope: Scope) -> Result<Vec<SavedWorkflow>, StoreError> {
        refuse_links(dir)?;
        let entries = match fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(io_error(dir, e)),
        };
        let mut local_names = BTreeSet::new();
        let mut local = BTreeMap::new();
        for entry in entries {
            let entry = entry.map_err(|e| io_error(dir, e))?;
            let path = entry.path();
            if path
                .extension()
                .is_none_or(|s| !s.eq_ignore_ascii_case("js") && !s.eq_ignore_ascii_case("ts"))
            {
                continue;
            }
            refuse_links(&path)?;
            let Some(name) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            if !entry.file_type().map_err(|e| io_error(&path, e))?.is_file()
                || validate_name(name).is_err()
            {
                continue;
            }
            let key = name.to_lowercase();
            if is_reserved_workflow_name(&key) {
                continue;
            }
            if !local_names.insert(key.clone()) {
                return Err(StoreError::InvalidPath(format!(
                    "ambiguous workflow {key} in {}",
                    dir.display()
                )));
            }
            local.insert(
                key,
                SavedWorkflow {
                    name: name.into(),
                    source: WorkflowSourceRef::File(path.clone()),
                    scope,
                },
            );
        }
        Ok(local.into_values().collect())
    }

    fn scan(
        dir: &Path,
        scope: Scope,
        found: &mut BTreeMap<String, SavedWorkflow>,
    ) -> Result<(), StoreError> {
        for workflow in Self::scan_entries(dir, scope)? {
            found
                .entry(workflow.name.to_lowercase())
                .or_insert(workflow);
        }
        Ok(())
    }
    /// # Errors
    /// Rejects invalid names, any linked ancestor and existing targets; never overwrites.
    pub fn save(&self, run: &RunDir, scope: Scope, cwd: &Path) -> Result<PathBuf, StoreError> {
        let meta_path = run.path().join("meta.json");
        let meta: serde_json::Value =
            serde_json::from_slice(&fs::read(&meta_path).map_err(|e| io_error(&meta_path, e))?)
                .map_err(|e| StoreError::InvalidPath(e.to_string()))?;
        let name = meta
            .get("name")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| StoreError::InvalidPath("meta.name missing".into()))?;
        validate_name(name)?;
        if is_reserved_workflow_name(name) {
            return Err(StoreError::InvalidPath(format!(
                "workflow name is reserved: {name}"
            )));
        }
        let dir = match scope {
            Scope::Project => cwd.join(".codex-wf/workflows"),
            Scope::Personal => self.root.join("workflows"),
            Scope::Builtin => {
                return Err(StoreError::InvalidPath(
                    "cannot save a workflow in builtin scope".into(),
                ));
            }
        };
        let extension = saved_extension(run)?;
        let path = dir.join(format!("{name}.{extension}"));
        refuse_links(&path)?;
        fs::create_dir_all(&dir).map_err(|e| io_error(&dir, e))?;
        refuse_links(&path)?;
        let _lock = save_lock(&dir)?;
        let mut existing = BTreeMap::new();
        Self::scan(&dir, scope, &mut existing)?;
        if existing.contains_key(&name.to_lowercase()) {
            return Err(StoreError::InvalidPath(format!(
                "workflow already exists: {name}"
            )));
        }
        let source = fs::read(run.script_path()).map_err(|e| io_error(&run.script_path(), e))?;
        let mut temp = tempfile::NamedTempFile::new_in(&dir).map_err(|e| io_error(&dir, e))?;
        temp.write_all(&source).map_err(|e| io_error(&path, e))?;
        temp.as_file().sync_all().map_err(|e| io_error(&path, e))?;
        temp.persist_noclobber(&path)
            .map_err(|e| io_error(&path, e.error))?;
        Ok(path)
    }
}
fn save_lock(dir: &Path) -> Result<fs::File, StoreError> {
    let path = dir.join(".save.lock");
    refuse_links(&path)?;
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(&path)
        .map_err(|e| io_error(&path, e))?;
    lock.lock().map_err(|e| io_error(&path, e))?;
    Ok(lock)
}

fn saved_extension(run: &RunDir) -> Result<&'static str, StoreError> {
    let path = run.path().join("run.json");
    refuse_links(&path)?;
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok("js"),
        Err(error) => return Err(io_error(&path, error)),
    };
    let config: serde_json::Value =
        serde_json::from_slice(&bytes).map_err(|e| StoreError::InvalidPath(e.to_string()))?;
    Ok(
        if config
            .get("typescript")
            .and_then(serde_json::Value::as_bool)
            == Some(true)
        {
            "ts"
        } else {
            "js"
        },
    )
}

/// # Errors
/// Reports home, directory or path validation failures.
pub fn find_workflows(cwd: &Path) -> Result<Vec<SavedWorkflow>, StoreError> {
    Workflows::new(crate::state_root()?).find(cwd)
}
/// # Errors
/// Reports invalid names, links and existing targets. Rename the workflow to save another version.
pub fn save_workflow(run: &RunDir, scope: Scope, cwd: &Path) -> Result<PathBuf, StoreError> {
    Workflows::new(crate::state_root()?).save(run, scope, cwd)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)] // Temporary workspace fixtures and assertions only.
mod tests {
    use super::*;

    #[test]
    fn reserved_ultracode_shadow_is_not_selected_and_cannot_be_saved() {
        let root = tempfile::tempdir().unwrap();
        let personal = tempfile::tempdir().unwrap();
        fs::create_dir(root.path().join(".git")).unwrap();
        let dir = root.path().join(".codex-wf/workflows");
        fs::create_dir_all(&dir).unwrap();
        let shadow = dir.join("Ultracode.js");
        fs::write(&shadow, "return 'shadow';").unwrap();
        let workflows = Workflows::new(personal.path().into());
        let found = workflows.find(root.path()).unwrap();
        let ultracode = found
            .iter()
            .find(|workflow| workflow.name.eq_ignore_ascii_case("ultracode"));
        if let Some(workflow) = ultracode {
            assert_eq!(workflow.scope, Scope::Builtin);
            assert!(!workflow.source.read_text().unwrap().contains("shadow"));
        }
        let builtin_registered = BUILTIN_WORKFLOWS
            .iter()
            .any(|(name, _)| name.eq_ignore_ascii_case("ultracode"));
        assert!(ultracode.is_some() || !builtin_registered);

        fs::remove_file(&shadow).unwrap();
        let run = RunDir::create(root.path(), "save-ultracode").unwrap();
        fs::write(
            run.path().join("meta.json"),
            serde_json::to_vec(&serde_json::json!({"name":"ULTRACODE"})).unwrap(),
        )
        .unwrap();
        fs::write(run.script_path(), "return 1;").unwrap();
        assert!(workflows.save(&run, Scope::Project, root.path()).is_err());
        assert!(workflows.save(&run, Scope::Personal, root.path()).is_err());
        assert!(!dir.join("ULTRACODE.js").exists());
        assert!(!personal.path().join("workflows").exists());
    }
}

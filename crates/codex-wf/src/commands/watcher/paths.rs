use super::{WatchDefinition, WatcherState};
use crate::runner::{read_json, write_json};
use std::{
    fs,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone)]
pub struct WatchPaths {
    root: PathBuf,
    directory: PathBuf,
    id: String,
}
impl WatchPaths {
    /// # Errors
    /// Rejects nonportable ids, relative roots and links within the state root.
    pub fn open(root: &Path, id: &str) -> Result<Self, String> {
        if !root.is_absolute()
            || id.is_empty()
            || id.len() > 128
            || !id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        {
            return Err("invalid watcher root or id".into());
        }
        let root = match wf_store::canonicalize_display(root) {
            Ok(root) => root,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => root.to_path_buf(),
            Err(error) => return Err(error.to_string()),
        };
        let watchers = root.join("watchers");
        let directory = watchers.join(id);
        for ancestor in [&watchers, &directory] {
            let meta = match fs::symlink_metadata(ancestor) {
                Ok(meta) => meta,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e.to_string()),
            };
            let link = meta.file_type().is_symlink();
            #[cfg(windows)]
            let link = {
                use std::os::windows::fs::MetadataExt;
                link || meta.file_attributes() & 0x400 != 0
            };
            if link {
                return Err("watcher paths cannot contain links".into());
            }
        }
        Ok(Self {
            root,
            directory,
            id: id.into(),
        })
    }
    pub(crate) fn create(&self) -> Result<(), String> {
        fs::create_dir_all(self.root.join("watchers")).map_err(|e| e.to_string())?;
        fs::create_dir(&self.directory).map_err(|e| e.to_string())
    }
    #[must_use]
    pub fn id(&self) -> &str {
        &self.id
    }
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.directory
    }
    #[must_use]
    pub fn spec(&self) -> PathBuf {
        self.directory.join("spec.json")
    }
    #[must_use]
    pub fn state(&self) -> PathBuf {
        self.directory.join("state.json")
    }
    #[must_use]
    pub fn events(&self) -> PathBuf {
        self.directory.join("events.jsonl")
    }
    #[must_use]
    pub fn stderr(&self) -> PathBuf {
        self.directory.join("stderr.log")
    }
    #[must_use]
    pub fn result(&self) -> PathBuf {
        self.directory.join("result.json")
    }
    #[must_use]
    pub fn stop_marker(&self) -> PathBuf {
        self.directory.join("stop")
    }
    /// # Errors
    /// Reports a missing or malformed definition.
    pub fn definition(&self) -> Result<WatchDefinition, String> {
        read_json(&self.spec())
    }
    /// # Errors
    /// Reports a missing or malformed state.
    pub fn saved_state(&self) -> Result<WatcherState, String> {
        read_json(&self.state())
    }
    pub(crate) fn save_definition(&self, definition: &WatchDefinition) -> Result<(), String> {
        write_json(&self.spec(), definition)
    }
}

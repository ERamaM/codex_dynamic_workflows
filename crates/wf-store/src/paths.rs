//! Run paths derived from the current environment, never from a shell.
use crate::{StoreError, error::io_error};
use std::{
    borrow::Cow,
    env, fs,
    path::{Path, PathBuf},
};

/// Remove the verbatim prefix from ordinary Windows drive paths for external tools.
#[must_use]
pub fn windows_display_path(path: &Path) -> Cow<'_, Path> {
    if let Some(rest) = path.to_str().and_then(|path| path.strip_prefix(r"\\?\"))
        && let [drive, b':', b'\\', ..] = rest.as_bytes()
        && drive.is_ascii_alphabetic()
    {
        return Cow::Owned(PathBuf::from(rest));
    }
    Cow::Borrowed(path)
}

/// # Errors
/// Reports paths that cannot be resolved by the filesystem.
pub fn canonicalize_display(path: &Path) -> std::io::Result<PathBuf> {
    let canonical = path.canonicalize()?;
    if cfg!(windows) {
        Ok(windows_display_path(&canonical).into_owned())
    } else {
        Ok(canonical)
    }
}

/// # Errors
/// Returns an error when no home is configured or the working directory is unavailable.
pub fn state_root() -> Result<PathBuf, StoreError> {
    if let Some(root) = env::var_os("CODEX_WF_HOME").filter(|value| !value.is_empty()) {
        let path = PathBuf::from(root);
        return if path.is_absolute() {
            Ok(path)
        } else {
            env::current_dir()
                .map(|cwd| cwd.join(path))
                .map_err(|error| io_error(Path::new("."), error))
        };
    }
    let home = if cfg!(windows) {
        env::var_os("USERPROFILE").or_else(|| env::var_os("HOME"))
    } else {
        env::var_os("HOME")
    };
    home.filter(|value| !value.is_empty())
        .map(|home| PathBuf::from(home).join(".codex-wf"))
        .ok_or_else(|| StoreError::InvalidPath("home directory is not configured".into()))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunDir {
    path: PathBuf,
}

impl RunDir {
    /// # Errors
    /// Rejects identifiers that are not portable single path components.
    pub fn open(root: impl AsRef<Path>, run_id: &str) -> Result<Self, StoreError> {
        if run_id.is_empty()
            || run_id.len() > 128
            || crate::workflows::is_device_name(run_id)
            || !run_id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
        {
            return Err(StoreError::InvalidRunId(run_id.into()));
        }
        Ok(Self {
            path: root.as_ref().join("runs").join(run_id),
        })
    }

    /// # Errors
    /// Returns validation or filesystem errors; refuses linked run directories.
    pub fn create(root: impl AsRef<Path>, run_id: &str) -> Result<Self, StoreError> {
        let dir = Self::open(root, run_id)?;
        crate::refuse_links(&dir.agents_dir())?;
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder
            .create(dir.agents_dir())
            .map_err(|error| io_error(&dir.path, error))?;
        Ok(dir)
    }

    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }
    #[must_use]
    pub fn journal_path(&self) -> PathBuf {
        self.path.join("journal.jsonl")
    }
    #[must_use]
    pub fn events_path(&self) -> PathBuf {
        self.path.join("events.jsonl")
    }
    #[must_use]
    pub fn agents_dir(&self) -> PathBuf {
        self.path.join("agents")
    }
    #[must_use]
    pub fn script_path(&self) -> PathBuf {
        self.path.join("script.js")
    }
    #[must_use]
    pub fn state_path(&self) -> PathBuf {
        self.path.join("state.json")
    }
    #[must_use]
    pub fn result_path(&self) -> PathBuf {
        self.path.join("result.json")
    }
}

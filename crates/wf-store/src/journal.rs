//! Append-only journal: complete corrupt records fail, crash tails are repaired.
use crate::{StoreError, error::io_error};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    fs::{File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};
use wf_core::{AgentKey, AgentOutcome, HostRead, SandboxMode};

pub type StoredOutcome = AgentOutcome;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum JournalEntry {
    ScriptRevision {
        revision: u32,
        sha256: String,
    },
    RepoInvalidated {
        seq: u64,
    },
    HostRead {
        seq: u64,
        #[serde(flatten)]
        read: HostRead,
    },
    AgentStarted {
        seq: u64,
        agent_id: String,
        key: AgentKey,
        sandbox: SandboxMode,
        isolated: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        phase: Option<String>,
    },
    AgentFinished {
        seq: u64,
        agent_id: String,
        outcome: StoredOutcome,
        tokens: u64,
    },
}

impl JournalEntry {
    #[must_use]
    pub fn seq(&self) -> Option<u64> {
        match self {
            Self::ScriptRevision { .. } => None,
            Self::AgentStarted { seq, .. }
            | Self::AgentFinished { seq, .. }
            | Self::HostRead { seq, .. }
            | Self::RepoInvalidated { seq } => Some(*seq),
        }
    }
}

pub(crate) fn decode_lines<T: DeserializeOwned>(
    bytes: &[u8],
) -> Result<(Vec<T>, usize), StoreError> {
    let mut entries = vec![];
    let mut valid = 0;
    for (index, chunk) in bytes.split_inclusive(|byte| *byte == b'\n').enumerate() {
        let complete = chunk.last() == Some(&b'\n');
        let line = if complete {
            &chunk[..chunk.len() - 1]
        } else {
            let len = chunk
                .iter()
                .rposition(|byte| *byte != 0)
                .map_or(0, |index| index + 1);
            &chunk[..len]
        };
        match serde_json::from_slice(line) {
            Ok(entry) => {
                entries.push(entry);
                valid += line.len() + usize::from(complete);
            }
            Err(error) if !complete && error.is_eof() => break,
            Err(error) => {
                return Err(StoreError::Corrupt {
                    line: index + 1,
                    message: error.to_string(),
                });
            }
        }
    }
    Ok((entries, valid))
}

/// # Errors
/// Reports I/O errors and corruption in complete records; ignores an incomplete tail.
pub fn read_journal(path: impl AsRef<Path>) -> Result<Vec<JournalEntry>, StoreError> {
    let path = path.as_ref();
    let mut file = File::open(path).map_err(|error| io_error(path, error))?;
    file.lock_shared().map_err(|error| io_error(path, error))?;
    let mut bytes = vec![];
    file.read_to_end(&mut bytes)
        .map_err(|error| io_error(path, error))?;
    decode_lines(&bytes).map(|(entries, _)| entries)
}

#[derive(Debug)]
pub struct Journal {
    path: PathBuf,
    file: File,
    known_len: u64,
}

impl Journal {
    /// # Errors
    /// Reports I/O errors or complete corrupt records before permitting writes.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, StoreError> {
        let path = path.as_ref().to_owned();
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .map_err(|error| io_error(&path, error))?;
        let mut journal = Self {
            path,
            file,
            known_len: 0,
        };
        journal.with_lock(File::lock, Self::repair_tail)?;
        Ok(journal)
    }

    fn with_lock<T>(
        &mut self,
        lock: fn(&File) -> std::io::Result<()>,
        f: impl FnOnce(&mut Self) -> Result<T, StoreError>,
    ) -> Result<T, StoreError> {
        lock(&self.file).map_err(|error| io_error(&self.path, error))?;
        let result = f(self);
        let unlock = self
            .file
            .unlock()
            .map_err(|error| io_error(&self.path, error));
        result.and_then(|value| unlock.map(|()| value))
    }

    fn repair_tail(&mut self) -> Result<(), StoreError> {
        let bytes = self.read_bytes()?;
        let (_, valid) = decode_lines::<JournalEntry>(&bytes)?;
        if valid < bytes.len() {
            self.file
                .set_len(valid as u64)
                .map_err(|error| io_error(&self.path, error))?;
        }
        self.known_len = valid as u64;
        if valid > 0 && bytes[valid - 1] != b'\n' {
            self.file
                .seek(SeekFrom::End(0))
                .map_err(|error| io_error(&self.path, error))?;
            self.file
                .write_all(b"\n")
                .map_err(|error| io_error(&self.path, error))?;
            self.known_len += 1;
        }
        if self.known_len != bytes.len() as u64 {
            self.file
                .sync_all()
                .map_err(|error| io_error(&self.path, error))?;
        }
        Ok(())
    }

    /// # Errors
    /// Fails on corruption or an unsuccessful append/fsync; never acknowledges lost records.
    pub fn append(&mut self, entry: &JournalEntry) -> Result<(), StoreError> {
        self.with_lock(File::lock, |journal| journal.append_locked(entry))
    }

    fn append_locked(&mut self, entry: &JournalEntry) -> Result<(), StoreError> {
        if self
            .file
            .metadata()
            .map_err(|error| io_error(&self.path, error))?
            .len()
            != self.known_len
        {
            self.repair_tail()?;
        }
        let mut bytes = serde_json::to_vec(entry).map_err(|error| StoreError::Corrupt {
            line: 0,
            message: error.to_string(),
        })?;
        bytes.push(b'\n');
        self.file
            .seek(SeekFrom::End(0))
            .map_err(|error| io_error(&self.path, error))?;
        self.file
            .write_all(&bytes)
            .map_err(|error| io_error(&self.path, error))?;
        self.known_len += bytes.len() as u64;
        if matches!(
            entry,
            JournalEntry::AgentFinished { .. }
                | JournalEntry::HostRead { .. }
                | JournalEntry::RepoInvalidated { .. }
        ) {
            self.file
                .sync_all()
                .map_err(|error| io_error(&self.path, error))?;
        }
        Ok(())
    }

    /// # Errors
    /// Reports I/O errors and corruption of complete records.
    pub fn read_all(&self) -> Result<Vec<JournalEntry>, StoreError> {
        read_journal(&self.path)
    }

    fn read_bytes(&mut self) -> Result<Vec<u8>, StoreError> {
        let mut bytes = vec![];
        self.file
            .seek(SeekFrom::Start(0))
            .and_then(|_| self.file.read_to_end(&mut bytes))
            .map_err(|error| io_error(&self.path, error))?;
        Ok(bytes)
    }
}

//! Locked JSONL event appends and crash-tail-tolerant replay.
use crate::{RunDir, StoreError, error::io_error, journal::decode_lines};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};
use wf_core::RunEvent;

/// # Errors
/// Reports event serialization, locking and append errors.
pub fn append_event(dir: &RunDir, event: &RunEvent) -> Result<(), StoreError> {
    let path = dir.events_path();
    let mut file = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(&path)
        .map_err(|error| io_error(&path, error))?;
    file.lock().map_err(|error| io_error(&path, error))?;
    repair_tail(&path, &mut file)?;
    file.seek(SeekFrom::End(0))
        .map_err(|error| io_error(&path, error))?;
    write_event(&path, &mut file, event)
}

#[derive(Debug)]
pub(crate) struct EventLog {
    path: PathBuf,
    file: File,
}

impl EventLog {
    pub(crate) fn open(dir: &RunDir) -> Result<Self, StoreError> {
        let path = dir.events_path();
        {
            let mut repair = OpenOptions::new()
                .create(true)
                .truncate(false)
                .read(true)
                .write(true)
                .open(&path)
                .map_err(|error| io_error(&path, error))?;
            repair.lock().map_err(|error| io_error(&path, error))?;
            repair_tail(&path, &mut repair)?;
        }
        let file = OpenOptions::new()
            .append(true)
            .read(true)
            .open(&path)
            .map_err(|error| io_error(&path, error))?;
        Ok(Self { path, file })
    }

    pub(crate) fn append(&mut self, event: &RunEvent) -> Result<(), StoreError> {
        self.file
            .lock()
            .map_err(|error| io_error(&self.path, error))?;
        // The update stream uses the open handle. Recheck its identity before
        // acknowledging lifecycle and journal events so replacement is visible.
        let result = if matches!(event, RunEvent::AgentUpdate { .. }) {
            Ok(())
        } else {
            self.verify_path()
        }
        .and_then(|()| write_event(&self.path, &mut self.file, event));
        let unlock = self
            .file
            .unlock()
            .map_err(|error| io_error(&self.path, error));
        result.and(unlock)
    }

    fn verify_path(&self) -> Result<(), StoreError> {
        use same_file::Handle;
        let original = self
            .file
            .try_clone()
            .and_then(Handle::from_file)
            .map_err(|e| io_error(&self.path, e))?;
        let current = Handle::from_path(&self.path).map_err(|e| io_error(&self.path, e))?;
        if original != current {
            return Err(StoreError::InvalidPath(
                "events log was replaced while the runner was active".into(),
            ));
        }
        Ok(())
    }
}

fn repair_tail(path: &Path, file: &mut File) -> Result<(), StoreError> {
    let len = file
        .metadata()
        .map_err(|error| io_error(path, error))?
        .len();
    if len > 0 {
        file.seek(SeekFrom::End(-1))
            .map_err(|error| io_error(path, error))?;
        let mut last = [0];
        file.read_exact(&mut last)
            .map_err(|error| io_error(path, error))?;
        if last[0] != b'\n' {
            file.seek(SeekFrom::Start(0))
                .map_err(|error| io_error(path, error))?;
            let mut existing = vec![];
            file.read_to_end(&mut existing)
                .map_err(|error| io_error(path, error))?;
            let (_, valid) = decode_lines::<RunEvent>(&existing)?;
            file.set_len(valid as u64)
                .map_err(|error| io_error(path, error))?;
            if valid > 0 && existing[valid - 1] != b'\n' {
                file.seek(SeekFrom::End(0))
                    .map_err(|error| io_error(path, error))?;
                file.write_all(b"\n")
                    .map_err(|error| io_error(path, error))?;
            }
        }
    }
    Ok(())
}

fn write_event(path: &Path, file: &mut File, event: &RunEvent) -> Result<(), StoreError> {
    #[derive(serde::Serialize)]
    struct Record<'a> {
        #[serde(flatten)]
        event: &'a RunEvent,
        #[serde(skip_serializing_if = "Option::is_none")]
        observed_ms: Option<u64>,
    }
    let observed_ms = matches!(
        event,
        RunEvent::AgentStarted { .. } | RunEvent::AgentFinished { .. } | RunEvent::Retry { .. }
    )
    .then(|| {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .ok()
    })
    .flatten()
    .and_then(|duration| u64::try_from(duration.as_millis()).ok());
    let mut bytes = serde_json::to_vec(&Record { event, observed_ms }).map_err(|error| {
        StoreError::Corrupt {
            line: 0,
            message: error.to_string(),
        }
    })?;
    bytes.push(b'\n');
    file.write_all(&bytes)
        .map_err(|error| io_error(path, error))
}

/// # Errors
/// Returns an error for corruption in complete lines or filesystem failures.
pub fn read_events(dir: &RunDir) -> Result<Vec<RunEvent>, StoreError> {
    let path = dir.events_path();
    let mut file = match fs::File::open(&path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
        Err(error) => return Err(io_error(&path, error)),
    };
    // Windows byte-range locks are mandatory even for readers. Take a shared
    // lock for a coherent snapshot instead of racing the append's exclusive lock.
    file.lock_shared().map_err(|error| io_error(&path, error))?;
    let mut bytes = vec![];
    file.read_to_end(&mut bytes)
        .map_err(|error| io_error(&path, error))?;
    decode_lines(&bytes).map(|(events, _)| events)
}

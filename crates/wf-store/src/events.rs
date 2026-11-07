//! Locked JSONL event appends and crash-tail-tolerant replay.
use crate::{RunDir, StoreError, error::io_error, journal::decode_lines};
use std::{
    fs::{self, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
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
    let len = file
        .metadata()
        .map_err(|error| io_error(&path, error))?
        .len();
    if len > 0 {
        file.seek(SeekFrom::End(-1))
            .map_err(|error| io_error(&path, error))?;
        let mut last = [0];
        file.read_exact(&mut last)
            .map_err(|error| io_error(&path, error))?;
        if last[0] != b'\n' {
            file.seek(SeekFrom::Start(0))
                .map_err(|error| io_error(&path, error))?;
            let mut existing = vec![];
            file.read_to_end(&mut existing)
                .map_err(|error| io_error(&path, error))?;
            let (_, valid) = decode_lines::<RunEvent>(&existing)?;
            file.set_len(valid as u64)
                .map_err(|error| io_error(&path, error))?;
            if valid > 0 && existing[valid - 1] != b'\n' {
                file.seek(SeekFrom::End(0))
                    .map_err(|error| io_error(&path, error))?;
                file.write_all(b"\n")
                    .map_err(|error| io_error(&path, error))?;
            }
        }
    }
    let mut bytes = serde_json::to_vec(event).map_err(|error| StoreError::Corrupt {
        line: 0,
        message: error.to_string(),
    })?;
    bytes.push(b'\n');
    file.seek(SeekFrom::End(0))
        .map_err(|error| io_error(&path, error))?;
    file.write_all(&bytes)
        .map_err(|error| io_error(&path, error))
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

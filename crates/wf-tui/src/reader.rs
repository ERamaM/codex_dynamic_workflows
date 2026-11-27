use std::{
    fs::File,
    io::{BufRead, BufReader, Seek, SeekFrom},
    path::{Path, PathBuf},
};
use wf_core::RunEvent;
use wf_store::StoreError;

#[derive(Debug, serde::Deserialize)]
pub struct ObservedEvent {
    #[serde(flatten)]
    pub event: RunEvent,
    #[serde(default)]
    pub observed_ms: Option<u64>,
}

#[derive(Debug)]
pub struct EventReader {
    path: PathBuf,
    offset: u64,

    line: usize,
}
impl EventReader {
    #[must_use]
    pub fn open(path: impl AsRef<Path>) -> Self {
        Self {
            path: path.as_ref().into(),
            offset: 0,

            line: 0,
        }
    }
    /// # Errors
    /// Reports complete corrupt lines, truncation and filesystem failures. An
    /// incomplete tail is reread from disk at the next poll.
    pub fn poll(&mut self) -> Result<Vec<RunEvent>, StoreError> {
        self.poll_observed()
            .map(|records| records.into_iter().map(|record| record.event).collect())
    }

    /// # Errors
    /// Reports complete corrupt lines, truncation and filesystem failures.
    pub fn poll_observed(&mut self) -> Result<Vec<ObservedEvent>, StoreError> {
        self.poll_observed_batch(usize::MAX)
    }

    /// Read at most `limit` complete events.
    ///
    /// # Errors
    /// Reports complete corrupt lines, truncation and filesystem failures.
    pub fn poll_observed_batch(&mut self, limit: usize) -> Result<Vec<ObservedEvent>, StoreError> {
        let path = self.path.clone();
        let io_error = |source| StoreError::Io {
            path: path.clone(),
            source,
        };
        let mut file = match File::open(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
            Err(error) => return Err(io_error(error)),
        };
        // Coordinate with the writer: mandatory Windows byte locks also cover reads.
        file.lock_shared().map_err(io_error)?;
        if file.metadata().map_err(io_error)?.len() < self.offset {
            return Err(StoreError::Corrupt {
                line: self.line + 1,
                message: "event log was truncated; reopen to rebuild the model".into(),
            });
        }
        file.seek(SeekFrom::Start(self.offset)).map_err(io_error)?;
        let mut reader = BufReader::new(file);
        let mut events = vec![];
        let mut record = vec![];
        let mut consumed = 0;
        while events.len() < limit {
            let received = reader.read_until(b'\n', &mut record).map_err(io_error)?;
            if record.last() != Some(&b'\n') {
                break;
            }
            let event = serde_json::from_slice(&record[..received - 1]).map_err(|error| {
                StoreError::Corrupt {
                    line: self.line + events.len() + 1,
                    message: error.to_string(),
                }
            })?;
            events.push(event);
            consumed += received as u64;
            record.clear();
        }
        self.offset += consumed;
        self.line += events.len();
        Ok(events)
    }
}

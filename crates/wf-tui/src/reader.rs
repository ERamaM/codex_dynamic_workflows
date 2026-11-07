use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};
use wf_core::RunEvent;
use wf_store::StoreError;

#[derive(Debug)]
pub struct EventReader {
    path: PathBuf,
    offset: u64,
    pending: Vec<u8>,
    line: usize,
}
impl EventReader {
    #[must_use]
    pub fn open(path: impl AsRef<Path>) -> Self {
        Self {
            path: path.as_ref().into(),
            offset: 0,
            pending: vec![],
            line: 0,
        }
    }
    /// # Errors
    /// Reports complete corrupt lines, truncation and filesystem failures. An
    /// incomplete UTF-8/JSON tail remains buffered until the newline arrives.
    pub fn poll(&mut self) -> Result<Vec<RunEvent>, StoreError> {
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
        let received = file.read_to_end(&mut self.pending).map_err(io_error)?;
        self.offset = self.offset.saturating_add(received as u64);
        let mut events = vec![];
        let mut consumed = 0;
        let mut lines = 0;
        for (index, byte) in self.pending.iter().enumerate() {
            if *byte != b'\n' {
                continue;
            }
            let event =
                serde_json::from_slice(&self.pending[consumed..index]).map_err(|error| {
                    StoreError::Corrupt {
                        line: self.line + lines + 1,
                        message: error.to_string(),
                    }
                })?;
            events.push(event);
            consumed = index + 1;
            lines += 1;
        }
        self.pending.drain(..consumed);
        self.line += lines;
        Ok(events)
    }
}

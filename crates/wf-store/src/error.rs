//! Source-bound storage errors.
use std::{
    io,
    path::{Path, PathBuf},
};

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("{}: {source}",path.display())]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("journal corruption at line {line}: {message}")]
    Corrupt { line: usize, message: String },
    #[error("execution already has a runner: {}",.0.display())]
    AlreadyRunning(PathBuf),
    #[error("invalid run id: {0}")]
    InvalidRunId(String),
    #[error("invalid state directory: {0}")]
    InvalidPath(String),
}

pub(crate) fn io_error(path: &Path, source: io::Error) -> StoreError {
    StoreError::Io {
        path: path.to_owned(),
        source,
    }
}

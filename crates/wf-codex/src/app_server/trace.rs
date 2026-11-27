use serde_json::Value;
use std::path::Path;
use tokio::{
    fs::{File, OpenOptions},
    io::{AsyncWriteExt, BufWriter},
};

pub(super) struct Trace(BufWriter<File>);

impl Trace {
    pub(super) async fn open(directory: &Path, id: &str) -> Result<Self, String> {
        if id.is_empty()
            || id.len() > 128
            || !id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        {
            return Err("invalid internal app-server trace ID".into());
        }
        tokio::fs::create_dir_all(directory)
            .await
            .map_err(|error| error.to_string())?;
        let mut options = OpenOptions::new();
        options.create(true).append(true);
        #[cfg(unix)]
        options.mode(0o600);
        let file = options
            .open(directory.join(format!("{id}.jsonl")))
            .await
            .map_err(|error| error.to_string())?;
        Ok(Self(BufWriter::with_capacity(16 * 1024, file)))
    }

    pub(super) async fn write(&mut self, frame: &Value) -> Result<(), String> {
        let mut bytes = serde_json::to_vec(frame).map_err(|error| error.to_string())?;
        bytes.push(b'\n');
        self.0
            .write_all(&bytes)
            .await
            .map_err(|error| error.to_string())
    }

    pub(super) async fn finish(mut self) -> Result<(), String> {
        self.0.flush().await.map_err(|error| error.to_string())
    }
}

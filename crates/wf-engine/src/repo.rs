//! Deterministic repository reads. Filesystem and Git access live in the native provider.
use crate::HostError;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, future::Future, pin::Pin};
use wf_core::{EventSink, HostRead};

pub type RepoFuture<'a> = Pin<Box<dyn Future<Output = Result<Value, String>> + Send + 'a>>;

pub trait RepoProvider: Send + Sync {
    fn read(&self, request: RepoRequest) -> RepoFuture<'_>;

    fn worktree_diff(&self, _worktree: wf_core::WorktreeInfo, _max_bytes: usize) -> RepoFuture<'_> {
        Box::pin(async { Err("worktree diff provider unavailable".into()) })
    }
}

const MAX_READS: u16 = 4096;
const MAX_BYTES: usize = 1024 * 1024;
const MAX_ENTRY_BYTES: usize = 8 * MAX_BYTES;
const MAX_TOTAL_BYTES: usize = 32 * MAX_BYTES;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(
    tag = "op",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum RepoRequest {
    Glob {
        pattern: String,
        #[serde(default = "default_max_results")]
        max_results: usize,
        #[serde(default)]
        include_ignored: bool,
    },
    ListFiles {
        #[serde(default = "default_dir")]
        dir: String,
        #[serde(default = "default_max_results")]
        max_results: usize,
        #[serde(default)]
        include_ignored: bool,
    },
    Read {
        path: String,
        #[serde(default = "default_read")]
        max_bytes: usize,
        start_line: Option<usize>,
        end_line: Option<usize>,
    },
    WorktreeDiff {
        path: String,
        #[serde(default = "default_diff")]
        max_bytes: usize,
    },
    GitStatus,
    GitDiff {
        target: Option<String>,
        #[serde(default)]
        stat_only: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        review_scope: bool,
        #[serde(default = "default_diff")]
        max_bytes: usize,
    },
    GitLog {
        #[serde(default = "default_log")]
        limit: usize,
        range: Option<String>,
    },
}

fn default_dir() -> String {
    ".".into()
}
const fn default_max_results() -> usize {
    2000
}
const fn default_read() -> usize {
    262_144
}
const fn default_diff() -> usize {
    524_288
}
const fn default_log() -> usize {
    20
}

impl RepoRequest {
    pub(crate) fn parse(encoded: &str) -> Result<Self, String> {
        if encoded.len() > 8192 {
            return Err("repository options exceed 8192 bytes".into());
        }
        let mut request: Self = serde_json::from_str(encoded).map_err(|e| e.to_string())?;
        match &mut request {
            Self::Glob { max_results, .. } | Self::ListFiles { max_results, .. } => {
                *max_results = (*max_results).min(4096);
            }
            Self::Read {
                max_bytes,
                start_line,
                end_line,
                ..
            } => {
                *max_bytes = (*max_bytes).min(MAX_BYTES);
                if *start_line == Some(0)
                    || end_line.is_some_and(|end| end < start_line.unwrap_or(1))
                {
                    return Err("repository line range must be one-based and increasing".into());
                }
            }
            Self::GitDiff { max_bytes, .. } | Self::WorktreeDiff { max_bytes, .. } => {
                *max_bytes = (*max_bytes).min(MAX_BYTES);
            }
            Self::GitLog { limit, .. } => *limit = (*limit).min(4096),
            Self::GitStatus => {}
        }
        Ok(request)
    }
}

fn digest(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    Sha256::digest(bytes)
        .iter()
        .flat_map(|byte| {
            [
                char::from(HEX[usize::from(byte >> 4)]),
                char::from(HEX[usize::from(byte & 0x0f)]),
            ]
        })
        .collect()
}

#[derive(Default)]
pub(crate) struct RepoReads {
    recorded: BTreeMap<(String, u32), HostRead>,
    recorded_bytes: usize,
    occurrences: BTreeMap<String, u32>,
    count: usize,
}

impl RepoReads {
    pub(crate) fn invalidate(&mut self) {
        *self = Self::default();
    }

    pub(crate) fn load(&mut self, read: &HostRead) -> Result<(), String> {
        let payload = serde_json::to_vec(&read.result).map_err(|e| e.to_string())?;
        if read.occurrence == 0
            || read.occurrence > u32::from(MAX_READS)
            || read.key.len() != 64
            || !read.key.bytes().all(|byte| byte.is_ascii_hexdigit())
            || payload.len() > MAX_ENTRY_BYTES
            || digest(&payload) != read.sha256
        {
            return Err("repository journal payload invalid".into());
        }
        let key = (read.key.clone(), read.occurrence);
        if self.recorded.contains_key(&key) {
            return Err("duplicate repository journal read".into());
        }
        self.recorded_bytes += payload.len();
        if self.recorded.len() >= usize::from(MAX_READS) || self.recorded_bytes > MAX_TOTAL_BYTES {
            return Err("repository journal replay exceeds limit".into());
        }
        self.recorded.insert(key, read.clone());
        Ok(())
    }

    pub(crate) async fn read(
        &mut self,
        provider: Option<&dyn RepoProvider>,
        sink: Option<&dyn EventSink>,
        request: RepoRequest,
    ) -> Result<Value, HostError> {
        if self.count >= usize::from(MAX_READS) {
            return Err(HostError::Catchable(
                "repository read budget exhausted".into(),
            ));
        }
        let key =
            digest(&serde_json::to_vec(&request).map_err(|e| HostError::Fatal(e.to_string()))?);
        let occurrence = self.occurrences.entry(key.clone()).or_default();
        *occurrence += 1;
        self.count += 1;
        if let Some(record) = self.recorded.get(&(key.clone(), *occurrence)) {
            return record.result.clone().map_err(HostError::Catchable);
        }
        if self.recorded.len() >= usize::from(MAX_READS) || self.recorded_bytes >= MAX_TOTAL_BYTES {
            return Err(HostError::Catchable(
                "repository journal is full; invalidate repository reads to refresh it".into(),
            ));
        }
        let provider =
            provider.ok_or_else(|| HostError::Catchable("repo provider unavailable".into()))?;
        let mut result = provider.read(request).await;
        let mut payload =
            serde_json::to_vec(&result).map_err(|e| HostError::Fatal(e.to_string()))?;
        if payload.len() > MAX_ENTRY_BYTES {
            result = Err("repository read payload exceeds journal limit".into());
            payload = serde_json::to_vec(&result).map_err(|e| HostError::Fatal(e.to_string()))?;
        }
        if self.recorded_bytes + payload.len() > MAX_TOTAL_BYTES {
            return Err(HostError::Catchable(
                "repository journal is full; invalidate repository reads to refresh it".into(),
            ));
        }
        self.recorded_bytes += payload.len();
        let record = HostRead {
            key,
            occurrence: *occurrence,
            sha256: digest(&payload),
            result: result.clone(),
        };
        if let Some(sink) = sink {
            sink.record_host_read_async(record.clone())
                .await
                .map_err(HostError::Fatal)?;
        }
        self.recorded
            .insert((record.key.clone(), record.occurrence), record);
        result.map_err(HostError::Catchable)
    }
}

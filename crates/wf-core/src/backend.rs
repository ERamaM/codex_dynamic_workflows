//! The only boundary through which agents run; engines can use in-memory fakes.

use std::{future::Future, pin::Pin};

use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::{AgentEvent, AgentOutcome, AgentSpec};

#[derive(Debug, Clone)]
pub enum BackendRequest {
    Version,
    RegisterMcp { executable: std::path::PathBuf },
}

pub trait AgentBackend: Send + Sync {
    /// Administrative CLI access shares the same injectable boundary as agents.
    /// Engines never call this method; ordinary fake backends need no processes.
    fn manage(
        &self,
        _request: BackendRequest,
    ) -> Pin<Box<dyn Future<Output = Result<String, String>> + Send + '_>> {
        Box::pin(async { Err("backend does not support administration".into()) })
    }
    fn run(
        &self,
        spec: AgentSpec,
        events: mpsc::Sender<AgentEvent>,
        cancel: CancellationToken,
    ) -> Pin<Box<dyn Future<Output = AgentOutcome> + Send + '_>>;
}

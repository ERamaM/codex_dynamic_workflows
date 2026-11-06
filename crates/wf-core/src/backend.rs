//! The only boundary through which agents run; engines can use in-memory fakes.

use std::{future::Future, pin::Pin};

use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::{AgentEvent, AgentOutcome, AgentSpec};

pub trait AgentBackend: Send + Sync {
    fn run(
        &self,
        spec: AgentSpec,
        events: mpsc::Sender<AgentEvent>,
        cancel: CancellationToken,
    ) -> Pin<Box<dyn Future<Output = AgentOutcome> + Send + '_>>;
}

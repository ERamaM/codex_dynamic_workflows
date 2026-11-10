mod batch;
mod lines;
mod process;
mod state;
use crate::{Delivery, DeliveryError, SessionRef};
use batch::Batch;
pub use lines::{MonitorRate, RateDecision};
use serde::{Deserialize, Serialize};
use std::{future::Future, path::PathBuf, pin::Pin, sync::Arc, time::Duration};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use wf_core::{AgentBackend, CommandRequest};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MonitorEnvironment {
    SandboxReadOnly,
    OutsideSandbox,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MonitorSpec {
    pub id: String,
    pub description: String,
    pub command: String,
    #[serde(default = "default_timeout")]
    pub timeout: Duration,
    pub session: SessionRef,
    pub cwd: PathBuf,
    pub codex_home: PathBuf,
    pub stderr_path: PathBuf,
    pub environment: MonitorEnvironment,
}
fn default_timeout() -> Duration {
    Duration::from_mins(5)
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum MonitorEnd {
    Exited { code: Option<i32>, events: u64 },
    TimedOut { events: u64 },
    SuppressedTooManyEvents { events: u64 },
    Cancelled,
    SessionClosed,
    Failed { reason: String, events: u64 },
}
impl MonitorSpec {
    /// # Errors
    /// Rejects invalid paths/limits before a command can start.
    pub fn validate(&self) -> Result<(), String> {
        if self.id.is_empty()
            || self.id.len() > 128
            || !self
                .id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        {
            return Err("invalid monitor id".into());
        }
        if self.description.trim().is_empty()
            || self.description.len() > 4096
            || self.command.trim().is_empty()
            || self.command.len() > 16 * 1024
        {
            return Err("monitor description/command required (max 4/16 KiB)".into());
        }
        if self.timeout.is_zero() || self.timeout > Duration::from_mins(30) {
            return Err("monitor timeout must be positive and at most 30 minutes".into());
        }
        if !self.cwd.is_absolute()
            || !self.cwd.is_dir()
            || !self.codex_home.is_absolute()
            || !self.stderr_path.is_absolute()
        {
            return Err("monitor requires absolute cwd, Codex home and trace path".into());
        }
        crate::session::refuse_links(&self.cwd)
            .map_err(|error| format!("unsafe monitor working directory: {error}"))?;
        crate::session::refuse_links(&self.stderr_path)?;
        Ok(())
    }
    fn request(&self) -> CommandRequest {
        let (program, args) = if cfg!(windows) {
            (
                "powershell.exe",
                vec![
                    "-NoProfile".into(),
                    "-NonInteractive".into(),
                    "-Command".into(),
                    self.command.clone().into(),
                ],
            )
        } else {
            ("bash", vec!["-c".into(), self.command.clone().into()])
        };
        CommandRequest {
            program: program.into(),
            args,
            cwd: self.cwd.clone(),
            home: self.codex_home.clone(),
        }
    }
}
/// Explicit outside-sandbox execution, principally for validated platform fallback.
/// A sandboxed specification cannot silently use this path.
pub async fn run_monitor(
    spec: MonitorSpec,
    delivery: Arc<dyn Delivery>,
    cancel: CancellationToken,
) -> MonitorEnd {
    if spec.environment != MonitorEnvironment::OutsideSandbox {
        return MonitorEnd::Failed {
            reason: "sandboxed monitor requires an AgentBackend; no fallback was launched".into(),
            events: 0,
        };
    }
    execute(spec, delivery, None, cancel).await
}
pub async fn run_monitor_with_backend(
    spec: MonitorSpec,
    delivery: Arc<dyn Delivery>,
    backend: Arc<dyn AgentBackend>,
    cancel: CancellationToken,
) -> MonitorEnd {
    if spec.environment != MonitorEnvironment::SandboxReadOnly {
        return MonitorEnd::Failed {
            reason: "outside-sandbox execution must be selected explicitly".into(),
            events: 0,
        };
    }
    execute(spec, delivery, Some(backend), cancel).await
}
async fn closed(delivery: &dyn Delivery, session: &SessionRef) -> DeliveryError {
    loop {
        match delivery.is_alive(session) {
            Ok(true) => {}
            Ok(false) => return DeliveryError::SessionClosed,
            Err(error) => return error,
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}
async fn execute(
    spec: MonitorSpec,
    delivery: Arc<dyn Delivery>,
    backend: Option<Arc<dyn AgentBackend>>,
    cancel: CancellationToken,
) -> MonitorEnd {
    let mut state = match state::State::new(&spec) {
        Ok(state) => state,
        Err(reason) => return MonitorEnd::Failed { reason, events: 0 },
    };
    match delivery.is_alive(&spec.session) {
        Ok(true) => {}
        Ok(false) => return MonitorEnd::SessionClosed,
        Err(error) => return state.failed(error.to_string()),
    }
    let stop = cancel.child_token();
    let _guard = stop.clone().drop_guard();
    let (sender, mut receiver) = mpsc::channel(64);
    let request = spec.request();
    let mut operation: Pin<Box<dyn Future<Output = Result<Option<i32>, String>> + Send + '_>> =
        match &backend {
            Some(backend) => backend.command(request, sender, stop.clone()),
            None => Box::pin(process::run(request, sender, stop.clone())),
        };
    let start = tokio::time::Instant::now();
    let mut ticker = tokio::time::interval(Duration::from_millis(100));
    let result = loop {
        let input = tokio::select! {
            biased;
            ()=cancel.cancelled()=>break MonitorEnd::Cancelled,
            _=ticker.tick()=>state::Input::Tick,
            chunk=receiver.recv(),if state.receiving=>state::Input::Chunk(chunk),
            result=&mut operation,if !state.exited=>state::Input::Exited(result),
        };
        let now = start.elapsed();
        if let Some(end) = state.apply(input, now, &spec, delivery.as_ref()) {
            break end;
        }
        if state.end.is_some() && !state.exited {
            stop.cancel();
        }
        if (state.end.is_none() || state.ready())
            && state.batch.due.is_some_and(|due| due <= start.elapsed())
        {
            let result = tokio::select! {
                biased;
                ()=cancel.cancelled()=>break MonitorEnd::Cancelled,
                error=closed(delivery.as_ref(),&spec.session)=>Err(error),
                result=state.batch.send(&spec,delivery.as_ref(),start.elapsed())=>result,
            };
            match result {
                Ok(_) => {}
                Err(DeliveryError::SessionClosed) => break MonitorEnd::SessionClosed,
                Err(error) => break state.failed(error.to_string()),
            }
        }
        if state.ready() && state.batch.due.is_none() {
            break state
                .end
                .clone()
                .unwrap_or_else(|| state.failed("monitor ended without outcome".into()));
        }
    };
    stop.cancel();
    if !state.exited {
        match tokio::time::timeout(Duration::from_secs(5), &mut operation).await {
            Ok(Ok(_)) => {}
            Ok(Err(error)) => return state.failed(format!("monitor cancellation failed: {error}")),
            Err(_) => {
                return state.failed(
                    "monitor process tree did not acknowledge cancellation within five seconds"
                        .into(),
                );
            }
        }
    }
    result
}

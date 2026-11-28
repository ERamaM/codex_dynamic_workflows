mod batch;
mod lines;
mod process;
mod state;
use crate::{Delivery, DeliveryError, SessionRef};
use batch::{Batch, Receipt};
pub use lines::{MonitorRate, RateDecision};
use serde::{Deserialize, Serialize};
use std::{future::Future, path::PathBuf, pin::Pin, sync::Arc, time::Duration};
use tokio::sync::mpsc;
use tokio::time::{Instant, MissedTickBehavior};
use tokio_util::sync::CancellationToken;
use wf_core::{CommandEvent, CommandRequest, HostAdminBackend, RunEvent};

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
                    format!("[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false);\n$global:LASTEXITCODE = $null;\n{}\n$wfCommandSucceeded = $?; if (!$wfCommandSucceeded -and ($null -eq $LASTEXITCODE -or $LASTEXITCODE -eq 0)) {{ exit 1 }}; if ($null -ne $LASTEXITCODE) {{ exit $LASTEXITCODE }}", self.command).into(),
                ],
            )
        } else {
            (
                monitor_shell(),
                vec!["-c".into(), self.command.clone().into()],
            )
        };
        CommandRequest {
            program: program.into(),
            args,
            cwd: self.cwd.clone(),
            home: self.codex_home.clone(),
        }
    }
}

fn monitor_shell() -> &'static str {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if std::env::var_os("PATH").is_some_and(|path| {
            std::env::split_paths(&path).any(|dir| {
                dir.join("bash").metadata().is_ok_and(|metadata| {
                    metadata.is_file() && metadata.permissions().mode() & 0o111 != 0
                })
            })
        }) {
            return "bash";
        }
    }
    "/bin/sh"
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
            reason: "sandboxed monitor requires an HostAdminBackend; no fallback was launched"
                .into(),
            events: 0,
        };
    }
    execute(spec, delivery, None, cancel).await
}
pub async fn run_monitor_with_backend(
    spec: MonitorSpec,
    delivery: Arc<dyn Delivery>,
    backend: Arc<dyn HostAdminBackend>,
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
type Operation<'a> = Pin<Box<dyn Future<Output = Result<Option<i32>, String>> + Send + 'a>>;

struct Submission {
    receipt: Receipt,
    reply: Pin<Box<dyn Future<Output = Result<(), DeliveryError>> + Send>>,
}

async fn submitted(delivery: &mut Option<Submission>) -> Result<(), DeliveryError> {
    match delivery.as_mut() {
        Some(delivery) => (&mut delivery.reply).await,
        None => std::future::pending().await,
    }
}
async fn execute(
    spec: MonitorSpec,
    delivery: Arc<dyn Delivery>,
    backend: Option<Arc<dyn HostAdminBackend>>,
    cancel: CancellationToken,
) -> MonitorEnd {
    if let Err(reason) = spec.validate() {
        return MonitorEnd::Failed { reason, events: 0 };
    }
    match delivery.is_alive(&spec.session) {
        Ok(true) => {}
        Ok(false) => return MonitorEnd::SessionClosed,
        Err(error) => {
            return MonitorEnd::Failed {
                reason: error.to_string(),
                events: 0,
            };
        }
    }
    let mut state = match state::State::new(&spec) {
        Ok(state) => state,
        Err(reason) => return MonitorEnd::Failed { reason, events: 0 },
    };
    let stop = cancel.child_token();
    let _guard = stop.clone().drop_guard();
    let (sender, mut receiver) = mpsc::channel(64);
    let request = spec.request();
    let mut operation: Operation<'_> = match &backend {
        Some(backend) => backend.command(request, sender, stop.clone()),
        None => Box::pin(process::run(request, sender, stop.clone())),
    };
    let result = drive_monitor(
        &spec,
        &mut state,
        delivery,
        &mut receiver,
        &mut operation,
        &cancel,
        &stop,
    )
    .await;
    stop.cancel();
    drop(receiver);
    if !state.exited {
        let _ = tokio::time::timeout(Duration::from_secs(5), &mut operation).await;
    }
    if let Err(error) = state.sync_stderr().await
        && !matches!(result, MonitorEnd::Cancelled | MonitorEnd::SessionClosed)
    {
        return state.failed(error);
    }
    result
}

async fn drive_monitor(
    spec: &MonitorSpec,
    state: &mut state::State,
    delivery: Arc<dyn Delivery>,
    receiver: &mut mpsc::Receiver<CommandEvent>,
    operation: &mut Operation<'_>,
    cancel: &CancellationToken,
    stop: &CancellationToken,
) -> MonitorEnd {
    let start = Instant::now();
    let mut ticker = tokio::time::interval(Duration::from_millis(100));
    ticker.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let mut submission = None;
    let mut cleanup_at = None;
    let mut delivery_at = None;
    loop {
        if state.ready() {
            if state.batch.due.is_none() {
                return terminal(state);
            }
            delivery_at.get_or_insert_with(|| Instant::now() + Duration::from_secs(30));
        } else if state.end.is_some() {
            if !state.exited {
                stop.cancel();
            }
            cleanup_at.get_or_insert_with(|| Instant::now() + Duration::from_secs(5));
        }
        if submission.is_none() && state.batch.due.is_some_and(|due| due <= start.elapsed()) {
            let (receipt, message) = state.batch.payload(spec);
            let session = spec.session.clone();
            let delivery = delivery.clone();
            submission = Some(Submission {
                receipt,
                reply: Box::pin(async move { delivery.send(&session, &message).await }),
            });
        }
        let cleanup = if state.ready() {
            delivery_at.map(|time| {
                (
                    time,
                    "monitor delivery grace expired; undelivered events remain in events.jsonl",
                )
            })
        } else {
            cleanup_at.map(|time| (time, "monitor process cleanup grace expired"))
        };
        let input = tokio::select! {
            biased;
            ()=cancel.cancelled()=>break MonitorEnd::Cancelled,
            ()=tokio::time::sleep_until(start + spec.timeout),if state.end.is_none()=>state::Input::Timeout,
            reason=grace_expired(cleanup)=>{
                let recorded = state.batch.record(&RunEvent::Limit { message: reason.into() });
                break recorded.map_or_else(|error| state.failed(error), |()| terminal(state));
            },
            reply=submitted(&mut submission)=>{
                if let Some(sent) = submission.take() {
                    match reply {
                        Ok(()) => state.batch.acknowledge(&sent.receipt, start.elapsed()),
                        Err(DeliveryError::Busy | DeliveryError::Transient(_)) => state.batch.defer(start.elapsed()),
                        Err(DeliveryError::SessionClosed) => break MonitorEnd::SessionClosed,
                        Err(error) => break state.failed(error.to_string()),
                    }
                }
                continue;
            },
            chunk=receiver.recv(),if state.receiving=>state::Input::Chunk(chunk),
            result=&mut *operation,if !state.exited=>state::Input::Exited(result),
            _=ticker.tick()=>state::Input::Tick,
        };
        if let Some(end) = state.apply(input, start.elapsed(), spec, delivery.as_ref()) {
            break end;
        }
    }
}

fn terminal(state: &state::State) -> MonitorEnd {
    state
        .end
        .clone()
        .unwrap_or_else(|| state.failed("monitor ended without outcome".into()))
}

async fn grace_expired(deadline: Option<(Instant, &'static str)>) -> &'static str {
    if let Some((time, reason)) = deadline {
        tokio::time::sleep_until(time).await;
        reason
    } else {
        std::future::pending().await
    }
}

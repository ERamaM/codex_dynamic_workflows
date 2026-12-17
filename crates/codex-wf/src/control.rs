use crate::control_transport::{self, Listener, Stream};
use crate::runner::RunnerState;
use serde_json::Value;
use std::{
    io,
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
pub use wf_core::ControlCommand;
use wf_engine::{ApprovalGate, Scheduler};
use wf_store::RunDir;

/// # Errors
/// Refuses unprotected listeners and reports unavailable local IPC.
pub(crate) fn listen(dir: &RunDir) -> Result<(Listener, String), String> {
    let endpoint = if cfg!(windows) {
        format!(r"\\.\pipe\codex-wf-{}", uuid::Uuid::new_v4())
    } else {
        let ipc = dir
            .path()
            .parent()
            .and_then(Path::parent)
            .ok_or("invalid run path")?
            .join("ipc");
        #[cfg(unix)]
        private_ipc_dir(&ipc)?;
        ipc.join(format!("{}.sock", uuid::Uuid::new_v4()))
            .to_str()
            .ok_or("IPC path must be UTF-8")?
            .into()
    };
    #[cfg(unix)]
    if endpoint.len() >= 100 {
        // Unix sockaddr paths are much shorter than ordinary filesystem paths.
        // Keep state where requested and put only the private socket in a short directory.
        return Listener::bind_temporary()
            .map_err(|error| format!("cannot create private control channel: {error}"));
    }
    let listener = Listener::bind(endpoint.clone())
        .map_err(|e| format!("cannot create private control channel: {e}"))?;
    Ok((listener, endpoint))
}

#[cfg(unix)]
fn private_ipc_dir(path: &Path) -> Result<(), String> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    wf_store::refuse_links(path).map_err(|error| error.to_string())?;
    match std::fs::DirBuilder::new().mode(0o700).create(path) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error.to_string()),
    }
    let metadata = std::fs::symlink_metadata(path).map_err(|error| error.to_string())?;
    if !metadata.is_dir() || metadata.permissions().mode() & 0o077 != 0 {
        return Err("control IPC directory must be private and must not be a link".into());
    }
    Ok(())
}

async fn read_line(stream: impl tokio::io::AsyncRead + Unpin) -> Result<String, String> {
    let mut line = String::new();
    let mut reader = BufReader::new(stream.take(64 * 1024));
    reader
        .read_line(&mut line)
        .await
        .map_err(|e| e.to_string())?;
    if !line.ends_with('\n') {
        return Err("control message incomplete or exceeds 64 KiB limit".into());
    }
    Ok(line)
}

/// # Errors
/// Reports a disconnected runner, rejected command or five second timeout.
pub async fn send(dir: &RunDir, command: &ControlCommand) -> Result<Value, String> {
    tokio::time::timeout(Duration::from_secs(5), async {
        let state = crate::runner::status(dir)?;
        reject_inactive_agent_action(command, &state)?;
        let endpoint = state
            .endpoint
            .ok_or("runner is not alive; control unavailable")?;
        let mut stream = control_transport::connect(&endpoint)
            .await
            .map_err(|e| e.to_string())?;
        let mut bytes = serde_json::to_vec(command).map_err(|e| e.to_string())?;
        bytes.push(b'\n');
        stream.write_all(&bytes).await.map_err(|e| e.to_string())?;
        let value: Value =
            serde_json::from_str(&read_line(&mut stream).await?).map_err(|e| e.to_string())?;
        if let Some(error) = value.get("error").and_then(Value::as_str) {
            return Err(error.into());
        }
        Ok(value)
    })
    .await
    .map_err(|_| "control request timed out after 5 seconds".to_owned())?
}

pub(crate) async fn interactive(
    dir: &RunDir,
    client_id: &str,
    connected: bool,
) -> Result<(), String> {
    send(
        dir,
        &ControlCommand::RegisterInteractive {
            client_id: client_id.into(),
            ttl_secs: if connected { 15 } else { 0 },
        },
    )
    .await
    .map(|_| ())
}

async fn handle(
    mut stream: Stream,
    dir: RunDir,
    scheduler: Arc<Scheduler>,
    state: Arc<Mutex<RunnerState>>,
    approvals: Arc<ApprovalGate>,
) -> Result<(), String> {
    let result = async {
        let command: ControlCommand =
            serde_json::from_str(&read_line(&mut stream).await?).map_err(|e| e.to_string())?;
        if command == ControlCommand::Status {
            let state = state.lock().map_err(|_| "state lock poisoned")?;
            return serde_json::to_value(&*state).map_err(|e| e.to_string());
        }
        handle_command(command, &dir, &scheduler, &state, &approvals).await
    }
    .await;
    let value = result.unwrap_or_else(|error| serde_json::json!({"error":error}));
    let mut bytes = serde_json::to_vec(&value).map_err(|e| e.to_string())?;
    bytes.push(b'\n');
    stream.write_all(&bytes).await.map_err(|e| e.to_string())
}

async fn handle_command(
    command: ControlCommand,
    dir: &RunDir,
    scheduler: &Scheduler,
    state: &Mutex<RunnerState>,
    approvals: &ApprovalGate,
) -> Result<Value, String> {
    let active = {
        let state = state.lock().map_err(|_| "state lock poisoned")?;
        reject_inactive_agent_action(&command, &state)?;
        matches!(state.status.as_str(), "running" | "paused")
    };
    match command {
        ControlCommand::InspectAgent { id, generation } => {
            let status = scheduler.inspect_agent(&id, generation)?;
            serde_json::to_value(status).map_err(|error| error.to_string())
        }
        ControlCommand::SteerAgent {
            id,
            generation,
            message,
        } => {
            let outcome = scheduler.steer_agent(&id, generation, message).await?;
            let response = wf_core::SteerResponse {
                agent: outcome.status,
                status: outcome.receipt,
            };
            serde_json::to_value(response).map_err(|error| error.to_string())
        }
        ControlCommand::StopAgent { id, generation } => {
            scheduler.stop_agent_generation(&id, generation).await?;
            runner_state_value(state)
        }
        ControlCommand::RestartAgent {
            id,
            generation,
            model_override,
            effort_override,
        } => {
            let overrides = wf_core::ModelDefaults {
                model: model_override,
                effort: effort_override,
            };
            scheduler
                .restart_agent_generation(&id, generation, overrides)
                .await?;
            runner_state_value(state)
        }
        ControlCommand::Pause
        | ControlCommand::Continue
        | ControlCommand::Stop
        | ControlCommand::Status
        | ControlCommand::RegisterInteractive { .. }
        | ControlCommand::RespondApproval { .. } => {
            handle_run_command(command, dir, scheduler, state, approvals, active)
        }
    }
}

fn handle_run_command(
    command: ControlCommand,
    dir: &RunDir,
    scheduler: &Scheduler,
    state: &Mutex<RunnerState>,
    approvals: &ApprovalGate,
    active: bool,
) -> Result<Value, String> {
    let mut state = state.lock().map_err(|_| "state lock poisoned")?;
    if active {
        let changed = match command {
            ControlCommand::Pause => {
                scheduler.pause();
                !state.paused
            }
            ControlCommand::Continue => {
                scheduler.continue_run();
                state.paused
            }
            ControlCommand::Stop => {
                scheduler.stop();
                false
            }
            ControlCommand::RegisterInteractive {
                client_id,
                ttl_secs,
            } => {
                approvals.register(client_id, ttl_secs)?;
                false
            }
            ControlCommand::RespondApproval {
                client_id,
                request_id,
                decision,
            } => {
                approvals.respond(&client_id, &request_id, decision)?;
                false
            }
            ControlCommand::Status
            | ControlCommand::InspectAgent { .. }
            | ControlCommand::StopAgent { .. }
            | ControlCommand::RestartAgent { .. }
            | ControlCommand::SteerAgent { .. } => false,
        };
        if changed {
            state.paused = scheduler.is_paused();
            state.status = if state.paused { "paused" } else { "running" }.into();
            state.save(dir)?;
        }
    }
    serde_json::to_value(&*state).map_err(|error| error.to_string())
}

fn runner_state_value(state: &Mutex<RunnerState>) -> Result<Value, String> {
    let state = state.lock().map_err(|_| "state lock poisoned")?;
    serde_json::to_value(&*state).map_err(|error| error.to_string())
}

fn reject_inactive_agent_action(
    command: &ControlCommand,
    state: &RunnerState,
) -> Result<(), String> {
    if !matches!(state.status.as_str(), "running" | "paused")
        && matches!(
            command,
            ControlCommand::InspectAgent { .. }
                | ControlCommand::StopAgent { .. }
                | ControlCommand::RestartAgent { .. }
                | ControlCommand::SteerAgent { .. }
                | ControlCommand::RespondApproval { .. }
        )
    {
        return Err(format!(
            "run is {}; agent actions and approval responses are unavailable",
            state.status
        ));
    }
    Ok(())
}

pub(crate) async fn serve(
    mut accept: impl AsyncFnMut() -> io::Result<Stream>,
    dir: RunDir,
    scheduler: Arc<Scheduler>,
    state: Arc<Mutex<RunnerState>>,
    approvals: Arc<ApprovalGate>,
    closing: tokio_util::sync::CancellationToken,
) -> Result<(), String> {
    let mut clients = tokio::task::JoinSet::new();
    let mut retry_at = tokio::time::Instant::now();
    loop {
        tokio::select! {
            ()=closing.cancelled()=>break,
            result=clients.join_next(),if !clients.is_empty()=>{ if let Some(Err(error))=result {eprintln!("control handler: {error}");} },
            stream=async { tokio::time::sleep_until(retry_at).await; accept().await },if clients.len()<16=>{
                let stream=match stream {
                    Ok(stream) => stream,
                    Err(error) if transient_accept(&error) => {
                        retry_at = tokio::time::Instant::now() + Duration::from_millis(25);
                        continue;
                    }
                    Err(error) => return Err(error.to_string()),
                };
                let (dir,scheduler,state,approvals)=(dir.clone(),scheduler.clone(),state.clone(),approvals.clone());
                clients.spawn(async move {let _=tokio::time::timeout(Duration::from_secs(5),handle(stream,dir,scheduler,state,approvals)).await;});
            },
        }
    }
    while clients.join_next().await.is_some() {}
    Ok(())
}

pub(crate) fn transient_accept(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::Interrupted
            | io::ErrorKind::WouldBlock
            | io::ErrorKind::ConnectionAborted
            | io::ErrorKind::ConnectionReset
            | io::ErrorKind::BrokenPipe
    ) || (cfg!(unix) && matches!(error.raw_os_error(), Some(23 | 24)))
        || (cfg!(windows) && matches!(error.raw_os_error(), Some(231..=233)))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Silent;
    impl wf_core::EventSink for Silent {
        fn emit(&self, _: &wf_core::RunEvent) -> Result<(), String> {
            Ok(())
        }
    }

    #[tokio::test]
    async fn control_rejects_agent_actions_on_terminal_run() -> Result<(), String> {
        let root = tempfile::tempdir().map_err(|error| error.to_string())?;
        let dir =
            RunDir::create(root.path(), "terminal-control").map_err(|error| error.to_string())?;
        let scheduler = Scheduler::new(
            Arc::new(wf_core::fake::FakeBackend::new(Vec::new())),
            wf_core::Limits::default(),
            None,
        )?;
        let state = Mutex::new(RunnerState {
            status: "completed".into(),
            pid: None,
            paused: false,
            endpoint: None,
            updated_at: None,
        });
        let approvals = ApprovalGate::new(false, Duration::ZERO, Arc::new(Silent));
        for command in [
            ControlCommand::InspectAgent {
                id: "agent-1".into(),
                generation: 1,
            },
            ControlCommand::StopAgent {
                id: "agent-1".into(),
                generation: 1,
            },
            ControlCommand::RestartAgent {
                id: "agent-1".into(),
                generation: 1,
                model_override: None,
                effort_override: None,
            },
            ControlCommand::SteerAgent {
                id: "agent-1".into(),
                generation: 1,
                message: "focus".into(),
            },
            ControlCommand::RespondApproval {
                client_id: "operator".into(),
                request_id: "unavailable".into(),
                decision: wf_core::ApprovalDecision::Deny { reason: None },
            },
        ] {
            assert!(
                handle_command(command, &dir, &scheduler, &state, &approvals)
                    .await
                    .is_err()
            );
        }
        Ok(())
    }

    #[tokio::test]
    async fn transient_control_accept_error_does_not_abort_running_workflow() -> Result<(), String>
    {
        let root = tempfile::tempdir().map_err(|error| error.to_string())?;
        let dir = RunDir::create(root.path(), "control").map_err(|error| error.to_string())?;
        let scheduler = Arc::new(Scheduler::new(
            Arc::new(wf_core::fake::FakeBackend::new(Vec::new())),
            wf_core::Limits::default(),
            None,
        )?);
        let state = Arc::new(Mutex::new(RunnerState {
            status: "running".into(),
            pid: None,
            paused: false,
            endpoint: None,
            updated_at: None,
        }));
        let (mut client, server) = tokio::io::duplex(4096);
        let mut incoming: std::collections::VecDeque<io::Result<Stream>> = [
            Err(io::Error::from(io::ErrorKind::ConnectionAborted)),
            Ok(Box::new(server) as Stream),
        ]
        .into();
        let closing = tokio_util::sync::CancellationToken::new();
        let driver = serve(
            async || {
                if let Some(stream) = incoming.pop_front() {
                    stream
                } else {
                    std::future::pending().await
                }
            },
            dir,
            scheduler,
            state,
            Arc::new(ApprovalGate::new(false, Duration::ZERO, Arc::new(Silent))),
            closing.clone(),
        );
        let send = async {
            let mut bytes =
                serde_json::to_vec(&ControlCommand::Status).map_err(|error| error.to_string())?;
            bytes.push(b'\n');
            client
                .write_all(&bytes)
                .await
                .map_err(|error| error.to_string())?;
            let line = read_line(client).await?;
            let response: Value = serde_json::from_str(&line).map_err(|error| error.to_string())?;
            assert_eq!(response["status"], "running");
            closing.cancel();
            Ok::<_, String>(())
        };
        tokio::time::timeout(Duration::from_secs(2), async {
            tokio::try_join!(driver, send)
        })
        .await
        .map_err(|error| error.to_string())??;
        Ok(())
    }

    async fn exchange(
        command: ControlCommand,
        dir: &RunDir,
        scheduler: &Arc<Scheduler>,
        state: &Arc<Mutex<RunnerState>>,
        gate: &Arc<ApprovalGate>,
    ) -> Value {
        let (mut peer, stream) = tokio::io::duplex(4096);
        let driver = handle(
            Box::new(stream) as Stream,
            dir.clone(),
            scheduler.clone(),
            state.clone(),
            gate.clone(),
        );
        let call = async {
            let mut wire = serde_json::to_vec(&command).unwrap();
            wire.push(b'\n');
            peer.write_all(&wire).await.unwrap();
            serde_json::from_str(&read_line(peer).await.unwrap()).unwrap()
        };
        let (response, served) = tokio::join!(call, driver);
        served.unwrap();
        response
    }

    #[tokio::test]
    async fn approval_registration_and_resolution_round_trip_over_control() {
        use tokio_util::sync::CancellationToken;
        use wf_core::{ApprovalDecision, ApprovalHandler, ApprovalRequest, RunEvent};

        #[derive(Default)]
        struct Captured(tokio::sync::Notify, Mutex<Option<String>>);
        impl wf_core::EventSink for Captured {
            fn emit(&self, event: &RunEvent) -> Result<(), String> {
                if let RunEvent::ApprovalRequested { request_id, .. } = event {
                    *self.1.lock().unwrap() = Some(request_id.clone());
                    self.0.notify_one();
                }
                Ok(())
            }
        }
        let root = tempfile::tempdir().unwrap();
        let dir = RunDir::create(root.path(), "approval-transport").unwrap();
        let scheduler = Arc::new(
            Scheduler::new(
                Arc::new(wf_core::fake::FakeBackend::new(Vec::new())),
                wf_core::Limits::default(),
                None,
            )
            .unwrap(),
        );
        let state = Arc::new(Mutex::new(RunnerState {
            status: "running".into(),
            pid: None,
            paused: false,
            endpoint: None,
            updated_at: None,
        }));
        let events = Arc::new(Captured::default());
        let gate = Arc::new(ApprovalGate::new(
            true,
            Duration::from_secs(3),
            events.clone(),
        ));
        let registered = exchange(
            ControlCommand::RegisterInteractive {
                client_id: "operator".into(),
                ttl_secs: 15,
            },
            &dir,
            &scheduler,
            &state,
            &gate,
        )
        .await;
        assert_eq!(registered["status"], "running");

        let reviewing = gate.review(
            ApprovalRequest {
                agent_id: "agent-1".into(),
                kind: "command".into(),
                summary: "git status".into(),
                reuse_key: None,
                blocked: None,
            },
            CancellationToken::new(),
        );
        let operator = async {
            events.0.notified().await;
            let request_id = events.1.lock().unwrap().clone().unwrap();
            exchange(
                ControlCommand::RespondApproval {
                    client_id: "operator".into(),
                    request_id,
                    decision: ApprovalDecision::ApproveOnce,
                },
                &dir,
                &scheduler,
                &state,
                &gate,
            )
            .await
        };
        let (decision, response) = tokio::join!(reviewing, operator);
        assert_eq!(decision, ApprovalDecision::ApproveOnce);
        assert_eq!(response["status"], "running");
    }
}

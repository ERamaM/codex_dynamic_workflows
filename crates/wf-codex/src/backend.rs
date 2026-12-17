use crate::{ParsedLine, build_command, parse_event_line, process};
use std::{
    future::Future,
    io::{self, Write},
    path::PathBuf,
    pin::Pin,
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWriteExt},
    sync::mpsc,
};
use tokio_util::sync::CancellationToken;
use wf_core::{AgentBackend, AgentEvent, AgentOutcome, AgentSpec, HostAdminBackend};

#[derive(Debug, Clone)]
pub struct CodexBackend {
    pub program: PathBuf,
    pub cwd: PathBuf,
    pub run_dir: PathBuf,
}

static TRACE: AtomicU64 = AtomicU64::new(0);
const MAX_LINE: usize = 8 * 1024 * 1024;

#[cfg(test)]
mod activity_tests {
    use super::*;

    #[tokio::test]
    async fn intermediate_message_emits_activity_and_keeps_final_text()
    -> Result<(), Box<dyn std::error::Error>> {
        let first = "intermediate";
        let last = "界".repeat(2000);
        let trace = [first, last.as_str()].map(|text| {
            serde_json::json!({"type":"item.completed","item":{"type":"agent_message","text":text}}).to_string() + "\n"
        }).concat();
        let raw = tempfile::NamedTempFile::new()?;
        let (send, mut receive) = mpsc::channel(8);
        let output = stdout(trace.as_bytes(), raw.reopen()?, send).await?;
        assert_eq!(output.final_text.as_deref(), Some(last.as_str()));
        assert!(
            matches!(receive.recv().await, Some(AgentEvent::Activity { kind: wf_core::ActivityKind::Message, text, truncated:false }) if text==first)
        );
        assert!(
            matches!(receive.recv().await, Some(AgentEvent::Activity { kind: wf_core::ActivityKind::Message, text, truncated:true }) if text.len()<=4096)
        );
        assert!(receive.recv().await.is_none());
        assert_eq!(std::fs::read_to_string(raw.path())?, trace);
        Ok(())
    }

    #[tokio::test]
    async fn exec_controlled_steer_reports_unsupported_without_relaunch()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let backend = CodexBackend {
            program: dir.path().join("missing-codex"),
            cwd: dir.path().to_path_buf(),
            run_dir: dir.path().to_path_buf(),
        };
        let cancel = CancellationToken::new();
        cancel.cancel();
        let (events, _received) = mpsc::channel(4);
        let (steering, steering_rx) = mpsc::channel(4);
        let (reply, receipt) = tokio::sync::oneshot::channel();
        steering
            .send(wf_core::SteerRequest {
                message: "private steer".into(),
                reply,
            })
            .await?;
        drop(steering);
        let outcome = backend
            .run_controlled(AgentSpec::new("hello"), events, cancel, steering_rx)
            .await;
        assert!(matches!(outcome, AgentOutcome::Stopped));
        assert_eq!(receipt.await?, wf_core::SteerReceipt::Unsupported);
        Ok(())
    }
}

#[derive(Debug, Default)]
struct Output {
    final_text: Option<String>,
    completed: bool,
    failure: Option<AgentOutcome>,
}

async fn report_io_error<T>(
    operation: impl Future<Output = io::Result<T>>,
    failed: &mpsc::UnboundedSender<io::Error>,
) -> io::Result<T> {
    operation.await.inspect_err(|error| {
        let _ = failed.send(io::Error::new(error.kind(), error.to_string()));
    })
}

async fn stdout(
    mut pipe: impl AsyncRead + Unpin,
    mut raw: std::fs::File,
    events: mpsc::Sender<AgentEvent>,
) -> io::Result<Output> {
    let mut output = Output::default();
    let mut pending = Vec::new();
    let mut buf = [0; 8192];
    loop {
        let n = pipe.read(&mut buf).await?;
        if n == 0 {
            break;
        }
        raw.write_all(&buf[..n])?;
        for byte in &buf[..n] {
            if *byte == b'\n' {
                let line = String::from_utf8_lossy(&pending);
                match parse_event_line(&line) {
                    ParsedLine::Event(event) => {
                        let _ = events.send(event).await;
                    }
                    ParsedLine::Final(text) => {
                        let _ = events
                            .send(crate::events::activity(
                                wf_core::ActivityKind::Message,
                                &text,
                            ))
                            .await;
                        output.final_text = Some(text);
                    }
                    ParsedLine::Completed { tokens } => {
                        output.completed = true;
                        let event = tokens.map_or_else(|| AgentEvent::Diagnostic { message: "Codex completed without token usage; budget cannot be measured for this agent".into() }, |usage| AgentEvent::Tokens { usage });
                        let _ = events.send(event).await;
                    }
                    ParsedLine::Failure {
                        reason,
                        retryable,
                        kind,
                    } => {
                        output.failure = Some(AgentOutcome::Failed {
                            reason,
                            retryable,
                            kind,
                        });
                    }
                    ParsedLine::Ignored(reason) => {
                        let _ = events
                            .send(AgentEvent::Diagnostic {
                                message: format!("ignored Codex event: {reason:?}"),
                            })
                            .await;
                    }
                }
                pending.clear();
            } else {
                if pending.len() >= MAX_LINE {
                    return Err(io::Error::other(
                        "Codex JSONL line exceeds the explicit 8 MiB limit; see raw trace",
                    ));
                }
                pending.push(*byte);
            }
        }
    }
    if !pending.is_empty() {
        return Err(io::Error::other(
            "Codex ended with an incomplete JSONL line; see raw trace",
        ));
    }
    Ok(output)
}

impl CodexBackend {
    async fn execute(
        &self,
        spec: AgentSpec,
        events: mpsc::Sender<AgentEvent>,
        cancel: CancellationToken,
    ) -> Result<AgentOutcome, String> {
        if cancel.is_cancelled() {
            return Ok(AgentOutcome::Stopped);
        }
        let agents = self.run_dir.join("agents");
        std::fs::create_dir_all(&agents).map_err(|e| e.to_string())?;
        let id = spec
            .agent_id
            .clone()
            .unwrap_or_else(|| format!("direct-{}", TRACE.fetch_add(1, Ordering::Relaxed)));
        if id.is_empty() || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
            return Err("invalid internal agent trace id".into());
        }
        let schema = spec
            .schema
            .as_ref()
            .map(|value| -> Result<_, String> {
                let mut file =
                    tempfile::NamedTempFile::new_in(&agents).map_err(|e| e.to_string())?;
                serde_json::to_writer(&mut file, value).map_err(|e| e.to_string())?;
                file.flush().map_err(|e| e.to_string())?;
                Ok(file)
            })
            .transpose()?;
        let command = build_command(
            self,
            &spec,
            schema.as_ref().map(tempfile::NamedTempFile::path),
        );
        let open = |extension: &str| {
            std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(agents.join(format!("{id}.{extension}")))
                .map_err(|e| e.to_string())
        };
        let raw = open("jsonl")?;
        let errors = open("stderr")?;
        let mut tree = process::spawn(&command)
            .map_err(|e| format!("cannot launch Codex {}: {e}", self.program.display()))?;
        let mut input = tree.child.stdin().take().ok_or("Codex stdin unavailable")?;
        let out = tree
            .child
            .stdout()
            .take()
            .ok_or("Codex stdout unavailable")?;
        let err = tree
            .child
            .stderr()
            .take()
            .ok_or("Codex stderr unavailable")?;
        let writer = async move {
            let result = async {
                input.write_all(command.stdin.as_bytes()).await?;
                input.shutdown().await
            }
            .await;
            match result {
                Err(error) if error.kind() == io::ErrorKind::BrokenPipe => Ok(()),
                result => result,
            }
        };
        // Poll all pipes concurrently: a 1 MiB stdin must not deadlock a chatty child.
        let (failed, mut io_errors) = mpsc::unbounded_channel();
        let operation = async {
            let (input, stdout, stderr, status) = tokio::join!(
                report_io_error(writer, &failed),
                report_io_error(stdout(out, raw, events), &failed),
                report_io_error(process::stderr_tail(err, Some(errors)), &failed),
                report_io_error(tree.child.wait(), &failed)
            );
            Ok::<_, io::Error>((input?, stdout?, stderr?, status?))
        };
        let result = tokio::select! {
            biased;
            () = cancel.cancelled() => None,
            Some(error) = io_errors.recv() => Some(Err(error)),
            result = operation => Some(result),
        };
        match result {
            None => {
                tree.terminate_and_reap(Duration::from_millis(150))
                    .await
                    .map_err(|e| format!("cannot stop Codex tree: {e}"))?;
                Ok(AgentOutcome::Stopped)
            }
            Some(Err(error)) => {
                let cleanup = tree.terminate_and_reap(Duration::ZERO).await.err();
                Err(cleanup.map_or_else(
                    || format!("Codex stream/process error: {error}"),
                    |cleanup| format!("Codex stream/process error: {error}; cleanup: {cleanup}"),
                ))
            }
            Some(Ok(((), output, errors, status))) => {
                tree.active = false;
                completion(output, &errors, status)
            }
        }
    }
}

fn completion(
    output: Output,
    errors: &[u8],
    status: std::process::ExitStatus,
) -> Result<AgentOutcome, String> {
    if let Some(outcome) = output.failure {
        return Ok(outcome);
    }
    if let Some(text) = output.final_text
        && status.success()
        && output.completed
    {
        return Ok(AgentOutcome::Completed {
            text,
            value: None,
            worktree: None,
        });
    }
    Err(format!(
        "Codex exited {status} without successful final completion: {}",
        String::from_utf8_lossy(errors)
    ))
}

impl AgentBackend for CodexBackend {
    fn model_defaults(&self) -> Option<wf_core::ModelDefaults> {
        crate::defaults::configured()
    }
    fn supports_steer(&self) -> bool {
        false
    }
    fn run(
        &self,
        spec: AgentSpec,
        events: mpsc::Sender<AgentEvent>,
        cancel: CancellationToken,
    ) -> Pin<Box<dyn Future<Output = AgentOutcome> + Send + '_>> {
        Box::pin(async move {
            Box::pin(self.run_with(
                spec,
                events,
                cancel,
                |cwd, spec, events, cancel| async move {
                    Box::pin(
                        Self {
                            cwd,
                            ..self.clone()
                        }
                        .execute(spec, events, cancel),
                    )
                    .await
                },
            ))
            .await
            .unwrap_or_else(|reason| AgentOutcome::Failed {
                reason,
                kind: wf_core::FailureKind::Generic,
                retryable: false,
            })
        })
    }
    fn run_controlled(
        &self,
        spec: AgentSpec,
        events: mpsc::Sender<AgentEvent>,
        cancel: CancellationToken,
        mut steering: mpsc::Receiver<wf_core::SteerRequest>,
    ) -> Pin<Box<dyn Future<Output = AgentOutcome> + Send + '_>> {
        Box::pin(async move {
            let run = self.run(spec, events, cancel);
            tokio::pin!(run);
            loop {
                tokio::select! {
                    biased;
                    outcome = &mut run => {
                        steering.close();
                        while let Ok(request) = steering.try_recv() {
                            let _ = request.reply.send(wf_core::SteerReceipt::Unsupported);
                        }
                        return outcome;
                    }
                    request = steering.recv() => match request {
                        Some(request) => {
                            let _ = request.reply.send(wf_core::SteerReceipt::Unsupported);
                        }
                        None => return run.await,
                    },
                }
            }
        })
    }
}

impl HostAdminBackend for CodexBackend {
    fn shell(
        &self,
        python: &std::path::Path,
        viewer: &std::path::Path,
        resume: Option<&str>,
    ) -> Result<(), String> {
        let mut relay = std::process::Command::new(python);
        relay
            .current_dir(&self.cwd)
            .args(["-I", "-u", "-c", include_str!("shell.py")])
            .arg(viewer)
            .arg(&self.program)
            .arg("--no-alt-screen");
        if let Some(id) = resume {
            relay.args(["resume", id]);
        }
        let status = relay
            .status()
            .map_err(|e| format!("terminal relay {}: {e}", python.display()))?;
        if !status.success() {
            return Err(format!("interactive shell exited with {status}"));
        }
        Ok(())
    }

    fn host_server(
        &self,
        request: wf_core::HostRequest,
        cancel: CancellationToken,
    ) -> Pin<Box<dyn Future<Output = Result<Option<i32>, String>> + Send + '_>> {
        Box::pin(crate::host::run_server(self, request, cancel))
    }
    fn host(
        &self,
        request: wf_core::HostRequest,
    ) -> Pin<Box<dyn Future<Output = Result<Option<i32>, String>> + Send + '_>> {
        Box::pin(crate::host::run(self, request))
    }
    fn command(
        &self,
        request: wf_core::CommandRequest,
        events: mpsc::Sender<wf_core::CommandEvent>,
        cancel: CancellationToken,
    ) -> Pin<Box<dyn Future<Output = Result<Option<i32>, String>> + Send + '_>> {
        Box::pin(crate::monitor::run(self, request, events, cancel))
    }
    fn session(
        &self,
        request: wf_core::SessionRequest,
    ) -> Pin<Box<dyn Future<Output = Result<wf_core::SessionResponse, String>> + Send + '_>> {
        Box::pin(crate::session_rpc::execute(self, request))
    }
    fn manage(
        &self,
        request: wf_core::BackendRequest,
    ) -> Pin<Box<dyn Future<Output = Result<String, String>> + Send + '_>> {
        Box::pin(crate::admin::execute(self, request))
    }
}

impl CodexBackend {
    pub(crate) async fn run_with<F>(
        &self,
        spec: AgentSpec,
        events: mpsc::Sender<AgentEvent>,
        cancel: CancellationToken,
        execute: impl FnOnce(PathBuf, AgentSpec, mpsc::Sender<AgentEvent>, CancellationToken) -> F,
    ) -> Result<AgentOutcome, String>
    where
        F: Future<Output = Result<AgentOutcome, String>> + Send,
    {
        let (path, worktree) = self.worktree_for(&spec).await?;
        let Some(worktree) = worktree else {
            return Box::pin(execute(path, spec, events, cancel)).await;
        };
        let outcome = Box::pin(execute(path, spec, events.clone(), cancel)).await;
        let successful = matches!(&outcome, Ok(AgentOutcome::Completed { .. }));
        let inspected = tokio::task::spawn_blocking(move || worktree.finish_attempt(successful))
            .await
            .map_err(|error| error.to_string())
            .and_then(|result| result);
        let info = match inspected {
            Ok(info) => info,
            Err(error) => {
                let _ = events
                    .send(AgentEvent::Diagnostic {
                        message: error.clone(),
                    })
                    .await;
                return match outcome {
                    Ok(AgentOutcome::Completed { .. }) => Err(error),
                    outcome => outcome,
                };
            }
        };
        if info.changed {
            let _ = events
                .send(AgentEvent::Diagnostic {
                    message: if info.snapshot.is_some() {
                        format!("worktree preserved: {}", info.path.display())
                    } else {
                        format!(
                            "worktree preserved without reusable snapshot: {}",
                            info.path.display()
                        )
                    },
                })
                .await;
        }
        Ok(match outcome? {
            AgentOutcome::Completed { text, value, .. } => AgentOutcome::Completed {
                text,
                value,
                worktree: Some(info),
            },
            other => other,
        })
    }

    pub(crate) async fn worktree_for(
        &self,
        spec: &AgentSpec,
    ) -> Result<(PathBuf, Option<crate::Worktree>), String> {
        if spec.isolation.is_none() {
            return Ok((self.cwd.clone(), None));
        }
        let run_id = self
            .run_dir
            .file_name()
            .and_then(std::ffi::OsStr::to_str)
            .filter(|id| branch_component(id));
        let agent_id = spec.agent_id.as_deref().filter(|id| branch_component(id));
        let nonce = TRACE.fetch_add(1, Ordering::Relaxed);
        let path = self
            .run_dir
            .join("worktrees")
            .join(format!("tree-{}-{nonce}", std::process::id()));
        let repo = self.cwd.clone();
        let create_path = path.clone();
        let branch = run_id
            .zip(agent_id)
            .map(|(run, agent)| format!("codex-wf/{run}/{agent}"));
        let worktree = tokio::task::spawn_blocking(move || {
            if let Some(branch) = branch {
                crate::Worktree::create_attempt(&repo, &create_path, &branch)
            } else {
                crate::Worktree::create(&repo, &create_path)
            }
        })
        .await
        .map_err(|error| error.to_string())??;
        Ok((path, Some(worktree)))
    }
}

fn branch_component(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 120
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

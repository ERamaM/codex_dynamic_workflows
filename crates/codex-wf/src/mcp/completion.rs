//! Bounded completion return over the existing MCP request, without waking or reviving a thread.
use crate::{commands, runner};
use rmcp::{
    Peer, RoleServer,
    model::{ProgressNotificationParam, ProgressToken},
};
use serde_json::{Value, json};
use std::{
    fs,
    path::Path,
    time::{Duration, SystemTime},
};
use tokio::time::Instant;
use wf_store::RunDir;
use wf_tui::AgentState::{Completed, Failed, Running, Stopped};

pub(super) fn notification(dir: &RunDir) -> Result<Value, String> {
    let config = runner::RunConfig::load(dir)?;
    Ok(if config.notification_session.is_some() {
        json!({"mode":"hosted-session","automatic":true,"delivery":dir.path().join("notification-delivery.json"),"message":"Id/status queued when idle; closing caller cancels pending delivery. Transport errors do not change workflow result."})
    } else {
        json!({"mode":"tool-wait","automatic":false,"waitTool":"workflow_wait","message":"Call workflow_wait now to receive completion and report the result in this turn. No idle-session push channel is available. For detached automatic notices use codex-wf session."})
    })
}

const DEFAULT_MAX_WAIT: Duration = Duration::from_secs(50);
const PROGRESS_MAX_WAIT: Duration = Duration::from_mins(5);
const INITIAL_POLL: Duration = Duration::from_millis(100);
const MAX_POLL: Duration = Duration::from_millis(500);

/// Return the durable result or a bounded snapshot. Cancelling the wait leaves the runner active.
/// # Errors
/// Reports invalid run state or a timeout above 50 seconds.
pub async fn wait_for_result(root: &Path, id: &str, timeout: Duration) -> Result<Value, String> {
    wait_with_progress(root, id, timeout, None).await
}

pub(super) async fn wait_with_progress(
    root: &Path,
    id: &str,
    timeout: Duration,
    progress: Option<(Peer<RoleServer>, ProgressToken)>,
) -> Result<Value, String> {
    let allowed = if progress.is_some() {
        PROGRESS_MAX_WAIT
    } else {
        DEFAULT_MAX_WAIT
    };
    if timeout > allowed {
        return Err(format!(
            "workflow_wait timeout must be between 0 and {} seconds",
            allowed.as_secs()
        ));
    }
    let dir = commands::select_run(root, Some(id))?;
    let mut progress = progress
        .filter(|_| !timeout.is_zero())
        .map(|(peer, token)| Progress::new(peer, token, &dir));
    let deadline = Instant::now() + timeout;
    let mut interval = INITIAL_POLL;
    let mut stamp = signature(&dir.state_path())?;
    let mut last_probe = Instant::now();
    let mut state = runner::status(&dir)?;
    loop {
        let now = Instant::now();
        let seen = signature(&dir.state_path())?;
        if stamp != seen || now.duration_since(last_probe) >= Duration::from_secs(1) {
            state = runner::status(&dir)?;
            interval = INITIAL_POLL;
            last_probe = now;
            stamp = seen;
        }
        if let Some(progress) = &mut progress {
            progress.report(&state.status, &dir).await;
        }
        let (_, reason) = classify(&dir, &state.status)?;
        if !in_progress(reason) || Instant::now() >= deadline {
            let result_dir = dir.clone();
            let mut result =
                tokio::task::spawn_blocking(move || super::result_envelope(&result_dir))
                    .await
                    .map_err(|error| error.to_string())??;
            let (terminal, reason) = classify(
                &dir,
                result["status"].as_str().ok_or("missing workflow status")?,
            )?;
            result["wait"] = json!({
                "terminal":terminal,
                "timedOut":in_progress(reason) && !timeout.is_zero() && Instant::now() >= deadline,
                "snapshot":timeout.is_zero(),
                "reason":reason
            });
            return Ok(result);
        }
        tokio::time::sleep_until(deadline.min(Instant::now() + interval)).await;
        interval = (interval * 2).min(MAX_POLL);
    }
}

fn signature(path: &Path) -> Result<(u64, SystemTime), String> {
    let metadata = fs::metadata(path).map_err(|error| error.to_string())?;
    Ok((
        metadata.len(),
        metadata.modified().map_err(|error| error.to_string())?,
    ))
}

fn in_progress(reason: &str) -> bool {
    matches!(reason, "running" | "starting")
}

fn classify(dir: &RunDir, status: &str) -> Result<(bool, &'static str), String> {
    match status {
        "completed" | "failed" | "stopped" | "interrupted" => Ok((true, "finished")),
        "prepared" => {
            let starting = runner::startup_pending(dir)
                || wf_store::RunLock::is_held(dir).map_err(|e| e.to_string())?;
            Ok((false, if starting { "starting" } else { "not-started" }))
        }
        "paused" => Ok((false, "paused")),
        "running" => Ok((false, "running")),
        other => Err(format!("unrecognized workflow state: {other}")),
    }
}

struct Progress {
    peer: Peer<RoleServer>,
    token: ProgressToken,
    model: wf_tui::RunModel,
    reader: wf_tui::EventReader,
    signature: Option<(u64, SystemTime)>,
    last_message: Option<String>,
    last_sent: Instant,
}

impl Progress {
    fn new(peer: Peer<RoleServer>, token: ProgressToken, dir: &RunDir) -> Self {
        Self {
            peer,
            token,
            model: wf_tui::RunModel::default(),
            reader: wf_tui::EventReader::open(dir.events_path()),
            signature: None,
            last_message: None,
            last_sent: Instant::now(),
        }
    }

    async fn report(&mut self, status: &str, dir: &RunDir) {
        let stamp = signature(&dir.events_path()).ok();
        if stamp != self.signature
            && let Ok(events) = self.reader.poll()
        {
            for event in &events {
                self.model.apply(event);
            }
            self.signature = stamp;
        }
        let running = self
            .model
            .agents
            .values()
            .filter(|agent| agent.state == Running)
            .count();
        let complete = self
            .model
            .agents
            .values()
            .filter(|agent| matches!(agent.state, Completed | Failed | Stopped))
            .count();
        let total = self.model.agents.len();
        let phase = self.model.current_phase.as_deref().unwrap_or(status);
        let message = format!(
            "{phase} {complete}/{total} · {running} running · {} known tokens",
            self.model.tokens()
        );
        if self.last_message.as_ref() == Some(&message)
            && self.last_sent.elapsed() < Duration::from_secs(3)
        {
            return;
        }
        let mut notification = ProgressNotificationParam::new(self.token.clone(), count(complete))
            .with_message(message.clone());
        if total > 0 {
            notification = notification.with_total(count(total));
        }
        let _ = tokio::time::timeout(
            Duration::from_millis(250),
            self.peer.notify_progress(notification),
        )
        .await;
        self.last_message = Some(message);
        self.last_sent = Instant::now();
    }
}

fn count(value: usize) -> f64 {
    f64::from(u32::try_from(value).unwrap_or(u32::MAX))
}

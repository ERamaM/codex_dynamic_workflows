//! Bounded completion return over the existing MCP request, without waking or reviving a thread.
use crate::{commands, runner};
use rmcp::{
    Peer, RoleServer,
    model::{ProgressNotificationParam, ProgressToken},
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    fs,
    future::Future,
    path::Path,
    pin::Pin,
    sync::{Mutex, OnceLock},
    time::{Duration, SystemTime},
};
use tokio::time::Instant;
use wf_core::RunEvent;
use wf_store::RunDir;
use wf_tui::AgentState::{Completed, Failed, Queued, Running, Stopped};

const FINAL_DESTINATIONS_LIMIT: usize = 1024;
const FINAL_KEYS_PER_DESTINATION: usize = 64;
const PROGRESS_MESSAGE_LIMIT: usize = 4096;

#[derive(Default)]
struct FinalLog {
    keys: BTreeSet<String>,
    order: VecDeque<String>,
}

impl FinalLog {
    fn claim(&mut self, key: &str) -> bool {
        if self.keys.contains(key) {
            return false;
        }
        self.keys.insert(key.to_owned());
        self.order.push_back(key.to_owned());
        while self.order.len() > FINAL_KEYS_PER_DESTINATION {
            if let Some(expired) = self.order.pop_front() {
                self.keys.remove(&expired);
            }
        }
        true
    }

    fn release(&mut self, key: &str) {
        if self.keys.remove(key)
            && let Some(position) = self.order.iter().position(|entry| entry == key)
        {
            self.order.remove(position);
        }
    }
}

#[derive(Default)]
struct FinalRegistry {
    destinations: BTreeMap<String, FinalLog>,
    order: VecDeque<String>,
}

impl FinalRegistry {
    fn claim(&mut self, destination: &str, key: &str) -> bool {
        if !self.destinations.contains_key(destination) {
            while self.destinations.len() >= FINAL_DESTINATIONS_LIMIT {
                let Some(expired) = self.order.pop_front() else {
                    break;
                };
                self.destinations.remove(&expired);
            }
            self.destinations
                .insert(destination.to_owned(), FinalLog::default());
        }
        if let Some(position) = self.order.iter().position(|entry| entry == destination) {
            self.order.remove(position);
        }
        self.order.push_back(destination.to_owned());
        self.destinations
            .get_mut(destination)
            .is_some_and(|log| log.claim(key))
    }

    fn release(&mut self, destination: &str, key: &str) {
        if let Some(log) = self.destinations.get_mut(destination) {
            log.release(key);
        }
    }
}

static FINAL_DELIVERIES: OnceLock<Mutex<FinalRegistry>> = OnceLock::new();

fn claim_final_delivery(destination: &str, key: &str) -> bool {
    let Some(lock) = FINAL_DELIVERIES
        .get_or_init(|| Mutex::new(FinalRegistry::default()))
        .lock()
        .ok()
    else {
        return true;
    };
    let mut registry = lock;
    registry.claim(destination, key)
}

fn release_final_delivery(destination: &str, key: &str) {
    if let Ok(mut registry) = FINAL_DELIVERIES
        .get_or_init(|| Mutex::new(FinalRegistry::default()))
        .lock()
    {
        registry.release(destination, key);
    }
}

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
const PROGRESS_COALESCE: Duration = Duration::from_millis(250);
const PROGRESS_HEARTBEAT: Duration = Duration::from_secs(3);
const PROGRESS_SEND_TIMEOUT: Duration = Duration::from_millis(250);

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
    progress: Option<(Peer<RoleServer>, ProgressToken, String)>,
) -> Result<Value, String> {
    wait_with_progress_cursor(root, id, timeout, progress, None).await
}

pub(super) async fn wait_with_progress_cursor(
    root: &Path,
    id: &str,
    timeout: Duration,
    progress: Option<(Peer<RoleServer>, ProgressToken, String)>,
    cursor: Option<&str>,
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
    let start_cursor = cursor
        .map(|value| {
            value
                .trim()
                .strip_prefix("v1:")
                .unwrap_or(value.trim())
                .parse::<usize>()
                .map_err(|_| {
                    "invalid cursor: expected the value returned by workflow_status".to_owned()
                })
        })
        .transpose()?;
    let mut progress = progress
        .filter(|_| !timeout.is_zero())
        .map(|(peer, token, connection)| {
            Progress::new(
                PeerDelivery::new(peer, connection),
                token,
                &dir,
                start_cursor,
            )
        });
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

fn bound_message(message: String) -> String {
    if message.len() <= PROGRESS_MESSAGE_LIMIT {
        return message;
    }
    let suffix = "...";
    if PROGRESS_MESSAGE_LIMIT <= suffix.len() {
        return message[..message.floor_char_boundary(PROGRESS_MESSAGE_LIMIT)].to_owned();
    }
    let end = message.floor_char_boundary(PROGRESS_MESSAGE_LIMIT - suffix.len());
    format!("{}{suffix}", &message[..end])
}

trait ProgressDelivery {
    fn destination(&self) -> String;

    fn notify<'a>(
        &'a mut self,
        notification: ProgressNotificationParam,
    ) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send + 'a>>;
}

struct PeerDelivery {
    peer: Option<Peer<RoleServer>>,
    destination: String,
}

impl PeerDelivery {
    fn new(peer: Peer<RoleServer>, destination: String) -> Self {
        Self {
            peer: Some(peer),
            destination,
        }
    }
}

impl ProgressDelivery for PeerDelivery {
    fn destination(&self) -> String {
        self.destination.clone()
    }

    fn notify<'a>(
        &'a mut self,
        notification: ProgressNotificationParam,
    ) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send + 'a>> {
        Box::pin(async move {
            let Some(peer) = self.peer.take() else {
                return Err("progress subscriber is closed".to_owned());
            };
            match peer.notify_progress(notification).await {
                Ok(()) => {
                    self.peer = Some(peer);
                    Ok(())
                }
                Err(error) => Err(error.to_string()),
            }
        })
    }
}

struct Progress<D: ProgressDelivery> {
    delivery: D,
    destination: String,
    token: ProgressToken,
    model: wf_tui::RunModel,
    reader: wf_tui::EventReader,
    signature: Option<(u64, SystemTime)>,
    last_message: Option<String>,
    last_sent: Option<Instant>,
    last_final: Option<String>,
    attempt: u32,
    run_started: bool,
    seen: usize,
    settled_base: usize,
    agents_base: usize,
    settled_count: usize,
    start_cursor: Option<usize>,
    closed: bool,
}

impl<D: ProgressDelivery> Progress<D> {
    fn new(delivery: D, token: ProgressToken, dir: &RunDir, start_cursor: Option<usize>) -> Self {
        let destination = delivery.destination();
        Self {
            delivery,
            destination,
            token,
            model: wf_tui::RunModel::default(),
            reader: wf_tui::EventReader::open(dir.events_path()),
            signature: None,
            last_message: None,
            last_sent: None,
            last_final: None,
            attempt: 1,
            run_started: false,
            seen: 0,
            settled_base: 0,
            agents_base: 0,
            settled_count: 0,
            start_cursor,
            closed: false,
        }
    }

    fn settled(model: &wf_tui::RunModel) -> usize {
        model
            .agents
            .values()
            .filter(|agent| matches!(agent.state, Completed | Failed | Stopped))
            .count()
    }

    fn refresh(&mut self, dir: &RunDir) {
        let stamp = signature(&dir.events_path()).ok();
        if stamp != self.signature
            && let Ok(events) = self.reader.poll()
        {
            for event in &events {
                if matches!(event, RunEvent::RunStarted { .. }) {
                    if self.run_started {
                        self.attempt = self.attempt.saturating_add(1);
                        self.settled_base =
                            self.settled_base.saturating_add(Self::settled(&self.model));
                        self.agents_base = self.agents_base.saturating_add(self.model.agents.len());
                    } else if !self.model.agents.is_empty() {
                        self.settled_base =
                            self.settled_base.saturating_add(Self::settled(&self.model));
                        self.agents_base = self.agents_base.saturating_add(self.model.agents.len());
                    }
                    self.run_started = true;
                }
                self.seen = self.seen.saturating_add(1);
                self.model.apply(event);
            }
            self.signature = stamp;
        }
        if let Some(start) = self.start_cursor
            && start > self.seen
        {
            // Cursors beyond the current durable log are stale (for example after
            // a reset or truncated log); resume with a full snapshot instead of
            // suppressing progress forever.
            self.start_cursor = None;
        }
    }
    fn counters(&self, status: &str, total: usize, terminal: bool) -> String {
        let running = self
            .model
            .agents
            .values()
            .filter(|agent| matches!(agent.state, Running | Queued))
            .count();
        let failed = self
            .model
            .agents
            .values()
            .filter(|agent| agent.state == Failed)
            .count();
        let skipped = self
            .model
            .agents
            .values()
            .filter(|agent| agent.state == Stopped)
            .count();
        let phase = self.model.current_phase.as_deref().unwrap_or(status);

        let message = if terminal {
            format!(
                "{phase} {}/{total} · {running} active · {failed} failed · {skipped} skipped · {} known tokens · cursor {}",
                self.settled_count,
                self.model.tokens(),
                self.seen
            )
        } else if total == 0 {
            format!(
                "{phase} 0 completed · 0 active · 0 failed · 0 skipped · {} known tokens · cursor {}",
                self.model.tokens(),
                self.seen
            )
        } else {
            format!(
                "{phase} {} completed · {total} discovered · {running} active · {failed} failed · {skipped} skipped · {} known tokens · cursor {}",
                self.settled_count,
                self.model.tokens(),
                self.seen
            )
        };
        bound_message(message)
    }
    async fn report(&mut self, status: &str, dir: &RunDir) {
        if self.closed {
            return;
        }
        self.refresh(dir);
        let settled = self.settled_base.saturating_add(Self::settled(&self.model));
        self.settled_count = self.settled_count.max(settled);
        let total = self.agents_base.saturating_add(self.model.agents.len());
        let terminal = matches!(status, "completed" | "failed" | "stopped" | "interrupted");
        let message = self.counters(status, total, terminal);
        let run_id = dir
            .path()
            .file_name()
            .and_then(std::ffi::OsStr::to_str)
            .unwrap_or_default();
        let token_key = serde_json::to_string(&self.token).unwrap_or_default();
        let delivery_key = format!("{token_key}:{run_id}:{}:{status}", self.attempt);
        let mut claimed_final = false;
        if terminal {
            if self.last_final.as_ref() == Some(&delivery_key) {
                return;
            }
            if !claim_final_delivery(&self.destination, &delivery_key) {
                return;
            }
            claimed_final = true;
        } else {
            if let Some(start) = self.start_cursor
                && self.seen <= start
            {
                return;
            }
            if let Some(last) = self.last_sent
                && last.elapsed() < PROGRESS_COALESCE
            {
                return;
            }
            if self.last_message.as_ref() == Some(&message)
                && self
                    .last_sent
                    .is_some_and(|last| last.elapsed() < PROGRESS_HEARTBEAT)
            {
                return;
            }
        }
        let mut notification =
            ProgressNotificationParam::new(self.token.clone(), count(self.settled_count))
                .with_message(message.clone());
        if terminal && total > 0 {
            notification = notification.with_total(count(total));
        }
        if let Ok(Ok(())) =
            tokio::time::timeout(PROGRESS_SEND_TIMEOUT, self.delivery.notify(notification)).await
        {
            if terminal {
                self.last_final = Some(delivery_key);
            } else {
                self.last_message = Some(message);
                self.last_sent = Some(Instant::now());
            }
        } else {
            if claimed_final {
                release_final_delivery(&self.destination, &delivery_key);
            }
            // Disconnecting a subscriber never stops the runner; drop the peer and stop pushes.
            self.closed = true;
        }
    }
}

fn count(value: usize) -> f64 {
    f64::from(u32::try_from(value).unwrap_or(u32::MAX))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)] // Focused completion fixtures and assertions only.
mod tests {
    use super::*;
    use std::sync::Arc;
    use wf_core::{AgentKey, AgentOutcome, AgentSpec, RunEvent};

    #[derive(Default)]
    struct FakeState {
        sent: Vec<Value>,
        attempts: Vec<Value>,
        failures_left: usize,
    }

    struct FakeDelivery {
        destination: String,
        state: Arc<Mutex<FakeState>>,
    }

    impl FakeDelivery {
        fn new(destination: &str, state: Arc<Mutex<FakeState>>) -> Self {
            Self {
                destination: destination.to_owned(),
                state,
            }
        }
    }

    impl ProgressDelivery for FakeDelivery {
        fn destination(&self) -> String {
            self.destination.clone()
        }

        fn notify<'a>(
            &'a mut self,
            notification: ProgressNotificationParam,
        ) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send + 'a>> {
            Box::pin(async move {
                let value = serde_json::to_value(&notification).map_err(|e| e.to_string())?;
                let mut state = self
                    .state
                    .lock()
                    .map_err(|_| "fake delivery lock poisoned".to_owned())?;
                state.attempts.push(value.clone());
                if state.failures_left > 0 {
                    state.failures_left -= 1;
                    return Err("fixture transport closed".into());
                }
                state.sent.push(value);
                Ok(())
            })
        }
    }

    fn token(value: &str) -> ProgressToken {
        serde_json::from_value(json!(value)).unwrap()
    }

    fn started(id: &str) -> RunEvent {
        let mut spec = AgentSpec::new("fixture");
        spec.phase = Some("Review".into());
        RunEvent::AgentStarted {
            id: id.into(),
            key: AgentKey(format!("key-{id}")),
            spec: Box::new(spec),
            attempt: 1,
            defaults: None,
        }
    }

    fn finished(id: &str) -> RunEvent {
        RunEvent::AgentFinished {
            id: id.into(),
            outcome: AgentOutcome::Completed {
                text: "ok".into(),
                value: None,
                worktree: None,
            },
        }
    }

    fn run_dir(root: &tempfile::TempDir, id: &str) -> RunDir {
        let dir = RunDir::create(root.path(), id).unwrap();
        wf_store::append_event(
            &dir,
            &RunEvent::RunStarted {
                run_id: id.into(),
                name: "m15-review".into(),
                phases: vec!["Review".into()],
            },
        )
        .unwrap();
        wf_store::append_event(
            &dir,
            &RunEvent::Phase {
                title: "Review".into(),
            },
        )
        .unwrap();
        dir
    }

    fn state() -> Arc<Mutex<FakeState>> {
        Arc::new(Mutex::new(FakeState::default()))
    }

    fn sent(state: &Arc<Mutex<FakeState>>) -> Vec<Value> {
        state.lock().unwrap().sent.clone()
    }

    #[tokio::test(start_paused = true)]
    async fn rapid_events_are_coalesced_with_monotonic_progress_and_stable_total_only() {
        let root = tempfile::tempdir().unwrap();
        let dir = run_dir(&root, "rapid-run");
        wf_store::append_event(&dir, &started("agent-1")).unwrap();
        wf_store::append_event(&dir, &started("agent-2")).unwrap();
        let state = state();
        let mut progress = Progress::new(
            FakeDelivery::new("rapid-peer", state.clone()),
            token("rapid-token"),
            &dir,
            None,
        );
        progress.report("running", &dir).await;
        assert_eq!(sent(&state).len(), 1);
        assert!(sent(&state)[0].get("total").is_none());

        wf_store::append_event(&dir, &finished("agent-1")).unwrap();
        wf_store::append_event(&dir, &finished("agent-2")).unwrap();
        // Rapid non-final changes stay coalesced inside the 250 ms window.
        progress.report("running", &dir).await;
        assert_eq!(sent(&state).len(), 1);

        tokio::time::advance(PROGRESS_COALESCE).await;
        progress.report("running", &dir).await;
        assert_eq!(sent(&state).len(), 2);
        assert!(sent(&state)[1].get("total").is_none());

        wf_store::append_event(&dir, &started("agent-3")).unwrap();
        wf_store::append_event(&dir, &finished("agent-3")).unwrap();
        // Final is immediate even inside the coalescing window.
        progress.report("completed", &dir).await;
        let sent = sent(&state);
        assert_eq!(sent.len(), 3);
        assert_eq!(sent[2]["total"], json!(3.0));
        let counts: Vec<f64> = sent
            .iter()
            .map(|value| value["progress"].as_f64().unwrap())
            .collect();
        assert_eq!(counts, vec![0.0, 2.0, 3.0]);
        assert!(counts.windows(2).all(|pair| pair[0] <= pair[1]));
    }

    #[tokio::test]
    async fn final_dedup_is_scoped_to_peer_destination_and_attempt() {
        let root = tempfile::tempdir().unwrap();
        let dir = run_dir(&root, "final-dedup-run");
        let first_state = state();
        let mut first = Progress::new(
            FakeDelivery::new("dedup-peer", first_state.clone()),
            token("dedup-token"),
            &dir,
            None,
        );
        first.report("completed", &dir).await;
        assert_eq!(sent(&first_state).len(), 1);

        let second_state = state();
        let mut second = Progress::new(
            FakeDelivery::new("dedup-peer", second_state.clone()),
            token("dedup-token"),
            &dir,
            None,
        );
        second.report("completed", &dir).await;
        assert_eq!(sent(&second_state), Vec::<Value>::new());

        let other_state = state();
        let mut other = Progress::new(
            FakeDelivery::new("other-dedup-peer", other_state.clone()),
            token("dedup-token"),
            &dir,
            None,
        );
        other.report("completed", &dir).await;
        assert_eq!(sent(&other_state).len(), 1);

        wf_store::append_event(
            &dir,
            &RunEvent::RunStarted {
                run_id: "final-dedup-run".into(),
                name: "m15-review".into(),
                phases: vec!["Review".into()],
            },
        )
        .unwrap();
        let attempt_state = state();
        let mut attempt = Progress::new(
            FakeDelivery::new("dedup-peer", attempt_state.clone()),
            token("dedup-token"),
            &dir,
            None,
        );
        attempt.report("completed", &dir).await;
        assert_eq!(sent(&attempt_state).len(), 1);
    }

    #[tokio::test]
    async fn two_subscribers_with_same_token_both_receive_final() {
        let root = tempfile::tempdir().unwrap();
        let dir = run_dir(&root, "two-subscribers-run");
        let first_state = state();
        let second_state = state();
        let mut first = Progress::new(
            FakeDelivery::new("subscriber-a", first_state.clone()),
            token("shared-token"),
            &dir,
            None,
        );
        let mut second = Progress::new(
            FakeDelivery::new("subscriber-b", second_state.clone()),
            token("shared-token"),
            &dir,
            None,
        );
        first.report("completed", &dir).await;
        second.report("completed", &dir).await;
        assert_eq!(sent(&first_state).len(), 1);
        assert_eq!(sent(&second_state).len(), 1);
    }

    #[tokio::test]
    async fn stale_and_current_cursors_resume_without_duplicate_or_suppressed_updates() {
        let root = tempfile::tempdir().unwrap();
        let dir = run_dir(&root, "cursor-run");
        let stale_state = state();
        let mut stale = Progress::new(
            FakeDelivery::new("stale-cursor-peer", stale_state.clone()),
            token("cursor-token"),
            &dir,
            Some(999),
        );
        stale.report("running", &dir).await;
        assert_eq!(sent(&stale_state).len(), 1);
        assert!(
            sent(&stale_state)[0]["message"]
                .as_str()
                .unwrap()
                .contains("cursor 2")
        );

        let current_state = state();
        let mut current = Progress::new(
            FakeDelivery::new("current-cursor-peer", current_state.clone()),
            token("cursor-token"),
            &dir,
            Some(2),
        );
        current.report("running", &dir).await;
        assert_eq!(sent(&current_state), Vec::<Value>::new());
        wf_store::append_event(
            &dir,
            &RunEvent::Phase {
                title: "Next".into(),
            },
        )
        .unwrap();
        current.report("running", &dir).await;
        assert_eq!(sent(&current_state).len(), 1);
    }

    #[tokio::test]
    async fn transport_failure_is_not_recorded_as_delivered_and_can_be_retried() {
        let root = tempfile::tempdir().unwrap();
        let dir = run_dir(&root, "transport-failure-run");
        let failed_state = state();
        failed_state.lock().unwrap().failures_left = 1;
        let mut failed = Progress::new(
            FakeDelivery::new("retry-peer", failed_state.clone()),
            token("retry-token"),
            &dir,
            None,
        );
        failed.report("completed", &dir).await;
        assert!(failed.closed);
        assert_eq!(sent(&failed_state), Vec::<Value>::new());
        assert_eq!(failed_state.lock().unwrap().attempts.len(), 1);

        let retry_state = state();
        let mut retry = Progress::new(
            FakeDelivery::new("retry-peer", retry_state.clone()),
            token("retry-token"),
            &dir,
            None,
        );
        retry.report("completed", &dir).await;
        let sent = sent(&retry_state);
        assert_eq!(sent.len(), 1);
        assert!(sent[0].get("total").is_none());
    }

    #[tokio::test]
    async fn bounded_message_keeps_utf8_and_byte_limit() {
        let root = tempfile::tempdir().unwrap();
        let dir = run_dir(&root, "bounded-message-run");
        wf_store::append_event(
            &dir,
            &RunEvent::Phase {
                title: "\u{754c}".repeat(3000),
            },
        )
        .unwrap();
        let state = state();
        let mut progress = Progress::new(
            FakeDelivery::new("bounded-peer", state.clone()),
            token("bounded-token"),
            &dir,
            None,
        );
        progress.report("running", &dir).await;
        let sent = sent(&state);
        assert_eq!(sent.len(), 1);
        let message = sent[0]["message"].as_str().unwrap();
        assert!(message.len() <= PROGRESS_MESSAGE_LIMIT);
        assert!(message.is_char_boundary(message.len()));
    }
}

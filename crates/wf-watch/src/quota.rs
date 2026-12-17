//! Durable, owner-bound quota alarms. They are only written under the run lease
//! and never start a workflow or keep an agent process alive.
use serde::{Deserialize, Serialize};
use std::{
    fmt, fs,
    io::Write,
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};
use wf_store::{RunDir, RunLock};

/// A reliable reset farther than this is not eligible for automatic resume.
pub const MAX_QUOTA_ALARM_WINDOW_MS: u64 = 24 * 60 * 60 * 1000;
/// After this many resets without observed progress the alarm returns to manual.
pub const MAX_QUOTA_NO_PROGRESS_RESETS: u32 = 2;
const ALARM_FILE: &str = "quota-alarm.json";
const ALARM_VERSION: u32 = 1;

pub trait QuotaClock: Send + Sync {
    fn now_utc_ms(&self) -> u64;
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct SystemQuotaClock;

impl QuotaClock for SystemQuotaClock {
    fn now_utc_ms(&self) -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| {
                u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)
            })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct ActiveQuotaAlarm {
    agent_id: String,
    armed_at_utc_ms: u64,
    reset_utc_ms: u64,
    expires_at_utc_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct QuotaAlarmRecord {
    version: u32,
    owner_digest: String,
    attempt: u64,
    no_progress_resets: u32,
    active: Option<ActiveQuotaAlarm>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_reason: Option<String>,
}

impl QuotaAlarmRecord {
    fn fresh(owner_digest: &str, attempt: u64) -> Self {
        Self {
            version: ALARM_VERSION,
            owner_digest: owner_digest.into(),
            attempt,
            no_progress_resets: 0,
            active: None,
            last_reason: None,
        }
    }
}

enum LoadedRecord {
    Missing,
    Valid(QuotaAlarmRecord),
    Corrupt(String),
}

/// Durable quota alarm bound to one owner digest and run attempt.
pub struct QuotaAlarm {
    dir: RunDir,
    owner_digest: String,
    attempt: u64,
    enabled: bool,
    clock: Arc<dyn QuotaClock>,
    state: Mutex<QuotaAlarmRecord>,
    notes: Mutex<Vec<String>>,
}

impl fmt::Debug for QuotaAlarm {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("QuotaAlarm")
            .field("dir", &self.dir)
            .field("attempt", &self.attempt)
            .field("enabled", &self.enabled)
            .finish_non_exhaustive()
    }
}

fn alarm_path(dir: &RunDir) -> std::path::PathBuf {
    dir.path().join(ALARM_FILE)
}

fn valid_owner_digest(owner_digest: &str) -> bool {
    !owner_digest.is_empty()
        && owner_digest.len() <= 256
        && owner_digest
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b':' | b'-' | b'_'))
}

fn valid_agent_id(agent_id: &str) -> bool {
    !agent_id.is_empty()
        && agent_id.len() <= 128
        && agent_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

fn valid_active(active: &ActiveQuotaAlarm) -> bool {
    valid_agent_id(&active.agent_id)
        && active.reset_utc_ms >= active.armed_at_utc_ms
        && active.expires_at_utc_ms >= active.reset_utc_ms
}

fn ensure_lease(dir: &RunDir) -> Result<(), String> {
    if RunLock::is_held(dir).map_err(|error| error.to_string())? {
        Ok(())
    } else {
        Err("quota alarm operation requires the run lease".into())
    }
}

fn load_record(dir: &RunDir) -> Result<LoadedRecord, String> {
    let path = alarm_path(dir);
    crate::session::refuse_links(&path)?;
    match fs::read(&path) {
        Ok(bytes) => match serde_json::from_slice::<QuotaAlarmRecord>(&bytes) {
            Ok(record) => Ok(LoadedRecord::Valid(record)),
            Err(error) => Ok(LoadedRecord::Corrupt(error.to_string())),
        },
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(LoadedRecord::Missing),
        Err(error) => Err(format!("{}: {error}", path.display())),
    }
}

fn persist_record(dir: &RunDir, record: &QuotaAlarmRecord) -> Result<(), String> {
    let path = alarm_path(dir);
    crate::session::refuse_links(&path)?;
    let parent = path.parent().ok_or("quota alarm path has no parent")?;
    let mut temp = tempfile::NamedTempFile::new_in(parent).map_err(|error| error.to_string())?;
    serde_json::to_writer(&mut temp, record).map_err(|error| error.to_string())?;
    temp.flush().map_err(|error| error.to_string())?;
    temp.as_file()
        .sync_all()
        .map_err(|error| error.to_string())?;
    temp.persist(&path).map_err(|error| error.to_string())?;
    Ok(())
}

fn discard(record: &mut QuotaAlarmRecord, reason: &str, message: String, notes: &mut Vec<String>) {
    record.active = None;
    record.last_reason = Some(reason.into());
    notes.push(message);
}

fn reconcile_loaded(
    record: &mut QuotaAlarmRecord,
    owner_digest: &str,
    attempt: u64,
    enabled: bool,
    now_utc_ms: u64,
    notes: &mut Vec<String>,
) -> bool {
    if record.version != ALARM_VERSION {
        *record = QuotaAlarmRecord::fresh(owner_digest, attempt);
        discard(
            record,
            "unsupported version",
            "discarded orphan quota alarm: unsupported state version".into(),
            notes,
        );
        return true;
    }
    if record.owner_digest != owner_digest {
        *record = QuotaAlarmRecord::fresh(owner_digest, attempt);
        discard(
            record,
            "owner mismatch",
            "discarded orphan quota alarm: owner mismatch".into(),
            notes,
        );
        return true;
    }
    let mut changed = false;
    if record.attempt != attempt {
        record.attempt = attempt;
        changed = true;
        if record.active.is_some() {
            notes.push("reconciled quota alarm after explicit run resume".into());
        }
    }
    if !enabled {
        record.no_progress_resets = 0;
        if record.active.take().is_some() {
            record.last_reason = Some("disabled".into());
            notes.push("discarded quota alarm: auto_resume_quota is disabled".into());
            changed = true;
        }
        return changed;
    }
    if record.no_progress_resets >= MAX_QUOTA_NO_PROGRESS_RESETS {
        if record.active.take().is_some() {
            record.last_reason = Some("no progress limit".into());
            notes.push(
                "discarded quota alarm: consecutive no-progress limit reached; manual resume required"
                    .into(),
            );
            changed = true;
        }
        return changed;
    }
    let Some(active) = record.active.clone() else {
        return changed;
    };
    if !valid_active(&active) {
        discard(
            record,
            "invalid state",
            "discarded quota alarm: invalid persisted alarm state".into(),
            notes,
        );
        return true;
    }
    if now_utc_ms >= active.expires_at_utc_ms {
        discard(
            record,
            "expired",
            "discarded quota alarm: expired".into(),
            notes,
        );
        return true;
    }
    if active.reset_utc_ms > now_utc_ms.saturating_add(MAX_QUOTA_ALARM_WINDOW_MS) {
        discard(
            record,
            "reset outside window",
            "discarded quota alarm: reset is more than 24 hours away".into(),
            notes,
        );
        return true;
    }
    changed
}

impl QuotaAlarm {
    /// Open and reconcile a durable alarm while the caller holds the run lease.
    /// `owner_digest` must be an opaque digest, never a raw caller identifier.
    /// # Errors
    /// Rejects invalid owner digests, missing leases and inaccessible state files.
    pub fn open(
        dir: &RunDir,
        owner_digest: &str,
        attempt: u64,
        enabled: bool,
        clock: Arc<dyn QuotaClock>,
    ) -> Result<Self, String> {
        if !valid_owner_digest(owner_digest) {
            return Err("quota alarm owner digest is invalid".into());
        }
        ensure_lease(dir)?;
        let now_utc_ms = clock.now_utc_ms();
        let mut notes = Vec::new();
        let (record, existed) = match load_record(dir)? {
            LoadedRecord::Missing => (QuotaAlarmRecord::fresh(owner_digest, attempt), false),
            LoadedRecord::Corrupt(error) => {
                let mut record = QuotaAlarmRecord::fresh(owner_digest, attempt);
                discard(
                    &mut record,
                    "corrupt state",
                    format!("discarded corrupt quota alarm state: {error}"),
                    &mut notes,
                );
                (record, true)
            }
            LoadedRecord::Valid(mut record) => {
                let changed = reconcile_loaded(
                    &mut record,
                    owner_digest,
                    attempt,
                    enabled,
                    now_utc_ms,
                    &mut notes,
                );
                if changed {
                    persist_record(dir, &record)?;
                }
                (record, false)
            }
        };
        let alarm = Self {
            dir: dir.clone(),
            owner_digest: owner_digest.into(),
            attempt,
            enabled,
            clock,
            state: Mutex::new(record),
            notes: Mutex::new(notes),
        };
        if existed {
            let state = alarm
                .state
                .lock()
                .map_err(|_| "quota alarm lock poisoned")?;
            persist_record(&alarm.dir, &state)?;
        }
        Ok(alarm)
    }

    fn push_note(&self, message: String) {
        if let Ok(mut notes) = self.notes.lock() {
            notes.push(message);
        }
    }

    #[must_use]
    pub fn drain_notes(&self) -> Vec<String> {
        self.notes
            .lock()
            .map(|mut notes| std::mem::take(&mut *notes))
            .unwrap_or_default()
    }

    /// Arm one deduplicated durable alarm for a reliable reset within 24 hours.
    /// Returns `false` when policy or limits require manual resume instead.
    /// # Errors
    /// Rejects missing leases, invalid agent ids and persistence failures.
    pub fn arm(&self, reset_utc_ms: u64, agent_id: &str) -> Result<bool, String> {
        ensure_lease(&self.dir)?;
        if !valid_agent_id(agent_id) {
            return Err("quota alarm agent id is invalid".into());
        }
        let now = self.clock.now_utc_ms();
        let mut state = self.state.lock().map_err(|_| "quota alarm lock poisoned")?;
        if !self.enabled {
            self.push_note("quota auto-resume is disabled; alarm not armed".into());
            return Ok(false);
        }
        if state.owner_digest != self.owner_digest || state.attempt != self.attempt {
            *state = QuotaAlarmRecord::fresh(&self.owner_digest, self.attempt);
        }
        if state.no_progress_resets >= MAX_QUOTA_NO_PROGRESS_RESETS {
            let changed = state.active.take().is_some();
            state.last_reason = Some("no progress limit".into());
            if changed {
                persist_record(&self.dir, &state)?;
            }
            self.push_note(
                "quota auto-resume stopped after two resets without progress; manual resume required"
                    .into(),
            );
            return Ok(false);
        }
        if let Err(outcome) = self.check_existing_alarm(&mut state, now, reset_utc_ms, agent_id)? {
            return Ok(outcome);
        }
        if reset_utc_ms <= now {
            self.push_note("quota reset time is not in the future; manual resume required".into());
            return Ok(false);
        }
        if reset_utc_ms.saturating_sub(now) > MAX_QUOTA_ALARM_WINDOW_MS {
            self.push_note("quota reset is more than 24 hours away; manual resume required".into());
            return Ok(false);
        }
        state.active = Some(ActiveQuotaAlarm {
            agent_id: agent_id.into(),
            armed_at_utc_ms: now,
            reset_utc_ms,
            expires_at_utc_ms: reset_utc_ms.saturating_add(MAX_QUOTA_ALARM_WINDOW_MS),
        });
        state.owner_digest.clone_from(&self.owner_digest);
        state.attempt = self.attempt;
        state.version = ALARM_VERSION;
        state.last_reason = None;
        persist_record(&self.dir, &state)?;
        Ok(true)
    }

    fn check_existing_alarm(
        &self,
        state: &mut QuotaAlarmRecord,
        now: u64,
        reset_utc_ms: u64,
        agent_id: &str,
    ) -> Result<Result<(), bool>, String> {
        let Some(active) = state.active.clone() else {
            return Ok(Ok(()));
        };
        if !valid_active(&active) || now >= active.expires_at_utc_ms {
            state.active = None;
            state.last_reason = Some("expired".into());
            persist_record(&self.dir, state)?;
            self.push_note("quota alarm expired; manual resume required".into());
            return Ok(Err(false));
        }
        if active.reset_utc_ms == reset_utc_ms && now < active.reset_utc_ms {
            if active.agent_id != agent_id {
                if let Some(current) = state.active.as_mut() {
                    current.agent_id = agent_id.into();
                }
                persist_record(&self.dir, state)?;
            }
            return Ok(Err(true));
        }
        if active.reset_utc_ms <= now {
            let next = state.no_progress_resets.saturating_add(1);
            state.no_progress_resets = next;
            state.active = None;
            if next >= MAX_QUOTA_NO_PROGRESS_RESETS {
                state.last_reason = Some("no progress limit".into());
                persist_record(&self.dir, state)?;
                self.push_note(
                    "quota auto-resume stopped after two consecutive resets without progress; manual resume required"
                        .into(),
                );
                return Ok(Err(false));
            }
            state.last_reason = Some("reset passed without progress".into());
            persist_record(&self.dir, state)?;
            if active.reset_utc_ms == reset_utc_ms {
                self.push_note("quota reset time has passed; manual resume required".into());
                return Ok(Err(false));
            }
        }
        Ok(Ok(()))
    }

    /// Cancel any active alarm after manual pause, stop, completion or invalidation.
    pub fn cancel(&self) {
        if ensure_lease(&self.dir).is_err() {
            return;
        }
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        if state.active.take().is_none() {
            return;
        }
        state.last_reason = Some("cancelled".into());
        if let Err(error) = persist_record(&self.dir, &state) {
            self.push_note(format!(
                "failed to persist quota alarm cancellation: {error}"
            ));
        }
        self.push_note("quota alarm cancelled by manual pause or stop".into());
    }

    /// Record progress so consecutive no-progress resets are counted from zero again.
    pub fn progress(&self) {
        if ensure_lease(&self.dir).is_err() {
            return;
        }
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        if state.no_progress_resets == 0 {
            return;
        }
        state.no_progress_resets = 0;
        if let Err(error) = persist_record(&self.dir, &state) {
            self.push_note(format!("failed to persist quota progress: {error}"));
        }
    }

    /// Return true once the durable reset time is reached and before expiry.
    #[must_use]
    pub fn due(&self) -> bool {
        if ensure_lease(&self.dir).is_err() {
            return false;
        }
        let now = self.clock.now_utc_ms();
        let Ok(mut state) = self.state.lock() else {
            return false;
        };
        if state.owner_digest != self.owner_digest || state.attempt != self.attempt {
            return false;
        }
        let Some(active) = state.active.clone() else {
            return false;
        };
        if !self.enabled {
            state.active = None;
            state.last_reason = Some("disabled".into());
            let _ = persist_record(&self.dir, &state);
            self.push_note("quota alarm discarded: auto_resume_quota is disabled".into());
            return false;
        }
        if !valid_active(&active) || now >= active.expires_at_utc_ms {
            state.active = None;
            state.last_reason = Some("expired".into());
            let _ = persist_record(&self.dir, &state);
            self.push_note("quota alarm expired; manual resume required".into());
            return false;
        }
        if active.reset_utc_ms > now.saturating_add(MAX_QUOTA_ALARM_WINDOW_MS) {
            state.active = None;
            state.last_reason = Some("reset outside window".into());
            let _ = persist_record(&self.dir, &state);
            self.push_note("quota alarm discarded: reset moved beyond 24-hour window".into());
            return false;
        }
        now >= active.reset_utc_ms
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)] // Disposable temp fixtures and test assertions only.
mod tests {
    use super::*;

    struct FakeClock(Mutex<u64>);

    impl FakeClock {
        fn new(now: u64) -> Arc<Self> {
            Arc::new(Self(Mutex::new(now)))
        }
        fn set(&self, now: u64) {
            *self.0.lock().unwrap() = now;
        }
    }

    impl QuotaClock for FakeClock {
        fn now_utc_ms(&self) -> u64 {
            *self.0.lock().unwrap()
        }
    }

    fn fixture(name: &str, now: u64) -> (tempfile::TempDir, RunDir, RunLock, Arc<FakeClock>) {
        let root = tempfile::tempdir().unwrap();
        let dir = RunDir::create(root.path(), name).unwrap();
        let lock = RunLock::acquire(&dir).unwrap();
        let clock = FakeClock::new(now);
        (root, dir, lock, clock)
    }

    fn open(dir: &RunDir, enabled: bool, attempt: u64, clock: Arc<FakeClock>) -> QuotaAlarm {
        QuotaAlarm::open(dir, "sha256:owner", attempt, enabled, clock).unwrap()
    }

    #[test]
    fn arms_dedupes_due_cancels_and_requires_the_run_lease() {
        let (_root, dir, _lock, clock) = fixture("quota-arm", 1_000_000);
        let alarm = open(&dir, true, 1, clock.clone());
        assert!(alarm.arm(1_060_000, "agent-1").unwrap());
        assert!(alarm.arm(1_060_000, "agent-1").unwrap());
        assert!(alarm.arm(1_060_000, "agent-2").unwrap());
        assert!(!alarm.due());
        clock.set(1_060_000);
        assert!(alarm.due());
        alarm.cancel();
        assert!(!alarm.due());
        let other_root = tempfile::tempdir().unwrap();
        let other = RunDir::create(other_root.path(), "quota-no-lease").unwrap();
        let unleased = QuotaAlarm::open(&other, "sha256:owner", 1, true, FakeClock::new(1_000_000));
        assert!(unleased.is_err());
    }

    #[test]
    fn rejects_disabled_past_and_beyond_window_resets_and_expires_old_alarms() {
        let (_root, dir, _lock, clock) = fixture("quota-window", 1_000_000);
        let disabled = open(&dir, false, 1, clock.clone());
        assert!(!disabled.arm(1_060_000, "agent-1").unwrap());
        let alarm = open(&dir, true, 1, clock.clone());
        assert!(!alarm.arm(999_999, "agent-1").unwrap());
        assert!(
            !alarm
                .arm(1_000_001 + MAX_QUOTA_ALARM_WINDOW_MS, "agent-1")
                .unwrap()
        );
        assert!(alarm.arm(1_060_000, "agent-1").unwrap());
        clock.set(1_060_000 + MAX_QUOTA_ALARM_WINDOW_MS);
        assert!(!alarm.due());
        let stored: QuotaAlarmRecord =
            serde_json::from_slice(&fs::read(alarm_path(&dir)).unwrap()).unwrap();
        assert!(stored.active.is_none());
        assert_eq!(stored.last_reason.as_deref(), Some("expired"));
    }

    #[test]
    fn clock_jump_forward_is_due_until_expiry_and_backward_beyond_window_discards() {
        let (_root, dir, _lock, clock) = fixture("quota-jump", 1_000_000);
        let alarm = open(&dir, true, 1, clock.clone());
        assert!(alarm.arm(87_000_000, "agent-1").unwrap());
        clock.set(90_000_000);
        assert!(alarm.due());
        clock.set(100_000);
        assert!(!alarm.due());
        let stored: QuotaAlarmRecord =
            serde_json::from_slice(&fs::read(alarm_path(&dir)).unwrap()).unwrap();
        assert!(stored.active.is_none());
    }

    #[test]
    fn two_consecutive_resets_without_progress_fall_back_to_manual_and_progress_resets_count() {
        let (_root, dir, _lock, clock) = fixture("quota-cap", 1_000_000);
        let alarm = open(&dir, true, 1, clock.clone());
        assert!(alarm.arm(1_100_000, "agent-1").unwrap());
        clock.set(1_100_000);
        assert!(alarm.due());
        assert!(!alarm.arm(1_100_000, "agent-1").unwrap());
        clock.set(1_100_001);
        assert!(alarm.arm(1_200_000, "agent-1").unwrap());
        clock.set(1_200_000);
        assert!(alarm.due());
        clock.set(1_200_001);
        assert!(!alarm.arm(1_300_000, "agent-1").unwrap());
        let _ = alarm.drain_notes();

        let (_root2, dir2, _lock2, clock2) = fixture("quota-progress", 1_000_000);
        let progressed = open(&dir2, true, 1, clock2.clone());
        assert!(progressed.arm(1_100_000, "agent-1").unwrap());
        clock2.set(1_100_000);
        assert!(progressed.due());
        clock2.set(1_100_001);
        progressed.progress();
        assert!(progressed.arm(1_200_000, "agent-1").unwrap());
        clock2.set(1_200_000);
        assert!(progressed.due());
        clock2.set(1_200_001);
        progressed.progress();
        assert!(progressed.arm(1_300_000, "agent-1").unwrap());
    }

    #[test]
    fn restart_reconciles_owner_and_attempt_and_rechecks_expiry() {
        let (_root, dir, lock, clock) = fixture("quota-restart", 1_000_000);
        let alarm = open(&dir, true, 1, clock.clone());
        assert!(alarm.arm(1_500_000, "agent-1").unwrap());
        drop(alarm);
        drop(lock);
        let restarted = {
            let lock = RunLock::acquire(&dir).unwrap();
            let resumed = open(&dir, true, 2, clock.clone());
            assert!(
                resumed
                    .drain_notes()
                    .iter()
                    .any(|n| n.contains("reconciled"))
            );
            clock.set(1_500_000);
            assert!(resumed.due());
            drop(lock);
            resumed
        };
        drop(restarted);
        let lock = RunLock::acquire(&dir).unwrap();
        let other_owner = QuotaAlarm::open(&dir, "sha256:other", 3, true, clock.clone()).unwrap();
        assert!(
            other_owner
                .drain_notes()
                .iter()
                .any(|n| n.contains("owner mismatch"))
        );
        assert!(!other_owner.due());
        drop(other_owner);
        drop(lock);

        let (_root2, dir2, _lock2, clock2) = fixture("quota-restart-expired", 1_000_000);
        let expired = open(&dir2, true, 1, clock2.clone());
        assert!(expired.arm(1_100_000, "agent-1").unwrap());
        drop(expired);
        clock2.set(1_100_000 + MAX_QUOTA_ALARM_WINDOW_MS + 1);
        let resumed = open(&dir2, true, 2, clock2.clone());
        assert!(resumed.drain_notes().iter().any(|n| n.contains("expired")));
        assert!(!resumed.due());
    }

    #[test]
    fn disabled_restart_discards_alarm_and_corrupt_state_is_replaced() {
        let (_root, dir, _lock, clock) = fixture("quota-disabled", 1_000_000);
        let alarm = open(&dir, true, 1, clock.clone());
        assert!(alarm.arm(1_500_000, "agent-1").unwrap());
        drop(alarm);
        let disabled = open(&dir, false, 2, clock.clone());
        assert!(
            disabled
                .drain_notes()
                .iter()
                .any(|n| n.contains("disabled"))
        );
        assert!(!disabled.due());
        drop(disabled);
        fs::write(alarm_path(&dir), b"{not json").unwrap();
        let recovered = open(&dir, true, 3, clock.clone());
        assert!(
            recovered
                .drain_notes()
                .iter()
                .any(|n| n.contains("corrupt"))
        );
        assert!(!recovered.due());
    }
}

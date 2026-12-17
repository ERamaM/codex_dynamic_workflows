//! Owner-bound production implementation of the engine quota wake contract.
use super::{RunConfig, WorkflowOwner};
use std::sync::Arc;
use wf_core::{EventSink, RunEvent, config::WorkflowConfig};
use wf_store::{JournalEntry, RunDir};
use wf_watch::{QuotaAlarm, SystemQuotaClock};

pub(super) struct RunnerQuotaWake {
    alarm: Option<Arc<QuotaAlarm>>,
    owner_valid: bool,
    sink: Option<Arc<dyn EventSink>>,
}

impl std::fmt::Debug for RunnerQuotaWake {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("RunnerQuotaWake")
            .field("owner_valid", &self.owner_valid)
            .field("has_alarm", &self.alarm.is_some())
            .finish_non_exhaustive()
    }
}

fn digest(with_owner: bool, owner: Option<&WorkflowOwner>) -> Result<String, String> {
    let mut bytes = b"codex-wf-quota-owner-v1\0".to_vec();
    if let Some(owner) = owner {
        bytes.extend(serde_json::to_vec(owner).map_err(|error| error.to_string())?);
    } else {
        bytes.extend_from_slice(b"no-owner");
    }
    let digest = crate::commands::digest(&bytes);
    Ok(if with_owner {
        format!("sha256:{digest}")
    } else {
        format!("none:{digest}")
    })
}

fn owner_binding(config: &RunConfig) -> Result<(String, bool), String> {
    let owner = config.owner.clone().or_else(|| {
        config
            .notification_session
            .clone()
            .map(WorkflowOwner::Hosted)
    });
    let valid = owner.is_some();
    Ok((digest(valid, owner.as_ref())?, valid))
}

fn current_attempt(entries: &[JournalEntry]) -> u64 {
    let revisions = entries
        .iter()
        .filter(|entry| matches!(entry, JournalEntry::ScriptRevision { .. }))
        .count();
    u64::try_from(revisions)
        .unwrap_or(u64::MAX)
        .saturating_add(1)
}

impl RunnerQuotaWake {
    pub(super) fn new(
        dir: &RunDir,
        config: &RunConfig,
        settings: &WorkflowConfig,
        entries: &[JournalEntry],
        sink: Arc<dyn EventSink>,
    ) -> Self {
        let mut wake = Self {
            alarm: None,
            owner_valid: false,
            sink: Some(sink),
        };
        let (owner_digest, owner_valid) = match owner_binding(config) {
            Ok(binding) => binding,
            Err(error) => {
                wake.note(format!("quota alarm unavailable: {error}"));
                return wake;
            }
        };
        wake.owner_valid = owner_valid;
        match QuotaAlarm::open(
            dir,
            &owner_digest,
            current_attempt(entries),
            settings.auto_resume_quota,
            Arc::new(SystemQuotaClock),
        ) {
            Ok(alarm) => wake.alarm = Some(Arc::new(alarm)),
            Err(error) => wake.note(format!("quota alarm unavailable: {error}")),
        }
        wake.flush_alarm_notes();
        wake
    }

    fn note(&self, message: String) {
        if let Some(sink) = &self.sink {
            let _ = sink.emit(&RunEvent::Limit { message });
        }
    }

    fn flush_alarm_notes(&self) {
        let Some(alarm) = &self.alarm else {
            return;
        };
        for note in alarm.drain_notes() {
            self.note(note);
        }
    }
}

impl wf_engine::QuotaWake for RunnerQuotaWake {
    fn arm(&self, reset_utc_ms: u64, agent_id: &str) -> Result<bool, String> {
        if !self.owner_valid {
            self.note("quota alarm not armed: workflow has no valid owner".into());
            return Ok(false);
        }
        let Some(alarm) = &self.alarm else {
            self.note("quota alarm not armed: durable alarm storage unavailable".into());
            return Ok(false);
        };
        let result = alarm.arm(reset_utc_ms, agent_id);
        self.flush_alarm_notes();
        result
    }

    fn cancel(&self) {
        if let Some(alarm) = &self.alarm {
            alarm.cancel();
            self.flush_alarm_notes();
        }
    }

    fn progress(&self) {
        if let Some(alarm) = &self.alarm {
            alarm.progress();
            self.flush_alarm_notes();
        }
    }

    fn due(&self) -> bool {
        let Some(alarm) = &self.alarm else {
            return false;
        };
        let due = alarm.due();
        self.flush_alarm_notes();
        due
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)] // Disposable temp fixtures and test assertions only.
mod tests {
    use super::*;
    use std::sync::Mutex;
    use std::time::{SystemTime, UNIX_EPOCH};
    use wf_watch::SessionRef;

    #[derive(Default)]
    struct Events(Mutex<Vec<RunEvent>>);

    impl EventSink for Events {
        fn emit(&self, event: &RunEvent) -> Result<(), String> {
            self.0.lock().unwrap().push(event.clone());
            Ok(())
        }
    }

    fn now_utc_ms() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis()
            .try_into()
            .unwrap()
    }

    fn owned_config() -> RunConfig {
        let mut config = RunConfig::new(std::env::temp_dir(), serde_json::Value::Null, None);
        config.owner = Some(WorkflowOwner::Hosted(SessionRef {
            host_id: "secret-host".into(),
            thread_id: "secret-thread".into(),
        }));
        config
    }

    #[test]
    fn owner_binding_hashes_raw_owner_and_marks_missing_owner_invalid() {
        let config = owned_config();
        let (owner_digest, valid) = owner_binding(&config).unwrap();
        assert!(valid);
        assert!(owner_digest.starts_with("sha256:"));
        assert!(!owner_digest.contains("secret-host"));
        assert!(!owner_digest.contains("secret-thread"));
        let missing = RunConfig::new(std::env::temp_dir(), serde_json::Value::Null, None);
        let (_, valid) = owner_binding(&missing).unwrap();
        assert!(!valid);
    }

    #[test]
    fn production_wake_arms_dedupes_cancels_and_persists_no_raw_owner() {
        let root = tempfile::tempdir().unwrap();
        let dir = RunDir::create(root.path(), "quota-wake").unwrap();
        let _lease = wf_store::RunLock::acquire(&dir).unwrap();
        let events = Arc::new(Events::default());
        let settings = WorkflowConfig {
            auto_resume_quota: true,
            ..WorkflowConfig::default()
        };
        let wake = RunnerQuotaWake::new(&dir, &owned_config(), &settings, &[], events);
        let reset = now_utc_ms() + 60_000;
        assert!(wf_engine::QuotaWake::arm(&wake, reset, "agent-1").unwrap());
        assert!(wf_engine::QuotaWake::arm(&wake, reset, "agent-1").unwrap());
        assert!(!wf_engine::QuotaWake::due(&wake));
        wf_engine::QuotaWake::cancel(&wake);
        assert!(!wf_engine::QuotaWake::due(&wake));
        let saved = std::fs::read_to_string(dir.path().join("quota-alarm.json")).unwrap();
        assert!(saved.contains("sha256:"));
        assert!(!saved.contains("secret-host"));
        assert!(!saved.contains("secret-thread"));
    }

    #[test]
    fn production_wake_is_opt_in_and_requires_an_owner() {
        let root = tempfile::tempdir().unwrap();
        let dir = RunDir::create(root.path(), "quota-opt-in").unwrap();
        let _lease = wf_store::RunLock::acquire(&dir).unwrap();
        let wake = RunnerQuotaWake::new(
            &dir,
            &owned_config(),
            &WorkflowConfig::default(),
            &[],
            Arc::new(Events::default()),
        );
        let reset = now_utc_ms() + 60_000;
        assert!(!wf_engine::QuotaWake::arm(&wake, reset, "agent-1").unwrap());

        let ownerless = RunConfig::new(std::env::temp_dir(), serde_json::Value::Null, None);
        let settings = WorkflowConfig {
            auto_resume_quota: true,
            ..WorkflowConfig::default()
        };
        let wake = RunnerQuotaWake::new(
            &dir,
            &ownerless,
            &settings,
            &[],
            Arc::new(Events::default()),
        );
        assert!(!wf_engine::QuotaWake::arm(&wake, reset, "agent-1").unwrap());
    }

    #[test]
    fn attempt_counts_script_revisions() {
        let revision = |revision| JournalEntry::ScriptRevision {
            revision,
            sha256: "fixture".into(),
        };
        assert_eq!(current_attempt(&[]), 1);
        assert_eq!(current_attempt(&[revision(1), revision(2)]), 3);
    }
}

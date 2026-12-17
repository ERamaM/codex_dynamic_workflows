use super::{AgentDirective, Scheduler};
use crate::EngineHost;
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, sync::Mutex, time::Duration};
use tokio::sync::{mpsc, oneshot, watch};
use wf_core::{AgentStatus, ControlAudit, ModelDefaults, SteerReceipt, SteerRequest};

const STEER_RECEIPT_TIMEOUT: Duration = Duration::from_secs(4);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct AgentProgress {
    pub(super) generation: u32,
    pub(super) live: bool,
}

#[allow(clippy::struct_excessive_bools)] // Independent control capabilities and lifecycle guards.
pub(super) struct AgentControl {
    pub(super) generation: u32,
    phase: Option<String>,
    activity: Option<String>,
    state: &'static str,
    pub(super) directive: watch::Sender<AgentDirective>,
    pub(super) next_overrides: Option<ModelDefaults>,
    steering: Option<mpsc::Sender<SteerRequest>>,
    steer_unsupported: bool,
    attempt_active: bool,
    steer_in_flight: bool,
    can_steer: bool,
    reason: Option<String>,
    finalizing: bool,
    progress: watch::Sender<AgentProgress>,
}

impl AgentControl {
    fn status(&self, id: &str) -> AgentStatus {
        AgentStatus {
            id: id.into(),
            generation: self.generation,
            state: self.state.into(),
            phase: self.phase.clone(),
            activity: self.activity.clone(),
            can_steer: self.can_steer,
            reason: self.reason.clone(),
        }
    }
}

pub(super) struct ControlLease<'a> {
    id: &'a str,
    controls: &'a Mutex<BTreeMap<String, AgentControl>>,
}

impl Drop for ControlLease<'_> {
    fn drop(&mut self) {
        if let Ok(mut controls) = self.controls.lock()
            && let Some(control) = controls.remove(self.id)
        {
            control.progress.send_replace(AgentProgress {
                generation: control.generation,
                live: false,
            });
        }
    }
}

pub(super) struct AttemptLease<'a> {
    scheduler: &'a Scheduler,
    id: &'a str,
    generation: u32,
}

impl<'a> AttemptLease<'a> {
    pub(super) const fn new(scheduler: &'a Scheduler, id: &'a str, generation: u32) -> Self {
        Self {
            scheduler,
            id,
            generation,
        }
    }
}

impl Drop for AttemptLease<'_> {
    fn drop(&mut self) {
        self.scheduler.end_attempt(self.id, self.generation);
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SteerOutcome {
    pub receipt: SteerReceipt,
    pub status: AgentStatus,
}

enum PreparedSteer {
    Immediate(SteerReceipt, AgentStatus),
    Reserved(mpsc::OwnedPermit<SteerRequest>, AgentStatus),
}

fn sha256_hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut encoded = String::with_capacity(64);
    for byte in Sha256::digest(bytes) {
        let _ = write!(encoded, "{byte:02x}");
    }
    encoded
}

fn check_generation(control: &AgentControl, id: &str, generation: u32) -> Result<(), String> {
    let current = control.generation;
    if current == generation {
        Ok(())
    } else {
        Err(format!(
            "stale agent generation for {id}: expected {current}, got {generation}"
        ))
    }
}

impl Scheduler {
    /// # Errors
    /// Reports an inactive agent or unavailable scheduler state.
    pub fn stop_agent(&self, id: &str) -> Result<(), String> {
        self.direct_sync(id, AgentDirective::Stop, None).map(|_| ())
    }

    /// # Errors
    /// Reports an inactive agent or unavailable scheduler state.
    pub fn restart_agent(&self, id: &str) -> Result<(), String> {
        self.restart_agent_with(id, ModelDefaults::default())
    }

    /// # Errors
    /// Reports an inactive agent, invalid overrides or unavailable scheduler state.
    pub fn restart_agent_with(&self, id: &str, overrides: ModelDefaults) -> Result<(), String> {
        overrides.validate()?;
        let generation = self.direct_sync(
            id,
            AgentDirective::Restart,
            (!overrides.is_empty()).then_some(overrides),
        )?;
        let audit = ControlAudit {
            agent_id: id.into(),
            generation,
            action: "restart".into(),
            message_sha256: None,
            receipt: "accepted".into(),
        };
        self.persist_control_audit_sync(&audit)
    }

    fn direct_sync(
        &self,
        id: &str,
        directive: AgentDirective,
        overrides: Option<ModelDefaults>,
    ) -> Result<u32, String> {
        let mut controls = self
            .controls
            .lock()
            .map_err(|_| "agent control lock poisoned")?;
        let control = controls
            .get_mut(id)
            .ok_or_else(|| format!("agent is not active: {id}"))?;
        if control.finalizing {
            return Err(format!("agent is finishing: {id}"));
        }
        match directive {
            AgentDirective::Stop => {
                if control.state == "restarting" {
                    return Err(format!("agent is restarting: {id}"));
                }
                control.directive.send_replace(AgentDirective::Stop);
                control.state = "stopping";
                control.can_steer = false;
                control.reason = Some("agent is stopping".into());
                control.steering = None;
            }
            AgentDirective::Restart => {
                if control.state == "stopping" {
                    return Err(format!("agent is stopping: {id}"));
                }
                if control.state == "restarting" {
                    return Err(format!("agent is already restarting: {id}"));
                }
                control.next_overrides = overrides;
                control.directive.send_replace(AgentDirective::Restart);
                control.state = "restarting";
                control.can_steer = false;
                control.reason = Some("agent is restarting".into());
                control.steering = None;
            }
            AgentDirective::None => {}
        }
        Ok(control.generation)
    }

    pub(super) fn register_control<'a>(
        &'a self,
        id: &'a str,
        phase: Option<String>,
    ) -> Result<(ControlLease<'a>, watch::Receiver<AgentDirective>), String> {
        let (directive, receiver) = watch::channel(AgentDirective::None);
        let (progress, _) = watch::channel(AgentProgress {
            generation: 1,
            live: true,
        });
        self.controls
            .lock()
            .map_err(|_| "agent control lock poisoned")?
            .insert(
                id.into(),
                AgentControl {
                    generation: 1,
                    phase,
                    activity: None,
                    state: "running",
                    directive,
                    next_overrides: None,
                    steering: None,
                    steer_unsupported: false,
                    attempt_active: false,
                    steer_in_flight: false,
                    can_steer: false,
                    reason: Some("agent is starting".into()),
                    finalizing: false,
                    progress,
                },
            );
        Ok((
            ControlLease {
                id,
                controls: &self.controls,
            },
            receiver,
        ))
    }

    pub(super) fn take_overrides(&self, id: &str) -> Result<Option<ModelDefaults>, String> {
        let mut controls = self
            .controls
            .lock()
            .map_err(|_| "agent control lock poisoned")?;
        Ok(controls
            .get_mut(id)
            .and_then(|control| control.next_overrides.take()))
    }

    pub(super) fn begin_generation(&self, id: &str, generation: u32) -> Result<(), String> {
        let mut controls = self
            .controls
            .lock()
            .map_err(|_| "agent control lock poisoned")?;
        let Some(control) = controls.get_mut(id) else {
            return Ok(());
        };
        if *control.directive.borrow() == AgentDirective::Restart {
            control.directive.send_replace(AgentDirective::None);
        }
        control.generation = generation;
        control.state = "running";
        control.attempt_active = false;
        control.steer_in_flight = false;
        control.can_steer = false;
        control.reason = Some("agent is starting".into());
        control.steering = None;
        Ok(())
    }

    pub(super) fn mark_attempt_active(
        &self,
        id: &str,
        generation: u32,
        steering: Option<mpsc::Sender<SteerRequest>>,
        can_steer: bool,
        reason: Option<String>,
        unsupported: bool,
    ) -> Result<(), String> {
        let mut controls = self
            .controls
            .lock()
            .map_err(|_| "agent control lock poisoned")?;
        let control = controls
            .get_mut(id)
            .ok_or_else(|| format!("agent control lost: {id}"))?;
        check_generation(control, id, generation)?;
        control.attempt_active = true;
        control.steering = steering;
        control.steer_unsupported = unsupported;
        control.steer_in_flight = false;
        control.can_steer = can_steer;
        control.reason = reason;
        if control.state != "stopping" && control.state != "restarting" {
            control.state = "running";
        }
        control.progress.send_replace(AgentProgress {
            generation,
            live: true,
        });
        Ok(())
    }

    pub(super) fn end_attempt(&self, id: &str, generation: u32) {
        let Ok(mut controls) = self.controls.lock() else {
            return;
        };
        let Some(control) = controls.get_mut(id) else {
            return;
        };
        if control.generation != generation {
            return;
        }
        control.attempt_active = false;
        control.steering = None;
        control.steer_in_flight = false;
        control.can_steer = false;
        if control.state == "running" {
            control.reason = Some("agent attempt is not active".into());
        }
    }

    pub(super) fn update_activity(&self, id: &str, activity: &'static str) {
        let Ok(mut controls) = self.controls.lock() else {
            return;
        };
        if let Some(control) = controls.get_mut(id) {
            control.activity = Some(activity.into());
        }
    }

    pub(super) fn pending_directive(
        &self,
        id: &str,
        generation: u32,
    ) -> Result<Option<AgentDirective>, String> {
        let controls = self
            .controls
            .lock()
            .map_err(|_| "agent control lock poisoned")?;
        let Some(control) = controls.get(id) else {
            return Ok(None);
        };
        if control.generation != generation {
            return Ok(None);
        }
        Ok(
            Some(*control.directive.borrow())
                .filter(|directive| *directive != AgentDirective::None),
        )
    }

    pub(super) fn commit_finish(
        &self,
        id: &str,
        generation: u32,
    ) -> Result<Option<AgentDirective>, String> {
        let mut controls = self
            .controls
            .lock()
            .map_err(|_| "agent control lock poisoned")?;
        let Some(control) = controls.get_mut(id) else {
            return Ok(None);
        };
        if control.generation != generation {
            return Ok(None);
        }
        match *control.directive.borrow() {
            AgentDirective::Stop => Ok(Some(AgentDirective::Stop)),
            AgentDirective::Restart => Ok(Some(AgentDirective::Restart)),
            AgentDirective::None => {
                control.finalizing = true;
                control.attempt_active = false;
                control.steering = None;
                control.can_steer = false;
                control.reason = Some("agent is finishing".into());
                control.state = "finishing";
                Ok(None)
            }
        }
    }

    pub(super) fn clear_restart(&self, id: &str, generation: u32) {
        let Ok(mut controls) = self.controls.lock() else {
            return;
        };
        let Some(control) = controls.get_mut(id) else {
            return;
        };
        if control.generation == generation
            && *control.directive.borrow() == AgentDirective::Restart
        {
            control.directive.send_replace(AgentDirective::None);
        }
    }

    /// # Errors
    /// Reports an unknown agent or a generation that is no longer current.
    pub fn inspect_agent(&self, id: &str, generation: u32) -> Result<AgentStatus, String> {
        let controls = self
            .controls
            .lock()
            .map_err(|_| "agent control lock poisoned")?;
        let control = controls
            .get(id)
            .ok_or_else(|| format!("agent is not active: {id}"))?;
        check_generation(control, id, generation)?;
        Ok(control.status(id))
    }

    /// # Errors
    /// Reports an inactive agent, stale generation or failed private audit persistence.
    pub async fn stop_agent_generation(&self, id: &str, generation: u32) -> Result<(), String> {
        let mut progress = {
            let mut controls = self
                .controls
                .lock()
                .map_err(|_| "agent control lock poisoned")?;
            let control = controls
                .get_mut(id)
                .ok_or_else(|| format!("agent is not active: {id}"))?;
            check_generation(control, id, generation)?;
            if control.finalizing {
                return Err(format!("agent is finishing: {id}"));
            }
            if control.state == "restarting" {
                return Err(format!("agent is restarting: {id}"));
            }
            let progress = control.progress.subscribe();
            if control.state != "stopping" {
                control.directive.send_replace(AgentDirective::Stop);
                control.state = "stopping";
                control.can_steer = false;
                control.reason = Some("agent is stopping".into());
                control.steering = None;
            }
            progress
        };
        loop {
            let state = *progress.borrow_and_update();
            if !state.live || state.generation > generation {
                return Ok(());
            }
            if progress.changed().await.is_err() {
                return Ok(());
            }
        }
    }

    /// # Errors
    /// Reports an inactive agent, stale generation, invalid overrides or failed audit persistence.
    pub async fn restart_agent_generation(
        &self,
        id: &str,
        generation: u32,
        overrides: ModelDefaults,
    ) -> Result<u32, String> {
        overrides.validate()?;
        let mut progress = {
            let mut controls = self
                .controls
                .lock()
                .map_err(|_| "agent control lock poisoned")?;
            let control = controls
                .get_mut(id)
                .ok_or_else(|| format!("agent is not active: {id}"))?;
            check_generation(control, id, generation)?;
            if control.finalizing {
                return Err(format!("agent is finishing: {id}"));
            }
            if control.state == "stopping" {
                return Err(format!("agent is stopping: {id}"));
            }
            if control.state == "restarting" {
                return Err(format!("agent is already restarting: {id}"));
            }
            let progress = control.progress.subscribe();
            control.next_overrides = (!overrides.is_empty()).then_some(overrides);
            control.directive.send_replace(AgentDirective::Restart);
            control.state = "restarting";
            control.can_steer = false;
            control.reason = Some("agent is restarting".into());
            control.steering = None;
            progress
        };
        let audit = ControlAudit {
            agent_id: id.into(),
            generation,
            action: "restart".into(),
            message_sha256: None,
            receipt: "accepted".into(),
        };
        <Scheduler as EngineHost>::control_audit(self, audit).await?;
        loop {
            let state = *progress.borrow_and_update();
            if state.generation > generation {
                return Ok(state.generation);
            }
            if !state.live {
                return Err(format!("agent ended before restart: {id}"));
            }
            progress
                .changed()
                .await
                .map_err(|_| format!("agent ended before restart: {id}"))?;
        }
    }

    fn prepare_steer(&self, id: &str, generation: u32) -> Result<PreparedSteer, String> {
        let supports = self.backend.supports_steer();
        let mut controls = self
            .controls
            .lock()
            .map_err(|_| "agent control lock poisoned")?;
        let control = controls
            .get_mut(id)
            .ok_or_else(|| format!("agent is not active: {id}"))?;
        check_generation(control, id, generation)?;
        if control.finalizing {
            return Err(format!("agent is finishing: {id}"));
        }
        if !supports {
            control.can_steer = false;
            control.reason = Some("backend does not support steering".into());
            return Ok(PreparedSteer::Immediate(
                SteerReceipt::Unsupported,
                control.status(id),
            ));
        }
        if control.state == "uncertain" {
            return Ok(PreparedSteer::Immediate(
                SteerReceipt::Rejected,
                control.status(id),
            ));
        }
        if control.steer_unsupported {
            return Ok(PreparedSteer::Immediate(
                SteerReceipt::Unsupported,
                control.status(id),
            ));
        }
        if matches!(control.state, "stopping" | "restarting") {
            return Ok(PreparedSteer::Immediate(
                SteerReceipt::Rejected,
                control.status(id),
            ));
        }
        if control.steer_in_flight {
            control.reason = Some("steer already in progress".into());
            return Ok(PreparedSteer::Immediate(
                SteerReceipt::Rejected,
                control.status(id),
            ));
        }
        if !control.attempt_active {
            control.reason = Some("agent attempt is not active".into());
            return Ok(PreparedSteer::Immediate(
                SteerReceipt::Rejected,
                control.status(id),
            ));
        }
        let Some(sender) = control.steering.clone() else {
            control.reason = Some("agent attempt is not active".into());
            return Ok(PreparedSteer::Immediate(
                SteerReceipt::Rejected,
                control.status(id),
            ));
        };
        let base = control.status(id);
        match sender.try_reserve_owned() {
            Ok(permit) => {
                control.steer_in_flight = true;
                Ok(PreparedSteer::Reserved(permit, base))
            }
            Err(mpsc::error::TrySendError::Full(_)) => {
                control.reason = Some("steer queue is full".into());
                Ok(PreparedSteer::Immediate(
                    SteerReceipt::Rejected,
                    control.status(id),
                ))
            }
            Err(mpsc::error::TrySendError::Closed(_)) => {
                control.state = "uncertain";
                control.can_steer = false;
                control.reason = Some("steer channel lost".into());
                Ok(PreparedSteer::Immediate(
                    SteerReceipt::Uncertain,
                    control.status(id),
                ))
            }
        }
    }

    fn apply_steer_receipt(
        &self,
        id: &str,
        generation: u32,
        receipt: SteerReceipt,
        fallback: AgentStatus,
    ) -> AgentStatus {
        let Ok(mut controls) = self.controls.lock() else {
            return fallback;
        };
        let Some(control) = controls.get_mut(id) else {
            return fallback;
        };
        if control.generation != generation {
            return fallback;
        }
        control.steer_in_flight = false;
        match receipt {
            SteerReceipt::Accepted => {
                if control.state == "running" {
                    control.reason = None;
                }
            }
            SteerReceipt::Unsupported => {
                control.steer_unsupported = true;
                control.can_steer = false;
                control.reason = Some("steering is unsupported".into());
            }
            SteerReceipt::Uncertain => {
                if control.state == "running" {
                    control.state = "uncertain";
                }
                control.can_steer = false;
                control.reason = Some("steer outcome uncertain".into());
            }
            SteerReceipt::Rejected => {
                control.reason = Some("steering was rejected".into());
            }
        }
        control.status(id)
    }

    async fn audit_steer(
        &self,
        id: &str,
        generation: u32,
        message_sha256: &str,
        receipt: SteerReceipt,
    ) -> Result<(), String> {
        let audit = ControlAudit {
            agent_id: id.into(),
            generation,
            action: "steer".into(),
            message_sha256: Some(message_sha256.into()),
            receipt: receipt.as_str().into(),
        };
        <Scheduler as EngineHost>::control_audit(self, audit).await
    }

    /// # Errors
    /// Reports invalid input, inactive agents, stale generations or audit failures.
    pub async fn steer_agent(
        &self,
        id: &str,
        generation: u32,
        message: String,
    ) -> Result<SteerOutcome, String> {
        wf_core::validate_steer_message(&message)?;
        let message_sha256 = sha256_hex(message.as_bytes());
        let prepared = self.prepare_steer(id, generation)?;
        match prepared {
            PreparedSteer::Immediate(receipt, status) => {
                self.audit_steer(id, generation, &message_sha256, receipt)
                    .await?;
                Ok(SteerOutcome { receipt, status })
            }
            PreparedSteer::Reserved(permit, fallback) => {
                // Invalidate reuse before the backend can observe the correction. A crash
                // between transmission and receipt must never replay a stale success.
                if let Some(sink) = &self.sink {
                    let intent = ControlAudit {
                        agent_id: id.into(),
                        generation,
                        action: "steer".into(),
                        message_sha256: Some(message_sha256.clone()),
                        receipt: "uncertain".into(),
                    };
                    sink.record_host_read_async(intent.to_host_read()?)
                        .await
                        .inspect_err(|error| self.fail(error.clone()))?;
                }
                let (tx, reply) = oneshot::channel();
                drop(permit.send(SteerRequest { message, reply: tx }));
                let receipt = match tokio::time::timeout(STEER_RECEIPT_TIMEOUT, reply).await {
                    Ok(Ok(receipt)) => receipt,
                    Ok(Err(_)) | Err(_) => SteerReceipt::Uncertain,
                };
                let status = self.apply_steer_receipt(id, generation, receipt, fallback);
                self.audit_steer(id, generation, &message_sha256, receipt)
                    .await?;
                Ok(SteerOutcome { receipt, status })
            }
        }
    }

    pub(super) fn persist_control_audit_sync(&self, audit: &ControlAudit) -> Result<(), String> {
        let read = audit.to_host_read()?;
        if let Some(sink) = &self.sink {
            sink.record_host_read(&read).inspect_err(|message| {
                self.fail(message.clone());
            })?;
        }
        self.store_audit(audit)
    }

    pub(super) async fn persist_control_audit(&self, audit: ControlAudit) -> Result<(), String> {
        let read = audit.to_host_read()?;
        if let Some(sink) = &self.sink {
            sink.record_host_read_async(read)
                .await
                .inspect_err(|message| {
                    self.fail(message.clone());
                })?;
        }
        self.store_audit(&audit)
    }

    fn store_audit(&self, audit: &ControlAudit) -> Result<(), String> {
        let mut audits = self
            .audits
            .lock()
            .map_err(|_| "control audit lock poisoned")?;
        if audits.len() >= 100_000 {
            return Err("control audit buffer limit reached".into());
        }
        audits.push(audit.clone());
        Ok(())
    }

    /// # Errors
    /// Reports a poisoned in-memory audit buffer.
    pub fn control_audits(&self) -> Result<Vec<ControlAudit>, String> {
        self.audits
            .lock()
            .map(|audits| audits.clone())
            .map_err(|_| "control audit lock poisoned".into())
    }
}

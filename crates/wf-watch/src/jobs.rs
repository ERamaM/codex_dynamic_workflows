use crate::{Schedule, ScheduleError, SessionRef, schedule::LIFETIME};
use serde::{Deserialize, Serialize};
use std::time::{Duration, SystemTime};
use wf_core::SessionStatus;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobEnd {
    Stopped,
    SessionClosed,
    Expired,
    MaxWakes,
    OnceCompleted,
    InvalidState,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobAction {
    Wait,
    Wake { final_notice: bool },
    Stopped(JobEnd),
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Job {
    pub id: String,
    pub session: SessionRef,
    pub prompt: String,
    pub schedule: Schedule,
    pub created_at: SystemTime,
    pub expires_at: SystemTime,
    pub max_wakes: u32,
    pub wakes: u32,
    pub limits: Vec<String>,
    next_at: Option<SystemTime>,
    pending: bool,
    final_notice: bool,
    end: Option<JobEnd>,
}
fn add(time: SystemTime, duration: Duration) -> Result<SystemTime, ScheduleError> {
    time.checked_add(duration)
        .ok_or_else(|| ScheduleError("schedule date overflows".into()))
}
fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

fn valid_prompt(prompt: &str) -> bool {
    !prompt.trim().is_empty() && prompt.len() <= 16 * 1024
}
impl Job {
    /// # Errors
    /// Rejects empty/oversized prompts, invalid ids, zero limits and overflowing dates.
    pub fn new(
        id: String,
        session: SessionRef,
        prompt: String,
        mut schedule: Schedule,
        now: SystemTime,
        max_wakes: u32,
    ) -> Result<Self, ScheduleError> {
        if !valid_id(&id) || !valid_id(&session.host_id) || !valid_id(&session.thread_id) {
            return Err(ScheduleError("invalid job id".into()));
        }
        if !valid_prompt(&prompt) || max_wakes == 0 {
            return Err(ScheduleError(
                "prompt required (max 16 KiB), max_wakes must be positive".into(),
            ));
        }
        let mut limits = vec![];
        if let Schedule::Every(duration) = &mut schedule {
            if duration.is_zero() || *duration > LIFETIME {
                return Err(ScheduleError(
                    "recurring interval must fit within seven-day lifetime".into(),
                ));
            }
            if *duration < Duration::from_mins(1) {
                *duration = Duration::from_mins(1);
                limits.push("interval rounded up to minimum 60 seconds".into());
            }
        }
        if max_wakes > 200 {
            limits.push("max_wakes capped at 200".into());
        }
        let due = match &schedule {
            Schedule::Once(at) => now.max(*at),
            _ => now,
        };
        if due > add(now, LIFETIME)? {
            return Err(ScheduleError(
                "one-off reminder cannot be scheduled more than seven days ahead".into(),
            ));
        }
        let expires_at = add(due, LIFETIME)?;
        let next_at = match &schedule {
            Schedule::Every(duration) => Some(add(now, *duration)?),
            Schedule::Cron(cron) => {
                cron.next_in_timezone(now, expires_at, &jiff::tz::TimeZone::system())?
            }
            Schedule::Once(_) => Some(due),
            Schedule::SelfPaced => Some(add(now, Duration::from_mins(1))?),
        };
        if next_at.is_none() {
            limits.push(
                "no cron occurrence before expiration; only the final expiration notice is due"
                    .into(),
            );
        }
        Ok(Self {
            id,
            session,
            prompt,
            schedule,
            created_at: now,
            expires_at,
            max_wakes: max_wakes.min(200),
            wakes: 0,
            limits,
            next_at,
            pending: false,
            final_notice: false,
            end: None,
        })
    }
    #[must_use]
    pub fn ended(&self) -> Option<JobEnd> {
        self.end
    }
    fn note(&mut self, message: &str) {
        if !self.limits.iter().any(|old| old == message) {
            self.limits.push(message.into());
        }
    }
    pub fn stop(&mut self, reason: JobEnd) {
        self.end = Some(reason);
        self.pending = false;
        self.next_at = None;
    }
    fn valid_bounds(&self) -> bool {
        let base = match self.schedule {
            Schedule::Once(at) => self.created_at.max(at),
            _ => self.created_at,
        };
        let valid_interval = !matches!(self.schedule,Schedule::Every(duration) if duration<Duration::from_mins(1) || duration>LIFETIME);
        valid_id(&self.id)
            && valid_id(&self.session.host_id)
            && valid_id(&self.session.thread_id)
            && valid_prompt(&self.prompt)
            && (1..=200).contains(&self.max_wakes)
            && self
                .created_at
                .checked_add(LIFETIME)
                .is_some_and(|limit| base <= limit)
            && valid_interval
            && self.expires_at >= self.created_at
            && base
                .checked_add(LIFETIME)
                .is_some_and(|latest| self.expires_at <= latest)
    }
    /// A busy turn retains only one pending wake. Expiration is a final external
    /// notice, never another execution of the approved prompt after its lifetime.
    pub fn tick(&mut self, now: SystemTime, state: SessionStatus) -> JobAction {
        if self.end.is_some() {
            return JobAction::Wait;
        }
        if state == SessionStatus::Closed {
            self.stop(JobEnd::SessionClosed);
            return JobAction::Stopped(JobEnd::SessionClosed);
        }
        if !self.valid_bounds() {
            self.note("invalid persisted schedule limits; job stopped");
            self.stop(JobEnd::InvalidState);
            return JobAction::Stopped(JobEnd::InvalidState);
        }
        if self.wakes >= self.max_wakes {
            self.note("max_wakes reached; job stopped");
            self.stop(JobEnd::MaxWakes);
            return JobAction::Stopped(JobEnd::MaxWakes);
        }
        if now >= self.expires_at {
            self.final_notice = true;
            self.pending = true;
        }
        if next_fire(self, now).is_some_and(|due| due <= now) {
            self.pending = true;
        }
        if self.pending && state == SessionStatus::Idle {
            JobAction::Wake {
                final_notice: self.final_notice,
            }
        } else {
            JobAction::Wait
        }
    }
    /// Acknowledge only after the local queue accepted the wake. Do not retry an
    /// ambiguous transport error as another wake with a different message id.
    /// # Errors
    /// Rejects missing pending delivery, ended jobs and overflowing dates.
    pub fn delivered(&mut self, now: SystemTime) -> Result<(), ScheduleError> {
        if !self.pending || self.end.is_some() {
            return Err(ScheduleError("job has no pending delivery".into()));
        }
        self.wakes = self.wakes.saturating_add(1);
        self.pending = false;
        if self.final_notice {
            self.note("seven-day lifetime expired; final notice sent");
            self.stop(JobEnd::Expired);
        } else if matches!(self.schedule, Schedule::Once(_)) {
            self.stop(JobEnd::OnceCompleted);
        } else if self.wakes >= self.max_wakes {
            self.note("max_wakes reached; job stopped");
            self.stop(JobEnd::MaxWakes);
        } else {
            // A late wall-clock adjustment must not select a time before the wake just delivered.
            let now = now.max(self.created_at).max(self.next_at.unwrap_or(now));
            self.next_at = match &self.schedule {
                Schedule::Every(duration) => Some(add(now, *duration)?),
                Schedule::Cron(cron) => {
                    cron.next_in_timezone(now, self.expires_at, &jiff::tz::TimeZone::system())?
                }
                Schedule::SelfPaced => {
                    self.note("self-paced fallback 3600 seconds unless schedule_wakeup sets the next delay");
                    Some(add(now, Duration::from_hours(1))?)
                }
                Schedule::Once(_) => None,
            };
        }
        Ok(())
    }
    /// # Errors
    /// Only an active, already approved self-paced job can select another delay.
    pub fn schedule_wakeup(
        &mut self,
        now: SystemTime,
        delay: Duration,
        stop: bool,
    ) -> Result<(), ScheduleError> {
        if self.end.is_some()
            || !matches!(self.schedule, Schedule::SelfPaced)
            || now >= self.expires_at
            || self.wakes >= self.max_wakes
            || !self.valid_bounds()
        {
            return Err(ScheduleError(
                "not inside an active approved self-paced loop".into(),
            ));
        }
        if stop {
            self.stop(JobEnd::Stopped);
            return Ok(());
        }
        let clamped = delay.clamp(Duration::from_mins(1), Duration::from_hours(1));
        if clamped != delay {
            self.note("self-paced delay clamped to 60..3600 seconds");
        }
        self.next_at = Some(add(now.max(self.created_at), clamped)?);
        self.pending = false;
        self.final_notice = false;
        Ok(())
    }
}
#[must_use]
pub fn next_fire(job: &Job, now: SystemTime) -> Option<SystemTime> {
    if job.end.is_some() || job.wakes >= job.max_wakes {
        return None;
    }
    if job.pending || now >= job.expires_at {
        return Some(now);
    }
    Some(job.next_at.unwrap_or(job.expires_at).min(job.expires_at))
}

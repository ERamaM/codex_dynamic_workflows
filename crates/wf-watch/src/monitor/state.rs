use super::{
    Batch, MonitorEnd, MonitorRate, MonitorSpec, RateDecision,
    lines::{Line, Lines},
};
use crate::{Delivery, MonitorEnvironment};
use std::{
    fs::{File, OpenOptions},
    io::Write,
    time::Duration,
};
use wf_core::{CommandEvent, RunEvent};

#[derive(Debug)]
pub(super) enum Input {
    Tick,
    Timeout,
    Chunk(Option<CommandEvent>),
    Exited(Result<Option<i32>, String>),
}
#[derive(Debug, PartialEq, Eq)]
enum TimeoutPhase {
    None,
    Pending,
    Recorded,
}
#[derive(Debug)]
pub(super) struct State {
    pub batch: Batch,
    pub end: Option<MonitorEnd>,
    pub receiving: bool,
    pub exited: bool,
    lines: Lines,
    rate: MonitorRate,
    events: u64,
    stderr: File,
    stderr_bytes: u64,
    source_finalized: bool,
    timeout: TimeoutPhase,
}
impl State {
    pub(super) fn new(spec: &MonitorSpec) -> Result<Self, String> {
        let parent = spec
            .stderr_path
            .parent()
            .ok_or("monitor trace parent missing")?;
        let stderr = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&spec.stderr_path)
            .map_err(|e| e.to_string())?;
        let event_path = parent.join("events.jsonl");
        crate::session::refuse_links(&event_path)?;
        let events = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(event_path)
            .map_err(|e| e.to_string())?;
        let mut batch = Batch::new(events, spec);
        batch.record(&RunEvent::RunStarted {
            run_id: spec.id.clone(),
            name: spec.description.clone(),
            phases: vec!["Monitor".into()],
        })?;
        batch.record(&RunEvent::Phase {
            title: "Monitor".into(),
        })?;
        if spec.environment == MonitorEnvironment::OutsideSandbox {
            batch.record(&RunEvent::Limit {
                message: "approved command executes outside the Codex sandbox".into(),
            })?;
        }
        Ok(Self {
            batch,
            end: None,
            receiving: true,
            exited: false,
            lines: Lines::default(),
            rate: MonitorRate::default(),
            events: 0,
            stderr,
            stderr_bytes: 0,
            source_finalized: false,
            timeout: TimeoutPhase::None,
        })
    }
    pub(super) fn failed(&self, reason: String) -> MonitorEnd {
        MonitorEnd::Failed {
            reason,
            events: self.events,
        }
    }
    pub(super) fn ready(&self) -> bool {
        self.exited && !self.receiving && self.source_finalized
    }
    fn line(&mut self, line: Line, now: Duration) -> Result<(), String> {
        self.events = self.events.saturating_add(1);
        match self.rate.observe(now) {
            RateDecision::Accept => {
                if line.truncated {
                    self.batch.record(&RunEvent::Limit {
                        message: "stdout line truncated at 4096 bytes".into(),
                    })?;
                }
                if line.invalid_utf8 {
                    self.batch.record(&RunEvent::Limit {
                        message: "invalid stdout UTF-8 replaced".into(),
                    })?;
                }
                self.batch.push(line.text, now, false)?;
            }
            RateDecision::Suppress => {}
            RateDecision::SuppressAndWarn => {
                let message = "More than 60 stdout lines per minute: events suppressed for this window; after three suppressed windows the monitor stops";
                self.batch.record(&RunEvent::Limit {
                    message: message.into(),
                })?;
                self.batch.push(message.into(), now, false)?;
            }
            RateDecision::Stop => {
                if self.end.is_none() {
                    self.end = Some(MonitorEnd::SuppressedTooManyEvents {
                        events: self.events,
                    });
                    let message = "Monitor stopped after three suppressed rate-limit windows";
                    self.batch.record(&RunEvent::Limit {
                        message: message.into(),
                    })?;
                    self.batch.push(message.into(), now, true)?;
                }
            }
        }
        Ok(())
    }
    fn chunk(&mut self, event: CommandEvent, now: Duration) -> Result<(), String> {
        match event {
            CommandEvent::Stdout(bytes) => {
                for byte in bytes {
                    if let Some(line) = self.lines.push(byte) {
                        self.line(line, now)?;
                    }
                }
            }
            CommandEvent::Stderr(bytes) => {
                self.stderr_bytes = self
                    .stderr_bytes
                    .saturating_add(u64::try_from(bytes.len()).map_err(|e| e.to_string())?);
                if self.stderr_bytes > 16 * 1024 * 1024 {
                    return Err("monitor stderr exceeded 16 MiB; monitor stopped".into());
                }
                self.stderr.write_all(&bytes).map_err(|e| e.to_string())?;
            }
        }
        Ok(())
    }
    fn finalize(&mut self, now: Duration) -> Result<(), String> {
        if !self.source_finalized && self.exited && !self.receiving {
            self.source_finalized = true;
            if let Some(line) = self.lines.finish() {
                self.line(line, now)?;
            }
            if self.batch.due.is_some() {
                self.batch.due = Some(now);
            }
        }
        if self.ready() && self.timeout == TimeoutPhase::Pending {
            self.timeout = TimeoutPhase::Recorded;
            let message = format!("Monitor timed out; observed {} stdout events", self.events);
            self.batch.record(&RunEvent::Limit {
                message: message.clone(),
            })?;
            self.batch.push(message, now, true)?;
            self.batch.due = Some(now);
            self.end = Some(MonitorEnd::TimedOut {
                events: self.events,
            });
        }
        Ok(())
    }
    pub(super) async fn sync_stderr(&self) -> Result<(), String> {
        let stderr = self.stderr.try_clone().map_err(|error| error.to_string())?;
        tokio::task::spawn_blocking(move || stderr.sync_all())
            .await
            .map_err(|error| error.to_string())?
            .map_err(|error| error.to_string())
    }
    pub(super) fn apply(
        &mut self,
        input: Input,
        now: Duration,
        spec: &MonitorSpec,
        delivery: &dyn Delivery,
    ) -> Option<MonitorEnd> {
        let result = match input {
            Input::Chunk(Some(event)) => self.chunk(event, now),
            Input::Chunk(None) => {
                self.receiving = false;
                Ok(())
            }
            Input::Exited(result) => {
                self.exited = true;
                if self.end.is_none() {
                    self.end = Some(match result {
                        Ok(code) => MonitorEnd::Exited {
                            code,
                            events: self.events,
                        },
                        Err(error) => self.failed(error),
                    });
                }
                Ok(())
            }
            Input::Tick => {
                match delivery.is_alive(&spec.session) {
                    Ok(false) => return Some(MonitorEnd::SessionClosed),
                    Err(error) => return Some(self.failed(error.to_string())),
                    Ok(true) => {}
                }
                Ok(())
            }
            Input::Timeout => {
                self.timeout = TimeoutPhase::Pending;
                self.end = Some(MonitorEnd::TimedOut {
                    events: self.events,
                });
                Ok(())
            }
        };
        if let Err(error) = result {
            return Some(self.failed(error));
        }
        if let Err(error) = self.finalize(now) {
            return Some(self.failed(error));
        }
        if self.ready()
            && let Some(
                MonitorEnd::Exited { events, .. }
                | MonitorEnd::SuppressedTooManyEvents { events }
                | MonitorEnd::Failed { events, .. },
            ) = self.end.as_mut()
        {
            *events = self.events;
        }
        None
    }
}

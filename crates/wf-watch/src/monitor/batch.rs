use crate::{Delivery, DeliveryError, MonitorSpec, wrap_external_event};
use std::{fs::File, io::Write, time::Duration};
use wf_core::RunEvent;

#[derive(Debug)]
pub(super) struct Batch {
    pub lines: Vec<String>,
    pub due: Option<Duration>,
    pub dropped: u64,
    events: File,
    written: u64,
}
impl Batch {
    pub(super) fn new(events: File) -> Self {
        Self {
            lines: vec![],
            due: None,
            dropped: 0,
            events,
            written: 0,
        }
    }
    pub(super) fn record(&mut self, event: &RunEvent) -> Result<(), String> {
        let mut bytes = serde_json::to_vec(event).map_err(|e| e.to_string())?;
        bytes.push(b'\n');
        self.written = self
            .written
            .saturating_add(u64::try_from(bytes.len()).map_err(|e| e.to_string())?);
        if self.written > 16 * 1024 * 1024 {
            return Err("monitor event log exceeded 16 MiB; monitor stopped".into());
        }
        self.events.write_all(&bytes).map_err(|e| e.to_string())
    }
    pub(super) fn push(
        &mut self,
        line: String,
        now: Duration,
        spec: &MonitorSpec,
    ) -> Result<(), String> {
        self.record(&RunEvent::Log {
            message: line.clone(),
        })?;
        if self.due.is_none() {
            self.due = Some(now + Duration::from_millis(200));
        }
        self.lines.push(line);
        if wrap_external_event(&spec.id, &spec.description, &self.lines).len() > 56 * 1024 {
            self.lines.pop();
            self.dropped = self.dropped.saturating_add(1);
        }
        Ok(())
    }
    pub(super) async fn send(
        &mut self,
        spec: &MonitorSpec,
        delivery: &dyn Delivery,
        now: Duration,
    ) -> Result<bool, DeliveryError> {
        if self.lines.is_empty() && self.dropped == 0 {
            self.due = None;
            return Ok(true);
        }
        let mut lines = self.lines.clone();
        if self.dropped > 0 {
            lines.push(format!(
                "{} lines coalesced to keep one bounded pending batch; inspect events.jsonl",
                self.dropped
            ));
        }
        let message = wrap_external_event(&spec.id, &spec.description, &lines);
        match delivery.send(&spec.session, &message).await {
            Ok(()) => {
                self.lines.clear();
                self.dropped = 0;
                self.due = None;
                Ok(true)
            }
            Err(DeliveryError::Busy) => {
                self.due = Some(now + Duration::from_secs(1));
                Ok(false)
            }
            Err(error) => Err(error),
        }
    }
}

use crate::{MonitorSpec, envelope::encoded_line_len, wrap_external_event};
use std::{fs::File, io::Write, time::Duration};
use wf_core::RunEvent;

#[derive(Debug)]
pub(super) struct Batch {
    lines: Vec<(String, usize)>,
    pub due: Option<Duration>,
    dropped: u64,
    line_bytes: usize,
    envelope_bytes: usize,
    events: File,
    written: u64,
}
pub(super) struct Receipt {
    count: usize,
    dropped: u64,
}

impl Batch {
    pub(super) fn new(events: File, spec: &MonitorSpec) -> Self {
        Self {
            lines: vec![],
            due: None,
            dropped: 0,
            line_bytes: 0,
            envelope_bytes: wrap_external_event(&spec.id, &spec.description, &[]).len(),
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
        terminal: bool,
    ) -> Result<(), String> {
        self.record(&RunEvent::Log {
            message: line.clone(),
        })?;
        if self.due.is_none() {
            self.due = Some(now + Duration::from_millis(200));
        }
        // Leave room for the coalescing note and a final stop/timeout notice.
        let reserved = if terminal { 128 } else { 512 };
        let bytes = encoded_line_len(&line);
        if self.envelope_bytes + self.line_bytes + bytes + reserved > 56 * 1024 {
            self.dropped = self.dropped.saturating_add(1);
        } else {
            self.line_bytes += bytes;
            self.lines.push((line, bytes));
        }
        Ok(())
    }
    pub(super) fn payload(&self, spec: &MonitorSpec) -> (Receipt, String) {
        let mut lines = self
            .lines
            .iter()
            .map(|(line, _)| line.clone())
            .collect::<Vec<_>>();
        if self.dropped > 0 {
            lines.push(format!(
                "{} lines coalesced to keep one bounded pending batch; inspect events.jsonl",
                self.dropped
            ));
        }
        (
            Receipt {
                count: self.lines.len(),
                dropped: self.dropped,
            },
            wrap_external_event(&spec.id, &spec.description, &lines),
        )
    }

    pub(super) fn acknowledge(&mut self, receipt: &Receipt, now: Duration) {
        for (_, bytes) in self.lines.drain(..receipt.count) {
            self.line_bytes -= bytes;
        }
        self.dropped -= receipt.dropped;
        self.due = (!self.lines.is_empty() || self.dropped != 0).then_some(now);
    }

    pub(super) fn defer(&mut self, now: Duration) {
        self.due = Some(now + Duration::from_secs(1));
    }
}

use std::time::Duration;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RateDecision {
    Accept,
    SuppressAndWarn,
    Suppress,
    Stop,
}
#[derive(Debug, Default)]
pub struct MonitorRate {
    start: Duration,
    lines: u64,
    suppressions: u8,
    suppressed: bool,
}
impl MonitorRate {
    pub fn observe(&mut self, now: Duration) -> RateDecision {
        if self.suppressions >= 3 {
            return RateDecision::Stop;
        }
        if now.saturating_sub(self.start) >= Duration::from_mins(1) {
            self.start = now;
            self.lines = 0;
            self.suppressed = false;
        }
        self.lines = self.lines.saturating_add(1);
        if self.lines <= 60 {
            return RateDecision::Accept;
        }
        if self.suppressed {
            return RateDecision::Suppress;
        }
        self.suppressed = true;
        self.suppressions = self.suppressions.saturating_add(1);
        if self.suppressions >= 3 {
            RateDecision::Stop
        } else {
            RateDecision::SuppressAndWarn
        }
    }
}
#[derive(Debug, Default)]
pub(super) struct Lines {
    bytes: Vec<u8>,
    truncated: bool,
}
#[derive(Debug)]
pub(super) struct Line {
    pub text: String,
    pub truncated: bool,
    pub invalid_utf8: bool,
}
impl Lines {
    pub(super) fn push(&mut self, byte: u8) -> Option<Line> {
        if byte == b'\n' {
            return Some(self.take());
        }
        if self.bytes.len() < 4096 {
            self.bytes.push(byte);
        } else {
            self.truncated = true;
        }
        None
    }
    pub(super) fn finish(&mut self) -> Option<Line> {
        if self.bytes.is_empty() && !self.truncated {
            None
        } else {
            Some(self.take())
        }
    }
    fn take(&mut self) -> Line {
        if !self.truncated && self.bytes.last() == Some(&b'\r') {
            self.bytes.pop();
        }
        if self.truncated
            && let Err(error) = std::str::from_utf8(&self.bytes)
            && error.error_len().is_none()
        {
            self.bytes.truncate(error.valid_up_to());
        }
        let invalid = std::str::from_utf8(&self.bytes).is_err();
        let mut text = String::from_utf8_lossy(&self.bytes).into_owned();
        if self.truncated {
            text.push_str(" [truncated at 4096 bytes]");
        }
        if invalid {
            text.push_str(" [invalid UTF-8 replaced]");
        }
        let line = Line {
            text,
            truncated: self.truncated,
            invalid_utf8: invalid,
        };
        self.bytes.clear();
        self.truncated = false;
        line
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn monitor_truncating_multibyte_utf8_at_4096_does_not_flag_invalid_utf8() {
        let text = "é".repeat(2047) + "界!\n";
        let mut lines = super::Lines::default();
        let line = text.bytes().find_map(|byte| lines.push(byte)).unwrap();
        assert!(line.truncated);
        assert!(!line.invalid_utf8);
        assert!(!line.text.contains('\u{fffd}'));
    }
}

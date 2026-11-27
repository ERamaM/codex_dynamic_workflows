use crate::CronExpr;
use serde::{Deserialize, Serialize};
use std::time::{Duration, SystemTime};

pub(crate) const LIFETIME: Duration = Duration::from_hours(7 * 24);
/// Explicit UTC timestamp for approval previews, without platform-specific debug output.
#[must_use]
pub fn format_utc(time: SystemTime) -> Option<String> {
    let duration = time.duration_since(SystemTime::UNIX_EPOCH).ok()?;
    let instant = jiff::Timestamp::new(
        i64::try_from(duration.as_secs()).ok()?,
        i32::try_from(duration.subsec_nanos()).ok()?,
    )
    .ok()?;
    let timestamp = instant.to_string();
    Some(
        timestamp
            .strip_suffix('Z')
            .map_or_else(|| timestamp.clone(), |value| format!("{value}+00:00")),
    )
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum Schedule {
    Every(Duration),
    Cron(CronExpr),
    Once(SystemTime),
    SelfPaced,
}
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("invalid schedule: {0}")]
pub struct ScheduleError(pub String);
#[derive(Debug, Clone)]
pub struct ParsedInterval {
    pub duration: Duration,
    pub notice: Option<String>,
}
/// # Errors
/// Rejects empty, zero, fractional, unknown-unit and overflowing durations.
pub fn parse_interval_report(text: &str) -> Result<ParsedInterval, ScheduleError> {
    let text = text.trim();
    let suffix = text
        .as_bytes()
        .last()
        .copied()
        .ok_or_else(|| ScheduleError("interval required".into()))?;
    let multiplier = match suffix {
        b's' => 1,
        b'm' => 60,
        b'h' => 3600,
        b'd' => 86400,
        _ => return Err(ScheduleError("use integer s, m, h or d units".into())),
    };
    let digits = text
        .get(..text.len() - 1)
        .ok_or_else(|| ScheduleError("invalid interval".into()))?;
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return Err(ScheduleError("positive integer interval required".into()));
    }
    let value = digits
        .parse::<u64>()
        .map_err(|e| ScheduleError(e.to_string()))?;
    let seconds = value
        .checked_mul(multiplier)
        .filter(|n| *n > 0)
        .ok_or_else(|| ScheduleError("interval is zero or overflows".into()))?;
    if Duration::from_secs(seconds) > LIFETIME {
        return Err(ScheduleError("interval cannot exceed seven days".into()));
    }
    Ok(ParsedInterval {
        duration: Duration::from_secs(seconds.max(60)),
        notice: (seconds < 60).then(|| "interval rounded up to minimum 60 seconds".into()),
    })
}
/// Use `parse_interval_report` for a user-facing preview of applied rounding.
/// # Errors
/// Rejects malformed, zero or overflowing intervals.
pub fn parse_interval(text: &str) -> Result<Duration, ScheduleError> {
    parse_interval_report(text).map(|value| value.duration)
}

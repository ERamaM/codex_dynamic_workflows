use crate::ScheduleError;
use jiff::{Timestamp, civil::DateTime, tz::TimeZone};
use serde::{Deserialize, Serialize};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, PartialEq, Eq)]
struct Field {
    values: Vec<bool>,
    restricted: bool,
}
impl Field {
    fn parse(text: &str, min: u32, max: u32, names: &[&str]) -> Result<Self, ScheduleError> {
        let weekday = names.first() == Some(&"sun");
        let number = |text: &str, end: bool| -> Result<u32, ScheduleError> {
            let value = text
                .bytes()
                .all(|byte| byte.is_ascii_digit())
                .then(|| text.parse::<u32>().ok())
                .flatten()
                .or_else(|| {
                    names
                        .iter()
                        .position(|name| name.eq_ignore_ascii_case(text))
                        .and_then(|i| u32::try_from(i).ok())
                        .map(|i| if weekday && end && i == 0 { 7 } else { i + min })
                })
                .ok_or_else(|| ScheduleError(format!("invalid cron number/name: {text}")))?;
            if !(min..=max).contains(&value) {
                return Err(ScheduleError(format!("cron field outside {min}..{max}")));
            }
            Ok(value)
        };
        let mut values =
            vec![false; usize::try_from(max + 1).map_err(|e| ScheduleError(e.to_string()))?];
        for item in text.split(',') {
            let (range, step) = match item.split_once('/') {
                Some((range, step)) => (
                    range,
                    step.bytes()
                        .all(|byte| byte.is_ascii_digit())
                        .then(|| step.parse::<usize>().ok())
                        .flatten()
                        .filter(|step| *step > 0)
                        .ok_or_else(|| ScheduleError("cron step must be positive".into()))?,
                ),
                None => (item, 1),
            };
            let natural_max = if weekday { 6 } else { max };
            let (start, end) = if range == "*" {
                (min, natural_max)
            } else if let Some((start, end)) = range.split_once('-') {
                let start = number(start, false)?;
                (start, number(end, start != 0)?)
            } else {
                let start = number(range, false)?;
                let start = if weekday && start == 7 && item.contains('/') {
                    0
                } else {
                    start
                };
                (
                    start,
                    if item.contains('/') {
                        natural_max
                    } else {
                        start
                    },
                )
            };
            if start > end {
                return Err(ScheduleError("descending cron range".into()));
            }
            for value in (start..=end).step_by(step) {
                let index = usize::try_from(value).map_err(|e| ScheduleError(e.to_string()))?;
                *values
                    .get_mut(index)
                    .ok_or_else(|| ScheduleError("invalid cron index".into()))? = true;
            }
        }
        Ok(Self {
            values,
            restricted: !text.contains('*'),
        })
    }
    fn contains(&self, value: u32) -> bool {
        usize::try_from(value)
            .ok()
            .and_then(|i| self.values.get(i))
            .copied()
            .unwrap_or(false)
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct CronExpr {
    text: String,
    fields: [Field; 5],
}
impl CronExpr {
    /// Five fields, ranges/lists/steps, month/weekday names, Sunday 0 or 7.
    /// # Errors
    /// Rejects invalid fields and expressions longer than 256 bytes.
    pub fn parse(text: &str) -> Result<Self, ScheduleError> {
        if text.len() > 256 {
            return Err(ScheduleError("cron exceeds 256 bytes".into()));
        }
        let parts: Vec<_> = text.split_whitespace().collect();
        let [minute, hour, day, month, weekday]: [&str; 5] = parts
            .try_into()
            .map_err(|_| ScheduleError("cron requires five fields".into()))?;
        Ok(Self {
            text: text.trim().into(),
            fields: [
                Field::parse(minute, 0, 59, &[])?,
                Field::parse(hour, 0, 23, &[])?,
                Field::parse(day, 1, 31, &[])?,
                Field::parse(
                    month,
                    1,
                    12,
                    &[
                        "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct",
                        "nov", "dec",
                    ],
                )?,
                Field::parse(
                    weekday,
                    0,
                    7,
                    &["sun", "mon", "tue", "wed", "thu", "fri", "sat"],
                )?,
            ],
        })
    }
    fn matches(&self, date: DateTime) -> bool {
        let [minute, hour, day, month, weekday] = &self.fields;
        let dom = day.contains(u32::from(date.day().unsigned_abs()));
        let sunday_index = u32::from(date.weekday().to_sunday_zero_offset().unsigned_abs());
        let dow = weekday.contains(sunday_index) || (sunday_index == 0 && weekday.contains(7));
        minute.contains(u32::from(date.minute().unsigned_abs()))
            && hour.contains(u32::from(date.hour().unsigned_abs()))
            && month.contains(u32::from(date.month().unsigned_abs()))
            && if day.restricted && weekday.restricted {
                dom || dow
            } else {
                dom && dow
            }
    }
    /// Search strictly after `after` and before `until`, in the supplied local zone.
    /// UTC-minute traversal naturally skips missing and includes repeated DST times.
    /// # Errors
    /// Rejects pre-epoch/out-of-range times and search windows exceeding eight days.
    pub fn next_in_timezone(
        &self,
        after: SystemTime,
        until: SystemTime,
        zone: &TimeZone,
    ) -> Result<Option<SystemTime>, ScheduleError> {
        let start = after
            .duration_since(UNIX_EPOCH)
            .map_err(|e| ScheduleError(e.to_string()))?
            .as_secs();
        let end = until
            .duration_since(UNIX_EPOCH)
            .map_err(|e| ScheduleError(e.to_string()))?;
        if end.as_secs().saturating_sub(start) > 8 * 86400 {
            return Err(ScheduleError("cron search exceeds eight-day bound".into()));
        }
        let mut candidate = (start / 60)
            .checked_add(1)
            .and_then(|n| n.checked_mul(60))
            .ok_or_else(|| ScheduleError("cron time overflows".into()))?;
        while Duration::from_secs(candidate) < end {
            let seconds = i64::try_from(candidate).map_err(|e| ScheduleError(e.to_string()))?;
            let instant = Timestamp::from_second(seconds)
                .map_err(|error| ScheduleError(error.to_string()))?;
            if self.matches(zone.to_datetime(instant)) {
                return UNIX_EPOCH
                    .checked_add(Duration::from_secs(candidate))
                    .map(Some)
                    .ok_or_else(|| ScheduleError("cron result overflows".into()));
            }
            candidate = candidate
                .checked_add(60)
                .ok_or_else(|| ScheduleError("cron time overflows".into()))?;
        }
        Ok(None)
    }
}
impl TryFrom<String> for CronExpr {
    type Error = ScheduleError;
    fn try_from(text: String) -> Result<Self, Self::Error> {
        Self::parse(&text)
    }
}
impl From<CronExpr> for String {
    fn from(cron: CronExpr) -> Self {
        cron.text
    }
}

#![allow(clippy::unwrap_used)] // Simulated time and deterministic schedule assertions only.
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use wf_core::SessionStatus;
use wf_watch::{
    CronExpr, Job, JobAction, JobEnd, Schedule, SessionRef, next_fire, parse_interval,
    parse_interval_report,
};
fn time(seconds: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(seconds)
}
fn job(schedule: Schedule, max: u32) -> Job {
    Job::new(
        "job".into(),
        SessionRef {
            thread_id: "thread".into(),
            host_id: "host".into(),
        },
        "approved scope".into(),
        schedule,
        time(0),
        max,
    )
    .unwrap()
}
#[test]
fn parse_interval_accepts_units_and_rejects_invalid() {
    for (text, seconds) in [("5m", 300), ("2h", 7200), ("1d", 86400), ("60s", 60)] {
        assert_eq!(parse_interval(text).unwrap(), Duration::from_secs(seconds));
    }
    for text in ["", "0s", "-1m", "1.5m", "m", "5x", "999999999999999999999d"] {
        assert!(parse_interval(text).is_err(), "{text}");
    }
}
#[test]
fn sub_minute_interval_rounds_up_and_reports_it() {
    let interval = parse_interval_report("30s").unwrap();
    assert_eq!(interval.duration, Duration::from_secs(60));
    assert!(interval.notice.is_some());
    assert!(parse_interval_report("1m").unwrap().notice.is_none());
}
#[test]
fn cron_fires_in_local_time_and_day_fields_follow_crontab_or() {
    let zone = jiff::tz::offset(2).to_time_zone();
    let after = timestamp("2026-11-07T08:59:00+02:00");
    let until = after + Duration::from_hours(24);
    let cron = CronExpr::parse("0 9 * * *").unwrap();
    assert_eq!(
        cron.next_in_timezone(after, until, &zone).unwrap(),
        Some(after + Duration::from_mins(1))
    );
    let sunday_or_7th = CronExpr::parse("0 9 7 * 0").unwrap();
    assert_eq!(
        sunday_or_7th.next_in_timezone(after, until, &zone).unwrap(),
        Some(after + Duration::from_mins(1))
    );
    for invalid in [
        "* * * *",
        "61 * * * *",
        "*/0 * * * *",
        "* * * 0 *",
        "* * * * 8",
    ] {
        assert!(CronExpr::parse(invalid).is_err());
    }
}

#[test]
fn cron_weekday_step_does_not_hit_sunday_and_allows_mon_sun() {
    use jiff::tz::TimeZone;
    let saturday = timestamp("2026-11-07T23:59:00Z");
    let sunday = saturday + Duration::from_mins(1);
    let monday = sunday + Duration::from_hours(24);
    assert_eq!(
        CronExpr::parse("0 0 * * 1/2")
            .unwrap()
            .next_in_timezone(saturday, monday + Duration::from_mins(1), &TimeZone::UTC)
            .unwrap(),
        Some(monday)
    );
    assert_eq!(
        CronExpr::parse("0 0 * * mon-sun")
            .unwrap()
            .next_in_timezone(saturday, monday, &TimeZone::UTC)
            .unwrap(),
        Some(sunday)
    );
    assert_eq!(
        CronExpr::parse("0 0 * * sun")
            .unwrap()
            .next_in_timezone(saturday, sunday, &TimeZone::UTC)
            .unwrap(),
        None
    );
}

#[test]
fn cron_rejects_plus_sign_and_survives_backward_clock_jump() {
    for invalid in ["+1 * * * *", "*/+2 * * * *", "* * * * +1"] {
        assert!(CronExpr::parse(invalid).is_err(), "{invalid}");
    }
    let start = time(600);
    let mut scheduled = Job::new(
        "job".into(),
        SessionRef {
            thread_id: "thread".into(),
            host_id: "host".into(),
        },
        "approved".into(),
        Schedule::Cron(CronExpr::parse("* * * * *").unwrap()),
        start,
        20,
    )
    .unwrap();
    assert!(matches!(
        scheduled.tick(time(660), SessionStatus::Idle),
        JobAction::Wake { .. }
    ));
    scheduled.delivered(time(120)).unwrap();
    assert!(next_fire(&scheduled, time(120)).is_some_and(|next| next > start));
}

#[test]
fn once_schedule_respects_max_horizon_and_valid_bounds_checks_prompt() {
    let mut scheduled = job(Schedule::Once(time(60)), 20);
    let beyond = time(7 * 86400 + 1);
    assert!(
        Job::new(
            "later".into(),
            scheduled.session.clone(),
            "approved".into(),
            Schedule::Once(beyond),
            time(0),
            20
        )
        .is_err()
    );
    assert!(parse_interval_report("8d").is_err());
    scheduled.prompt.clear();
    assert_eq!(
        scheduled.tick(time(60), SessionStatus::Idle),
        JobAction::Stopped(JobEnd::InvalidState)
    );
}
#[test]
fn recurring_job_expires_after_seven_days_with_final_fire() {
    let mut job = job(Schedule::Every(Duration::from_mins(1)), 200);
    let deadline = time(7 * 86400);
    assert_eq!(
        job.tick(deadline, SessionStatus::Idle),
        JobAction::Wake { final_notice: true }
    );
    job.delivered(deadline).unwrap();
    assert_eq!(job.ended(), Some(JobEnd::Expired));
    assert_eq!(next_fire(&job, deadline + Duration::from_mins(1)), None);
}
#[test]
fn missed_fires_coalesce_into_one() {
    let mut job = job(Schedule::Every(Duration::from_mins(1)), 200);
    for minute in 1..=10 {
        assert_eq!(
            job.tick(time(minute * 60), SessionStatus::Busy),
            JobAction::Wait
        );
    }
    assert_eq!(job.wakes, 0);
    assert_eq!(
        job.tick(time(601), SessionStatus::Idle),
        JobAction::Wake {
            final_notice: false
        }
    );
    job.delivered(time(601)).unwrap();
    assert_eq!(job.wakes, 1);
    assert_eq!(job.tick(time(602), SessionStatus::Idle), JobAction::Wait);
    assert_eq!(next_fire(&job, time(602)), Some(time(661)));
}
#[test]
fn max_wakes_stops_job_and_reports_it() {
    let mut job = job(Schedule::Every(Duration::from_mins(1)), 1);
    assert_eq!(
        job.tick(time(60), SessionStatus::Idle),
        JobAction::Wake {
            final_notice: false
        }
    );
    job.delivered(time(60)).unwrap();
    assert_eq!(job.ended(), Some(JobEnd::MaxWakes));
    assert!(job.limits.iter().any(|text| text.contains("max_wakes")));
    assert_eq!(next_fire(&job, time(1000)), None);
    let capped = self::job(Schedule::Every(Duration::from_mins(1)), 999);
    assert_eq!(capped.max_wakes, 200);
    assert!(
        capped
            .limits
            .iter()
            .any(|text| text.contains("capped at 200"))
    );
}
#[test]
fn closed_session_stops_jobs_without_resuming() {
    let mut job = job(Schedule::Every(Duration::from_mins(1)), 200);
    assert_eq!(
        job.tick(time(60), SessionStatus::Closed),
        JobAction::Stopped(JobEnd::SessionClosed)
    );
    assert_eq!(next_fire(&job, time(61)), None);
    assert_eq!(job.wakes, 0);
}
#[test]
fn persisted_jobs_cannot_extend_lifetime_or_shorten_minimum_interval() {
    let mut extended = job(Schedule::Every(Duration::from_mins(1)), 200);
    extended.expires_at = time(8 * 86400);
    assert_eq!(
        extended.tick(time(60), SessionStatus::Idle),
        JobAction::Stopped(JobEnd::InvalidState)
    );
    let mut too_fast = job(Schedule::Every(Duration::from_mins(1)), 200);
    too_fast.schedule = Schedule::Every(Duration::from_secs(1));
    assert_eq!(
        too_fast.tick(time(60), SessionStatus::Idle),
        JobAction::Stopped(JobEnd::InvalidState)
    );
}
#[test]
fn self_paced_delay_is_bounded_and_once_only_fires_once() {
    let mut job = job(Schedule::SelfPaced, 200);
    job.schedule_wakeup(time(0), Duration::from_secs(3), false)
        .unwrap();
    assert_eq!(next_fire(&job, time(0)), Some(time(60)));
    job.schedule_wakeup(time(0), Duration::from_hours(2), false)
        .unwrap();
    assert_eq!(next_fire(&job, time(0)), Some(time(3600)));
    job.schedule_wakeup(time(0), Duration::ZERO, true).unwrap();
    assert_eq!(job.ended(), Some(JobEnd::Stopped));
    let mut once = self::job(Schedule::Once(time(10)), 200);
    assert!(
        once.schedule_wakeup(time(0), Duration::from_mins(1), false)
            .is_err()
    );
    assert_eq!(
        once.tick(time(10), SessionStatus::Idle),
        JobAction::Wake {
            final_notice: false
        }
    );
    once.delivered(time(10)).unwrap();
    assert_eq!(once.ended(), Some(JobEnd::OnceCompleted));
}

fn timestamp(iso: &str) -> SystemTime {
    let instant = iso.parse::<jiff::Timestamp>().unwrap();
    time(u64::try_from(instant.as_second()).unwrap())
}

#[test]
fn cron_skips_missing_and_runs_both_repeated_minutes_at_dst_transitions() {
    let eastern = jiff::tz::TimeZone::get("America/New_York").unwrap();
    let spring = CronExpr::parse("30 2 * * *").unwrap();
    assert_eq!(
        spring
            .next_in_timezone(
                timestamp("2026-03-08T00:00:00-05:00"),
                timestamp("2026-03-10T00:00:00-04:00"),
                &eastern,
            )
            .unwrap(),
        Some(timestamp("2026-03-09T02:30:00-04:00"))
    );
    let autumn = CronExpr::parse("30 1 * * *").unwrap();
    let early = timestamp("2026-11-01T01:30:00-04:00");
    let late = timestamp("2026-11-01T01:30:00-05:00");
    let end = timestamp("2026-11-01T03:00:00-05:00");
    assert_eq!(
        autumn
            .next_in_timezone(early - Duration::from_mins(1), end, &eastern)
            .unwrap(),
        Some(early)
    );
    assert_eq!(
        autumn.next_in_timezone(early, end, &eastern).unwrap(),
        Some(late)
    );
}

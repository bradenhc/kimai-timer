// Copyright (c) 2026 Braden Hitchcock - MIT License (see LICENSE file for details)

//! Reads the dates and times a user gives for a period of work, from flags or interactive
//! pickers, shared by `kt add` and `kt amend`.
//!
//! Dates are `YYYY-MM-DD` and times `HH:MM`, both in local time. Unless the user allows the future
//! (`--future`), a date after today or a time after now on today is refused, and the pickers stop
//! at now.

use anyhow::{Result, anyhow, bail};
use chrono::{DateTime, Local, NaiveDate, NaiveDateTime, NaiveTime, Timelike, Utc};
use inquire::{DateSelect, Select};

/// Prompts the user to select a date from a picker in the console.
///
/// The `today` and `allow_future` parameters control whether dates are capped at today. When
/// `starting` is `Some`, the picker opens on that date — used to pre-seed the end date with
/// the already-chosen start date.
///
pub(super) fn select_date(
    prompt: &str,
    today: NaiveDate,
    starting: Option<NaiveDate>,
    allow_future: bool,
) -> Result<NaiveDate> {
    let mut picker = DateSelect::new(prompt);
    if let Some(sd) = starting {
        picker = picker.with_starting_date(sd);
    }
    if !allow_future {
        picker = picker.with_max_date(today);
    }
    Ok(picker.prompt()?)
}

/// Parses a date string supplied via a CLI flag, enforcing the future restriction when needed.
///
/// Returns a descriptive error if the string is malformed or the date is in the future without
/// `--future` being set.
///
pub(super) fn parse_date(
    s: &str,
    flag: &str,
    today: NaiveDate,
    allow_future: bool,
) -> Result<NaiveDate> {
    let date = NaiveDate::parse_from_str(s, "%Y-%m-%d")
        .map_err(|_| anyhow!("invalid {flag}: '{s}' (expected YYYY-MM-DD)"))?;
    if !allow_future && date > today {
        bail!("{flag} '{s}' is in the future: pass --future to allow it");
    }
    Ok(date)
}

/// Parses a time string supplied via a CLI flag, enforcing the future restriction when needed.
///
/// Accepts any valid `HH:MM` (not restricted to 3-minute boundaries, unlike the interactive
/// picker). Returns a normalized zero-padded `HH:MM` string consistent with `select_time`.
///
pub(super) fn parse_time_flag(
    s: &str,
    flag: &str,
    date: NaiveDate,
    now: DateTime<Local>,
    allow_future: bool,
) -> Result<String> {
    let t = NaiveTime::parse_from_str(s, "%H:%M")
        .map_err(|_| anyhow!("invalid {flag}: '{s}' (expected HH:MM)"))?;
    if !allow_future && date == now.date_naive() {
        let now_mins = now.hour() * 60 + now.minute();
        let provided_mins = t.hour() * 60 + t.minute();
        if provided_mins > now_mins {
            bail!("{flag} '{s}' is in the future: pass --future to allow it");
        }
    }
    Ok(format!("{:02}:{:02}", t.hour(), t.minute()))
}

/// Prompts the user to select a time from a list in the console.
///
/// Times are offered in 3-minute increments to keep the list short; use the `--start-time` and
/// `--end-time` flags for any other minute. When today is selected without `--future`, the cap
/// is snapped down to the nearest 3-minute boundary at or before the current minute. When
/// `starting` is `Some`, the list opens on that minute, which is offered even when it is off the
/// grid or past the cap, so a current value can always be kept.
///
pub(super) fn select_time(
    prompt: &str,
    date: NaiveDate,
    now: DateTime<Local>,
    allow_future: bool,
    starting: Option<NaiveTime>,
) -> Result<String> {
    let today = now.date_naive();

    let raw_cap: u16 = if !allow_future && date == today {
        u16::try_from(now.hour() * 60 + now.minute()).unwrap_or(1439)
    } else {
        1439
    };
    let cap = (raw_cap / 3) * 3;

    let (times, cursor) = time_options_from(cap, starting);

    Ok(Select::new(prompt, times)
        .with_starting_cursor(cursor)
        .prompt()?)
}

/// Builds the selectable times up to `cap_minutes`, as [`build_time_options`] does, plus the
/// minute of `starting` when it is off the grid or past the cap, and returns them with the index
/// of `starting` (or 0 without one).
///
fn time_options_from(cap_minutes: u16, starting: Option<NaiveTime>) -> (Vec<String>, usize) {
    let mut times = build_time_options(cap_minutes);
    let Some(starting) = starting else {
        return (times, 0);
    };

    let starting = format!("{:02}:{:02}", starting.hour(), starting.minute());
    let cursor = match times.binary_search(&starting) {
        Ok(i) => i,
        Err(i) => {
            times.insert(i, starting);
            i
        }
    };

    (times, cursor)
}

/// Builds the list of selectable time strings from `00:00` up to and including `cap_minutes`.
///
/// `cap_minutes` must already be snapped to a 3-minute boundary by the caller; this function
/// only filters and formats.
///
pub(super) fn build_time_options(cap_minutes: u16) -> Vec<String> {
    (0u16..1440)
        .step_by(3)
        .filter(|&m| m <= cap_minutes)
        .map(|m| format!("{:02}:{:02}", m / 60, m % 60))
        .collect()
}

/// Combines `date` and `time_str` (HH:MM) into a UTC timestamp using the local timezone.
///
pub(super) fn combine_date_time(date: NaiveDate, time_str: &str) -> Result<DateTime<Utc>> {
    let mut parts = time_str.split(':');
    let hours: u32 = parts
        .next()
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| anyhow!("invalid time format: {time_str}"))?;
    let minutes: u32 = parts
        .next()
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| anyhow!("invalid time format: {time_str}"))?;

    let t = NaiveTime::from_hms_opt(hours, minutes, 0)
        .ok_or_else(|| anyhow!("invalid time: {hours:02}:{minutes:02}"))?;

    combine_naive(NaiveDateTime::new(date, t))
}

/// Turns a local date and time into a UTC timestamp, failing if it is not one moment in the local
/// timezone (in a daylight saving gap or overlap).
///
pub(super) fn combine_naive(at: NaiveDateTime) -> Result<DateTime<Utc>> {
    at.and_local_timezone(Local)
        .single()
        .ok_or_else(|| anyhow!("ambiguous or invalid local datetime: {at}"))
        .map(|dt| dt.with_timezone(&Utc))
}

/// Fails unless `end` is after `start`, as every period of work with an end must be.
///
pub(super) fn require_end_after_start(start: DateTime<Utc>, end: DateTime<Utc>) -> Result<()> {
    if end <= start {
        bail!("end time must be after start time");
    }
    Ok(())
}

// -------------------------------------------------------------------------------------------------
// END OF LOGIC - MODULE UNIT TESTS BELOW HERE
// -------------------------------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_time_options_full_day() {
        let times = build_time_options(1437);
        assert_eq!(times.len(), 480);
        assert_eq!(times.first().map(String::as_str), Some("00:00"));
        assert_eq!(times.last().map(String::as_str), Some("23:57"));
    }

    #[test]
    fn build_time_options_past_date_snaps_to_1437() {
        // cap 1439 floors to (1439/3)*3 = 1437, giving the same full grid as allow_future
        let cap = (1439u16 / 3) * 3;
        let times = build_time_options(cap);
        assert_eq!(times.len(), 480);
        assert_eq!(times.last().map(String::as_str), Some("23:57"));
    }

    #[test]
    fn build_time_options_now_on_3min_boundary() {
        // now = 14:06 → raw_cap = 846, snaps to (846/3)*3 = 846; last entry must be "14:06"
        let cap = (846u16 / 3) * 3;
        let times = build_time_options(cap);
        assert_eq!(times.last().map(String::as_str), Some("14:06"));
        assert!(!times.contains(&"14:09".to_string()));
    }

    #[test]
    fn build_time_options_now_between_boundaries() {
        // now = 14:07 → raw_cap = 847, snaps to (847/3)*3 = 846; last entry must be "14:06"
        let cap = (847u16 / 3) * 3;
        let times = build_time_options(cap);
        assert_eq!(times.last().map(String::as_str), Some("14:06"));
        assert!(!times.contains(&"14:09".to_string()));
    }

    #[test]
    fn build_time_options_midnight() {
        // now = 00:00 → raw_cap = 0, snaps to 0; only "00:00" in the list
        let cap = 0u16;
        let times = build_time_options(cap);
        assert_eq!(times.len(), 1);
        assert_eq!(times[0], "00:00");
    }

    #[test]
    fn time_options_open_on_the_starting_minute() {
        let at = |h, m| NaiveTime::from_hms_opt(h, m, 42);

        let (times, cursor) = time_options_from(1437, at(9, 3));
        assert_eq!((times.len(), times[cursor].as_str()), (480, "09:03"));

        let (times, cursor) = time_options_from(1437, at(9, 4));
        assert_eq!((times.len(), times[cursor].as_str()), (481, "09:04"));
        assert_eq!(times[cursor - 1..=cursor + 1], ["09:03", "09:04", "09:06"]);

        let (times, cursor) = time_options_from(600, at(23, 0));
        assert_eq!(
            (times.last().unwrap().as_str(), cursor),
            ("23:00", times.len() - 1)
        );

        assert_eq!(time_options_from(600, None).1, 0);
    }

    #[test]
    fn parse_date_valid_past() {
        let today = NaiveDate::from_ymd_opt(2026, 6, 27).unwrap();
        let past = NaiveDate::from_ymd_opt(2026, 6, 1).unwrap();
        let result = parse_date("2026-06-01", "--start-date", today, false);
        assert_eq!(result.unwrap(), past);
    }

    #[test]
    fn parse_date_rejects_future_without_flag() {
        let today = NaiveDate::from_ymd_opt(2026, 6, 27).unwrap();
        let err = parse_date("2099-01-01", "--start-date", today, false).unwrap_err();
        assert!(err.to_string().contains("--start-date"));
        assert!(err.to_string().contains("--future"));
    }

    #[test]
    fn parse_date_accepts_future_with_flag() {
        let today = NaiveDate::from_ymd_opt(2026, 6, 27).unwrap();
        let result = parse_date("2099-01-01", "--start-date", today, true);
        assert!(result.is_ok());
    }

    #[test]
    fn parse_date_rejects_malformed_string() {
        let today = NaiveDate::from_ymd_opt(2026, 6, 27).unwrap();
        let err = parse_date("27/06/2026", "--start-date", today, false).unwrap_err();
        assert!(err.to_string().contains("expected YYYY-MM-DD"));
    }

    #[test]
    fn parse_date_rejects_invalid_month() {
        let today = NaiveDate::from_ymd_opt(2026, 6, 27).unwrap();
        let err = parse_date("2026-13-01", "--start-date", today, false).unwrap_err();
        assert!(err.to_string().contains("expected YYYY-MM-DD"));
    }

    #[test]
    fn parse_time_flag_valid_time() {
        let date = NaiveDate::from_ymd_opt(2026, 1, 1).unwrap();
        let now: DateTime<Local> = Local::now();
        let result = parse_time_flag("09:00", "--start-time", date, now, false);
        assert_eq!(result.unwrap(), "09:00");
    }

    #[test]
    fn parse_time_flag_normalises_output() {
        let date = NaiveDate::from_ymd_opt(2026, 1, 1).unwrap();
        let now: DateTime<Local> = Local::now();
        let result = parse_time_flag("9:00", "--start-time", date, now, false);
        assert_eq!(result.unwrap(), "09:00");
    }

    #[test]
    fn parse_time_flag_accepts_off_boundary() {
        let date = NaiveDate::from_ymd_opt(2026, 1, 1).unwrap();
        let now: DateTime<Local> = Local::now();
        let result = parse_time_flag("14:07", "--start-time", date, now, false);
        assert_eq!(result.unwrap(), "14:07");
    }

    #[test]
    fn parse_time_flag_rejects_malformed() {
        let date = NaiveDate::from_ymd_opt(2026, 1, 1).unwrap();
        let now: DateTime<Local> = Local::now();
        let err = parse_time_flag("9am", "--start-time", date, now, false).unwrap_err();
        assert!(err.to_string().contains("expected HH:MM"));
    }

    #[test]
    fn parse_time_flag_rejects_invalid_hour() {
        let date = NaiveDate::from_ymd_opt(2026, 1, 1).unwrap();
        let now: DateTime<Local> = Local::now();
        let err = parse_time_flag("25:00", "--start-time", date, now, false).unwrap_err();
        assert!(err.to_string().contains("expected HH:MM"));
    }

    #[test]
    fn parse_time_flag_rejects_future_on_today_without_flag() {
        // Use a fixed time of 09:00 today; 23:59 should be rejected.
        let today = Local::now().date_naive();
        let now = today
            .and_hms_opt(9, 0, 0)
            .unwrap()
            .and_local_timezone(Local)
            .unwrap();
        let err = parse_time_flag("23:59", "--end-time", today, now, false).unwrap_err();
        assert!(err.to_string().contains("--future"));
    }

    #[test]
    fn parse_time_flag_accepts_future_on_today_with_flag() {
        let today = Local::now().date_naive();
        let now = today
            .and_hms_opt(9, 0, 0)
            .unwrap()
            .and_local_timezone(Local)
            .unwrap();
        let result = parse_time_flag("23:59", "--end-time", today, now, true);
        assert_eq!(result.unwrap(), "23:59");
    }

    #[test]
    fn parse_time_flag_allows_future_time_on_past_date() {
        // "Future" time on a past date is fine even without --future.
        let past_date = NaiveDate::from_ymd_opt(2026, 1, 1).unwrap();
        let now: DateTime<Local> = Local::now();
        let result = parse_time_flag("23:59", "--end-time", past_date, now, false);
        assert!(result.is_ok());
    }
}

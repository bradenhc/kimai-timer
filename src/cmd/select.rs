// Copyright (c) 2026 Braden Hitchcock - MIT License (see LICENSE file for details)

//! Chooses the one period of work `kt amend` or `kt delete` acts on, without the user ever seeing
//! an ID.
//!
//! [`Selector`] holds the flags that choose it. `--at` ([`At`]) names a moment, the open Local
//! Session (`now`) or the Local Interval made most recently (`last`). A moment selects the period
//! containing it; one inside an Overlap fails, listing every period there, so a correction never
//! lands on the wrong one. Without `--at`, an interactive picker lists the open Local Session
//! first, then the Local Intervals in a [`Window`] of Days newest-first, the same Intervals
//! `kt log` lists over that window. Without a terminal to show the picker on, `--at` is required.

use std::io::IsTerminal;

use anyhow::{Result, anyhow, bail};
use chrono::{DateTime, Local, NaiveDateTime, NaiveTime, Utc};
use clap::Args;
use inquire::Select;

use crate::cmd::{Window, describe_period, describe_periods, local};
use crate::report::{Grouping, Report};
use crate::store::{Interval, Kind, Period, RoundingMode, Session, Store};

/// The flags that choose the period a correction acts on.
///
#[derive(Debug, Args)]
pub(crate) struct Selector {
    /// The period to act on: the one containing a moment in local time (YYYY-MM-DDTHH:MM, or
    /// HH:MM for today), `now` for the open session, or `last` for the interval made most
    /// recently.
    #[arg(
        long,
        value_name = "WHEN",
        value_parser = At::parse,
        conflicts_with_all = ["days", "period", "week"]
    )]
    at: Option<At>,

    /// The window of Days the picker lists, ending today, when --at is not passed.
    #[command(flatten)]
    window: Window,
}

impl Selector {
    /// Returns the one period the flags choose.
    ///
    pub(crate) fn select(&self, store: &Store) -> Result<Period> {
        match &self.at {
            Some(at) => at.select(store),
            None => self.pick(store),
        }
    }

    /// Asks the user to pick a period from those in the window, the open Local Session first.
    ///
    fn pick(&self, store: &Store) -> Result<Period> {
        if !std::io::stdin().is_terminal() {
            bail!(
                "no terminal to show the period picker on: choose a period with \
                 --at <YYYY-MM-DDTHH:MM|HH:MM|now|last>"
            );
        }

        let now = Utc::now();
        let names = |id: &_| store.activity_names(id);
        let report = Report::build(
            store.intervals(),
            store.session(),
            now,
            self.window.days(now.with_timezone(&Local).date_naive()),
            &Local,
            RoundingMode::default(),
            &Grouping {
                by: Kind::Activity,
                names: &names,
            },
        );

        let mut periods = pickable(store.session(), report.intervals());
        if periods.is_empty() {
            bail!(
                "nothing to pick: no session is open and no interval is in the window; widen it \
                 with -w, -p or -d N, or choose a period with --at"
            );
        }

        let lines: Vec<String> = periods.iter().map(|p| describe_period(store, p)).collect();
        let chosen = Select::new("Period?  ", lines).raw_prompt()?.index;
        Ok(periods.swap_remove(chosen))
    }
}

/// Lists the periods the picker offers: the open Local Session first, then `intervals` from the
/// newest start to the oldest.
///
fn pickable(session: Option<&Session>, intervals: &[&Interval]) -> Vec<Period> {
    let mut newest_first: Vec<&Interval> = intervals.to_vec();
    newest_first.sort_by_key(|i| std::cmp::Reverse(i.start));

    session
        .cloned()
        .map(Period::Session)
        .into_iter()
        .chain(newest_first.into_iter().cloned().map(Period::Interval))
        .collect()
}

/// What `--at` names.
///
#[derive(Clone, Debug)]
pub(crate) enum At {
    /// The period containing this moment.
    Moment(DateTime<Utc>),

    /// The open Local Session.
    Now,

    /// The Local Interval made most recently, by Event Log order.
    Last,
}

impl At {
    /// Parses `now`, `last`, `YYYY-MM-DDTHH:MM` or `HH:MM` (today), the last two in local time.
    ///
    fn parse(s: &str) -> Result<Self> {
        let invalid =
            || anyhow!("invalid --at: '{s}' (expected YYYY-MM-DDTHH:MM, HH:MM, now or last)");

        let naive = match s {
            "now" => return Ok(Self::Now),
            "last" => return Ok(Self::Last),
            _ => {
                if let Ok(at) = NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M") {
                    at
                } else {
                    let time = NaiveTime::parse_from_str(s, "%H:%M").map_err(|_| invalid())?;
                    Local::now().date_naive().and_time(time)
                }
            }
        };

        let at = naive
            .and_local_timezone(Local)
            .single()
            .ok_or_else(|| anyhow!("--at '{s}' is not a single moment in local time"))?;

        Ok(Self::Moment(at.with_timezone(&Utc)))
    }

    /// Returns the one period this names.
    ///
    fn select(&self, store: &Store) -> Result<Period> {
        match self {
            Self::Now => store
                .session()
                .cloned()
                .map(Period::Session)
                .ok_or_else(|| anyhow!("--at now: no session is open")),

            Self::Last => store
                .last_interval()
                .cloned()
                .map(Period::Interval)
                .ok_or_else(|| anyhow!("--at last: no interval has been recorded")),

            Self::Moment(at) => {
                let mut periods = store.periods_at(*at);
                match periods.len() {
                    0 => bail!("no interval or session contains {}", local(*at)),
                    1 => Ok(periods.remove(0)),
                    _ => {
                        let (mut intervals, mut session): (Vec<Interval>, _) = (Vec::new(), None);
                        for period in periods {
                            match period {
                                Period::Interval(i) => intervals.push(i),
                                Period::Session(s) => session = Some(s),
                            }
                        }
                        bail!(
                            "{} is inside an overlap: correct one of these periods at a moment \
                             only it contains:{}",
                            local(*at),
                            describe_periods(store, &intervals, session.as_ref())
                        )
                    }
                }
            }
        }
    }
}

// -------------------------------------------------------------------------------------------------
// END OF LOGIC - MODULE UNIT TESTS BELOW HERE
// -------------------------------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use chrono::{Duration, TimeZone};

    use super::*;
    use crate::store::{ActivityId, EventId};

    fn at(hour: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 3, 15, hour, 0, 0).unwrap()
    }

    fn interval(start: u32) -> Interval {
        Interval {
            id: EventId::new().into(),
            activity_id: ActivityId::from(EventId::new()),
            start: at(start),
            end: at(start) + Duration::minutes(30),
        }
    }

    fn starts(periods: &[Period]) -> Vec<(bool, u32)> {
        use chrono::Timelike;
        periods
            .iter()
            .map(|p| (matches!(p, Period::Session(_)), p.start().hour()))
            .collect()
    }

    #[test]
    fn the_picker_lists_the_session_first_then_intervals_newest_first() {
        let (nine, eleven, ten) = (interval(9), interval(11), interval(10));
        let session = Session::new(ActivityId::from(EventId::new()), at(8));

        let periods = pickable(Some(&session), &[&nine, &eleven, &ten]);

        assert_eq!(
            starts(&periods),
            [(true, 8), (false, 11), (false, 10), (false, 9)]
        );
    }

    #[test]
    fn the_picker_lists_only_intervals_when_no_session_is_open() {
        let (nine, ten) = (interval(9), interval(10));

        assert_eq!(
            starts(&pickable(None, &[&nine, &ten])),
            [(false, 10), (false, 9)]
        );
        assert!(pickable(None, &[]).is_empty());
    }
}

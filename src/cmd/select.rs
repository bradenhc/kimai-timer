// Copyright (c) 2026 Braden Hitchcock - MIT License (see LICENSE file for details)

//! Chooses the one period of work `kt amend` or `kt delete` acts on, without the user ever seeing
//! an ID.
//!
//! [`Selector`] holds the flags that choose it. Today that is `--at` ([`At`]), which names a
//! moment, the open Local Session (`now`) or the Local Interval made most recently (`last`). A
//! moment selects the period containing it; one inside an Overlap fails, listing every period
//! there, so a correction never lands on the wrong one. Without `--at` the period is meant to come
//! from an interactive picker, which does not exist yet, so `--at` is required for now.

use anyhow::{Result, anyhow, bail};
use chrono::{DateTime, Local, NaiveDateTime, NaiveTime, Utc};
use clap::Args;

use crate::cmd::{describe_periods, local};
use crate::store::{Interval, Period, Store};

/// The flags that choose the period a correction acts on.
///
#[derive(Debug, Args)]
pub(crate) struct Selector {
    /// The period to act on: the one containing a moment in local time (YYYY-MM-DDTHH:MM, or
    /// HH:MM for today), `now` for the open session, or `last` for the interval made most
    /// recently.
    #[arg(long, value_name = "WHEN", value_parser = At::parse)]
    at: Option<At>,
}

impl Selector {
    /// Returns the one period the flags choose.
    ///
    pub(crate) fn select(&self, store: &Store) -> Result<Period> {
        match &self.at {
            Some(at) => at.select(store),
            None => bail!(
                "choose a period with --at <YYYY-MM-DDTHH:MM|HH:MM|now|last>: there is no picker yet"
            ),
        }
    }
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

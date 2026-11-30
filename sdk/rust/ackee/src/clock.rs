//! ABI 1.53: the wall clock — the date and time, for stamping a save and showing a clock
//! ([ADR 0153](../../../../docs/adr/0153-six-things-a-game-asked-for.md)).
//!
//! ```no_run
//! # use ackee::prelude::*;
//! # fn f(ctx: &mut Context<'_>) {
//! if let Some(clock) = ctx.clock() {
//!     // Keep the seconds with the save; show them as the player's own time.
//!     ctx.set_global("save_time", clock.unix_seconds as f64);
//!     let at = clock.local();
//!     ctx.info(&format!("saved {} {:02}:{:02}", at.iso_date(), at.hour, at.minute));
//! }
//! # }
//! ```
//!
//! The clock is for people, not for the simulation: two machines in a network session read
//! two clocks, so nothing that must agree between them may depend on it. A run that does not
//! take real time (a headless simulation, a parity run, a test) is given a clock that counts on
//! from 2000-01-01 by the time it has run, and a replay the answers its recording got, so both
//! repeat exactly; [`Clock::simulated`] says when that is so.
//!
//! On a host older than 1.53 there is no clock: [`Context::clock`] is `None`.

use ackee_script_api::*;

use crate::Context;

/// The date and time ([`Context::clock`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Clock {
    /// Seconds since 1970-01-01 00:00:00 UTC, leap seconds not counted: what to keep in a
    /// save, and what two stamps are compared by.
    pub unix_seconds: i64,
    /// Local time less UTC, in seconds (3600 an hour east of Greenwich); 0 where the machine
    /// would not say.
    pub utc_offset_seconds: i32,
    /// Not the machine's clock: a run that takes no real time, or a replay.
    pub simulated: bool,
}

impl Clock {
    /// The date and time in UTC.
    pub fn utc(&self) -> DateTime {
        DateTime::from_unix(self.unix_seconds)
    }

    /// The date and time where the player is.
    pub fn local(&self) -> DateTime {
        DateTime::from_unix(self.unix_seconds + i64::from(self.utc_offset_seconds))
    }

    /// Whole seconds from `earlier` (a stamp kept from an earlier read) to now; negative where
    /// the machine's clock was set back in between.
    pub fn seconds_since(&self, earlier: i64) -> i64 {
        self.unix_seconds - earlier
    }
}

/// A date and a time of day in the Gregorian calendar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DateTime {
    pub year: i32,
    /// 1 to 12.
    pub month: u32,
    /// 1 to 31.
    pub day: u32,
    /// 0 to 23.
    pub hour: u32,
    /// 0 to 59.
    pub minute: u32,
    /// 0 to 59.
    pub second: u32,
    /// The day of the week, 0 for Monday to 6 for Sunday.
    pub weekday: u32,
}

impl DateTime {
    /// The date and time a count of seconds since 1970-01-01 00:00:00 is. Add a local offset
    /// to the seconds first for local time ([`Clock::local`] does).
    ///
    /// Whole-number arithmetic only, written out the same in the C++ SDK, so both give the
    /// same date for the same seconds.
    pub fn from_unix(seconds: i64) -> Self {
        let days = seconds.div_euclid(86_400);
        let of_day = seconds.rem_euclid(86_400);
        // Howard Hinnant's civil_from_days: eras of 400 years, each starting on 1 March.
        let z = days + 719_468;
        let era = z.div_euclid(146_097);
        let day_of_era = z.rem_euclid(146_097);
        let year_of_era =
            (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
        let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
        let shifted_month = (5 * day_of_year + 2) / 153;
        let day = day_of_year - (153 * shifted_month + 2) / 5 + 1;
        let month = if shifted_month < 10 {
            shifted_month + 3
        } else {
            shifted_month - 9
        };
        let year = year_of_era + era * 400 + i64::from(month <= 2);
        Self {
            year: year as i32,
            month: month as u32,
            day: day as u32,
            hour: (of_day / 3_600) as u32,
            minute: (of_day / 60 % 60) as u32,
            second: (of_day % 60) as u32,
            // 1970-01-01 was a Thursday, day 3 of a week that starts on Monday.
            weekday: (days + 3).rem_euclid(7) as u32,
        }
    }

    /// The date as `YYYY-MM-DD`: what a `{name:date}` argument of a localised string takes.
    pub fn iso_date(&self) -> String {
        format!("{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }

    /// The time of day as `HH:MM:SS`.
    pub fn iso_time(&self) -> String {
        format!("{:02}:{:02}:{:02}", self.hour, self.minute, self.second)
    }
}

/// The wall clock (ABI 1.53).
impl Context<'_> {
    /// Whether the engine has the wall clock (ABI 1.53).
    pub fn has_clock(&self) -> bool {
        self.api().abi_minor >= ACKEE_CLOCK_MINOR
    }

    /// The date and time. Every read in a frame gets one answer. `None` on an engine older
    /// than 1.53.
    pub fn clock(&self) -> Option<Clock> {
        if !self.has_clock() {
            return None;
        }
        let mut raw = AckeeClock::default();
        // SAFETY: `raw` is a valid place for the engine to write one clock.
        unsafe { (self.api().clock_now)(self.raw.host, &mut raw) }.then_some(Clock {
            unix_seconds: raw.unix_seconds,
            utc_offset_seconds: raw.utc_offset_seconds,
            simulated: raw.flags & ACKEE_CLOCK_SIMULATED != 0,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seconds_are_dates_and_days_of_the_week() {
        let at = |seconds| {
            let d = DateTime::from_unix(seconds);
            (
                d.year, d.month, d.day, d.hour, d.minute, d.second, d.weekday,
            )
        };
        assert_eq!(at(0), (1970, 1, 1, 0, 0, 0, 3), "a Thursday");
        assert_eq!(at(946_684_800), (2000, 1, 1, 0, 0, 0, 5), "a Saturday");
        assert_eq!(at(1_709_210_096), (2024, 2, 29, 12, 34, 56, 3));
        assert_eq!(at(1_767_225_599), (2025, 12, 31, 23, 59, 59, 2));
        assert_eq!(at(-1), (1969, 12, 31, 23, 59, 59, 2), "a Wednesday");
        assert_eq!(at(-31_622_400), (1968, 12, 31, 0, 0, 0, 1));
        let stamp = DateTime::from_unix(1_709_210_096);
        assert_eq!(stamp.iso_date(), "2024-02-29");
        assert_eq!(stamp.iso_time(), "12:34:56");
    }

    #[test]
    fn local_time_is_the_offset_on() {
        let clock = Clock {
            // 2026-11-30 23:30:00 UTC, five hours behind it.
            unix_seconds: 1_796_081_400,
            utc_offset_seconds: -5 * 3_600,
            simulated: false,
        };
        assert_eq!(clock.utc().iso_date(), "2026-11-30");
        assert_eq!(clock.utc().iso_time(), "23:30:00");
        assert_eq!(clock.local().iso_time(), "18:30:00");
        let east = Clock {
            utc_offset_seconds: 9 * 3_600,
            ..clock
        };
        assert_eq!(east.local().iso_date(), "2026-12-01", "past midnight");
        assert_eq!(east.local().weekday, 1, "a Tuesday");
        assert_eq!(clock.seconds_since(1_796_081_400 - 180), 180);
    }
}

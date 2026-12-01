//! The date and time gameplay reads (ABI 1.53, ADR 0153).
//!
//! A game stamps its saves and shows a clock with it, and nothing in the simulation may depend
//! on it. So the engine decides the clock's answer once, at the start of each frame, and keeps
//! it in [`WallClock`]:
//!
//! - a run that takes real time (a window, with no fixed step) reads the machine's clock and
//!   its local offset from UTC;
//! - a run that takes no real time (a headless simulation, a parity run, a test, anything with
//!   a fixed step) counts on from [`WallClock::SIMULATED_EPOCH`] by the time it has run, in UTC,
//!   so two runs say the same;
//! - a replay answers what its recording answered, where the recording's game read the clock,
//!   and is otherwise a run that takes no real time.
//!
//! A recording being made keeps the clock from the first frame the game reads it, each time
//! the answer changes (once a second), so a recording of a game that never reads the clock is
//! written as it always was.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use ackee_core::{ClockReading, Time, WallClock};
use ackee_ecs::World;
use ackee_platform::InputRecording;

use crate::game::InputReplay;

/// Sets the frame's clock. Called by a frame loop once time has advanced (the engine's own,
/// and the editor's while it plays); `fixed_step` is whether the frame took a fixed step
/// rather than the time that really passed.
pub fn advance(world: &mut World, fixed_step: bool) {
    let (frame, elapsed) = world
        .resource::<Time>()
        .map_or((0, Duration::ZERO), |time| {
            (time.frame().saturating_sub(1), time.real_elapsed())
        });
    let replayed = world.resource::<InputReplay>().map(|replay| {
        replay
            .0
            .clock_at(frame)
            .map(|(unix_seconds, utc_offset_seconds)| ClockReading {
                unix_seconds,
                utc_offset_seconds,
                simulated: true,
            })
    });
    let now = match replayed {
        Some(Some(recorded)) => recorded,
        // A replay of a game that never read the clock: a run that takes no real time.
        Some(None) => WallClock::simulated(elapsed),
        None if fixed_step => WallClock::simulated(elapsed),
        None => machine_clock(),
    };
    if world.resource::<WallClock>().is_none() {
        world.insert_resource(WallClock::default());
    }
    let clock = world.resource_mut::<WallClock>().expect("inserted above");
    clock.set(now);
    let (read, previous) = (clock.was_read(), clock.previous());
    // A recording being made keeps the clock once the game has read it. The first read is
    // seen a frame late, so the frame it happened on is recorded with what it was told.
    if read
        && replayed.is_none()
        && let Some(recording) = world.resource_mut::<InputRecording>()
    {
        if recording.clock.is_empty() && frame > 0 {
            recording.record_clock(
                frame - 1,
                previous.unix_seconds,
                previous.utc_offset_seconds,
            );
        }
        recording.record_clock(frame, now.unix_seconds, now.utc_offset_seconds);
    }
}

/// The machine's clock: seconds since 1970 in UTC and the local offset from it.
fn machine_clock() -> ClockReading {
    let unix_seconds = match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(since) => since.as_secs() as i64,
        // A clock set before 1970 is that many seconds short of it, rounded away from it.
        Err(before) => -(before.duration().as_secs_f64().ceil() as i64),
    };
    ClockReading {
        unix_seconds,
        utc_offset_seconds: local_offset::at(unix_seconds),
        simulated: false,
    }
}

/// Local time less UTC, in seconds, as the operating system says for the moment given.
mod local_offset {
    #[cfg(windows)]
    #[expect(
        unsafe_code,
        reason = "GetTimeZoneInformation is a Windows API call that fills one struct"
    )]
    pub(super) fn at(_unix_seconds: i64) -> i32 {
        use windows::Win32::System::Time::{GetTimeZoneInformation, TIME_ZONE_INFORMATION};
        // What the call returns: which of the zone's two biases is in force now.
        const STANDARD: u32 = 1;
        const DAYLIGHT: u32 = 2;
        let mut zone = TIME_ZONE_INFORMATION::default();
        // SAFETY: the one argument is a pointer to a TIME_ZONE_INFORMATION the call fills,
        // valid for the call; nothing is kept.
        let kind = unsafe { GetTimeZoneInformation(&mut zone) };
        // Bias is minutes to add to local time to reach UTC: the offset with its sign turned.
        let bias = match kind {
            STANDARD => zone.Bias + zone.StandardBias,
            DAYLIGHT => zone.Bias + zone.DaylightBias,
            // No daylight saving in this zone (0), or the call failed and left zeros.
            _ => zone.Bias,
        };
        (-bias).saturating_mul(60)
    }

    #[cfg(unix)]
    #[expect(
        unsafe_code,
        reason = "localtime_r is the C library's call that fills one struct"
    )]
    pub(super) fn at(unix_seconds: i64) -> i32 {
        let seconds = unix_seconds as libc::time_t;
        // SAFETY: an all-zero `tm` is a valid one for `localtime_r` to fill.
        let mut local: libc::tm = unsafe { std::mem::zeroed() };
        // SAFETY: both pointers are to values that live through the call, which keeps
        // neither; `localtime_r` is the re-entrant form and touches no shared buffer.
        let filled = unsafe { libc::localtime_r(&seconds, &mut local) };
        match filled.is_null() {
            true => 0,
            false => local.tm_gmtoff as i32,
        }
    }

    #[cfg(not(any(windows, unix)))]
    pub(super) fn at(_unix_seconds: i64) -> i32 {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ackee_platform::ClockEvent;

    fn world_at(frames: u32) -> World {
        let mut world = World::new();
        let mut time = Time::default();
        for _ in 0..frames {
            time.update_with_delta(Duration::from_secs_f64(1.0 / 60.0));
        }
        world.insert_resource(time);
        world
    }

    fn step(world: &mut World, fixed_step: bool) -> ClockReading {
        world
            .resource_mut::<Time>()
            .unwrap()
            .update_with_delta(Duration::from_secs_f64(1.0 / 60.0));
        advance(world, fixed_step);
        world.resource::<WallClock>().unwrap().peek()
    }

    #[test]
    fn a_fixed_step_run_counts_from_the_epoch_by_the_time_it_has_run() {
        let mut world = world_at(0);
        let first = step(&mut world, true);
        assert_eq!(first.unix_seconds, WallClock::SIMULATED_EPOCH);
        assert_eq!(first.utc_offset_seconds, 0);
        assert!(first.simulated);
        for _ in 0..179 {
            step(&mut world, true);
        }
        // Three seconds of sixtieths: the clock has moved on three, give or take a rounding.
        let later = step(&mut world, true).unix_seconds - WallClock::SIMULATED_EPOCH;
        assert!((2..=3).contains(&later), "{later}");
        // A second run says the same on every frame.
        let mut again = world_at(0);
        let mut repeat = world_at(0);
        for _ in 0..200 {
            assert_eq!(step(&mut again, true), step(&mut repeat, true));
        }
    }

    #[test]
    fn a_run_in_real_time_reads_the_machine() {
        let mut world = world_at(0);
        let now = step(&mut world, false);
        assert!(!now.simulated);
        // After this was written, and within a day's offset either way.
        assert!(now.unix_seconds > 1_764_000_000, "{now:?}");
        assert!(now.utc_offset_seconds.abs() <= 16 * 3_600, "{now:?}");
        assert_eq!(now.utc_offset_seconds % 60, 0, "whole minutes: {now:?}");
    }

    #[test]
    fn a_recording_keeps_the_clock_from_the_first_read_and_a_replay_answers_it() {
        // Recorded in real time, with the game reading the clock from its fourth frame.
        let mut world = world_at(0);
        world.insert_resource(InputRecording::default());
        for _ in 0..3 {
            step(&mut world, false);
        }
        assert!(
            world.resource::<InputRecording>().unwrap().clock.is_empty(),
            "a clock nobody read is not recorded"
        );
        step(&mut world, false);
        let told = world.resource::<WallClock>().unwrap().read();
        step(&mut world, false);
        let recording = world.remove_resource::<InputRecording>().unwrap();
        assert_eq!(
            recording.clock.first(),
            Some(&ClockEvent {
                frame: 3,
                unix_seconds: told.unix_seconds,
                utc_offset_seconds: told.utc_offset_seconds,
            }),
            "the frame of the first read, with what it was told"
        );
        // Replayed at a fixed step, the same frame is told the same, marked as not the
        // machine's.
        let mut replay = world_at(0);
        replay.insert_resource(InputReplay(recording));
        for _ in 0..3 {
            step(&mut replay, true);
        }
        let answered = step(&mut replay, true);
        assert_eq!(
            (answered.unix_seconds, answered.utc_offset_seconds),
            (told.unix_seconds, told.utc_offset_seconds)
        );
        assert!(answered.simulated);
        // A replay of a recording without a clock is a run that takes no real time.
        let mut plain = world_at(0);
        plain.insert_resource(InputReplay(InputRecording::default()));
        assert_eq!(
            step(&mut plain, true).unix_seconds,
            WallClock::SIMULATED_EPOCH
        );
    }
}

//! Frame timing.

use std::time::Duration;

// `std::time::Instant` panics on wasm32; `web_time` is the same type natively.
use web_time::Instant;

/// The largest time scale [`Time::set_scale`] accepts. The fixed step still runs at most eight
/// steps a frame ([`FixedTimestep`]), so at 60 frames a second and a 60 Hz step a scale beyond
/// eight drops time rather than simulating it.
pub const MAX_TIME_SCALE: f32 = 100.0;

/// Per-frame timing information, updated once at the start of every frame.
///
/// There are two clocks (Phase 32). The **game's** -- [`Time::delta`] and [`Time::elapsed`] --
/// is what the world runs by: the fixed step, the animators, particles and everything else that
/// moves. It stops while [`Time::paused`] and runs at [`Time::scale`] times the real one. The
/// **real** clock -- [`Time::real_delta`] and [`Time::real_elapsed`] -- is the frame's own time,
/// for menus (whose game `dt` is zero while paused), auto-exposure and the asset watchers.
/// Unpaused at scale 1 the two are the same, to the nanosecond.
#[derive(Debug, Clone)]
pub struct Time {
    last_update: Option<Instant>,
    delta: Duration,
    elapsed: Duration,
    real_delta: Duration,
    real_elapsed: Duration,
    frame: u64,
    /// Upper bound for a single frame's delta, so a debugger pause or window
    /// drag doesn't produce one enormous step.
    max_delta: Duration,
    paused: bool,
    /// The engine's own hold on the clock (Phase 77c): a streaming grid waiting for a cell
    /// that is due. Separate from [`Time::paused`], which is the game's.
    held: bool,
    scale: f32,
    /// Real time run (unpaused) at the current scale, and the game time handed out for it. Each
    /// frame's scaled delta is the difference between the scaled total and what was already
    /// given, so rounding never accumulates: at scale 0.5 a second of 1/60 s frames is exactly
    /// half the nanoseconds of that second, and the fixed step runs exactly half its steps.
    scaled_run: Duration,
    scaled_issued: Duration,
}

impl Default for Time {
    fn default() -> Self {
        Self {
            last_update: None,
            delta: Duration::ZERO,
            elapsed: Duration::ZERO,
            real_delta: Duration::ZERO,
            real_elapsed: Duration::ZERO,
            frame: 0,
            max_delta: Duration::from_millis(250),
            paused: false,
            held: false,
            scale: 1.0,
            scaled_run: Duration::ZERO,
            scaled_issued: Duration::ZERO,
        }
    }
}

impl Time {
    /// Advances time using the wall clock.
    pub fn update(&mut self) {
        let now = Instant::now();
        let delta = self.last_update.map_or(Duration::ZERO, |last| now - last);
        self.last_update = Some(now);
        self.update_with_delta(delta);
    }

    /// Advances time by an explicit amount (tests, replays, fixed-rate capture). `delta` is
    /// real time; the game's delta is it scaled, or zero while paused.
    pub fn update_with_delta(&mut self, delta: Duration) {
        let real = delta.min(self.max_delta);
        self.real_delta = real;
        self.real_elapsed += real;
        self.delta = if self.paused || self.held {
            Duration::ZERO
        } else if self.scale == 1.0 {
            real
        } else {
            self.scaled_run += real;
            let nanos = self.scaled_run.as_nanos() as f64 * f64::from(self.scale);
            let total = Duration::from_nanos(nanos.round() as u64);
            let delta = total.saturating_sub(self.scaled_issued);
            self.scaled_issued = total;
            delta
        };
        self.elapsed += self.delta;
        self.frame += 1;
    }

    /// The game time of the previous frame: the real frame time times [`Time::scale`], and
    /// zero while [`Time::paused`].
    pub fn delta(&self) -> Duration {
        self.delta
    }

    /// [`Time::delta`] in seconds.
    pub fn delta_secs(&self) -> f32 {
        self.delta.as_secs_f32()
    }

    /// Total (clamped) game time since the first update: it stands still while paused.
    pub fn elapsed(&self) -> Duration {
        self.elapsed
    }

    pub fn elapsed_secs(&self) -> f32 {
        self.elapsed.as_secs_f32()
    }

    /// The real duration of the previous frame (clamped like [`Time::delta`]), whatever the
    /// pause and the scale say: what a menu animates by while the game is paused.
    pub fn real_delta(&self) -> Duration {
        self.real_delta
    }

    /// [`Time::real_delta`] in seconds.
    pub fn real_delta_secs(&self) -> f32 {
        self.real_delta.as_secs_f32()
    }

    /// Total (clamped) real time since the first update, paused or not.
    pub fn real_elapsed(&self) -> Duration {
        self.real_elapsed
    }

    pub fn real_elapsed_secs(&self) -> f32 {
        self.real_elapsed.as_secs_f32()
    }

    /// Number of updates so far.
    pub fn frame(&self) -> u64 {
        self.frame
    }

    /// Whether the game's clock is stopped: [`Time::delta`] is zero, the fixed step runs no
    /// steps and whatever moves by the game's time holds still.
    pub fn paused(&self) -> bool {
        self.paused
    }

    /// Stops or restarts the game's clock from the next update on. The real clock runs on.
    pub fn set_paused(&mut self, paused: bool) {
        self.paused = paused;
    }

    /// Whether the engine is holding the game's clock (Phase 77c): as [`Time::paused`] does,
    /// the game's delta is zero and the fixed step runs no steps, but the game's own pause is
    /// left as it was, so a hold never unpauses a paused game nor pauses one the game resumes.
    pub fn held(&self) -> bool {
        self.held
    }

    /// Holds or releases the game's clock from the next update on: the engine's, never the
    /// game's (a streaming grid waiting for a due cell on a slow disk).
    pub fn set_held(&mut self, held: bool) {
        self.held = held;
    }

    /// How fast the game's clock runs against the real one: 1 is real time, 0.5 half speed.
    pub fn scale(&self) -> f32 {
        self.scale
    }

    /// Sets [`Time::scale`] from the next update on: finite, at least zero and at most
    /// [`MAX_TIME_SCALE`]. Anything else is refused (false) and the scale stays as it was.
    ///
    /// The scale is its own multiplier on the game's clock. It never touches
    /// [`FixedTime::rate`], which belongs to netplay: a scaled frame simply hands the fixed step
    /// less (or more) time.
    pub fn set_scale(&mut self, scale: f32) -> bool {
        if !(scale.is_finite() && (0.0..=MAX_TIME_SCALE).contains(&scale)) {
            return false;
        }
        if scale != self.scale {
            self.scale = scale;
            self.scaled_run = Duration::ZERO;
            self.scaled_issued = Duration::ZERO;
        }
        true
    }

    /// Unpaused at scale 1: what a network session starts from, because neither the pause nor
    /// the scale may hold in one.
    pub fn reset_scale_and_pause(&mut self) {
        self.paused = false;
        self.set_scale(1.0);
    }
}

/// Accumulates frame time and reports how many fixed steps (e.g. physics) to run.
#[derive(Debug, Clone)]
pub struct FixedTimestep {
    step: Duration,
    accumulator: Duration,
    max_steps_per_frame: u32,
}

impl FixedTimestep {
    pub fn new(step: Duration) -> Self {
        assert!(!step.is_zero(), "fixed timestep must be non-zero");
        Self {
            step,
            accumulator: Duration::ZERO,
            max_steps_per_frame: 8,
        }
    }

    pub fn step(&self) -> Duration {
        self.step
    }

    /// Adds `delta` and returns the number of steps to simulate this frame.
    /// Excess time beyond `max_steps_per_frame` is dropped to avoid a spiral of death.
    pub fn advance(&mut self, delta: Duration) -> u32 {
        self.accumulator += delta;
        let mut steps = 0;
        while self.accumulator >= self.step && steps < self.max_steps_per_frame {
            self.accumulator -= self.step;
            steps += 1;
        }
        if steps == self.max_steps_per_frame {
            self.accumulator = self.accumulator.min(self.step);
        }
        steps
    }

    /// How far we are into the next step, in `[0, 1]`, for render interpolation. It is
    /// only exactly 1 right after a frame hit the catch-up limit.
    pub fn alpha(&self) -> f32 {
        (self.accumulator.as_secs_f32() / self.step.as_secs_f32()).min(1.0)
    }

    /// Changes the step length, keeping the accumulated time.
    pub fn set_step(&mut self, step: Duration) {
        assert!(!step.is_zero(), "fixed timestep must be non-zero");
        self.step = step;
    }
}

/// The fixed-rate simulation clock, as a world resource.
///
/// Every frame the schedule adds the frame's delta and runs the fixed-update stage once
/// per whole step: physics, animation sampling and gameplay `on_fixed_tick` callbacks.
/// Rendering can blend between the last two fixed states with [`FixedTime::alpha`].
#[derive(Debug, Clone)]
pub struct FixedTime {
    timestep: FixedTimestep,
    tick: u64,
    steps_this_frame: u32,
    rate: f32,
}

impl Default for FixedTime {
    /// 60 steps per second.
    fn default() -> Self {
        Self::new(Duration::from_secs_f64(1.0 / 60.0))
    }
}

impl FixedTime {
    pub fn new(step: Duration) -> Self {
        Self {
            timestep: FixedTimestep::new(step),
            tick: 0,
            steps_this_frame: 0,
            rate: 1.0,
        }
    }

    /// Length of one fixed step.
    pub fn step(&self) -> Duration {
        self.timestep.step()
    }

    /// Length of one fixed step in seconds.
    pub fn step_secs(&self) -> f32 {
        self.timestep.step().as_secs_f32()
    }

    pub fn set_step(&mut self, step: Duration) {
        self.timestep.set_step(step);
    }

    /// Number of fixed steps completed so far. During a fixed step this is the number of
    /// that step, starting at 1.
    pub fn tick(&self) -> u64 {
        self.tick
    }

    /// How many fixed steps run (or ran) this frame.
    pub fn steps_this_frame(&self) -> u32 {
        self.steps_this_frame
    }

    /// Fraction of a step accumulated since the last fixed step, in `[0, 1]`.
    pub fn alpha(&self) -> f32 {
        self.timestep.alpha()
    }

    /// How fast steps come due: at 1.05, a step runs every 1/1.05 of its length. Each step
    /// still simulates its full length, so a networked client can run slightly ahead or behind
    /// the server's clock while simulating exactly what the server does.
    pub fn rate(&self) -> f32 {
        self.rate
    }

    pub fn set_rate(&mut self, rate: f32) {
        self.rate = if rate.is_finite() && rate > 0.0 {
            rate
        } else {
            1.0
        };
    }

    /// Adds a frame's time and returns how many fixed steps to run.
    pub fn advance(&mut self, delta: Duration) -> u32 {
        let delta = if self.rate == 1.0 {
            delta
        } else {
            delta.mul_f32(self.rate)
        };
        self.steps_this_frame = self.timestep.advance(delta);
        self.steps_this_frame
    }

    /// Counts the start of a fixed step.
    pub fn begin_step(&mut self) {
        self.tick += 1;
    }
}

/// What the wall clock says: the date and time, for a game's saves and its menus (ADR 0153).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ClockReading {
    /// Seconds since 1970-01-01 00:00:00 UTC, leap seconds not counted.
    pub unix_seconds: i64,
    /// Local time less UTC, in seconds.
    pub utc_offset_seconds: i32,
    /// Not the machine's clock: a run that takes no real time counting on from
    /// [`WallClock::SIMULATED_EPOCH`], or a replay answering what its recording answered.
    pub simulated: bool,
}

/// The date and time as gameplay reads it this frame (ADR 0153): set once a frame by the
/// engine, so every read in a frame gets one answer, and so a run that must repeat (a fixed
/// step, a replay) is given an answer that repeats.
#[derive(Debug, Default)]
pub struct WallClock {
    now: ClockReading,
    /// What it said the frame before, which is what a read on that frame got.
    previous: ClockReading,
    /// Set by the first read and never cleared: a recording keeps the clock from then on.
    read: std::sync::atomic::AtomicBool,
}

impl WallClock {
    /// Where a run that takes no real time counts from: 2000-01-01 00:00:00 UTC.
    pub const SIMULATED_EPOCH: i64 = 946_684_800;

    /// What a run that takes no real time says after `elapsed` of it: the epoch plus the whole
    /// seconds run, in UTC.
    pub fn simulated(elapsed: Duration) -> ClockReading {
        ClockReading {
            unix_seconds: Self::SIMULATED_EPOCH + elapsed.as_secs() as i64,
            utc_offset_seconds: 0,
            simulated: true,
        }
    }

    /// This frame's answer, marking the clock as one the game reads. Any thread may ask.
    pub fn read(&self) -> ClockReading {
        self.read.store(true, std::sync::atomic::Ordering::Relaxed);
        self.now
    }

    /// This frame's answer, without marking it read: for the engine.
    pub fn peek(&self) -> ClockReading {
        self.now
    }

    /// What the clock said the frame before.
    pub fn previous(&self) -> ClockReading {
        self.previous
    }

    /// Whether the game has ever read the clock.
    pub fn was_read(&self) -> bool {
        self.read.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Sets the new frame's answer; the engine's, at the start of a frame.
    pub fn set(&mut self, now: ClockReading) {
        self.previous = self.now;
        self.now = now;
    }
}

/// The date and time a count of seconds since 1970-01-01 is, in the proleptic Gregorian
/// calendar: `(year, month 1-12, day 1-31, hour, minute, second)`. Add a local offset to the
/// seconds first for local time.
pub fn civil_from_unix(seconds: i64) -> (i64, u32, u32, u32, u32, u32) {
    let days = seconds.div_euclid(86_400);
    let of_day = seconds.rem_euclid(86_400) as u32;
    // Howard Hinnant's civil_from_days, with the era starting on 0000-03-01.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let day_of_era = z.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * day_of_year + 2) / 153;
    let day = (day_of_year - (153 * shifted_month + 2) / 5 + 1) as u32;
    let month = if shifted_month < 10 {
        shifted_month + 3
    } else {
        shifted_month - 9
    } as u32;
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (
        year,
        month,
        day,
        of_day / 3_600,
        of_day / 60 % 60,
        of_day % 60,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_accumulates_and_clamps() {
        let mut time = Time::default();
        time.update_with_delta(Duration::from_millis(16));
        time.update_with_delta(Duration::from_secs(5));
        assert_eq!(time.frame(), 2);
        assert_eq!(time.delta(), Duration::from_millis(250));
        assert_eq!(time.elapsed(), Duration::from_millis(266));
    }

    #[test]
    fn fixed_timestep_counts_steps_and_keeps_remainder() {
        let mut fixed = FixedTimestep::new(Duration::from_millis(10));
        assert_eq!(fixed.advance(Duration::from_millis(25)), 2);
        assert!((fixed.alpha() - 0.5).abs() < 1e-6);
        assert_eq!(fixed.advance(Duration::from_millis(5)), 1);
    }

    #[test]
    fn fixed_timestep_limits_catch_up() {
        let mut fixed = FixedTimestep::new(Duration::from_millis(10));
        assert_eq!(fixed.advance(Duration::from_secs(10)), 8);
        assert!(fixed.alpha() <= 1.0);
    }

    #[test]
    fn fixed_time_counts_ticks_per_frame() {
        let mut fixed = FixedTime::new(Duration::from_millis(10));
        assert_eq!(fixed.advance(Duration::from_millis(25)), 2);
        fixed.begin_step();
        fixed.begin_step();
        assert_eq!(fixed.tick(), 2);
        assert_eq!(fixed.steps_this_frame(), 2);
        assert!((fixed.alpha() - 0.5).abs() < 1e-6);
        assert_eq!(fixed.advance(Duration::from_millis(1)), 0);
        assert_eq!(fixed.steps_this_frame(), 0);

        // A 1/60 s frame with a 1/60 s step runs exactly one step, with nothing left over.
        let mut sixty = FixedTime::default();
        for _ in 0..600 {
            assert_eq!(sixty.advance(Duration::from_secs_f64(1.0 / 60.0)), 1);
        }
        assert_eq!(sixty.alpha(), 0.0);
    }

    #[test]
    fn a_faster_rate_runs_more_steps_of_the_same_length() {
        let mut fixed = FixedTime::new(Duration::from_millis(10));
        fixed.set_rate(1.5);
        assert_eq!(fixed.step(), Duration::from_millis(10));
        let steps: u32 = (0..10)
            .map(|_| fixed.advance(Duration::from_millis(10)))
            .sum();
        assert_eq!(steps, 15);
        fixed.set_rate(f32::NAN);
        assert_eq!(fixed.rate(), 1.0);
    }

    /// Phase 32a: unpaused at scale 1 the game's clock is the real one, to the nanosecond.
    #[test]
    fn unpaused_at_scale_one_the_game_clock_is_the_real_one() {
        let mut time = Time::default();
        let mut plain = Time::default();
        assert!(time.set_scale(1.0));
        time.set_paused(false);
        for millis in [0, 16, 17, 5_000, 1, 33] {
            time.update_with_delta(Duration::from_millis(millis));
            plain.update_with_delta(Duration::from_millis(millis));
            assert_eq!(time.delta(), plain.delta());
            assert_eq!(time.delta(), time.real_delta());
            assert_eq!(time.elapsed(), time.real_elapsed());
        }
    }

    /// Paused, the game's clock stops and the real one runs on; unpaused it goes on from where
    /// it stopped.
    #[test]
    fn paused_the_game_clock_stops_and_the_real_one_runs_on() {
        let mut time = Time::default();
        time.update_with_delta(Duration::from_millis(16));
        time.set_paused(true);
        assert!(time.paused());
        for _ in 0..10 {
            time.update_with_delta(Duration::from_millis(16));
            assert_eq!(time.delta(), Duration::ZERO);
            assert_eq!(time.real_delta(), Duration::from_millis(16));
        }
        assert_eq!(time.elapsed(), Duration::from_millis(16));
        assert_eq!(time.real_elapsed(), Duration::from_millis(176));
        assert_eq!(time.frame(), 11);
        time.set_paused(false);
        time.update_with_delta(Duration::from_millis(16));
        assert_eq!(time.elapsed(), Duration::from_millis(32));
    }

    /// At scale 0.5, a second of real time is half a second of game time and exactly half a
    /// second of fixed steps, however the second was cut into frames: the scaled total is
    /// rounded once, not each frame's share of it.
    #[test]
    fn at_half_scale_a_real_second_is_half_a_second_of_fixed_steps() {
        let sixtieth = Duration::from_secs_f64(1.0 / 60.0);
        let mut time = Time::default();
        let mut fixed = FixedTime::default();
        assert!(time.set_scale(0.5));
        let mut steps = 0;
        for _ in 0..60 {
            time.update_with_delta(sixtieth);
            steps += fixed.advance(time.delta());
        }
        assert_eq!(steps, 30);
        assert_eq!(time.real_elapsed(), sixtieth * 60);
        assert_eq!(time.elapsed(), sixtieth * 30);
        // Ten seconds of it, still exactly half.
        for _ in 0..600 {
            time.update_with_delta(sixtieth);
            steps += fixed.advance(time.delta());
        }
        assert_eq!(steps, 330);
        // The scale never touches the fixed step's own rate, which netplay owns.
        assert_eq!(fixed.rate(), 1.0);
        assert_eq!(fixed.step(), sixtieth);
    }

    #[test]
    fn a_scale_out_of_range_is_refused() {
        let mut time = Time::default();
        assert!(time.set_scale(2.0));
        for scale in [f32::NAN, f32::INFINITY, -0.5, MAX_TIME_SCALE * 2.0] {
            assert!(!time.set_scale(scale));
            assert_eq!(time.scale(), 2.0);
        }
        assert!(time.set_scale(0.0));
        time.update_with_delta(Duration::from_millis(16));
        assert_eq!(time.delta(), Duration::ZERO);
        time.set_paused(true);
        time.reset_scale_and_pause();
        assert!(!time.paused());
        assert_eq!(time.scale(), 1.0);
    }

    #[test]
    fn the_wall_clock_keeps_one_answer_a_frame_and_remembers_being_read() {
        let mut clock = WallClock::default();
        assert!(!clock.was_read());
        let first = WallClock::simulated(Duration::from_millis(1_999));
        assert_eq!(first.unix_seconds, WallClock::SIMULATED_EPOCH + 1);
        assert!(first.simulated);
        clock.set(first);
        assert_eq!(clock.peek(), first);
        assert!(
            !clock.was_read(),
            "the engine looking is not the game reading"
        );
        assert_eq!(clock.read(), first);
        assert!(clock.was_read());
        clock.set(WallClock::simulated(Duration::from_secs(5)));
        assert_eq!(clock.previous(), first);
        assert_eq!(clock.read().unix_seconds, WallClock::SIMULATED_EPOCH + 5);
    }

    #[test]
    fn seconds_since_1970_are_dates() {
        assert_eq!(civil_from_unix(0), (1970, 1, 1, 0, 0, 0));
        assert_eq!(
            civil_from_unix(WallClock::SIMULATED_EPOCH),
            (2000, 1, 1, 0, 0, 0)
        );
        // A leap day, the second before a year turns, and times before 1970.
        assert_eq!(civil_from_unix(1_709_210_096), (2024, 2, 29, 12, 34, 56));
        assert_eq!(civil_from_unix(1_767_225_599), (2025, 12, 31, 23, 59, 59));
        assert_eq!(civil_from_unix(-1), (1969, 12, 31, 23, 59, 59));
        assert_eq!(civil_from_unix(-31_622_400), (1968, 12, 31, 0, 0, 0));
    }

    #[test]
    fn a_hold_stops_the_clock_and_leaves_the_pause_alone() {
        let mut time = Time::default();
        time.set_held(true);
        time.update_with_delta(Duration::from_millis(16));
        assert_eq!(time.delta(), Duration::ZERO);
        assert_eq!(time.real_delta(), Duration::from_millis(16));
        assert!(time.held() && !time.paused());
        time.set_paused(true);
        time.set_held(false);
        time.update_with_delta(Duration::from_millis(16));
        assert_eq!(time.delta(), Duration::ZERO, "the game's pause still holds");
        time.set_paused(false);
        time.update_with_delta(Duration::from_millis(16));
        assert_eq!(time.delta(), Duration::from_millis(16));
    }
}

//! Frame timing.

use std::time::Duration;

// `std::time::Instant` panics on wasm32; `web_time` is the same type natively.
use web_time::Instant;

/// Per-frame timing information, updated once at the start of every frame.
#[derive(Debug, Clone)]
pub struct Time {
    last_update: Option<Instant>,
    delta: Duration,
    elapsed: Duration,
    frame: u64,
    /// Upper bound for a single frame's delta, so a debugger pause or window
    /// drag doesn't produce one enormous step.
    max_delta: Duration,
}

impl Default for Time {
    fn default() -> Self {
        Self {
            last_update: None,
            delta: Duration::ZERO,
            elapsed: Duration::ZERO,
            frame: 0,
            max_delta: Duration::from_millis(250),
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

    /// Advances time by an explicit amount (tests, replays, fixed-rate capture).
    pub fn update_with_delta(&mut self, delta: Duration) {
        self.delta = delta.min(self.max_delta);
        self.elapsed += self.delta;
        self.frame += 1;
    }

    /// Duration of the previous frame.
    pub fn delta(&self) -> Duration {
        self.delta
    }

    /// Duration of the previous frame in seconds.
    pub fn delta_secs(&self) -> f32 {
        self.delta.as_secs_f32()
    }

    /// Total (clamped) time since the first update.
    pub fn elapsed(&self) -> Duration {
        self.elapsed
    }

    pub fn elapsed_secs(&self) -> f32 {
        self.elapsed.as_secs_f32()
    }

    /// Number of updates so far.
    pub fn frame(&self) -> u64 {
        self.frame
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
}

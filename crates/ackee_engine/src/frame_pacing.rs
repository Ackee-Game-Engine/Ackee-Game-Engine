//! Frame pacing in the windowed runner: the frame rate limit, and when frame generation's real
//! frame is presented ([ADR 0058](../../../docs/adr/0058-frame-pacing.md), and
//! [ADR 0048](../../../docs/adr/0048-frame-generation-and-presentation.md) for frame
//! generation).
//!
//! Everything here runs on the profiler's clock ([`ackee_core::profile::now`], a [`Duration`]
//! since the process started), which is the clock [`ackee_render::PresentRecord`]s are on. The
//! arithmetic is kept apart from the clock so it can be tested without waiting.
//!
//! **Where the limiter waits.** After the frame is presented and before the next one reads its
//! input: the runner calls `FramePacer::limit_frame_rate` at the end of a redraw, and the
//! window's events that arrive while it waits are handled before the next redraw reads the pads
//! and advances the clock. A frame is then simulated, drawn and presented straight after its
//! input was read, so the limit costs no latency beyond the frame's own work. Waiting anywhere
//! else — before the present, or between reading input and simulating — would hold a finished
//! frame, or stale input, for the length of the wait.
//!
//! **How it waits.** Each frame starts on a grid: the next frame may start one interval after
//! this one was *due* to start, not after it actually did, so a wait that overshoots by a
//! fraction of a millisecond is taken back by the next and the rate never drifts. A frame that
//! is late (its work took longer than the interval) starts at once, and the grid starts again
//! from it rather than hurrying the frames after it. The wait sleeps to within a margin of the
//! deadline and spins the rest. On Windows `std::thread::sleep` is a high-resolution waitable
//! timer (Windows 10 1803 and later), which oversleeps by about half a millisecond with no
//! `timeBeginPeriod`; the margin follows how much the sleeps have overslept lately
//! ([`SleepMargin`]), so the spin is about as short as the timer allows. Without a limit
//! nothing sleeps or spins.
//!
//! **With a low latency mode** ([ADR 0126](../../../docs/adr/0126-nvidia-reflex.md): NVIDIA
//! Reflex). The GPU's driver has a wait of its own for this same place, which it uses to start
//! each frame just in time for the GPU. While the mode is on the driver paces the frames: the
//! limit is handed to it as the least interval between frames, this limiter stands aside, and
//! the wait is the driver's alone. Two limiters each waiting for their own grid would hold a
//! frame for whichever was later and beat against each other. While the mode is off this
//! limiter keeps the limit as before, and the driver's wait is still called after it, as NVIDIA
//! asks of an application that has the mode: it returns at once unless the player's own
//! driver settings give it a reason to wait.

use std::time::Duration;

use ackee_render::{RenderError, Renderer};

pub use ackee_render::presentation::FRAME_RATE_LIMIT_RANGE;
/// The wait and its margin live beside the render thread's, which waits with them too.
pub use ackee_render::presentation::{SleepMargin, wait_until};

/// With V-Sync on, a limit at least this share of the display's refresh rate is left to V-Sync:
/// a limit of 60 on a display at 59.94 Hz would otherwise fight the display for a frame now
/// and then.
const DISPLAY_GOVERNS: f64 = 0.995;

/// The time between frames a frame rate limit asks for, or `None` where nothing is to be
/// limited: no limit, or a limit the display already holds.
///
/// `limit` is in frames a second (0 for none). `refresh` is the display's refresh rate in hertz
/// (0 where it is not known). `display_paced` is whether the present mode waits for the
/// display (V-Sync on). `presents_per_frame` is 2 while frame generation generates, since each
/// rendered frame then takes two refreshes.
///
/// With V-Sync on and a limit at or above what the display allows, V-Sync governs and the
/// limiter stands aside; below it, the limiter governs.
pub fn limit_interval(
    limit: f32,
    refresh: f32,
    display_paced: bool,
    presents_per_frame: u32,
) -> Option<Duration> {
    if !(limit.is_finite() && limit > 0.0) {
        return None;
    }
    let limit = f64::from(limit);
    let display_rate = f64::from(refresh) / f64::from(presents_per_frame.max(1));
    if display_paced && refresh > 0.0 && limit >= display_rate * DISPLAY_GOVERNS {
        return None;
    }
    Some(Duration::from_secs_f64(1.0 / limit))
}

/// When each frame may start under a frame rate limit.
#[derive(Debug, Default, Clone)]
pub struct FrameLimiter {
    /// When the frame now running was due to start, once there has been one.
    started: Option<Duration>,
}

impl FrameLimiter {
    /// When the next frame may start, given that it is `now` and a frame should take
    /// `interval`; `None` to start at once. The frame is then taken to have started at the
    /// time returned (or `now`), which is what the next call measures from.
    pub fn next_start(&mut self, now: Duration, interval: Option<Duration>) -> Option<Duration> {
        let due = interval
            .zip(self.started)
            .map(|(interval, started)| started + interval)
            .filter(|due| *due > now);
        self.started = Some(due.unwrap_or(now));
        due
    }

    /// Forgets the grid: the next frame starts at once and the grid starts from it.
    pub fn reset(&mut self) {
        self.started = None;
    }
}

/// How long frame generation holds the real frame after the generated one, without V-Sync.
///
/// `production` is the smoothed time a frame takes to simulate and draw, the hold and the
/// limiter's wait left out. Without a limit the hold is half of it: the generated frame is
/// shown for half a frame and the real one for the rest of the frame's own time, which is the
/// even split a frame that cannot overlap its successor allows (see
/// `FramePacer::present_real_frame`).
///
/// Under a limit of `interval` a frame repeats every interval as long as its work and hold fit
/// in it, so the real frame belongs halfway between two generated ones: half the interval
/// after its generated frame. That fits while the work takes at most half the interval; past
/// that the hold shrinks to what is left of the interval (`interval - production`), which keeps
/// the limit and splits the interval as evenly as it can, until it is less than half the work
/// and the hold without a limit takes over.
pub fn real_frame_hold(production: Duration, interval: Option<Duration>) -> Duration {
    let unlimited = production / 2;
    match interval.map(|interval| (interval, interval.saturating_sub(production))) {
        Some((interval, left)) if left > unlimited => left.min(interval / 2),
        _ => unlimited,
    }
}

/// The windowed runner's pacing: the frame rate limit, and the real frame a generating frame
/// leaves waiting (Phase 22, frame generation).
///
/// Each rendered frame presents twice while frame generation runs: the generated frame, halfway
/// between the last real frame and this one, and then this one. The real frame is therefore
/// shown one generated frame late, which is the latency frame generation costs by design.
///
/// **With V-Sync** (FIFO or FIFO relaxed) the swapchain paces the two: each present takes a
/// refresh of its own, so the real frame is handed over at once and the display spaces them.
///
/// **Without V-Sync** a present is shown as soon as it is made (Immediate), or at the next
/// refresh as the newest (Mailbox), so the real frame is held after the generated one for
/// [`real_frame_hold`] of the smoothed production time. The production time is the time from
/// one real present to the next generated one -- what a frame costs to simulate and draw --
/// with the limiter's wait between them taken out, smoothed exponentially (1/8 of each new
/// frame). It leaves out the hold itself: smoothing the whole real-to-real interval, hold
/// included, would feed the hold back into itself and settle at a hold as long as the frame,
/// halving the frame rate. The hold is capped at 25 ms, and a gap over 250 ms (a load, a window
/// being dragged) is not taken as a frame's cost.
///
/// The frame rate limit counts **rendered** frames: at a limit of 60 with frame generation on,
/// 60 frames are simulated and drawn a second and 120 are presented.
///
/// Without a limit this is simple and bounded, not ideal: the hold is spent on the main thread,
/// so a frame that takes `p` to produce is shown for `p / 2` generated and `p` real, and the
/// real frame rate drops to `1 / (1.5 p)` while `2 / (1.5 p)` frames reach the screen. Pacing
/// evenly at the full rate needs the hold to overlap the next frame's work, which is the render
/// thread's to give (Phase 23); with V-Sync the display does it already, and under a limit the
/// hold fits inside the limiter's wait.
#[derive(Debug, Default)]
pub(crate) struct FramePacer {
    /// The smoothed production time, in seconds, once one has been measured.
    production: Option<f64>,
    limiter: FrameLimiter,
    margin: SleepMargin,
    /// The interval the last frame was limited to.
    interval: Option<Duration>,
    /// How long the limiter waited after the last real present, which the next production time
    /// leaves out.
    waited: Duration,
}

impl FramePacer {
    /// How much of each new production time the smoothed one takes.
    const SMOOTHING: f64 = 0.125;
    /// The longest the real frame is held.
    const MAX_HOLD: Duration = Duration::from_millis(25);
    /// A gap longer than this is not a frame's cost.
    const MAX_PRODUCTION: Duration = Duration::from_millis(250);

    /// Presents the renderer's waiting real frame, if it has one, after the pacing above.
    pub(crate) fn present_real_frame(
        &mut self,
        renderer: &mut Renderer,
    ) -> Result<(), RenderError> {
        if !renderer.has_pending_present() {
            return Ok(());
        }
        ackee_core::profile_scope!("frame generation present");
        let display_paced = renderer
            .present_mode()
            .is_some_and(ackee_render::presentation::waits_for_display);
        let waited = std::mem::take(&mut self.waited);
        if !display_paced {
            let mut recent = renderer.present_history().rev();
            if let Some(generated) = recent.next().filter(|present| present.generated) {
                if let Some(production) = recent
                    .find(|present| !present.generated)
                    .and_then(|real| generated.at.checked_sub(real.at))
                    .map(|gap| gap.saturating_sub(waited))
                    .filter(|production| *production <= Self::MAX_PRODUCTION)
                {
                    let seconds = production.as_secs_f64();
                    self.production = Some(match self.production {
                        Some(smoothed) => smoothed + (seconds - smoothed) * Self::SMOOTHING,
                        None => seconds,
                    });
                }
                if let Some(smoothed) = self.production {
                    let production = Duration::from_secs_f64(smoothed);
                    let hold = real_frame_hold(production, self.interval).min(Self::MAX_HOLD);
                    wait_until(generated.at + hold, &mut self.margin);
                }
            }
        }
        renderer.present_pending()?;
        Ok(())
    }

    /// Waits until the next frame may start under the renderer's frame rate limit, if it has
    /// one that the display does not already hold. Called after the frame is presented and
    /// before the next one reads its input.
    pub(crate) fn limit_frame_rate(&mut self, renderer: &Renderer) {
        let present_mode = renderer.present_mode();
        let display_paced = present_mode.is_some_and(ackee_render::presentation::waits_for_display);
        let generating = renderer.frame_generation() && renderer.frame_generation_available();
        let interval = limit_interval(
            renderer.frame_rate_limit(),
            renderer.display_refresh_rate(),
            display_paced,
            if generating { 2 } else { 1 },
        );
        self.pace(renderer.low_latency(), interval);
    }

    /// The wait before the next frame, given the interval the limit asks for: the driver's
    /// where its low latency mode paces frames, and this limiter's (with the driver's wait
    /// called after it, for nothing) where it does not. See the module's documentation.
    fn pace(&mut self, low_latency: &ackee_render::LowLatency, interval: Option<Duration>) {
        if low_latency.paces_frames() {
            // The limit is the driver's to keep, and the grid starts again from the frame
            // this limiter next governs.
            low_latency.set_minimum_interval(interval);
            self.limiter.reset();
            self.interval = interval;
            self.waited = low_latency.sleep();
            return;
        }
        if interval != self.interval {
            // A new limit starts its grid from this frame.
            self.limiter.reset();
            self.interval = interval;
        }
        let now = ackee_core::profile::now();
        self.waited = match self.limiter.next_start(now, interval) {
            Some(start) => {
                ackee_core::profile_scope!("frame rate limit");
                wait_until(start, &mut self.margin)
            }
            None => Duration::ZERO,
        };
        self.waited += low_latency.sleep();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(value: f64) -> Duration {
        Duration::from_secs_f64(value / 1000.0)
    }

    #[test]
    fn the_limit_steps_aside_where_the_display_holds_the_rate() {
        let at = |limit, refresh, paced, presents| {
            limit_interval(limit, refresh, paced, presents).map(|d| d.as_secs_f64() * 1000.0)
        };
        assert_eq!(at(0.0, 60.0, false, 1), None, "no limit");
        assert_eq!(at(f32::NAN, 60.0, false, 1), None);
        assert_eq!(at(-30.0, 60.0, false, 1), None);
        // Without V-Sync the limit always governs.
        assert!((at(60.0, 60.0, false, 1).unwrap() - 16.6667).abs() < 1e-3);
        assert!((at(240.0, 144.0, false, 1).unwrap() - 4.1667).abs() < 1e-3);
        // With V-Sync, a limit at or above the refresh is V-Sync's...
        assert_eq!(at(144.0, 144.0, true, 1), None);
        assert_eq!(at(240.0, 144.0, true, 1), None);
        assert_eq!(at(60.0, 59.94, true, 1), None, "60 on a 59.94 Hz display");
        // ...and one below it the limiter's.
        assert!((at(60.0, 144.0, true, 1).unwrap() - 16.6667).abs() < 1e-3);
        // Where the refresh is not known, the limiter keeps the limit.
        assert!(at(60.0, 0.0, true, 1).is_some());
        // Generating frames present twice a frame, so V-Sync holds half the refresh.
        assert_eq!(at(72.0, 144.0, true, 2), None);
        assert!((at(60.0, 144.0, true, 2).unwrap() - 16.6667).abs() < 1e-3);
    }

    /// The pacing decisions a 60 fps limit makes over a second of frames whose work varies:
    /// every frame starts on the grid, so the mean frame time is exactly the interval.
    #[test]
    fn frames_start_on_a_grid_that_does_not_drift() {
        let interval = Some(ms(1000.0 / 60.0));
        let mut limiter = FrameLimiter::default();
        let mut now = ms(5.0);
        assert_eq!(
            limiter.next_start(now, interval),
            None,
            "the first frame runs"
        );
        let first = now;
        let mut starts = vec![first];
        for frame in 0..120u32 {
            // Work of 2 to 12 ms, and a wait that oversleeps its deadline by up to 0.4 ms.
            now += ms(2.0 + f64::from(frame * 7 % 11));
            let start = limiter
                .next_start(now, interval)
                .expect("a frame this short waits");
            assert!(start > now);
            now = start + ms(f64::from(frame % 5) * 0.1);
            starts.push(start);
        }
        for pair in starts.windows(2) {
            let gap = (pair[1] - pair[0]).as_secs_f64() * 1000.0;
            assert!(
                (gap - 16.6667).abs() < 1e-3,
                "{gap} ms between frame starts"
            );
        }
        // The oversleeps were taken back: 120 frames are 2 s to the microsecond.
        let total = (*starts.last().unwrap() - first).as_secs_f64();
        assert!((total - 2.0).abs() < 1e-6, "{total} s");
    }

    #[test]
    fn a_late_frame_starts_at_once_and_the_grid_starts_again_from_it() {
        let interval = Some(ms(10.0));
        let mut limiter = FrameLimiter::default();
        assert_eq!(limiter.next_start(ms(0.0), interval), None);
        assert_eq!(limiter.next_start(ms(4.0), interval), Some(ms(10.0)));
        // 25 ms of work: late, so no wait, and no hurried frames after it.
        assert_eq!(limiter.next_start(ms(35.0), interval), None);
        assert_eq!(limiter.next_start(ms(38.0), interval), Some(ms(45.0)));
        // No limit: nothing waits, and a limit again starts from the frame it comes back at.
        assert_eq!(limiter.next_start(ms(46.0), None), None);
        assert_eq!(limiter.next_start(ms(47.0), None), None);
        assert_eq!(limiter.next_start(ms(48.0), interval), Some(ms(57.0)));
        limiter.reset();
        assert_eq!(limiter.next_start(ms(60.0), interval), None);
        assert_eq!(limiter.next_start(ms(61.0), interval), Some(ms(70.0)));
    }

    #[test]
    fn the_real_frame_is_held_halfway_between_generated_frames() {
        let hold = |production: f64, interval: Option<f64>| {
            real_frame_hold(ms(production), interval.map(ms)).as_secs_f64() * 1000.0
        };
        // No limit: half the production.
        assert!((hold(10.0, None) - 5.0).abs() < 1e-6);
        // A 60 fps limit with work that fits in half the interval: half the interval.
        assert!((hold(4.0, Some(16.0)) - 8.0).abs() < 1e-6);
        assert!((hold(8.0, Some(16.0)) - 8.0).abs() < 1e-6);
        // Work past half the interval: what is left of the interval, so the limit holds.
        assert!((hold(10.0, Some(16.0)) - 6.0).abs() < 1e-6);
        // Work past two thirds: half the work, as without a limit.
        assert!((hold(12.0, Some(16.0)) - 6.0).abs() < 1e-6);
        assert!((hold(20.0, Some(16.0)) - 10.0).abs() < 1e-6);
    }

    /// The two limiters agree: while the driver's low latency mode paces frames it is handed
    /// the limit and this limiter does not wait, and while it does not, this limiter waits and
    /// the driver is handed no limit. Either way the frames come at the limit, not at half of
    /// it, and the driver's sleep is called once a frame.
    #[test]
    fn the_driver_takes_the_limit_while_it_paces() {
        use ackee_render::low_latency::fake::FakeLatency;
        use ackee_render::{LowLatency, LowLatencyMode};

        let interval = Some(ms(8.0));
        let frames = 25u32;
        let run = |mode: LowLatencyMode| {
            let fake = std::sync::Arc::new(FakeLatency::default());
            let low_latency = LowLatency::with_backend(Box::new(std::sync::Arc::clone(&fake)));
            low_latency.set_mode(mode);
            let mut pacer = FramePacer::default();
            pacer.pace(&low_latency, interval);
            let mut last = ackee_core::profile::now();
            let mut waited = Duration::ZERO;
            let mut gaps = Vec::new();
            for _ in 0..frames {
                // A millisecond of work, then the wait.
                let until = ackee_core::profile::now() + ms(1.0);
                while ackee_core::profile::now() < until {
                    std::hint::spin_loop();
                }
                pacer.pace(&low_latency, interval);
                waited += pacer.waited;
                let now = ackee_core::profile::now();
                gaps.push((now - last).as_secs_f64() * 1000.0);
                last = now;
            }
            // The median frame: the tests beside this one spin too, and a frame the machine
            // made late is not the limiter's.
            gaps.sort_by(f64::total_cmp);
            let median = gaps[gaps.len() / 2];
            (fake, pacer, median, waited)
        };

        let (fake, pacer, median, waited) = run(LowLatencyMode::On);
        assert_eq!(fake.sleeps(), frames as usize + 1);
        let told = fake.modes();
        assert_eq!(told.len(), 1, "{told:?}");
        assert_eq!(told[0].mode, LowLatencyMode::On);
        assert_eq!(told[0].minimum_interval_us, 8_000);
        assert!(
            pacer.limiter.started.is_none(),
            "the engine's limiter stood aside"
        );
        assert!(
            (7.5..10.0).contains(&median),
            "{median} ms a frame (median) with the driver pacing"
        );
        assert!(waited > ms(100.0), "the wait was the driver's: {waited:?}");

        let (fake, pacer, median, _) = run(LowLatencyMode::Off);
        assert_eq!(
            fake.sleeps(),
            frames as usize + 1,
            "called whatever the mode"
        );
        let told = fake.modes();
        assert_eq!(told.len(), 1, "{told:?}");
        assert_eq!(told[0].mode, LowLatencyMode::Off);
        assert_eq!(
            told[0].minimum_interval_us, 0,
            "the limit is the engine's to keep"
        );
        assert!(
            pacer.limiter.started.is_some(),
            "the engine's limiter governs"
        );
        assert!(
            (7.5..10.0).contains(&median),
            "{median} ms a frame (median) with the engine pacing"
        );

        // No limit: nothing waits in either mode.
        for mode in [LowLatencyMode::Off, LowLatencyMode::Boost] {
            let fake = std::sync::Arc::new(FakeLatency::default());
            let low_latency = LowLatency::with_backend(Box::new(std::sync::Arc::clone(&fake)));
            low_latency.set_mode(mode);
            let mut pacer = FramePacer::default();
            for _ in 0..5 {
                pacer.pace(&low_latency, None);
                assert!(pacer.waited < ms(2.0), "{:?}", pacer.waited);
            }
            assert_eq!(fake.modes()[0].minimum_interval_us, 0);
        }

        // And with no mode at all, the limiter is as it always was.
        let none = LowLatency::unavailable(ackee_render::low_latency::Unavailable::NoWindow);
        none.set_mode(LowLatencyMode::On);
        let mut pacer = FramePacer::default();
        pacer.pace(&none, interval);
        pacer.pace(&none, interval);
        assert!(pacer.limiter.started.is_some());
    }

    /// The real clock, sleeping and spinning: a 60, 144 and 240 fps limit over a run of frames
    /// with work in them keeps its mean frame time within 0.3 ms of the interval. The grid
    /// makes the mean exact but for the first and last frames' error, so this holds on a busy
    /// machine too. A frame the machine made late (a hitch longer than the frame) restarts the
    /// grid, and the gap before it is not the limiter's, so it is left out of the mean.
    #[test]
    fn the_wait_keeps_the_rate_on_the_real_clock() {
        for fps in [60.0f32, 144.0, 240.0] {
            let interval = limit_interval(fps, 0.0, false, 1).unwrap();
            let mut limiter = FrameLimiter::default();
            let mut margin = SleepMargin::default();
            let frames = (fps as usize / 2).max(60);
            // Each frame's start, and whether the limiter set it.
            let mut starts: Vec<(Duration, bool)> = Vec::with_capacity(frames + 1);
            let mut late = Vec::new();
            for frame in 0..=frames {
                let paced = match limiter.next_start(ackee_core::profile::now(), Some(interval)) {
                    Some(start) => {
                        wait_until(start, &mut margin);
                        late.push(ackee_core::profile::now().saturating_sub(start));
                        true
                    }
                    None => false,
                };
                starts.push((ackee_core::profile::now(), paced));
                // A frame's work: a fifth of the interval, give or take.
                let work = interval / 5 + interval / 10 * (frame as u32 % 3);
                let until = ackee_core::profile::now() + work;
                while ackee_core::profile::now() < until {
                    std::hint::spin_loop();
                }
            }
            let gaps: Vec<f64> = starts
                .windows(2)
                .filter(|pair| pair[1].1)
                .map(|pair| (pair[1].0 - pair[0].0).as_secs_f64())
                .collect();
            // A machine too busy to keep a fifth of the interval for the frame's work (the
            // tests beside this one spin too) is not measuring the limiter.
            if gaps.len() * 2 < frames {
                eprintln!(
                    "{fps} fps: only {} of {frames} frames were on time: too busy to measure",
                    gaps.len()
                );
                continue;
            }
            let mean = gaps.iter().sum::<f64>() / gaps.len() as f64;
            let error_ms = (mean - interval.as_secs_f64()) * 1000.0;
            late.sort_unstable();
            let p99 = late[(late.len() - 1) * 99 / 100].as_secs_f64() * 1000.0;
            eprintln!(
                "{fps} fps: mean frame {:.4} ms (error {error_ms:+.4} ms) over {} frames, start \
                 late by {:.4} ms median, {p99:.4} ms p99, margin {:.3} ms",
                mean * 1000.0,
                gaps.len(),
                late[late.len() / 2].as_secs_f64() * 1000.0,
                margin.margin().as_secs_f64() * 1000.0,
            );
            assert!(
                error_ms.abs() < 0.3,
                "{fps} fps: the mean frame is {error_ms:+.4} ms off"
            );
        }
    }
}

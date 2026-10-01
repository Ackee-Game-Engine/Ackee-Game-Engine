//! How a window's frames reach the display: the V-Sync mode a game asks for, and the present
//! mode of the surface that carries it out ([ADR 0058](../../../docs/adr/0058-frame-pacing.md)).
//!
//! A game asks for one of four behaviours rather than a present mode, because which present
//! modes a surface offers depends on the GPU, the driver and the backend, and a menu cannot
//! offer what it cannot see. Each behaviour is a list of present modes in order of preference;
//! the first one the surface supports is used, and FIFO, which every surface supports, is the
//! last resort of all of them.
//!
//! | `vsync_mode` | Behaviour | Present modes, preferred first |
//! |---|---|---|
//! | 0 `Off` | No waiting for the display and no tearing | Mailbox, Immediate, FIFO |
//! | 1 `On` | Every frame waits for a refresh | FIFO |
//! | 2 `Adaptive` | Waits for a refresh, tears a frame that misses one | FIFO relaxed, FIFO |
//! | 3 `Tearing` | No waiting, torn frames allowed: the least latency | Immediate, Mailbox, FIFO |
//!
//! `Off` prefers Mailbox over Immediate: the frame shown at each refresh is the newest whole
//! one, so the game runs as fast as it likes and nothing tears, at a latency within a refresh of
//! Immediate's. Where the surface has no Mailbox (some drivers, and D3D12 without
//! `DXGI_FEATURE_PRESENT_ALLOW_TEARING` offers only FIFO and Mailbox), Immediate stands in. That
//! is the V-Sync switch most games show; `Tearing` is there for a player who wants the last
//! fraction of a refresh and does not mind the tear.
//!
//! The waits the windowed runner paces frames with live here too ([`wait_until`],
//! [`SleepMargin`]), since a render thread waits with them as well: for frame generation's real
//! frame ([`RealFramePacer`], and on the GPU's times [`ReadyPacer`]).

use std::time::Duration;

/// Frames a second a frame rate limit may ask for (`frame_rate_limit` by name); 0, no limit,
/// is the one value outside it that is taken.
pub const FRAME_RATE_LIMIT_RANGE: (f32, f32) = (1.0, 1000.0);

/// The present modes by the names `present_mode_available_<name>` asks after.
pub const PRESENT_MODE_NAMES: [(&str, wgpu::PresentMode); 4] = [
    ("fifo", wgpu::PresentMode::Fifo),
    ("fifo_relaxed", wgpu::PresentMode::FifoRelaxed),
    ("mailbox", wgpu::PresentMode::Mailbox),
    ("immediate", wgpu::PresentMode::Immediate),
];

/// The present mode [`PRESENT_MODE_NAMES`] calls `name`.
pub fn present_mode_named(name: &str) -> Option<wgpu::PresentMode> {
    PRESENT_MODE_NAMES
        .iter()
        .find(|(known, _)| *known == name)
        .map(|(_, mode)| *mode)
}

/// What a game asks of presentation: `vsync_mode` by name, and `vsync` as a switch between
/// [`VsyncMode::On`] and [`VsyncMode::Off`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum VsyncMode {
    /// No waiting for the display, no tearing where the surface can avoid it (Mailbox).
    Off,
    /// Every frame waits for a refresh (FIFO). The default.
    #[default]
    On,
    /// Waits for a refresh, and shows a late frame at once, torn (FIFO relaxed).
    Adaptive,
    /// No waiting and tearing allowed (Immediate): the least latency.
    Tearing,
}

impl VsyncMode {
    /// Every mode, in the order `vsync_mode` numbers them.
    pub const ALL: [Self; 4] = [Self::Off, Self::On, Self::Adaptive, Self::Tearing];

    /// The mode `vsync_mode` numbers `index`, if it is one.
    pub fn from_index(index: f32) -> Option<Self> {
        (index.fract() == 0.0 && (0.0..4.0).contains(&index)).then(|| Self::ALL[index as usize])
    }

    /// The number `vsync_mode` reads for this mode.
    pub fn index(self) -> u32 {
        match self {
            Self::Off => 0,
            Self::On => 1,
            Self::Adaptive => 2,
            Self::Tearing => 3,
        }
    }

    /// What `vsync` reads: whether presentation waits for the display.
    pub fn waits(self) -> bool {
        matches!(self, Self::On | Self::Adaptive)
    }

    /// The present modes that carry this mode out, preferred first. FIFO is always last, since
    /// every surface has it.
    pub fn preferences(self) -> &'static [wgpu::PresentMode] {
        use wgpu::PresentMode::{Fifo, FifoRelaxed, Immediate, Mailbox};
        match self {
            Self::Off => &[Mailbox, Immediate, Fifo],
            Self::On => &[Fifo],
            Self::Adaptive => &[FifoRelaxed, Fifo],
            Self::Tearing => &[Immediate, Mailbox, Fifo],
        }
    }

    /// The present mode this mode takes on a surface that supports `supported`: the first of
    /// [`VsyncMode::preferences`] among them, or FIFO where the list says nothing useful.
    pub fn choose(self, supported: &[wgpu::PresentMode]) -> wgpu::PresentMode {
        self.preferences()
            .iter()
            .copied()
            .find(|mode| supported.contains(mode))
            .unwrap_or(wgpu::PresentMode::Fifo)
    }
}

/// Whether a present mode shows each frame at a refresh of the display, so the display is what
/// paces the frames: FIFO, and FIFO relaxed while the game keeps up.
pub fn waits_for_display(mode: wgpu::PresentMode) -> bool {
    matches!(
        mode,
        wgpu::PresentMode::Fifo | wgpu::PresentMode::FifoRelaxed | wgpu::PresentMode::AutoVsync
    )
}

/// The number `present_mode` reads for a present mode: 1 FIFO, 2 FIFO relaxed, 3 Mailbox,
/// 4 Immediate. 0 is kept for "no surface".
pub fn present_mode_index(mode: wgpu::PresentMode) -> u32 {
    match mode {
        wgpu::PresentMode::Fifo | wgpu::PresentMode::AutoVsync => 1,
        wgpu::PresentMode::FifoRelaxed => 2,
        wgpu::PresentMode::Mailbox => 3,
        wgpu::PresentMode::Immediate | wgpu::PresentMode::AutoNoVsync => 4,
    }
}

/// How far ahead of a deadline to stop sleeping and spin: a little more than the timer has
/// overslept lately.
///
/// A sleep that oversleeps by more than the margin raises it at once; the margin then comes
/// back down slowly (1/32 of the way a sleep) towards what the sleeps are doing now, so one bad
/// sleep costs some spinning for a second or so rather than a late frame every so often.
#[derive(Debug, Clone, Copy)]
pub struct SleepMargin {
    /// The oversleep being allowed for.
    oversleep: Duration,
}

impl Default for SleepMargin {
    fn default() -> Self {
        Self {
            oversleep: Duration::from_millis(1),
        }
    }
}

impl SleepMargin {
    /// What is added to the oversleep, for the timer's noise.
    const SLACK: Duration = Duration::from_micros(200);
    /// The shortest margin: under this a sleep saves nothing worth the risk.
    pub const MIN: Duration = Duration::from_micros(300);
    /// The longest: a timer that bad is spun past rather than trusted.
    pub const MAX: Duration = Duration::from_millis(3);

    /// How far ahead of a deadline the sleep stops.
    pub fn margin(self) -> Duration {
        (self.oversleep + Self::SLACK).clamp(Self::MIN, Self::MAX)
    }

    /// Notes how much a sleep overslept.
    pub fn observe(&mut self, oversleep: Duration) {
        let oversleep = oversleep.min(Self::MAX);
        if oversleep > self.oversleep {
            self.oversleep = oversleep;
        } else {
            self.oversleep -= (self.oversleep - oversleep) / 32;
        }
    }
}

/// Waits until `deadline` on the profiler's clock ([`ackee_core::profile::now`]): a sleep to
/// within `margin` of it, and a spin for the rest. Returns how long it waited.
///
/// On Windows `std::thread::sleep` is a high-resolution waitable timer (Windows 10 1803 and
/// later), which oversleeps by about half a millisecond with no `timeBeginPeriod`; the margin
/// follows how much the sleeps have overslept lately, so the spin is about as short as the timer
/// allows ([ADR 0058](../../../docs/adr/0058-frame-pacing.md)).
pub fn wait_until(deadline: Duration, margin: &mut SleepMargin) -> Duration {
    wait(deadline, margin, None, || false)
}

/// [`wait_until`], stopping early as soon as `stop` says so; `stop` is asked at least once a
/// millisecond. Returns how long it waited.
pub fn wait_until_or(
    deadline: Duration,
    margin: &mut SleepMargin,
    stop: impl FnMut() -> bool,
) -> Duration {
    wait(deadline, margin, Some(Duration::from_millis(1)), stop)
}

/// The wait both of those are: sleeps of at most `look`, where there is one.
fn wait(
    deadline: Duration,
    margin: &mut SleepMargin,
    look: Option<Duration>,
    mut stop: impl FnMut() -> bool,
) -> Duration {
    let began = ackee_core::profile::now();
    loop {
        let now = ackee_core::profile::now();
        let Some(left) = deadline.checked_sub(now).filter(|left| !left.is_zero()) else {
            return now.saturating_sub(began);
        };
        if stop() {
            return now.saturating_sub(began);
        }
        let keep = margin.margin();
        if left > keep {
            let asked = look.map_or(left - keep, |look| (left - keep).min(look));
            std::thread::sleep(asked);
            let slept = ackee_core::profile::now().saturating_sub(now);
            margin.observe(slept.saturating_sub(asked));
        } else {
            std::hint::spin_loop();
        }
    }
}

/// When the render thread presents frame generation's real frame (Phase 23, step 5): halfway
/// between the generated frame just presented and the next one, by when they were presented. A
/// window's frames are paced on the GPU's times instead ([`ReadyPacer`]) where the device can
/// time them; this is a recording renderer's pacer, and a window's without GPU timestamps.
///
/// A generating frame presents its generated frame at the end of its draw and leaves the real
/// one waiting; where the display does not pace presents (no V-Sync), the render thread holds it
/// for half the smoothed interval between generated frames, so the two alternate evenly. It
/// measures generated to generated, which the synchronous pacer (ADR 0048) could not: there the
/// hold sat inside the interval and fed back into itself, while on a render thread it overlaps
/// the next frame's simulation. The main thread waiting for the frame half ends the hold at
/// once, since holding then would delay the next frame rather than space the two. A gap over
/// 250 ms (a load, a window being dragged) is not taken as a frame's, and the hold is at most
/// 25 ms.
#[derive(Debug, Default)]
pub struct RealFramePacer {
    /// The smoothed interval between generated frames, in seconds, once one was measured.
    interval: Option<f64>,
    margin: SleepMargin,
    /// The last generated frame [`RealFramePacer::hold_after`] took an interval to.
    last: Option<Duration>,
}

impl RealFramePacer {
    /// How much of each new interval the smoothed one takes.
    const SMOOTHING: f64 = 0.125;
    /// The longest the real frame is held.
    pub const MAX_HOLD: Duration = Duration::from_millis(25);
    /// A gap longer than this is not a frame's.
    const MAX_INTERVAL: Duration = Duration::from_millis(250);

    /// When the real frame is due, given the presents so far (oldest first) the last of which
    /// is the generated frame just presented; `None` where there is nothing to hold for yet.
    pub fn due(
        &mut self,
        mut presents: impl DoubleEndedIterator<Item = crate::PresentRecord>,
    ) -> Option<Duration> {
        let generated = presents.next_back().filter(|present| present.generated)?;
        if let Some(gap) = presents
            .rev()
            .find(|present| present.generated)
            .and_then(|previous| generated.at.checked_sub(previous.at))
            .filter(|gap| *gap <= Self::MAX_INTERVAL)
        {
            let seconds = gap.as_secs_f64();
            self.interval = Some(match self.interval {
                Some(smoothed) => smoothed + (seconds - smoothed) * Self::SMOOTHING,
                None => seconds,
            });
        }
        let hold = Duration::from_secs_f64(self.interval? / 2.0).min(Self::MAX_HOLD);
        Some(generated.at + hold)
    }

    /// Waits until `due`, or until `stop` says to present at once.
    pub fn wait(&mut self, due: Duration, stop: impl FnMut() -> bool) -> Duration {
        wait_until_or(due, &mut self.margin, stop)
    }

    /// The hold, from the presents so far newest first: learns the interval between the last
    /// two generated frames presented, if it has not yet, and gives half the smoothed interval.
    /// For a window whose GPU keeps no time ([`ReadyPacer`] otherwise).
    pub fn hold_after(
        &mut self,
        presents: impl IntoIterator<Item = crate::PresentRecord>,
    ) -> Option<Duration> {
        let mut generated = presents.into_iter().filter(|present| present.generated);
        if let (Some(last), Some(before)) = (generated.next(), generated.next())
            && self.last != Some(last.at)
        {
            self.last = Some(last.at);
            if let Some(gap) = last
                .at
                .checked_sub(before.at)
                .filter(|gap| *gap <= Self::MAX_INTERVAL)
            {
                let seconds = gap.as_secs_f64();
                self.interval = Some(match self.interval {
                    Some(smoothed) => smoothed + (seconds - smoothed) * Self::SMOOTHING,
                    None => seconds,
                });
            }
        }
        Some(Duration::from_secs_f64(self.interval? / 2.0).min(Self::MAX_HOLD))
    }
}

/// When frame generation's real frame is presented where the GPU's times of the presented
/// images are known ([`crate::PresentRecord::ready`]): half the interval between generated
/// frames after the GPU *finished* the generated one, which is when it could first be shown.
///
/// [`RealFramePacer`] measures from when the generated frame was presented, which is when the
/// frame-generation pass was submitted: the pass runs after whatever the GPU still had to do and
/// for a millisecond or more itself, so a real frame held from there reaches the display well
/// before half the interval -- 2 % of it in the villa at 60 fps. This one measures the interval
/// between generated frames as the GPU finished them, and learns from the GPU's times how late
/// a real frame aimed at a moment is finished (the copy's own time, the submit's, the clocks'
/// offset): an eighth of each miss is taken off the next hold. Its times arrive a frame or two
/// after the present, which is soon enough for an interval and a correction.
#[derive(Debug, Default)]
pub struct ReadyPacer {
    /// The smoothed interval between generated frames finished on the GPU, in seconds.
    interval: Option<f64>,
    /// How much later than aimed the real frame is finished, smoothed, in seconds.
    correction: f64,
    /// The number of the last generated frame whose interval was taken.
    seen: Option<u64>,
}

impl ReadyPacer {
    /// How much of each new interval, and each new miss, is taken.
    const SMOOTHING: f64 = 0.125;
    /// How much of a new interval shorter than the smoothed one is taken: the pacer's own floor
    /// and hold keep an interval from shrinking faster than they allow, so a long one (a load,
    /// a generator starting) is let go of quickly.
    const FALLING: f64 = 0.25;
    /// The shortest interval between generated frames, as a share of the smoothed one: a frame
    /// ready sooner waits (see [`ReadyPacer::floor`]); and where the frames come as the CPU
    /// makes them (a frame rate limit), which the floor can hold nearly to the interval.
    const FLOOR: f64 = 0.97;
    const FIRM_FLOOR: f64 = 0.995;
    /// A gap longer than this is not a frame's.
    const MAX_INTERVAL: Duration = Duration::from_millis(100);

    /// Learns from presents numbered from `first`, oldest first, with the GPU's times where
    /// they have come back: each generated, real, generated run not seen before. `correcting`:
    /// whether the real frames' misses are the hold's to correct (not where something else
    /// places them).
    pub fn observe<'a>(
        &mut self,
        first: u64,
        presents: impl IntoIterator<Item = &'a crate::PresentRecord>,
        correcting: bool,
    ) {
        let presents: Vec<(u64, &crate::PresentRecord)> = (first..).zip(presents).collect();
        for run in presents.windows(3) {
            let [(_, g), (_, r), (index, next)] = run else {
                continue;
            };
            if self.seen.is_some_and(|seen| *index <= seen)
                || !(g.generated && !r.generated && next.generated)
            {
                continue;
            }
            let (Some(g), Some(r), Some(next)) = (g.ready, r.ready, next.ready) else {
                continue;
            };
            self.seen = Some(*index);
            let Some(gap) = next
                .checked_sub(g)
                .filter(|gap| !gap.is_zero() && *gap <= Self::MAX_INTERVAL)
            else {
                continue;
            };
            let gap = gap.as_secs_f64();
            let interval = match self.interval {
                Some(smoothed) if gap < smoothed => smoothed + (gap - smoothed) * Self::FALLING,
                Some(smoothed) => smoothed + (gap - smoothed) * Self::SMOOTHING,
                None => gap,
            };
            self.interval = Some(interval);
            // How far from half-way the real frame was finished: the next hold is that much
            // shorter (an eighth of it at a time). A miss is counted as at most a tenth of the
            // interval: a real frame the GPU held up behind other work misses by more, and
            // would otherwise throw the hold far out.
            if !correcting {
                continue;
            }
            let miss = (r.as_secs_f64() - g.as_secs_f64()) - gap / 2.0;
            let miss = miss.clamp(-interval / 10.0, interval / 10.0);
            self.correction = (self.correction + miss * Self::SMOOTHING)
                .clamp(-RealFramePacer::MAX_HOLD.as_secs_f64(), interval / 2.0);
        }
    }

    /// The smoothed interval between generated frames, once one is known.
    pub fn interval(&self) -> Option<Duration> {
        self.interval.map(Duration::from_secs_f64)
    }

    /// The shortest time from one generated frame to the next, once an interval is known.
    ///
    /// A real frame is held half the smoothed interval after its generated frame, and is within
    /// a tenth of half the actual interval only while that is within about a tenth of the
    /// smoothed one. A frame late by more cannot be helped; one early is held to this floor,
    /// which keeps the next real frame from landing past half-way: 97 % of the interval, which
    /// lets a frame rate that rises reach the pacer within a few dozen frames, or `firm`, where
    /// the frames come no faster than the CPU hands them over (a frame rate limit), 99.5 %,
    /// which holds the generated frames to the limit's grid however the frames' own work
    /// wavers, and moves the grid only for a frame late past it.
    pub fn floor(&self, firm: bool) -> Option<Duration> {
        let share = match firm {
            true => Self::FIRM_FLOOR,
            false => Self::FLOOR,
        };
        Some(Duration::from_secs_f64(self.interval? * share))
    }

    /// How long after the GPU finishes a generated frame its real frame is submitted, once an
    /// interval is known.
    pub fn hold(&self) -> Option<Duration> {
        let hold = (self.interval? / 2.0 - self.correction).max(0.0);
        Some(Duration::from_secs_f64(hold).min(RealFramePacer::MAX_HOLD))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wgpu::PresentMode::{Fifo, FifoRelaxed, Immediate, Mailbox};

    fn ms(value: f64) -> Duration {
        Duration::from_secs_f64(value / 1000.0)
    }

    #[test]
    fn the_sleep_margin_rises_at_once_and_falls_slowly() {
        let mut margin = SleepMargin::default();
        assert_eq!(margin.margin(), ms(1.2));
        margin.observe(ms(2.0));
        assert_eq!(margin.margin(), ms(2.2), "a bad sleep raises it at once");
        for _ in 0..32 {
            margin.observe(ms(0.5));
        }
        let after = margin.margin().as_secs_f64() * 1000.0;
        assert!(
            after > 1.2 && after < 2.2,
            "{after} ms after a second of good sleeps"
        );
        for _ in 0..1000 {
            margin.observe(ms(0.5));
        }
        assert!((margin.margin().as_secs_f64() * 1000.0 - 0.7).abs() < 0.01);
        for _ in 0..1000 {
            margin.observe(Duration::ZERO);
        }
        assert_eq!(margin.margin(), SleepMargin::MIN, "never under the floor");
        margin.observe(Duration::from_secs(1));
        assert_eq!(margin.margin(), SleepMargin::MAX, "nor over the ceiling");
    }

    /// The real frame is held half the smoothed interval between generated frames after the
    /// generated one, from the second generated frame on.
    #[test]
    fn the_real_frame_is_due_halfway_to_the_next_generated_frame() {
        let present = |at: f64, generated| crate::PresentRecord {
            at: ms(at),
            generated,
            ready: None,
        };
        let mut pacer = RealFramePacer::default();
        assert_eq!(pacer.due([present(0.0, false)].into_iter()), None);
        assert_eq!(
            pacer.due([present(0.0, true)].into_iter()),
            None,
            "one generated frame is no interval"
        );
        // Generated frames 10 ms apart: the real one 5 ms after the last.
        let due = pacer
            .due([present(0.0, true), present(5.0, false), present(10.0, true)].into_iter())
            .unwrap();
        assert!((due.as_secs_f64() * 1000.0 - 15.0).abs() < 1e-6);
        // Smoothed: one interval of 18 ms moves it an eighth of the way.
        let due = pacer
            .due(
                [
                    present(10.0, true),
                    present(15.0, false),
                    present(28.0, true),
                ]
                .into_iter(),
            )
            .unwrap();
        assert!((due.as_secs_f64() * 1000.0 - (28.0 + 11.0 / 2.0)).abs() < 1e-6);
        // A hitch is not an interval, and the hold is capped.
        let mut slow = RealFramePacer::default();
        let due = slow
            .due([present(0.0, true), present(100.0, true)].into_iter())
            .unwrap();
        assert_eq!(due, ms(100.0) + RealFramePacer::MAX_HOLD);
        assert_eq!(
            slow.due([present(100.0, true), present(400.0, true)].into_iter()),
            Some(ms(400.0) + RealFramePacer::MAX_HOLD),
            "a 300 ms gap keeps the interval there was"
        );
        // The last present was real: nothing to hold.
        assert_eq!(
            pacer.due([present(28.0, true), present(30.0, false)].into_iter()),
            None
        );
    }

    /// Without the GPU's times, the hold is half the smoothed interval between the generated
    /// frames presented, each interval taken once.
    #[test]
    fn the_cpu_hold_is_half_the_interval_between_generated_frames() {
        let present = |at: f64, generated| crate::PresentRecord {
            at: ms(at),
            generated,
            ready: None,
        };
        let mut pacer = RealFramePacer::default();
        assert_eq!(pacer.hold_after([present(10.0, true)]), None);
        // Newest first: generated frames 10 ms apart.
        let newest = [
            present(15.0, false),
            present(10.0, true),
            present(0.0, true),
        ];
        assert_eq!(pacer.hold_after(newest), Some(ms(5.0)));
        assert_eq!(
            pacer.hold_after(newest),
            Some(ms(5.0)),
            "the same interval is not taken twice"
        );
        let later = [
            present(28.0, true),
            present(15.0, false),
            present(10.0, true),
        ];
        let hold = pacer.hold_after(later).unwrap();
        assert!((hold.as_secs_f64() * 1000.0 - 11.0 / 2.0).abs() < 1e-6);
    }

    /// Generated, real, generated presents with the GPU's times: `(generated finished, real
    /// finished)` a frame, `interval` apart.
    fn gpu_runs(frames: &[(f64, f64)]) -> Vec<crate::PresentRecord> {
        frames
            .iter()
            .flat_map(|&(generated, real)| {
                [(generated, true), (real, false)].map(|(at, generated)| crate::PresentRecord {
                    at: ms(at) / 2,
                    generated,
                    ready: Some(ms(at)),
                })
            })
            .collect()
    }

    /// On the GPU's times: the real frame is held half the smoothed interval between generated
    /// frames less what it has been missing half-way by, the floor is just under the interval,
    /// and a long interval (a load) is let go of faster than a short one is.
    #[test]
    fn the_gpu_pacer_holds_the_real_frame_half_way() {
        let mut pacer = ReadyPacer::default();
        assert_eq!((pacer.hold(), pacer.floor(false)), (None, None));
        // Real frames landing exactly half-way, 10 ms apart: nothing to correct.
        let even: Vec<(f64, f64)> = (0..20)
            .map(|i| (i as f64 * 10.0, i as f64 * 10.0 + 5.0))
            .collect();
        pacer.observe(0, &gpu_runs(&even), true);
        assert!((pacer.interval().unwrap().as_secs_f64() * 1000.0 - 10.0).abs() < 1e-6);
        assert!((pacer.hold().unwrap().as_secs_f64() * 1000.0 - 5.0).abs() < 1e-6);
        assert!((pacer.floor(false).unwrap().as_secs_f64() * 1000.0 - 9.7).abs() < 1e-6);
        assert!((pacer.floor(true).unwrap().as_secs_f64() * 1000.0 - 9.95).abs() < 1e-6);
        // A real frame 1 ms late: the hold is an eighth of that shorter. One 4 ms late counts
        // as a tenth of the interval late (the GPU held it up; the hold was not wrong).
        pacer.observe(
            38,
            &gpu_runs(&[(190.0, 195.0), (200.0, 206.0), (210.0, 215.0)]),
            true,
        );
        let hold = pacer.hold().unwrap().as_secs_f64() * 1000.0;
        assert!((hold - 4.875).abs() < 1e-6, "{hold} ms");
        pacer.observe(42, &gpu_runs(&[(210.0, 219.0), (220.0, 225.0)]), true);
        let hold = pacer.hold().unwrap().as_secs_f64() * 1000.0;
        assert!((hold - 4.75).abs() < 1e-6, "{hold} ms");
        // Where something else places the real frames, their misses are not the hold's.
        let mut placed = ReadyPacer::default();
        placed.observe(
            0,
            &gpu_runs(&[(0.0, 6.0), (10.0, 16.0), (20.0, 26.0)]),
            false,
        );
        assert!((placed.hold().unwrap().as_secs_f64() * 1000.0 - 5.0).abs() < 1e-6);
        // A long interval falls away a quarter at a time, a short one comes in an eighth.
        let mut slow = ReadyPacer::default();
        slow.observe(
            0,
            &gpu_runs(&[(0.0, 15.0), (30.0, 45.0), (40.0, 45.0)]),
            true,
        );
        let interval = slow.interval().unwrap().as_secs_f64() * 1000.0;
        assert!((interval - (30.0 - 20.0 * 0.25)).abs() < 1e-6, "{interval}");
        // A gap over 100 ms is not a frame's.
        let mut hitch = ReadyPacer::default();
        hitch.observe(0, &gpu_runs(&[(0.0, 5.0), (150.0, 155.0)]), true);
        assert_eq!(hitch.interval(), None);
    }

    #[test]
    fn a_wait_stops_when_asked() {
        let mut margin = SleepMargin::default();
        let start = ackee_core::profile::now();
        let mut looks = 0;
        let waited = wait_until_or(start + Duration::from_secs(5), &mut margin, || {
            looks += 1;
            looks > 3
        });
        assert!(waited < Duration::from_millis(500), "{waited:?}");
    }

    #[test]
    fn modes_are_numbered_as_the_names_say() {
        for mode in VsyncMode::ALL {
            assert_eq!(VsyncMode::from_index(mode.index() as f32), Some(mode));
        }
        assert_eq!(VsyncMode::from_index(1.5), None);
        assert_eq!(VsyncMode::from_index(4.0), None);
        assert_eq!(VsyncMode::from_index(-1.0), None);
        assert_eq!(VsyncMode::from_index(f32::NAN), None);
        assert_eq!(VsyncMode::default(), VsyncMode::On);
        assert!(VsyncMode::On.waits() && VsyncMode::Adaptive.waits());
        assert!(!VsyncMode::Off.waits() && !VsyncMode::Tearing.waits());
    }

    #[test]
    fn each_mode_takes_the_first_present_mode_the_surface_has() {
        let everything = [Fifo, FifoRelaxed, Mailbox, Immediate];
        assert_eq!(VsyncMode::Off.choose(&everything), Mailbox);
        assert_eq!(VsyncMode::On.choose(&everything), Fifo);
        assert_eq!(VsyncMode::Adaptive.choose(&everything), FifoRelaxed);
        assert_eq!(VsyncMode::Tearing.choose(&everything), Immediate);
        // D3D12 without the tearing feature: FIFO and Mailbox.
        assert_eq!(VsyncMode::Off.choose(&[Fifo, Mailbox]), Mailbox);
        assert_eq!(VsyncMode::Tearing.choose(&[Fifo, Mailbox]), Mailbox);
        assert_eq!(VsyncMode::Adaptive.choose(&[Fifo, Mailbox]), Fifo);
        // A driver without Mailbox: Off tears rather than wait.
        assert_eq!(VsyncMode::Off.choose(&[Fifo, Immediate]), Immediate);
        // FIFO alone, or a surface that says nothing: FIFO whatever is asked.
        for mode in VsyncMode::ALL {
            assert_eq!(mode.choose(&[Fifo]), Fifo);
            assert_eq!(mode.choose(&[]), Fifo);
        }
    }

    #[test]
    fn only_the_fifo_modes_wait_for_the_display() {
        assert!(waits_for_display(Fifo) && waits_for_display(FifoRelaxed));
        assert!(!waits_for_display(Mailbox) && !waits_for_display(Immediate));
        assert_eq!(
            [Fifo, FifoRelaxed, Mailbox, Immediate].map(present_mode_index),
            [1, 2, 3, 4]
        );
    }
}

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
//! frame ([`RealFramePacer`]).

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
/// between the generated frame just presented and the next one.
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
            .due([present(10.0, true), present(15.0, false), present(28.0, true)].into_iter())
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

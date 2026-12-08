//! Frame pacing to the display through Core Animation's display link (Phase 100A12).
//!
//! V-Sync paces a game at the display's own rate: the swapchain hands out a drawable a refresh
//! at a time. Below it, at the 30 frames a second a hot phone or Low Power Mode asks for, the
//! frame rate limit waited on a clock of its own, which knows nothing of when the display
//! refreshes: a frame finished just before a refresh is shown at it and one finished just after
//! waits for the next, so frames meant to be 33.3 ms apart arrived 16.7 and 50 ms apart now and
//! then. A display link is a callback at each of the display's refreshes. The limit waits for
//! it instead, starting a frame every so many refreshes, so each frame has the same number of
//! refreshes to be drawn in and is shown at the same point in its slot.
//!
//! [`DisplayLink`] runs a `CADisplayLink` on a thread of its own, with a run loop of its own,
//! so the frame limit can block the main thread waiting for it: on macOS 14 and later the
//! window's view makes it (and moves it to whichever screen the window is on), on iOS
//! `CADisplayLink` itself. Asked for a rate ([`DisplayLink::set_rate`]), it gives it to the
//! link as its preferred frame rate range, so a ProMotion display can run slower rather than
//! wake for refreshes nothing is drawn in. Elsewhere, before macOS 14, or with
//! `ACKEE_DISPLAY_LINK=off`, [`DisplayLink::start`] answers `None` and the limit keeps its own
//! clock.
//!
//! What counts the refreshes, [`Cadence`] and [`refreshes_per_frame`], is plain arithmetic, the
//! same on every platform, and tested on its own.

use std::time::Duration;

/// The variable that turns the display link off, for a measurement against the frame limit's
/// own clock: `ACKEE_DISPLAY_LINK=off`.
pub const DISPLAY_LINK_ENV: &str = "ACKEE_DISPLAY_LINK";

/// How far a frame interval may be from a whole number of the link's intervals and still be
/// paced by it: 59.94 Hz holds 30 frames a second, 60 Hz does not hold 45.
const WHOLE: f64 = 0.03;

/// How many of the link's ticks a frame takes to hold `interval` between frames, where ticks
/// come `period` apart: `None` where that is not a whole number of them, which the frame limit
/// then paces on its own clock.
pub fn refreshes_per_frame(period: Duration, interval: Duration) -> Option<u32> {
    let period = period.as_secs_f64();
    if period <= 0.0 {
        return None;
    }
    let ratio = interval.as_secs_f64() / period;
    let whole = ratio.round();
    (whole >= 1.0 && (ratio - whole).abs() <= WHOLE * whole).then_some(whole as u32)
}

/// Which of the display link's ticks each frame starts on.
///
/// The frames start on a grid of ticks: a frame may start `every` ticks after the last one
/// was *due* to, so the cadence never drifts. A frame that is late -- its work took longer
/// than its ticks -- starts at once, and the grid starts again from it rather than hurrying
/// the frames after it, as the frame limit's own clock does.
#[derive(Debug, Default, Clone)]
pub struct Cadence {
    /// The tick the frame now running was due on, once there has been one.
    started: Option<u64>,
}

impl Cadence {
    /// The tick the next frame waits for, given that `now` ticks have come and a frame takes
    /// `every` of them; `None` to start at once. The frame is then taken to have started on
    /// the tick returned (or `now`), which the next call counts from.
    pub fn next(&mut self, now: u64, every: u32) -> Option<u64> {
        let due = self
            .started
            .map(|started| started + u64::from(every.max(1)))
            .filter(|due| *due > now);
        self.started = Some(due.unwrap_or(now));
        due
    }

    /// Forgets the grid: the next frame starts at once and the grid starts from it.
    pub fn reset(&mut self) {
        self.started = None;
    }
}

/// What the link's thread and the frame limit share.
#[derive(Debug, Default)]
struct Shared {
    ticks: std::sync::Mutex<Ticks>,
    ticked: std::sync::Condvar,
}

#[derive(Debug, Default, Clone, Copy)]
struct Ticks {
    /// The ticks so far.
    count: u64,
    /// The time between the last tick's frame and the next one, in seconds.
    period: f64,
    /// The rate the frame limit wants, frames a second; zero for none, which pauses the link.
    wanted: f32,
    /// Set when the link is to stop.
    stopping: bool,
}

/// A display link on a thread of its own: see the module's documentation.
#[derive(Debug)]
pub struct DisplayLink {
    shared: std::sync::Arc<Shared>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl DisplayLink {
    /// Starts a display link for the display `window` is on, paused until [`Self::set_rate`]
    /// asks for a rate; `None` where there is none. Call it from the main thread, which macOS
    /// makes a view's display link on.
    pub fn start(window: &winit::window::Window) -> Option<Self> {
        if std::env::var(DISPLAY_LINK_ENV).is_ok_and(|value| value.eq_ignore_ascii_case("off")) {
            return None;
        }
        let shared = std::sync::Arc::new(Shared::default());
        let thread = platform::start(window, std::sync::Arc::clone(&shared))?;
        Some(Self {
            shared,
            thread: Some(thread),
        })
    }

    /// Asks for ticks at `fps` a second, which the link takes as its preferred rate; zero
    /// pauses it. Taken up by the link's thread at its next turn, within 50 ms.
    pub fn set_rate(&self, fps: f32) {
        self.lock().wanted = if fps.is_finite() { fps.max(0.0) } else { 0.0 };
    }

    /// The ticks so far and the time between them, once the link has ticked since it was last
    /// asked for a rate.
    pub fn ticks(&self) -> Option<(u64, Duration)> {
        let ticks = *self.lock();
        (ticks.period > 0.0).then(|| (ticks.count, Duration::from_secs_f64(ticks.period)))
    }

    /// Waits until `tick` has come, or for `timeout`; whether it came.
    pub fn wait_for(&self, tick: u64, timeout: Duration) -> bool {
        let guard = self.lock();
        let (guard, _) = self
            .shared
            .ticked
            .wait_timeout_while(guard, timeout, |ticks| {
                ticks.count < tick && !ticks.stopping
            })
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.count >= tick
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Ticks> {
        lock(&self.shared)
    }
}

fn lock(shared: &Shared) -> std::sync::MutexGuard<'_, Ticks> {
    shared
        .ticks
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl Drop for DisplayLink {
    fn drop(&mut self) {
        self.lock().stopping = true;
        self.shared.ticked.notify_all();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(not(all(target_vendor = "apple", not(target_arch = "wasm32"))))]
mod platform {
    pub(super) fn start(
        _window: &winit::window::Window,
        _shared: std::sync::Arc<super::Shared>,
    ) -> Option<std::thread::JoinHandle<()>> {
        None
    }
}

#[cfg(all(target_vendor = "apple", not(target_arch = "wasm32")))]
#[expect(
    unsafe_code,
    reason = "CADisplayLink is made with a target and a raw selector, and run on a run loop \
              objc2 cannot check the thread of (scripts/unsafe-allow.toml)"
)]
mod platform {
    use std::sync::Arc;

    use objc2::rc::Retained;
    use objc2::runtime::NSObject;
    use objc2::{AnyThread, DefinedClass, define_class, msg_send, sel};
    use objc2_foundation::{NSDate, NSDefaultRunLoopMode, NSRunLoop};
    use objc2_quartz_core::{CADisplayLink, CAFrameRateRange};

    use super::{Shared, lock};

    define_class!(
        // SAFETY: NSObject has no subclassing requirements, and the target has no `Drop`.
        #[unsafe(super(NSObject))]
        #[name = "AckeeDisplayLinkTarget"]
        #[ivars = Arc<Shared>]
        struct Target;

        impl Target {
            /// Each of the display's refreshes the link is set to.
            #[unsafe(method(tick:))]
            fn tick(&self, link: &CADisplayLink) {
                let period = link.targetTimestamp() - link.timestamp();
                let shared = self.ivars();
                let mut ticks = lock(shared);
                ticks.count += 1;
                if period > 0.0 {
                    ticks.period = period;
                }
                drop(ticks);
                shared.ticked.notify_all();
            }
        }
    );

    impl Target {
        fn new(shared: Arc<Shared>) -> Retained<Self> {
            let this = Self::alloc().set_ivars(shared);
            // SAFETY: NSObject's `init`, on an instance whose ivars were just set.
            unsafe { msg_send![super(this), init] }
        }
    }

    /// The link, moved from the thread that made it to the thread that runs it.
    struct Moved(Retained<CADisplayLink>);

    // SAFETY: the link is made on the main thread before any run loop has it, and from then
    // on is touched only by the thread it is moved to, which adds it to its own run loop.
    unsafe impl Send for Moved {}

    /// macOS 14 and later: the window's view makes the link, on the main thread, and it
    /// follows the window from screen to screen.
    #[cfg(target_os = "macos")]
    fn make(window: &winit::window::Window, target: &Target) -> Option<Retained<CADisplayLink>> {
        use objc2::runtime::NSObjectProtocol;
        use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
        objc2::MainThreadMarker::new()?;
        let RawWindowHandle::AppKit(handle) = window.window_handle().ok()?.as_raw() else {
            return None;
        };
        // SAFETY: winit's AppKit handle is the window's NSView, alive while the window is,
        // read on the main thread; `displayLinkWithTarget:selector:` is asked of it only
        // where it answers to it (macOS 14 and later), with a target that answers `tick:`.
        unsafe {
            let view: &objc2_app_kit::NSView = handle.ns_view.cast().as_ref();
            if !view.respondsToSelector(sel!(displayLinkWithTarget:selector:)) {
                return None;
            }
            Some(view.displayLinkWithTarget_selector(target, sel!(tick:)))
        }
    }

    /// iOS: `CADisplayLink` itself, for the device's screen.
    #[cfg(not(target_os = "macos"))]
    fn make(_window: &winit::window::Window, target: &Target) -> Option<Retained<CADisplayLink>> {
        // SAFETY: the class method takes any object as its target; this one answers `tick:`.
        Some(unsafe { CADisplayLink::displayLinkWithTarget_selector(target, sel!(tick:)) })
    }

    pub(super) fn start(
        window: &winit::window::Window,
        shared: Arc<Shared>,
    ) -> Option<std::thread::JoinHandle<()>> {
        let target = Target::new(Arc::clone(&shared));
        // The link keeps its target alive.
        let link = Moved(make(window, &target)?);
        link.0.setPaused(true);
        std::thread::Builder::new()
            .name("ackee-display-link".into())
            .spawn(move || run(link, &shared))
            .ok()
    }

    /// The link's thread: its run loop, turned at least every 50 ms to take up the rate the
    /// frame limit asks for and to see whether it should stop.
    fn run(link: Moved, shared: &Shared) {
        let link = link.0;
        let run_loop = NSRunLoop::currentRunLoop();
        // SAFETY: the run loop is this thread's own, and the link was made for no other.
        let mode = unsafe {
            link.addToRunLoop_forMode(&run_loop, NSDefaultRunLoopMode);
            NSDefaultRunLoopMode
        };
        let mut rate = 0.0;
        loop {
            let (wanted, stopping) = {
                let ticks = lock(shared);
                (ticks.wanted, ticks.stopping)
            };
            if stopping {
                break;
            }
            if wanted != rate {
                rate = wanted;
                // A new rate is timed afresh from its first tick.
                lock(shared).period = 0.0;
                if rate > 0.0 {
                    link.setPreferredFrameRateRange(CAFrameRateRange::new(rate, rate, rate));
                }
                link.setPaused(rate <= 0.0);
            }
            run_loop.runMode_beforeDate(mode, &NSDate::dateWithTimeIntervalSinceNow(0.05));
        }
        link.invalidate();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hz(rate: f64) -> Duration {
        Duration::from_secs_f64(1.0 / rate)
    }

    #[test]
    fn a_frame_takes_a_whole_number_of_refreshes_or_the_limit_keeps_its_clock() {
        // A link at the display's own rate.
        assert_eq!(refreshes_per_frame(hz(60.0), hz(30.0)), Some(2));
        assert_eq!(refreshes_per_frame(hz(60.0), hz(60.0)), Some(1));
        assert_eq!(refreshes_per_frame(hz(120.0), hz(30.0)), Some(4));
        assert_eq!(refreshes_per_frame(hz(120.0), hz(60.0)), Some(2));
        assert_eq!(refreshes_per_frame(hz(59.94), hz(30.0)), Some(2));
        // A link the system slowed to the rate asked for: a tick a frame.
        assert_eq!(refreshes_per_frame(hz(30.0), hz(30.0)), Some(1));
        // Not a whole number of refreshes: 45 at 60 Hz, 50 at 120 Hz.
        assert_eq!(refreshes_per_frame(hz(60.0), hz(45.0)), None);
        assert_eq!(refreshes_per_frame(hz(120.0), hz(50.0)), None);
        // Faster than the display, and no display at all.
        assert_eq!(refreshes_per_frame(hz(60.0), hz(144.0)), None);
        assert_eq!(refreshes_per_frame(Duration::ZERO, hz(30.0)), None);
    }

    /// A frame's work of any length short of its slot: the frames still start a fixed number
    /// of refreshes apart, never bunched.
    #[test]
    fn frames_start_the_same_number_of_refreshes_apart() {
        for (display, fps, every) in [(60.0, 30.0, 2), (120.0, 30.0, 4), (120.0, 60.0, 2)] {
            let every = refreshes_per_frame(hz(display), hz(fps)).map(|n| (n, every));
            let (every, expected) = every.unwrap();
            assert_eq!(every, expected);
            let mut cadence = Cadence::default();
            let mut now = 0;
            let mut starts = Vec::new();
            // The work of each frame, in refreshes, varies from almost none to almost all of
            // its slot.
            for frame in 0..40u64 {
                let start = cadence.next(now, every).unwrap_or(now);
                starts.push(start);
                now = start + (frame % u64::from(every));
            }
            let gaps: Vec<u64> = starts.windows(2).map(|pair| pair[1] - pair[0]).collect();
            assert!(
                gaps.iter().all(|gap| *gap == u64::from(every)),
                "{display} Hz at {fps}: {gaps:?}"
            );
        }
    }

    #[test]
    fn a_late_frame_starts_at_once_and_the_grid_starts_again_from_it() {
        let mut cadence = Cadence::default();
        assert_eq!(cadence.next(10, 2), None);
        assert_eq!(cadence.next(11, 2), Some(12));
        // Its work took three refreshes: the next starts at once, on 15, and counts from there.
        assert_eq!(cadence.next(15, 2), None);
        assert_eq!(cadence.next(15, 2), Some(17));
        cadence.reset();
        assert_eq!(cadence.next(30, 2), None);
    }
}

//! When the window's next frame is due.
//!
//! The shell draws a frame only when something asks for one: an input event, egui's own
//! animations, the app's `repaint_after`, or another thread's `Context::request_repaint`. This
//! is the bookkeeping between those requests and the event loop's sleep.

use std::time::{Duration, Instant};

/// The earliest frame anyone has asked for, if anyone has, and how long the frame before it
/// holds it back.
#[derive(Debug, Default)]
pub(crate) struct Repaint {
    at: Option<Instant>,
    held_until: Option<Instant>,
}

impl Repaint {
    /// Asks for a frame at `when`, or sooner if one is already wanted sooner.
    pub(crate) fn request(&mut self, when: Instant) {
        self.at = Some(self.at.map_or(when, |at| at.min(when)));
    }

    /// Asks for a frame `delay` after `now`. A delay too long to add to the clock is egui's way
    /// of saying "never".
    pub(crate) fn request_after(&mut self, now: Instant, delay: Duration) {
        if let Some(when) = now.checked_add(delay) {
            self.request(when);
        }
    }

    /// Whether a frame is due at `now`.
    pub(crate) fn is_due(&self, now: Instant) -> bool {
        self.next().is_some_and(|at| at <= now)
    }

    /// When the loop has to wake for the next frame; `None` lets it sleep until an event.
    pub(crate) fn next(&self) -> Option<Instant> {
        let at = self.at?;
        Some(self.held_until.map_or(at, |held| at.max(held)))
    }

    /// A frame is starting: whatever was asked for is being served, and whatever held it back
    /// is over. The frame asks again for what it still needs.
    pub(crate) fn clear(&mut self) {
        *self = Self::default();
    }

    /// Holds the next frame back until `earliest`, whenever it is asked for and whoever asks:
    /// after a frame nothing else paces (one that could not be presented, or was presented
    /// without waiting for the display). A frame the system itself asks for is not held.
    pub(crate) fn hold_until(&mut self, earliest: Instant) {
        self.held_until = Some(self.held_until.map_or(earliest, |held| held.max(earliest)));
    }
}

/// Whether a repaint egui asked for while it had completed `asked_at` passes still needs a frame
/// now that it has completed `completed`.
///
/// A request made between frames arrives with the same count; one made during a frame arrives
/// after that frame has ended, one higher. Anything older was served by a frame that has
/// already run, and drawing again for it is how a UI ends up repainting forever.
pub(crate) fn still_wanted(asked_at: u64, completed: u64) -> bool {
    completed <= asked_at.saturating_add(1)
}

/// The earliest the frame after a presented one may start, if that has to be held back: for a
/// frame that began at `started` and `took` this long, on a display that refreshes every
/// `refresh`.
///
/// Presenting with vertical sync is what paces an animation: the call waits for the display,
/// and a frame then takes about a refresh. Where it does not wait (OpenGL on Windows did not,
/// on the development machine: 700 frames a second of an animation), the frame is over in a
/// millisecond and the next would start at once, so it is held to one a refresh instead. A
/// frame that did wait is left alone.
///
/// The shell asks this on OpenGL only. The hold is kept by the event loop's timer, which is
/// coarser than a display: once frames are held they never wait in the present again, and on
/// Vulkan, whose present does wait, that turned 144 frames a second into about 60.
pub(crate) fn pace(started: Instant, took: Duration, refresh: Duration) -> Option<Instant> {
    (took < refresh / 2).then(|| started + refresh)
}

/// How long a display that refreshes `millihertz` times a thousand seconds shows a frame; a
/// sixtieth of a second where the system does not say, or says something absurd.
pub(crate) fn refresh_interval(millihertz: Option<u32>) -> Duration {
    match millihertz {
        Some(millihertz) if (10_000..=1_000_000).contains(&millihertz) => {
            Duration::from_secs_f64(1000.0 / f64::from(millihertz))
        }
        _ => Duration::from_secs_f64(1.0 / 60.0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_asked_means_sleep() {
        let repaint = Repaint::default();
        assert!(!repaint.is_due(Instant::now()));
        assert_eq!(repaint.next(), None);
    }

    #[test]
    fn the_soonest_request_wins() {
        let now = Instant::now();
        let mut repaint = Repaint::default();
        repaint.request_after(now, Duration::from_secs(5));
        repaint.request_after(now, Duration::from_secs(1));
        repaint.request_after(now, Duration::from_secs(3));
        assert_eq!(repaint.next(), Some(now + Duration::from_secs(1)));
        assert!(!repaint.is_due(now));
        assert!(repaint.is_due(now + Duration::from_secs(1)));
    }

    #[test]
    fn a_frame_serves_what_was_asked() {
        let now = Instant::now();
        let mut repaint = Repaint::default();
        repaint.request(now);
        assert!(repaint.is_due(now));
        repaint.clear();
        assert!(!repaint.is_due(now + Duration::from_secs(60)));
        assert_eq!(repaint.next(), None);
    }

    #[test]
    fn never_is_not_a_time() {
        let mut repaint = Repaint::default();
        repaint.request_after(Instant::now(), Duration::MAX);
        assert_eq!(repaint.next(), None);
    }

    #[test]
    fn an_unpresented_frame_is_held_back() {
        let now = Instant::now();
        let mut repaint = Repaint::default();
        let held = now + Duration::from_millis(100);
        // Nothing wanted: nothing to hold back, and no reason to wake.
        repaint.hold_until(held);
        assert_eq!(repaint.next(), None);
        assert!(!repaint.is_due(held));
        // An animation asks for the next frame at once, behind a minimised window: whether
        // it asked before the hold or, from another thread, after it.
        repaint.request(now);
        assert!(!repaint.is_due(now));
        assert_eq!(repaint.next(), Some(held));
        assert!(repaint.is_due(held));
        // The frame runs, and the hold is over with it.
        repaint.clear();
        repaint.request(now);
        assert!(repaint.is_due(now));
        // A later request stays later.
        repaint.clear();
        repaint.request(now + Duration::from_secs(2));
        repaint.hold_until(held);
        assert_eq!(repaint.next(), Some(now + Duration::from_secs(2)));
        // And the longest hold is the one that counts.
        repaint.hold_until(now + Duration::from_secs(3));
        repaint.hold_until(held);
        assert_eq!(repaint.next(), Some(now + Duration::from_secs(3)));
    }

    #[test]
    fn a_frame_that_did_not_wait_for_the_display_is_paced() {
        let now = Instant::now();
        let refresh = refresh_interval(Some(144_000));
        assert!((refresh.as_secs_f64() - 1.0 / 144.0).abs() < 1e-9);
        // Over in a millisecond: nothing waited, so the next frame waits out the refresh.
        assert_eq!(
            pace(now, Duration::from_millis(1), refresh),
            Some(now + refresh)
        );
        // Presenting took most of a refresh: the display is pacing, and is left to.
        assert_eq!(pace(now, Duration::from_millis(6), refresh), None);
        assert_eq!(pace(now, Duration::from_millis(40), refresh), None);
    }

    #[test]
    fn a_display_that_does_not_say_is_taken_for_sixty_hertz() {
        let sixtieth = Duration::from_secs_f64(1.0 / 60.0);
        assert_eq!(refresh_interval(None), sixtieth);
        assert_eq!(refresh_interval(Some(0)), sixtieth);
        assert_eq!(refresh_interval(Some(1)), sixtieth);
        assert_eq!(
            refresh_interval(Some(59_940)),
            Duration::from_secs_f64(1000.0 / 59_940.0)
        );
    }

    #[test]
    fn old_requests_are_not_drawn_again() {
        // Asked between frames, or during the frame that has just ended.
        assert!(still_wanted(7, 7));
        assert!(still_wanted(7, 8));
        // Two frames have run since.
        assert!(!still_wanted(7, 9));
        assert!(still_wanted(u64::MAX, u64::MAX));
    }
}

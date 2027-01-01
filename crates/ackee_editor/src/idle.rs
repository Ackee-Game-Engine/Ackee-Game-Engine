//! When the editor's window draws: every frame while something happens in it, and seldom while
//! nobody touches it, so an editor left open costs a laptop next to nothing.
//!
//! "Seldom" is not "never": files that change on disk, an assistant's or Blender's messages, a
//! finished build and the autosave are all noticed by a frame, so one is still drawn every
//! [`IDLE_FRAME`].

use std::time::{Duration, Instant};

/// How long after the last input the window goes on drawing every frame: long enough for what
/// the input started (a camera easing to a stop, temporal anti-aliasing settling) to finish.
const LINGER: Duration = Duration::from_secs(3);

/// How often an idle window draws.
pub(crate) const IDLE_FRAME: Duration = Duration::from_millis(100);

/// How often a window nothing of which can be seen draws.
const HIDDEN_FRAME: Duration = Duration::from_millis(500);

/// What decides how soon the next frame is drawn.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Activity {
    /// When the window last had any input.
    pub touched: Instant,
    /// When the last frame was drawn.
    pub drawn: Instant,
    /// Whether all of the window is covered.
    pub hidden: bool,
    /// Whether the game plays, or the developer asked for every frame.
    pub busy: bool,
    /// How soon the interface itself wants to be drawn again: an animation, a task's progress.
    pub wanted: Duration,
}

impl Activity {
    /// When the next frame is due; no later than `now` for at once.
    pub fn next_frame(&self, now: Instant) -> Instant {
        let lively = self.busy || now.duration_since(self.touched) < LINGER;
        if self.hidden && !self.busy {
            return self.drawn + HIDDEN_FRAME;
        }
        if lively {
            return now;
        }
        self.drawn + self.wanted.min(IDLE_FRAME)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_left_alone_draws_seldom_and_wakes_at_once() {
        let start = Instant::now();
        let now = start + Duration::from_secs(60);
        let just = now - Duration::from_millis(5);
        let idle = Activity {
            touched: start,
            drawn: just,
            hidden: false,
            busy: false,
            wanted: Duration::MAX,
        };
        assert_eq!(idle.next_frame(now), just + IDLE_FRAME);
        // Touched lately, playing, or with something of its own moving.
        let touched = Activity {
            touched: just,
            ..idle
        };
        assert_eq!(touched.next_frame(now), now);
        assert_eq!(Activity { busy: true, ..idle }.next_frame(now), now);
        let moving = Activity {
            wanted: Duration::ZERO,
            ..idle
        };
        assert!(moving.next_frame(now) <= now);
        // Covered, it draws less still, unless the game in it plays.
        let covered = Activity {
            hidden: true,
            ..touched
        };
        assert_eq!(covered.next_frame(now), just + HIDDEN_FRAME);
        let playing = Activity {
            busy: true,
            ..covered
        };
        assert_eq!(playing.next_frame(now), now);
    }
}

//! Notify states (Phase 80a): a window of a clip with a beginning, every tick inside it, and
//! an end -- an attack's hit window, a stretch where the character may not be interrupted, a
//! trail that draws while a sword swings.
//!
//! A clip's notify states are set on its [`ClipSet`](crate::ClipSet) beside its events. As the
//! graph plays the clip, each state the playhead is inside of on a tick fires
//! [`NotifyPhase::Begin`] on the tick it is entered and [`NotifyPhase::Tick`] on every tick
//! it is inside (the beginning's included), and [`NotifyPhase::End`] on the tick it is left:
//! when the playhead passes its end, when the branch playing the clip loses all its weight,
//! when the node stops being reached (a state machine moved on), or when the montage playing
//! it is interrupted or stopped. A window passed over in one tick fires its beginning and its
//! end together. So an end always follows a beginning, which is what a hit window that turns
//! a hitbox on and off needs.
//!
//! They arrive with the clip's other events, in [`TickOutput::events`](crate::TickOutput),
//! named `<name>:begin`, `<name>:tick` and `<name>:end` ([`notify_name`]), which is how
//! gameplay in either language hears them through the event calls it already has.

use serde::{Deserialize, Serialize};

/// A window of a clip.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NotifyState {
    pub name: String,
    /// Seconds from the clip's start.
    pub begin: f32,
    /// Seconds from the clip's start; after `begin`. A window running past the clip's end
    /// ends with it.
    pub end: f32,
}

impl NotifyState {
    pub fn new(name: &str, begin: f32, end: f32) -> Self {
        Self {
            name: name.to_owned(),
            begin,
            end,
        }
    }

    /// Whether a playhead at `time` is inside: from the beginning, up to but not at the end.
    pub fn contains(&self, time: f32) -> bool {
        self.begin <= time && time < self.end
    }

    /// What is wrong with the window, if anything.
    pub fn problem(&self) -> Option<String> {
        if self.name.is_empty() {
            return Some("a notify state needs a name".into());
        }
        if !(self.begin.is_finite() && self.end.is_finite() && self.begin >= 0.0) {
            return Some(format!(
                "notify state `{}` runs from {} to {} s: both need to be times",
                self.name, self.begin, self.end
            ));
        }
        if self.end <= self.begin {
            return Some(format!(
                "notify state `{}` ends ({} s) before it begins ({} s)",
                self.name, self.end, self.begin
            ));
        }
        None
    }
}

/// Which part of a notify state an event is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum NotifyPhase {
    Begin,
    Tick,
    End,
}

impl NotifyPhase {
    /// What follows the state's name in the event's name.
    pub fn suffix(self) -> &'static str {
        match self {
            Self::Begin => ":begin",
            Self::Tick => ":tick",
            Self::End => ":end",
        }
    }
}

/// The name an event of a notify state fires under: `HitWindow:begin`.
pub fn notify_name(state: &str, phase: NotifyPhase) -> String {
    format!("{state}{}", phase.suffix())
}

/// A notify state's name and phase from an event's name, if it is one.
pub fn parse_notify_name(event: &str) -> Option<(&str, NotifyPhase)> {
    [NotifyPhase::Begin, NotifyPhase::Tick, NotifyPhase::End]
        .into_iter()
        .find_map(|phase| {
            event
                .strip_suffix(phase.suffix())
                .filter(|name| !name.is_empty())
                .map(|name| (name, phase))
        })
}

/// The events a clip's states fire for one tick, as `(state index, phase)` in the order they
/// fire, and which states are open afterwards.
///
/// `open` holds whether each state was open after the last tick; `from` and `to` are where
/// the playhead was and is, `wrapped` whether it went round the loop point between them,
/// and `seen` whether the branch is seen at all this tick.
pub(crate) fn step(
    states: &[NotifyState],
    open: &mut [bool],
    from: f32,
    to: f32,
    wrapped: bool,
    seen: bool,
    mut emit: impl FnMut(usize, NotifyPhase),
) {
    let crossed = |x: f32| match wrapped {
        false => from < x && x <= to,
        true => x > from || x <= to,
    };
    for (index, state) in states.iter().enumerate() {
        let was = open.get(index).copied().unwrap_or(false);
        let now = seen && state.contains(to);
        let left = was && (!now || crossed(state.end));
        if left {
            emit(index, NotifyPhase::End);
        }
        if now && (!was || left) {
            emit(index, NotifyPhase::Begin);
        } else if seen && !now && !was && crossed(state.begin) && crossed(state.end) {
            emit(index, NotifyPhase::Begin);
            emit(index, NotifyPhase::End);
        }
        if now {
            emit(index, NotifyPhase::Tick);
        }
        if let Some(slot) = open.get_mut(index) {
            *slot = now;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(states: &[NotifyState], steps: &[(f32, f32, bool, bool)]) -> Vec<String> {
        let mut open = vec![false; states.len()];
        let mut out = Vec::new();
        for (tick, &(from, to, wrapped, seen)) in steps.iter().enumerate() {
            step(states, &mut open, from, to, wrapped, seen, |i, phase| {
                out.push(format!("{tick} {}", notify_name(&states[i].name, phase)));
            });
        }
        out
    }

    #[test]
    fn a_window_begins_ticks_and_ends() {
        let states = [NotifyState::new("Hit", 0.2, 0.4)];
        let steps: Vec<_> = (0..6)
            .map(|i| (i as f32 * 0.1, (i + 1) as f32 * 0.1 + 0.01, false, true))
            .collect();
        assert_eq!(
            run(&states, &steps),
            ["1 Hit:begin", "1 Hit:tick", "2 Hit:tick", "3 Hit:end"]
        );
    }

    #[test]
    fn a_window_passed_over_in_one_tick_begins_and_ends_together() {
        let states = [NotifyState::new("Flash", 0.3, 0.35)];
        assert_eq!(
            run(&states, &[(0.25, 0.5, false, true)]),
            ["0 Flash:begin", "0 Flash:end"]
        );
    }

    #[test]
    fn an_unseen_branch_ends_what_it_had_open_and_begins_nothing() {
        let states = [NotifyState::new("Hold", 0.0, 1.0)];
        assert_eq!(
            run(
                &states,
                &[
                    (0.0, 0.1, false, true),
                    (0.1, 0.2, false, false),
                    (0.2, 0.3, false, false)
                ]
            ),
            ["0 Hold:begin", "0 Hold:tick", "1 Hold:end"]
        );
    }

    #[test]
    fn a_loop_ends_a_window_at_its_end_and_reopens_one_at_its_start() {
        let states = [
            NotifyState::new("Late", 0.8, 1.0),
            NotifyState::new("Early", 0.0, 0.1),
        ];
        assert_eq!(
            run(
                &states,
                &[(0.85, 0.9, false, true), (0.9, 0.05, true, true)]
            ),
            [
                "0 Late:begin",
                "0 Late:tick",
                "1 Late:end",
                "1 Early:begin",
                "1 Early:tick"
            ]
        );
    }

    #[test]
    fn names_round_trip() {
        for phase in [NotifyPhase::Begin, NotifyPhase::Tick, NotifyPhase::End] {
            let name = notify_name("Attack", phase);
            assert_eq!(parse_notify_name(&name), Some(("Attack", phase)));
        }
        assert_eq!(parse_notify_name("Footstep"), None);
        assert_eq!(parse_notify_name(":begin"), None);
        assert!(NotifyState::new("x", 0.5, 0.2).problem().is_some());
        assert!(NotifyState::new("x", 0.2, 0.5).problem().is_none());
    }
}

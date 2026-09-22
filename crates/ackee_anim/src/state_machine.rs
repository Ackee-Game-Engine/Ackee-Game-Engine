//! State machines: which state a character is in, and how it gets from one to the next.
//!
//! The graph decides what is true (each transition's condition is a function it evaluates)
//! and what each state looks like (a pose handle per state); the machine only keeps the
//! books: the current state, and the cross-fade in progress if there is one.

/// One transition of a machine.
#[derive(Debug, Clone, PartialEq)]
pub struct TransitionDef {
    pub from: usize,
    pub to: usize,
    /// Cross-fade seconds.
    pub duration: f32,
    /// Among transitions that could fire, the highest priority wins, then the earliest.
    pub priority: i32,
    /// Fires when the state's clips have played out (to within the cross-fade), as well as
    /// when its condition holds.
    pub automatic: bool,
}

/// A machine as the evaluator needs it: states by index, in the asset's order.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct StateMachineDef {
    pub states: Vec<String>,
    pub entry: usize,
    pub transitions: Vec<TransitionDef>,
}

impl StateMachineDef {
    pub fn state_index(&self, name: &str) -> Option<usize> {
        self.states.iter().position(|s| s == name)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Fade {
    from: usize,
    elapsed: f32,
    duration: f32,
}

/// Where a machine is.
#[derive(Debug, Clone, PartialEq)]
pub struct MachineState {
    pub current: usize,
    fade: Option<Fade>,
    /// Seconds in the current state.
    pub time_in_state: f32,
}

impl MachineState {
    pub fn enter(def: &StateMachineDef) -> Self {
        Self {
            current: def.entry.min(def.states.len().saturating_sub(1)),
            fade: None,
            time_in_state: 0.0,
        }
    }

    /// The state being faded out and how far the fade has come (eased), if one is running.
    pub fn fade(&self) -> Option<(usize, f32)> {
        self.fade.map(|fade| {
            let t = (fade.elapsed / fade.duration).clamp(0.0, 1.0);
            (fade.from, t * t * (3.0 - 2.0 * t))
        })
    }

    /// One tick: finish or advance the fade, then take the best transition out of the
    /// current state. `conditions` run parallel to the definition's transitions;
    /// `remaining` is how long the current state's clips still have to play.
    ///
    /// A transition can fire while a fade is still running: the fade restarts from the
    /// state that was current, which pops slightly, and is what lets a character that
    /// started to stop start running again without waiting for the stop to finish.
    pub fn step(&mut self, def: &StateMachineDef, conditions: &[bool], remaining: f32, delta: f32) {
        self.time_in_state += delta;
        if let Some(fade) = &mut self.fade {
            fade.elapsed += delta;
            if fade.elapsed >= fade.duration {
                self.fade = None;
            }
        }
        let current = self.current;
        let best = def
            .transitions
            .iter()
            .enumerate()
            .filter(|(_, t)| t.from == current && t.to < def.states.len() && t.to != current)
            .filter(|(index, t)| {
                conditions.get(*index).copied().unwrap_or(false)
                    || (t.automatic && remaining <= t.duration.max(0.0))
            })
            // `max_by_key` keeps the last of equals, so the order is reversed to make the
            // earliest transition win a tie.
            .rev()
            .max_by_key(|(_, t)| t.priority);
        if let Some((_, transition)) = best {
            self.current = transition.to;
            self.time_in_state = 0.0;
            self.fade = (transition.duration > 0.0).then_some(Fade {
                from: current,
                elapsed: 0.0,
                duration: transition.duration,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn locomotion() -> StateMachineDef {
        StateMachineDef {
            states: vec!["Idle".into(), "Move".into(), "Land".into()],
            entry: 0,
            transitions: vec![
                TransitionDef {
                    from: 0,
                    to: 1,
                    duration: 0.2,
                    priority: 0,
                    automatic: false,
                },
                TransitionDef {
                    from: 0,
                    to: 2,
                    duration: 0.0,
                    priority: 5,
                    automatic: false,
                },
                TransitionDef {
                    from: 2,
                    to: 0,
                    duration: 0.1,
                    priority: 0,
                    automatic: true,
                },
            ],
        }
    }

    #[test]
    fn transitions_fade_priorities_win_and_automatic_ones_wait_for_the_clip() {
        let def = locomotion();
        let mut state = MachineState::enter(&def);
        state.step(&def, &[false, false, false], f32::INFINITY, 0.1);
        assert_eq!((state.current, state.fade()), (0, None));

        state.step(&def, &[true, false, false], f32::INFINITY, 0.1);
        assert_eq!(state.current, 1);
        assert_eq!(state.fade(), Some((0, 0.0)));
        state.step(&def, &[true, false, false], f32::INFINITY, 0.1);
        assert_eq!(state.fade(), Some((0, 0.5)));
        state.step(&def, &[true, false, false], f32::INFINITY, 0.1);
        assert_eq!(state.fade(), None, "the fade is over");

        // Both conditions out of Idle hold: the higher priority wins, and it cuts.
        let mut state = MachineState::enter(&def);
        state.step(&def, &[true, true, false], f32::INFINITY, 0.1);
        assert_eq!((state.current, state.fade()), (2, None));
        // Land returns on its own once its clip is within the fade of its end.
        state.step(&def, &[false, false, false], 0.5, 0.1);
        assert_eq!(state.current, 2);
        state.step(&def, &[false, false, false], 0.1, 0.1);
        assert_eq!(state.current, 0);
    }
}

//! State machines: which state a character is in, and how it gets from one to the next.
//!
//! The graph decides what is true (each transition's condition is a function it evaluates)
//! and what each state looks like (a pose handle per state); the machine only keeps the
//! books: the current state, the cross-fades in progress, and whether an inertialization
//! fired this tick.
//!
//! **Interrupted transitions.** A transition can fire while another is still fading. A
//! cross-fade then fades from the blend as it stands -- the earlier fade carries on
//! underneath, so the pose leaving is the pose that was on screen and still moving -- and an
//! inertialization takes the blend as it stands as its outgoing pose. Neither restarts from
//! one state, which is what used to pop. A chain of fades is kept up to [`MAX_FADES`] deep;
//! past that the oldest is dropped, which pops a little and takes a character changing its
//! mind five times in a fifth of a second.

/// How a transition gets from one state's pose to the next.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TransitionBlend {
    /// Both states play for the duration, mixed by a smoothstep.
    #[default]
    CrossFade,
    /// The new state plays at once, and the difference from the pose that was shown decays
    /// to nothing over the duration (see [`crate::inertialize`]).
    Inertialize,
}

/// One transition of a machine.
#[derive(Debug, Clone, PartialEq)]
pub struct TransitionDef {
    pub from: usize,
    pub to: usize,
    /// Cross-fade (or inertialization) seconds.
    pub duration: f32,
    /// Among transitions that could fire, the highest priority wins, then the earliest.
    pub priority: i32,
    /// Fires when the state's clips have played out (to within the cross-fade), as well as
    /// when its condition holds.
    pub automatic: bool,
    pub blend: TransitionBlend,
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

    /// Whether any transition inertializes, which is what makes the evaluator remember the
    /// machine's pose from one tick to the next.
    pub fn inertializes(&self) -> bool {
        self.transitions
            .iter()
            .any(|t| t.blend == TransitionBlend::Inertialize)
    }
}

/// How many cross-fades can be under way at once, each fading over the ones before it.
pub const MAX_FADES: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq)]
struct Fade {
    from: usize,
    elapsed: f32,
    duration: f32,
}

impl Fade {
    fn alpha(&self) -> f32 {
        let t = (self.elapsed / self.duration).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    }
}

/// What a machine shows: a base state, and states faded over it one after the other, each
/// with how far its fade has come (eased). The last layer's state is the current one.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Blending {
    pub base: usize,
    pub layers: Vec<(usize, f32)>,
}

impl Blending {
    /// Each state's share of the blend, in the order they first appear (base first), with a
    /// state that appears twice counted once.
    pub fn weights(&self) -> Vec<(usize, f32)> {
        // From the top down: a layer takes its alpha of what the layers above it leave.
        let mut shares = vec![0.0; self.layers.len()];
        let mut rest = 1.0f32;
        for (index, (_, alpha)) in self.layers.iter().enumerate().rev() {
            shares[index] = alpha * rest;
            rest *= 1.0 - alpha;
        }
        let mut out: Vec<(usize, f32)> = vec![(self.base, rest)];
        for ((state, _), share) in self.layers.iter().zip(shares) {
            match out.iter_mut().find(|(s, _)| s == state) {
                Some((_, w)) => *w += share,
                None => out.push((*state, share)),
            }
        }
        out
    }
}

/// Where a machine is.
#[derive(Debug, Clone, PartialEq)]
pub struct MachineState {
    pub current: usize,
    /// Oldest first; each fades into the next one's `from`, the last into `current`.
    fades: Vec<Fade>,
    /// Seconds in the current state.
    pub time_in_state: f32,
    /// Set on the tick an inertializing transition fired: what was being shown, and the
    /// transition's duration.
    leaving: Option<(Blending, f32)>,
}

impl MachineState {
    pub fn enter(def: &StateMachineDef) -> Self {
        Self {
            current: def.entry.min(def.states.len().saturating_sub(1)),
            fades: Vec::new(),
            time_in_state: 0.0,
            leaving: None,
        }
    }

    /// The state being faded out by the latest fade and how far that fade has come (eased),
    /// if one is running.
    pub fn fade(&self) -> Option<(usize, f32)> {
        self.fades.last().map(|fade| (fade.from, fade.alpha()))
    }

    /// What the machine shows this tick, before any inertialization.
    pub fn blending(&self) -> Blending {
        Self::chain(&self.fades, self.current)
    }

    /// On the tick an inertializing transition fired: what was shown until then, and the
    /// transition's duration.
    pub fn leaving(&self) -> Option<&(Blending, f32)> {
        self.leaving.as_ref()
    }

    fn chain(fades: &[Fade], current: usize) -> Blending {
        let Some(first) = fades.first() else {
            return Blending {
                base: current,
                layers: Vec::new(),
            };
        };
        let targets = fades.iter().skip(1).map(|f| f.from).chain([current]);
        Blending {
            base: first.from,
            layers: targets.zip(fades).map(|(to, f)| (to, f.alpha())).collect(),
        }
    }

    /// One tick: finish or advance the fades, then take the best transition out of the
    /// current state. `conditions` run parallel to the definition's transitions;
    /// `remaining` is how long the current state's clips still have to play.
    ///
    /// A transition can fire while a fade is still running: see the module's notes.
    pub fn step(&mut self, def: &StateMachineDef, conditions: &[bool], remaining: f32, delta: f32) {
        self.time_in_state += delta;
        self.leaving = None;
        for fade in &mut self.fades {
            fade.elapsed += delta;
        }
        // A fade that has finished hides everything under it.
        if let Some(done) = self.fades.iter().rposition(|f| f.elapsed >= f.duration) {
            self.fades.drain(..=done);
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
            if transition.duration <= 0.0 {
                // A cut.
                self.fades.clear();
            } else if transition.blend == TransitionBlend::Inertialize {
                let shown = Self::chain(&self.fades, current);
                self.fades.clear();
                self.leaving = Some((shown, transition.duration));
            } else {
                self.fades.push(Fade {
                    from: current,
                    elapsed: 0.0,
                    duration: transition.duration,
                });
                if self.fades.len() > MAX_FADES {
                    self.fades.remove(0);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn transition(from: usize, to: usize, duration: f32, priority: i32) -> TransitionDef {
        TransitionDef {
            from,
            to,
            duration,
            priority,
            automatic: false,
            blend: TransitionBlend::CrossFade,
        }
    }

    fn locomotion() -> StateMachineDef {
        StateMachineDef {
            states: vec!["Idle".into(), "Move".into(), "Land".into()],
            entry: 0,
            transitions: vec![
                transition(0, 1, 0.2, 0),
                transition(0, 2, 0.0, 5),
                TransitionDef {
                    automatic: true,
                    ..transition(2, 0, 0.1, 0)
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

    #[test]
    fn an_interrupted_fade_fades_from_the_blend_and_an_inertialization_leaves_it() {
        let def = StateMachineDef {
            states: vec!["A".into(), "B".into(), "C".into()],
            entry: 0,
            transitions: vec![
                transition(0, 1, 0.4, 0),
                transition(1, 2, 0.4, 0),
                TransitionDef {
                    blend: TransitionBlend::Inertialize,
                    ..transition(2, 0, 0.3, 0)
                },
            ],
        };
        let mut state = MachineState::enter(&def);
        state.step(&def, &[true, false, false], f32::INFINITY, 0.1);
        state.step(&def, &[false, false, false], f32::INFINITY, 0.1);
        // A -> B is half done when B -> C fires: B -> C fades over the A/B blend.
        state.step(&def, &[false, true, false], f32::INFINITY, 0.1);
        let blending = state.blending();
        assert_eq!(blending.base, 0);
        assert_eq!(blending.layers.len(), 2);
        assert_eq!((blending.layers[0].0, blending.layers[1]), (1, (2, 0.0)));
        let weights = blending.weights();
        assert_eq!(
            weights.iter().map(|(s, _)| *s).collect::<Vec<_>>(),
            [0, 1, 2]
        );
        let total: f32 = weights.iter().map(|(_, w)| w).sum();
        assert!((total - 1.0).abs() < 1e-6);
        assert_eq!(weights[2].1, 0.0, "the new fade starts at nothing");

        // C -> A inertializes: the whole blend is what it leaves, and nothing fades after.
        state.step(&def, &[false, false, true], f32::INFINITY, 0.1);
        let (left, duration) = state.leaving().cloned().expect("an inertialization fired");
        assert_eq!((left.base, left.layers.len(), duration), (0, 2, 0.3));
        assert_eq!(state.blending().layers.len(), 0);
        assert_eq!(state.current, 0);
        state.step(&def, &[false, false, false], f32::INFINITY, 0.1);
        assert!(state.leaving().is_none(), "only on the tick it fired");
    }
}

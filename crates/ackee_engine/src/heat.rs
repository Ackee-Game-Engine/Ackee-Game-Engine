//! Heat and battery in a running game (Phase 100A12): the platform's thermal state and Low
//! Power Mode, through `ackee_render::thermal`'s controller, to what the renderer draws with.
//!
//! The window's runner asks the platform once a second ([`ackee_platform::power`]) and hands
//! each frame's time to the controller, which steps down at once as the device warms and back
//! up one state at a time once it has stayed cooler for ten seconds. What it advises is applied
//! where the renderer can take it while it runs:
//!
//! - **resolution:** dynamic resolution's upper bound comes down to the advice's share of the
//!   window's own, or, where dynamic resolution is off, the render scale does;
//! - **frame rate:** 30 frames a second on a critical device, or in Low Power Mode as the
//!   player's battery saver, as the controller advises; never above a limit the game set
//!   itself. A mobile preset's own rate (30 on High) is not imposed on a desktop game.
//!
//! What the window asked for is kept when the device first warms and put back once it is
//! nominal again. A game that started on a mobile preset ([`crate::mobile_profile`]) also draws
//! with a lower one's scalability while the controller advises it. A run that must reproduce
//! itself (a replay, a fixed time step) is never stepped down.

use std::time::Instant;

use ackee_platform::power::{Heat, PowerState};
use ackee_render::mobile::MobilePreset;
use ackee_render::thermal::{ThermalAdvice, ThermalController, ThermalState};
use ackee_render::{DynamicResolution, Renderer};

/// How often the platform is asked, in seconds.
const POLL_SECONDS: f64 = 1.0;

/// The preset the controller is told the game chose. A desktop game has no mobile preset; the
/// highest stands for it, and only the resolution ceiling and the 30 fps steps are taken.
const CHOSEN: MobilePreset = MobilePreset::High;

/// The frame rate a critical device and the battery saver hold to.
const LOW_FPS: f32 = 30.0;

/// What the window asked for before heat changed anything.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Baseline {
    pub dynamic_resolution: bool,
    pub dynamic: DynamicResolution,
    pub render_scale: f32,
    /// 0 for none.
    pub frame_rate_limit: f32,
}

impl Baseline {
    /// Takes what the game has set since `was` was: a render scale or a frame rate limit that is
    /// no longer what heat left there.
    fn adopt(&mut self, was: Applied, render_scale: f32, frame_rate_limit: f32) {
        if !self.dynamic_resolution && (render_scale - was.render_scale).abs() > 1e-4 {
            self.render_scale = render_scale;
        }
        if frame_rate_limit != was.frame_rate_limit {
            self.frame_rate_limit = frame_rate_limit;
        }
    }
}

/// What the renderer should draw with for some advice.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Applied {
    pub dynamic: DynamicResolution,
    pub render_scale: f32,
    pub frame_rate_limit: f32,
}

/// What the controller's advice comes to here: a share of the window's resolution, and a
/// frame rate to hold to, if any.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Step {
    pub max_scale: f32,
    pub fps: Option<f32>,
}

impl Step {
    pub(crate) fn of(controller: &ThermalController) -> Self {
        let advice: ThermalAdvice = controller.advice();
        let low = controller.applied() == ThermalState::Critical
            || controller.battery_saver
            || controller.thirty_fps;
        Self {
            max_scale: advice.max_scale,
            fps: low.then_some(LOW_FPS),
        }
    }

    /// Whether anything is lowered.
    pub(crate) fn lowers(self) -> bool {
        self.max_scale < 1.0 || self.fps.is_some()
    }
}

/// The renderer's settings for a step, from what the window asked for.
pub(crate) fn applied(step: Step, base: Baseline) -> Applied {
    let scale = step.max_scale.clamp(0.25, 1.0);
    let mut dynamic = base.dynamic;
    let mut render_scale = base.render_scale;
    if base.dynamic_resolution {
        dynamic.max = (base.dynamic.max * scale).max(0.25);
        dynamic.min = base.dynamic.min.min(dynamic.max);
    } else {
        render_scale = (base.render_scale * scale).max(0.25);
    }
    let frame_rate_limit = match (step.fps, base.frame_rate_limit) {
        (None, limit) => limit,
        (Some(cap), limit) if limit > 0.0 => limit.min(cap),
        (Some(cap), _) => cap,
    };
    Applied {
        dynamic,
        render_scale,
        frame_rate_limit,
    }
}

fn thermal_state(heat: Heat) -> ThermalState {
    match heat {
        Heat::Nominal => ThermalState::Nominal,
        Heat::Fair => ThermalState::Fair,
        Heat::Serious => ThermalState::Serious,
        Heat::Critical => ThermalState::Critical,
    }
}

/// The runner's heat control.
#[derive(Debug)]
pub(crate) struct HeatControl {
    controller: ThermalController,
    last: Option<Instant>,
    since_poll: f64,
    /// Set while anything is stepped down: what to put back.
    baseline: Option<Baseline>,
    /// What was last set from it, to tell what the game has set since.
    set: Option<Applied>,
    /// The state and battery saver last logged.
    shown: (ThermalState, bool),
    /// On a phone or tablet, the preset in force, which heat steps down (Phase 100A12).
    preset: Option<MobilePreset>,
    /// The scalability a stepped-down preset took the place of.
    scalability: Option<ackee_render::Scalability>,
}

impl Default for HeatControl {
    fn default() -> Self {
        Self {
            controller: ThermalController::new(CHOSEN),
            last: None,
            since_poll: POLL_SECONDS,
            baseline: None,
            set: None,
            shown: (ThermalState::Nominal, false),
            preset: None,
            scalability: None,
        }
    }
}

impl HeatControl {
    /// Heat control for a game that started on a mobile preset, which it steps down as well.
    pub(crate) fn for_preset(preset: MobilePreset) -> Self {
        Self {
            controller: ThermalController::new(preset),
            preset: Some(preset),
            ..Self::default()
        }
    }

    /// The preset's scalability where the advice asks for a lower preset than the game started
    /// on, and what the game had once it no longer does.
    fn apply_preset(&mut self, renderer: &mut Renderer, advised: MobilePreset) {
        let Some(started) = self.preset else {
            return;
        };
        if advised < started {
            let lower = advised.settings().scalability;
            if renderer.scalability() != lower {
                self.scalability
                    .get_or_insert_with(|| renderer.scalability());
                ackee_core::log::info!(preset = advised.name(), "the mobile preset steps down");
                renderer.set_scalability(lower);
            }
        } else if let Some(own) = self.scalability.take() {
            ackee_core::log::info!(preset = started.name(), "the mobile preset is back");
            renderer.set_scalability(own);
        }
    }

    /// One frame: asks the platform when it is time, advances the controller and applies its
    /// advice to `renderer`.
    pub(crate) fn tick(&mut self, renderer: &mut Renderer) {
        let now = Instant::now();
        let seconds = self
            .last
            .map_or(0.0, |last| now.duration_since(last).as_secs_f64());
        self.last = Some(now);
        self.since_poll += seconds;
        if self.since_poll >= POLL_SECONDS {
            self.since_poll = 0.0;
            match ackee_platform::power::read() {
                Some(state) => self.report(state),
                // A platform that does not say leaves the game as it is.
                None => return,
            }
        }
        self.controller.advance(seconds);
        self.apply(renderer);
    }

    fn report(&mut self, state: PowerState) {
        self.controller.report(thermal_state(state.heat));
        self.controller.battery_saver = state.low_power;
    }

    fn apply(&mut self, renderer: &mut Renderer) {
        let advice = self.controller.advice();
        let step = Step::of(&self.controller);
        let stepped = step.lowers();
        let now = (self.controller.applied(), self.controller.battery_saver);
        if now != self.shown {
            self.shown = now;
            ackee_core::log::info!(
                state = ?now.0,
                battery_saver = now.1,
                max_scale = step.max_scale,
                fps = step.fps.unwrap_or(0.0),
                preset = advice.preset.name(),
                "the device's heat and power: the game steps down where they ask"
            );
        }
        self.apply_preset(renderer, advice.preset);
        match (stepped, self.baseline) {
            (false, None) => {}
            // Cool again: what the window asked for comes back.
            (false, Some(base)) => {
                self.baseline = None;
                self.set = None;
                set(renderer, base, base_applied(base));
            }
            (true, base) => {
                // A game sets its own scale and limit as it loads, which on a device that started
                // warm is after the first step down: those are what it steps down from.
                if let (Some(base), Some(was)) = (self.baseline.as_mut(), self.set) {
                    base.adopt(was, renderer.render_scale(), renderer.frame_rate_limit());
                }
                let base = *self
                    .baseline
                    .get_or_insert(base.unwrap_or_else(|| Baseline {
                        dynamic_resolution: renderer.dynamic_resolution(),
                        dynamic: renderer.dynamic_resolution_settings(),
                        render_scale: renderer.render_scale(),
                        frame_rate_limit: renderer.frame_rate_limit(),
                    }));
                let now = applied(step, base);
                self.set = Some(now);
                set(renderer, base, now);
            }
        }
    }
}

fn base_applied(base: Baseline) -> Applied {
    Applied {
        dynamic: base.dynamic,
        render_scale: base.render_scale,
        frame_rate_limit: base.frame_rate_limit,
    }
}

/// Sets only what differs, so a frame with nothing new changes nothing in the renderer.
fn set(renderer: &mut Renderer, base: Baseline, to: Applied) {
    if base.dynamic_resolution {
        if renderer.dynamic_resolution_settings() != to.dynamic {
            renderer.set_dynamic_resolution_settings(to.dynamic);
        }
    } else if renderer.render_scale() != to.render_scale {
        renderer.set_render_scale(to.render_scale);
    }
    if renderer.frame_rate_limit() != to.frame_rate_limit {
        renderer.set_frame_rate_limit(to.frame_rate_limit);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn step_for(state: ThermalState, battery_saver: bool) -> Step {
        let mut controller = ThermalController::new(CHOSEN);
        controller.report(state);
        controller.battery_saver = battery_saver;
        Step::of(&controller)
    }

    fn base(dynamic_resolution: bool, frame_rate_limit: f32) -> Baseline {
        Baseline {
            dynamic_resolution,
            dynamic: DynamicResolution {
                budget_ms: 16.6,
                min: 0.5,
                max: 1.0,
            },
            render_scale: 1.0,
            frame_rate_limit,
        }
    }

    #[test]
    fn a_game_s_own_scale_is_stepped_down_from_when_it_comes_late() {
        let mut base = Baseline {
            dynamic_resolution: false,
            dynamic: DynamicResolution::default(),
            render_scale: 0.75,
            frame_rate_limit: 0.0,
        };
        let step = Step {
            max_scale: 0.7,
            fps: None,
        };
        let was = applied(step, base);
        // Left alone, it stays.
        base.adopt(was, was.render_scale, was.frame_rate_limit);
        assert_eq!(base.render_scale, 0.75);
        base.adopt(was, 0.5, 60.0);
        let now = applied(step, base);
        assert!((now.render_scale - 0.35).abs() < 1e-5);
        assert_eq!(now.frame_rate_limit, 60.0);
    }

    #[test]
    fn a_cool_device_draws_as_the_window_asked() {
        let step = step_for(ThermalState::Nominal, false);
        assert!(!step.lowers(), "{step:?}");
        let to = applied(step, base(true, 0.0));
        assert_eq!(to.dynamic.max, 1.0);
        assert_eq!(to.frame_rate_limit, 0.0, "no limit where the game set none");
    }

    #[test]
    fn a_warmer_device_lowers_the_resolution_ceiling_first() {
        let fair = applied(step_for(ThermalState::Fair, false), base(true, 0.0));
        assert!((fair.dynamic.max - 0.85).abs() < 1e-6, "{fair:?}");
        assert_eq!(fair.dynamic.min, 0.5);
        assert_eq!(
            fair.frame_rate_limit, 0.0,
            "a fair device keeps its frame rate"
        );
        let serious = applied(step_for(ThermalState::Serious, false), base(true, 0.0));
        assert!((serious.dynamic.max - 0.7).abs() < 1e-6);
        assert_eq!(serious.frame_rate_limit, 0.0);
        // Without dynamic resolution, the render scale itself comes down.
        let fixed = applied(step_for(ThermalState::Serious, false), base(false, 0.0));
        assert!((fixed.render_scale - 0.7).abs() < 1e-6);
        assert_eq!(fixed.dynamic, base(false, 0.0).dynamic);
    }

    #[test]
    fn a_critical_device_also_halves_the_ceiling_and_drops_to_thirty_frames() {
        let critical = applied(step_for(ThermalState::Critical, false), base(true, 0.0));
        assert!((critical.dynamic.max - 0.5).abs() < 1e-6);
        assert_eq!(critical.frame_rate_limit, 30.0);
        // A limit the game set lower than the advice's stays.
        let own = applied(step_for(ThermalState::Critical, false), base(true, 24.0));
        assert_eq!(own.frame_rate_limit, 24.0);
        // The bounds stay in order where the ceiling falls below the floor.
        let mut low_floor = base(true, 0.0);
        low_floor.dynamic.min = 0.6;
        let critical = applied(step_for(ThermalState::Critical, false), low_floor);
        assert!(critical.dynamic.min <= critical.dynamic.max);
    }

    #[test]
    fn low_power_mode_is_the_battery_saver_at_thirty_frames() {
        let step = step_for(ThermalState::Nominal, true);
        assert!(step.lowers());
        let saver = applied(step, base(true, 0.0));
        assert_eq!(saver.frame_rate_limit, 30.0);
        assert_eq!(saver.dynamic.max, 1.0, "a cool device keeps its resolution");
    }

    #[test]
    fn thermal_states_map_one_to_one() {
        assert_eq!(thermal_state(Heat::Nominal), ThermalState::Nominal);
        assert_eq!(thermal_state(Heat::Fair), ThermalState::Fair);
        assert_eq!(thermal_state(Heat::Serious), ThermalState::Serious);
        assert_eq!(thermal_state(Heat::Critical), ThermalState::Critical);
    }

    #[test]
    fn the_control_steps_down_at_once_and_back_after_cooling() {
        let mut control = HeatControl::default();
        control.report(PowerState {
            heat: Heat::Serious,
            low_power: false,
        });
        assert_eq!(control.controller.applied(), ThermalState::Serious);
        control.report(PowerState {
            heat: Heat::Nominal,
            low_power: false,
        });
        control.controller.advance(5.0);
        assert_eq!(
            control.controller.applied(),
            ThermalState::Serious,
            "not yet"
        );
        control.controller.advance(6.0);
        assert_eq!(
            control.controller.applied(),
            ThermalState::Fair,
            "one step at a time"
        );
    }
}

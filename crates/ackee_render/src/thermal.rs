//! Heat and battery (Phase 100A12): one controller that steps a mobile game's cost down as
//! the device warms, and back up once it has cooled.
//!
//! The platform reports a [`ThermalState`]: iOS and macOS from `ProcessInfo.thermalState`,
//! Android from its thermal and performance-hint APIs (Phase 100B8 feeds the same
//! controller). The controller answers with [`ThermalAdvice`]: a ceiling on the render
//! scale, which Phase 22's dynamic resolution keeps under, then a lower [`MobilePreset`],
//! then 30 frames a second. A hotter state applies at once; a cooler one only after the
//! device has stayed cooler for [`RECOVER_SECONDS`], one step at a time, so the game does
//! not flicker between presets at a boundary (hysteresis).
//!
//! Battery: a game can ask for a 30 fps mode, and the player's "battery saver" holds the
//! preset at Mid or below and the frame rate at 30.

use crate::mobile::MobilePreset;

/// How hot the device says it is, coolest first (Apple's four states; Android's headroom is
/// mapped onto them).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ThermalState {
    Nominal,
    Fair,
    Serious,
    Critical,
}

impl ThermalState {
    /// Android's thermal headroom (ADPF `getThermalHeadroom`: 1.0 is where throttling
    /// starts) as a state.
    pub fn from_headroom(headroom: f32) -> Self {
        match headroom {
            h if h < 0.7 => Self::Nominal,
            h if h < 0.85 => Self::Fair,
            h if h < 1.0 => Self::Serious,
            _ => Self::Critical,
        }
    }
}

/// How long a cooler state must last before the controller steps back up, in seconds.
pub const RECOVER_SECONDS: f64 = 10.0;

/// What the game should draw with now.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ThermalAdvice {
    /// The highest render scale dynamic resolution may use, as a share of the preset's own.
    pub max_scale: f32,
    pub preset: MobilePreset,
    pub target_fps: u32,
}

/// The controller.
#[derive(Debug, Clone)]
pub struct ThermalController {
    /// The preset the device profile chose (100A9), where a cool device stays.
    chosen: MobilePreset,
    /// The state the advice is for, which lags a cooling device by [`RECOVER_SECONDS`].
    applied: ThermalState,
    /// The state the platform last reported, and how long it has been cooler than `applied`.
    reported: ThermalState,
    cooler_for: f64,
    /// The game asked for 30 fps.
    pub thirty_fps: bool,
    /// The player turned on battery saver.
    pub battery_saver: bool,
}

impl ThermalController {
    pub fn new(chosen: MobilePreset) -> Self {
        Self {
            chosen,
            applied: ThermalState::Nominal,
            reported: ThermalState::Nominal,
            cooler_for: 0.0,
            thirty_fps: false,
            battery_saver: false,
        }
    }

    /// The state the advice follows now.
    pub fn applied(&self) -> ThermalState {
        self.applied
    }

    /// The platform's latest state; applied at once when it is hotter.
    pub fn report(&mut self, state: ThermalState) {
        self.reported = state;
        if state > self.applied {
            self.applied = state;
            self.cooler_for = 0.0;
        } else if state == self.applied {
            self.cooler_for = 0.0;
        }
    }

    /// The frame's time: a device that has stayed cooler for long enough steps up one state.
    pub fn advance(&mut self, seconds: f64) {
        if self.reported >= self.applied {
            return;
        }
        self.cooler_for += seconds.max(0.0);
        if self.cooler_for >= RECOVER_SECONDS {
            self.applied = match self.applied {
                ThermalState::Critical => ThermalState::Serious,
                ThermalState::Serious => ThermalState::Fair,
                _ => ThermalState::Nominal,
            };
            self.cooler_for = 0.0;
        }
    }

    pub fn advice(&self) -> ThermalAdvice {
        let step_down = |preset: MobilePreset| match preset {
            MobilePreset::High => MobilePreset::Mid,
            _ => MobilePreset::Low,
        };
        let (max_scale, mut preset, mut fps) = match self.applied {
            ThermalState::Nominal => (1.0, self.chosen, self.chosen.settings().target_fps),
            ThermalState::Fair => (0.85, self.chosen, self.chosen.settings().target_fps),
            ThermalState::Serious => {
                let preset = step_down(self.chosen);
                (0.7, preset, preset.settings().target_fps)
            }
            ThermalState::Critical => (0.5, MobilePreset::Low, 30),
        };
        if self.battery_saver {
            preset = preset.min(MobilePreset::Mid);
            fps = 30;
        }
        if self.thirty_fps {
            fps = 30;
        }
        ThermalAdvice {
            max_scale,
            preset,
            target_fps: fps.min(preset.settings().target_fps.max(30)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(controller: &mut ThermalController, seconds: f64) {
        let frames = (seconds * 60.0).round() as usize;
        for _ in 0..frames {
            controller.advance(1.0 / 60.0);
        }
    }

    #[test]
    fn heat_steps_down_at_once_and_cooling_steps_back_with_hysteresis() {
        let mut c = ThermalController::new(MobilePreset::High);
        assert_eq!(c.advice().preset, MobilePreset::High);
        assert_eq!(c.advice().max_scale, 1.0);

        c.report(ThermalState::Fair);
        assert_eq!(c.advice().max_scale, 0.85, "resolution goes first");
        assert_eq!(c.advice().preset, MobilePreset::High);

        c.report(ThermalState::Serious);
        assert_eq!(c.advice().preset, MobilePreset::Mid, "then the preset");

        c.report(ThermalState::Critical);
        assert_eq!(
            c.advice(),
            ThermalAdvice {
                max_scale: 0.5,
                preset: MobilePreset::Low,
                target_fps: 30
            }
        );

        // Cooled at once: nothing changes for ten seconds, then one step at a time.
        c.report(ThermalState::Nominal);
        run(&mut c, 9.9);
        assert_eq!(c.applied(), ThermalState::Critical);
        run(&mut c, 0.2);
        assert_eq!(c.applied(), ThermalState::Serious);
        run(&mut c, 10.0);
        assert_eq!(c.applied(), ThermalState::Fair);
        run(&mut c, 10.0);
        assert_eq!(c.applied(), ThermalState::Nominal);
        assert_eq!(c.advice().preset, MobilePreset::High);
    }

    #[test]
    fn a_state_that_flickers_at_a_boundary_does_not_step_back_up() {
        let mut c = ThermalController::new(MobilePreset::Mid);
        c.report(ThermalState::Serious);
        for _ in 0..20 {
            c.report(ThermalState::Fair);
            run(&mut c, 5.0);
            c.report(ThermalState::Serious);
            run(&mut c, 0.5);
        }
        assert_eq!(c.applied(), ThermalState::Serious);
        assert_eq!(c.advice().preset, MobilePreset::Low);
    }

    #[test]
    fn battery_saver_and_thirty_fps() {
        let mut c = ThermalController::new(MobilePreset::High);
        c.battery_saver = true;
        assert_eq!(c.advice().preset, MobilePreset::Mid);
        assert_eq!(c.advice().target_fps, 30);
        let mut c = ThermalController::new(MobilePreset::Mid);
        assert_eq!(c.advice().target_fps, 60);
        c.thirty_fps = true;
        assert_eq!(c.advice().target_fps, 30);
    }

    #[test]
    fn android_headroom_maps_onto_the_states() {
        assert_eq!(ThermalState::from_headroom(0.2), ThermalState::Nominal);
        assert_eq!(ThermalState::from_headroom(0.8), ThermalState::Fair);
        assert_eq!(ThermalState::from_headroom(0.95), ThermalState::Serious);
        assert_eq!(ThermalState::from_headroom(1.2), ThermalState::Critical);
    }
}

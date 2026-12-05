//! How hot the device is and whether it is saving power (Phase 100A12).
//!
//! macOS and iOS say both through `NSProcessInfo`: its `thermalState` (nominal, fair, serious,
//! critical) and `isLowPowerModeEnabled`, which the player turns on in Settings or Control
//! Centre (and macOS on battery, where the user asked for it). Reading them costs one
//! Objective-C message each, so the engine asks once a second rather than waiting for
//! `NSProcessInfo`'s notifications. Android's thermal headroom (Phase 100B8) arrives through
//! the same [`PowerState`]; elsewhere [`read`] answers `None`, and nothing is stepped down.

/// How hot the device says it is, coolest first: Apple's four thermal states.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Heat {
    Nominal,
    Fair,
    Serious,
    Critical,
}

impl Heat {
    /// `NSProcessInfoThermalState`: 0 nominal, 1 fair, 2 serious, 3 critical. A value from a
    /// later SDK is taken as the nearest one known.
    pub fn from_apple(state: isize) -> Self {
        match state {
            ..=0 => Self::Nominal,
            1 => Self::Fair,
            2 => Self::Serious,
            _ => Self::Critical,
        }
    }

    /// The state's name, for the log and `ACKEE_THERMAL_STATE`.
    pub fn name(self) -> &'static str {
        match self {
            Self::Nominal => "nominal",
            Self::Fair => "fair",
            Self::Serious => "serious",
            Self::Critical => "critical",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        [Self::Nominal, Self::Fair, Self::Serious, Self::Critical]
            .into_iter()
            .find(|heat| heat.name().eq_ignore_ascii_case(name.trim()))
    }
}

/// The device's heat and power saving, as the platform reports them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PowerState {
    pub heat: Heat,
    /// Low Power Mode, which the engine takes as the player's battery saver.
    pub low_power: bool,
}

/// The variable that stands in for the platform's heat, to try a game hot without heating
/// the device: `ACKEE_THERMAL_STATE=serious`. Low Power Mode is still the platform's.
pub const THERMAL_STATE_ENV: &str = "ACKEE_THERMAL_STATE";

/// The device's state now, or `None` where the platform does not say.
pub fn read() -> Option<PowerState> {
    let platform = platform_state();
    let forced = std::env::var(THERMAL_STATE_ENV)
        .ok()
        .and_then(|name| Heat::parse(&name));
    match (platform, forced) {
        (Some(state), Some(heat)) => Some(PowerState { heat, ..state }),
        (None, Some(heat)) => Some(PowerState {
            heat,
            low_power: false,
        }),
        (state, None) => state,
    }
}

#[cfg(all(target_vendor = "apple", not(target_arch = "wasm32")))]
fn platform_state() -> Option<PowerState> {
    apple::read()
}

#[cfg(not(all(target_vendor = "apple", not(target_arch = "wasm32"))))]
fn platform_state() -> Option<PowerState> {
    None
}

#[cfg(all(target_vendor = "apple", not(target_arch = "wasm32")))]
#[expect(
    unsafe_code,
    reason = "NSProcessInfo is reached by Objective-C messages, which objc2 cannot check \
              without its Foundation crate on iOS (scripts/unsafe-allow.toml)"
)]
mod apple {
    use objc2::msg_send;
    use objc2::rc::Retained;
    use objc2::runtime::{AnyClass, AnyObject};

    use super::{Heat, PowerState};

    pub(super) fn read() -> Option<PowerState> {
        let class = AnyClass::get(c"NSProcessInfo")?;
        // SAFETY: `processInfo` is NSProcessInfo's class method returning the process's shared
        // instance; `thermalState` returns an NSInteger and `isLowPowerModeEnabled` a BOOL
        // (both on every macOS and iOS this engine supports), read while the instance is held.
        unsafe {
            let info: Option<Retained<AnyObject>> = msg_send![class, processInfo];
            let info = info?;
            let state: isize = msg_send![&*info, thermalState];
            let low_power: bool = msg_send![&*info, isLowPowerModeEnabled];
            Some(PowerState {
                heat: Heat::from_apple(state),
                low_power,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apple_s_thermal_states_in_order() {
        assert_eq!(Heat::from_apple(0), Heat::Nominal);
        assert_eq!(Heat::from_apple(1), Heat::Fair);
        assert_eq!(Heat::from_apple(2), Heat::Serious);
        assert_eq!(Heat::from_apple(3), Heat::Critical);
        assert_eq!(Heat::from_apple(7), Heat::Critical);
        assert_eq!(Heat::from_apple(-1), Heat::Nominal);
        assert!(Heat::Fair > Heat::Nominal && Heat::Critical > Heat::Serious);
    }

    #[test]
    fn a_state_by_name() {
        assert_eq!(Heat::parse("Serious"), Some(Heat::Serious));
        assert_eq!(Heat::parse(" critical "), Some(Heat::Critical));
        assert_eq!(Heat::parse("toasty"), None);
        for heat in [Heat::Nominal, Heat::Fair, Heat::Serious, Heat::Critical] {
            assert_eq!(Heat::parse(heat.name()), Some(heat));
        }
    }

    /// A Mac or an iOS device answers; the state is whatever it is as the test runs.
    #[cfg(all(target_vendor = "apple", not(target_arch = "wasm32")))]
    #[test]
    fn this_mac_says_how_hot_it_is() {
        assert!(apple::read().is_some());
    }
}

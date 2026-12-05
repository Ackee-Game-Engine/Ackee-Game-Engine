//! The device a game runs on, as a phone or tablet has one (Phase 100A20): the screen's safe
//! area, which way up it is held, its motion sensors and haptics, and whether the app is in
//! front.
//!
//! The platform layers fill [`Device`] (iOS's in Phase 100A7, Android's in 100B) and take the
//! haptics a game queued; gameplay reads it through the ABI. On a desktop nothing fills it and
//! it says what a desktop is: no insets, no sensors, no haptics, always active, and turned the
//! way the window is.

use ackee_core::math::Vec2;

/// Which way up the device is held.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceOrientation {
    Portrait,
    PortraitUpsideDown,
    /// Turned anticlockwise from upright: the top of the device on the left.
    LandscapeLeft,
    /// Turned clockwise: the top of the device on the right.
    LandscapeRight,
}

/// The ways a game lets the device turn it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OrientationLock {
    #[default]
    Free,
    Portrait,
    Landscape,
}

/// A haptic a phone plays (Apple's impact, notification and selection generators; Android's
/// equivalents).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HapticKind {
    Light,
    Medium,
    Heavy,
    Success,
    Warning,
    Error,
    Selection,
}

/// Whether the app is in front.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AppLifecycle {
    #[default]
    Active,
    /// On screen and not taking input: a call, the app switcher, a system sheet.
    Inactive,
    /// Off screen.
    Background,
}

/// What the platform says of the device.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Device {
    /// Safe-area insets in physical pixels: left, top, right, bottom.
    pub safe_area: [f32; 4],
    /// Which way up it is; `None` on a desktop, where the window's shape says.
    pub orientation: Option<DeviceOrientation>,
    /// What the game asked for; the platform turns the screen within it.
    pub orientation_lock: OrientationLock,
    pub accelerometer: Option<[f32; 3]>,
    pub gyroscope: Option<[f32; 3]>,
    /// Whether it can play haptics at all.
    pub has_haptics: bool,
    /// Haptics asked for and not yet played: the platform takes them each frame.
    pub haptics: Vec<(HapticKind, f32)>,
    pub lifecycle: AppLifecycle,
}

impl Device {
    /// Which way up, from the platform, or on a desktop from the window's shape.
    pub fn orientation(&self, window: Option<Vec2>) -> DeviceOrientation {
        self.orientation.unwrap_or(match window {
            Some(size) if size.y > size.x => DeviceOrientation::Portrait,
            _ => DeviceOrientation::LandscapeLeft,
        })
    }

    /// Queues a haptic at `intensity` (clamped to 0 to 1); false, queuing nothing, on a device
    /// without haptics.
    pub fn play_haptic(&mut self, kind: HapticKind, intensity: f32) -> bool {
        if !self.has_haptics {
            return false;
        }
        self.haptics.push((kind, intensity.clamp(0.0, 1.0)));
        true
    }

    /// The haptics queued since the last call, for the platform to play.
    pub fn take_haptics(&mut self) -> Vec<(HapticKind, f32)> {
        std::mem::take(&mut self.haptics)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_desktop_is_turned_the_way_its_window_is_and_plays_no_haptics() {
        let mut device = Device::default();
        assert_eq!(
            device.orientation(Some(Vec2::new(1280.0, 720.0))),
            DeviceOrientation::LandscapeLeft
        );
        assert_eq!(
            device.orientation(Some(Vec2::new(720.0, 1280.0))),
            DeviceOrientation::Portrait
        );
        assert!(!device.play_haptic(HapticKind::Heavy, 1.0));
        device.has_haptics = true;
        assert!(device.play_haptic(HapticKind::Heavy, 2.0));
        assert_eq!(device.take_haptics(), [(HapticKind::Heavy, 1.0)]);
        assert!(device.take_haptics().is_empty());
    }
}

//! Phone and tablet screens (Phase 100A16): their size, density, refresh rate and the safe
//! area their notch, rounded corners and home indicator leave, in each orientation.
//!
//! The device builds read the same numbers from the platform at run time; this table is what
//! the editor's device preview (100A18) draws and what the tests lay UI out against, so a
//! layout anchored to its safe zone is checked on every listed device and orientation without
//! one.

use crate::ui_layout::Frame;

/// Which way up the device is held.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Orientation {
    Portrait,
    PortraitUpsideDown,
    /// Turned anticlockwise from portrait: the top of the device (the notch) on the left.
    LandscapeLeft,
    /// Turned clockwise: the notch on the right.
    LandscapeRight,
}

impl Orientation {
    pub const ALL: [Self; 4] = [
        Self::Portrait,
        Self::PortraitUpsideDown,
        Self::LandscapeLeft,
        Self::LandscapeRight,
    ];

    pub fn is_landscape(self) -> bool {
        matches!(self, Self::LandscapeLeft | Self::LandscapeRight)
    }

    /// Whether a game locked to `lock` may turn to this orientation.
    pub fn allowed(self, lock: OrientationLock) -> bool {
        match lock {
            OrientationLock::Free => true,
            OrientationLock::Portrait => !self.is_landscape(),
            OrientationLock::Landscape => self.is_landscape(),
        }
    }
}

/// What a game allows (`[ios] orientation`, `[android] orientation`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OrientationLock {
    #[default]
    Free,
    Portrait,
    Landscape,
}

/// A device's screen.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScreenProfile {
    pub name: &'static str,
    /// The screen in points (dp on Android), held in portrait.
    pub points: [f32; 2],
    /// Pixels per point.
    pub scale: f32,
    /// The display's refresh rate in hertz.
    pub refresh_hz: u32,
    /// Safe-area insets in points, left, top, right, bottom, held in portrait.
    pub portrait_insets: [f32; 4],
    /// The same with the notch on the left (`LandscapeLeft`).
    pub landscape_insets: [f32; 4],
}

impl ScreenProfile {
    /// The screen in points in an orientation.
    pub fn size(&self, orientation: Orientation) -> [f32; 2] {
        let [w, h] = self.points;
        if orientation.is_landscape() {
            [h, w]
        } else {
            [w, h]
        }
    }

    /// The screen in pixels in an orientation.
    pub fn pixels(&self, orientation: Orientation) -> [u32; 2] {
        let [w, h] = self.size(orientation);
        [
            (w * self.scale).round() as u32,
            (h * self.scale).round() as u32,
        ]
    }

    /// The safe-area insets in points, left, top, right, bottom.
    pub fn insets(&self, orientation: Orientation) -> [f32; 4] {
        let [l, t, r, b] = self.portrait_insets;
        let [ll, lt, lr, lb] = self.landscape_insets;
        match orientation {
            Orientation::Portrait => [l, t, r, b],
            // Upside down, the notch is at the bottom; iPhones do not turn this way, and an
            // iPad's or Android's insets swap top and bottom.
            Orientation::PortraitUpsideDown => [r, b, l, t],
            Orientation::LandscapeLeft => [ll, lt, lr, lb],
            Orientation::LandscapeRight => [lr, lt, ll, lb],
        }
    }

    /// The layout frame for this screen at a UI scale: the screen in UI units and the safe
    /// insets in the same units.
    pub fn frame(&self, orientation: Orientation, ui_scale: f32) -> Frame {
        let [w, h] = self.pixels(orientation);
        let mut frame = Frame::for_window(w, h, ui_scale);
        let units_per_point = frame.screen[1] / self.size(orientation)[1];
        frame.safe = self
            .insets(orientation)
            .map(|inset| inset * units_per_point);
        frame
    }
}

/// The screens the editor's device preview offers and the tests check: the reference devices
/// in hand first (the iPhone 14 and the iPad Pro), then the two whose pixels are the sizes App
/// Store Connect asks screenshots in (the 6.9-inch iPhone's 1320 x 2868 and the 13-inch iPad's
/// 2064 x 2752), then common Android sizes.
pub const SCREENS: [ScreenProfile; 7] = [
    ScreenProfile {
        name: "iPhone 14",
        points: [390.0, 844.0],
        scale: 3.0,
        refresh_hz: 60,
        portrait_insets: [0.0, 47.0, 0.0, 34.0],
        landscape_insets: [47.0, 0.0, 47.0, 21.0],
    },
    ScreenProfile {
        name: "iPad Pro 11-inch (M2)",
        points: [834.0, 1194.0],
        scale: 2.0,
        refresh_hz: 120,
        portrait_insets: [0.0, 24.0, 0.0, 20.0],
        landscape_insets: [0.0, 24.0, 0.0, 20.0],
    },
    ScreenProfile {
        name: "iPhone 16 Pro Max",
        points: [440.0, 956.0],
        scale: 3.0,
        refresh_hz: 120,
        portrait_insets: [0.0, 62.0, 0.0, 34.0],
        landscape_insets: [62.0, 0.0, 62.0, 21.0],
    },
    ScreenProfile {
        name: "iPad Pro 13-inch (M4)",
        points: [1032.0, 1376.0],
        scale: 2.0,
        refresh_hz: 120,
        portrait_insets: [0.0, 24.0, 0.0, 20.0],
        landscape_insets: [0.0, 24.0, 0.0, 20.0],
    },
    ScreenProfile {
        name: "Android phone 20:9 (Pixel 8)",
        points: [412.0, 915.0],
        scale: 2.625,
        refresh_hz: 120,
        portrait_insets: [0.0, 40.0, 0.0, 24.0],
        landscape_insets: [40.0, 0.0, 0.0, 24.0],
    },
    ScreenProfile {
        name: "Android phone 19.5:9 (Galaxy S)",
        points: [360.0, 780.0],
        scale: 3.0,
        refresh_hz: 120,
        portrait_insets: [0.0, 32.0, 0.0, 24.0],
        landscape_insets: [32.0, 0.0, 0.0, 24.0],
    },
    ScreenProfile {
        name: "Android tablet 10-inch",
        points: [800.0, 1280.0],
        scale: 2.0,
        refresh_hz: 60,
        portrait_insets: [0.0, 24.0, 0.0, 24.0],
        landscape_insets: [0.0, 24.0, 0.0, 24.0],
    },
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui_layout::{Overrides, UiLayout, UiValues, lay_out};

    #[test]
    fn insets_turn_with_the_device() {
        let iphone = &SCREENS[0];
        assert_eq!(iphone.pixels(Orientation::Portrait), [1170, 2532]);
        assert_eq!(iphone.pixels(Orientation::LandscapeLeft), [2532, 1170]);
        assert_eq!(
            iphone.insets(Orientation::LandscapeLeft),
            [47.0, 0.0, 47.0, 21.0]
        );
        let pixel = &SCREENS[4];
        // The camera hole is on the left turned one way, on the right turned the other.
        assert_eq!(pixel.insets(Orientation::LandscapeLeft)[0], 40.0);
        assert_eq!(pixel.insets(Orientation::LandscapeRight)[2], 40.0);
        assert_eq!(pixel.insets(Orientation::PortraitUpsideDown)[3], 40.0);
    }

    #[test]
    fn the_store_sizes_are_there() {
        let sizes: Vec<[u32; 2]> = SCREENS
            .iter()
            .map(|screen| screen.pixels(Orientation::Portrait))
            .collect();
        assert!(
            sizes.contains(&[1320, 2868]),
            "the 6.9-inch iPhone: {sizes:?}"
        );
        assert!(sizes.contains(&[2064, 2752]), "the 13-inch iPad: {sizes:?}");
    }

    #[test]
    fn orientation_locks() {
        assert!(Orientation::LandscapeLeft.allowed(OrientationLock::Free));
        assert!(!Orientation::LandscapeLeft.allowed(OrientationLock::Portrait));
        assert!(!Orientation::Portrait.allowed(OrientationLock::Landscape));
    }

    /// UI anchored to the safe area stays inside it on every device, at every orientation and
    /// UI scale.
    #[test]
    fn a_safe_zone_keeps_its_ui_inside_the_safe_area_everywhere() {
        let hud = UiLayout::template("hud").expect("the hud starter layout");
        let score_node = hud
            .nodes()
            .iter()
            .position(|(_, node)| node.id == "score")
            .expect("the hud has a score");
        for screen in &SCREENS {
            for orientation in Orientation::ALL {
                for ui_scale in [1.0, 1.5] {
                    let frame = screen.frame(orientation, ui_scale);
                    let [sw, sh] = frame.screen;
                    let [l, t, r, b] = frame.safe;
                    let placed = lay_out(&hud, &frame, &UiValues::default(), &Overrides::default());
                    let score = placed
                        .iter()
                        .find(|p| p.node == score_node)
                        .unwrap_or_else(|| panic!("no score in {placed:?}"));
                    let [x, y, w, h] = score.rect;
                    let at = format!(
                        "{} {orientation:?} at {ui_scale}x: {:?}",
                        screen.name, score.rect
                    );
                    assert!(x >= l - 1e-3 && y >= t - 1e-3, "{at}");
                    assert!(x + w <= sw - r + 1e-3 && y + h <= sh - b + 1e-3, "{at}");
                }
            }
        }
    }
}

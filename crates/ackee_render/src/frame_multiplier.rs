//! How many frames are shown for each one drawn (Phase 117c): the setting, what a machine and a
//! display allow of it, and the engine's own way of following a frame rate where NVIDIA's is
//! not to be had.
//!
//! The multiplier past 2 is DLSS Multi Frame Generation's, through Streamline, on an RTX 50
//! card. FSR 3's generator, and DLSS's on an RTX 40 card, show one generated frame for each
//! drawn. A setting the machine cannot do draws with the most it can, and
//! [`FrameGenerationMode::resolve`] says so.

use std::time::Duration;

/// What a game asks of frame generation (`frame_generation` by name, `[window]
/// frame_generation`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum FrameGenerationMode {
    #[default]
    Off,
    /// This many frames shown for each drawn, 2 to 6.
    Times(u8),
    /// As many as hold the target frame rate, the display's unless one is set.
    Dynamic,
}

impl From<bool> for FrameGenerationMode {
    fn from(on: bool) -> Self {
        if on { Self::DOUBLE } else { Self::Off }
    }
}

impl FrameGenerationMode {
    /// One generated frame for each drawn.
    pub const DOUBLE: Self = Self::Times(2);
    /// The most frames shown for each drawn any card makes.
    pub const MOST: u8 = 6;

    /// Every mode, in a menu's order.
    pub const ALL: [Self; 7] = [
        Self::Off,
        Self::Times(2),
        Self::Times(3),
        Self::Times(4),
        Self::Times(5),
        Self::Times(6),
        Self::Dynamic,
    ];

    pub fn is_on(self) -> bool {
        self != Self::Off
    }

    /// The mode `frame_generation` numbers `index`: 0 off, 1 or 2 twice the frames (1 is what
    /// "on" always was), 3 to 6 that many, 7 dynamic.
    pub fn from_index(index: f32) -> Option<Self> {
        if index.fract() != 0.0 {
            return None;
        }
        match index as i32 {
            0 => Some(Self::Off),
            1 | 2 => Some(Self::DOUBLE),
            times @ 3..=6 => Some(Self::Times(times as u8)),
            7 => Some(Self::Dynamic),
            _ => None,
        }
    }

    /// The number `frame_generation` reads: 1 for twice the frames, as it always has.
    pub fn index(self) -> u32 {
        match self {
            Self::Off => 0,
            Self::Times(2) => 1,
            Self::Times(times) => u32::from(times),
            Self::Dynamic => 7,
        }
    }

    /// The name `[window] frame_generation` and `--frame-generation` take.
    pub fn name(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Times(3) => "3x",
            Self::Times(4) => "4x",
            Self::Times(5) => "5x",
            Self::Times(6) => "6x",
            Self::Times(_) => "2x",
            Self::Dynamic => "dynamic",
        }
    }

    /// The mode [`FrameGenerationMode::name`] calls `name`; `on` is `2x`.
    pub fn named(name: &str) -> Option<Self> {
        match name {
            "on" => Some(Self::DOUBLE),
            _ => Self::ALL.into_iter().find(|mode| mode.name() == name),
        }
    }

    /// What is run of this mode where `limits` are the machine's and the display's.
    pub fn resolve(self, limits: Limits) -> Resolved {
        match self {
            Self::Off => Resolved::Off,
            Self::Times(asked) => {
                let machine = limits.machine.clamp(2, Self::MOST);
                let given = asked
                    .clamp(2, Self::MOST)
                    .min(machine)
                    .min(limits.display());
                Resolved::Times(given)
            }
            Self::Dynamic if limits.vendor_dynamic => Resolved::VendorDynamic,
            // One generated frame is all there is to choose from.
            Self::Dynamic if limits.machine <= 2 => Resolved::Times(2),
            // Direct3D 12 has NVIDIA's own dynamic mode or, on an older driver, none.
            Self::Dynamic if limits.direct3d => {
                Resolved::Times(limits.machine.min(Self::MOST).min(limits.display()))
            }
            Self::Dynamic => Resolved::EngineDynamic {
                most: limits.machine.min(Self::MOST).min(limits.display()),
            },
        }
    }
}

/// What bounds the multiplier.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Limits {
    /// The most frames shown for each drawn the machine makes: 2 on an RTX 40 card and with
    /// FSR 3, up to 6 on an RTX 50.
    pub machine: u8,
    /// NVIDIA's Dynamic Multi Frame Generation runs here: Direct3D 12, an RTX 50 card and
    /// driver 595.41 or newer.
    pub vendor_dynamic: bool,
    pub direct3d: bool,
    /// Each frame waits for the display.
    pub vsync: bool,
    /// The display's refresh rate in hertz, where it is known.
    pub refresh: Option<f32>,
}

impl Limits {
    /// The most a display takes: with V-Sync, frames made faster than a slow display shows them
    /// queue up and add latency. NVIDIA's guide puts the most at 4 at 60 Hz and 5 at 75 Hz.
    fn display(self) -> u8 {
        match self.refresh {
            Some(refresh) if self.vsync && refresh <= 62.0 => 4,
            Some(refresh) if self.vsync && refresh <= 77.0 => 5,
            _ => FrameGenerationMode::MOST,
        }
    }
}

/// What is run of a [`FrameGenerationMode`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resolved {
    Off,
    Times(u8),
    /// NVIDIA's own dynamic mode.
    VendorDynamic,
    /// The engine's [`MultiplierController`], up to `most`.
    EngineDynamic {
        most: u8,
    },
}

/// Picks the multiplier that reaches a target frame rate from how long the drawn frames take:
/// the engine's own, for Vulkan, where NVIDIA has no dynamic mode.
///
/// It goes up as soon as the target is missed, since that is what a player sees, and down only
/// after the lower multiplier would have done, with room to spare, for a while: each change is
/// visible, and a frame time on the edge between two would otherwise flip between them.
#[derive(Debug, Clone, Copy, Default)]
pub struct MultiplierController {
    /// The smoothed time between drawn frames, in seconds.
    drawn: Option<f64>,
    current: u8,
    /// Frames in a row a lower multiplier would have done for.
    easy: u32,
}

impl MultiplierController {
    const SMOOTHING: f64 = 0.125;
    /// How far past the target a lower multiplier has to reach before it is taken.
    const ROOM: f64 = 1.05;
    /// How far under the target counts as missing it: a frame's own noise does not.
    const SLACK: f64 = 0.98;
    /// How many frames in a row it has to.
    const PATIENCE: u32 = 30;
    /// A gap longer than this is not a frame's.
    const LONGEST: Duration = Duration::from_millis(250);

    /// The multiplier for the next frame, 2 to `most`, the last drawn frame having taken
    /// `drawn`.
    pub fn step(&mut self, drawn: Duration, target: f32, most: u8) -> u8 {
        let most = most.clamp(2, FrameGenerationMode::MOST);
        self.current = self.current.clamp(2, most);
        if drawn.is_zero() || drawn > Self::LONGEST || target <= 0.0 {
            return self.current;
        }
        let seconds = drawn.as_secs_f64();
        let smoothed = match self.drawn {
            Some(smoothed) => smoothed + (seconds - smoothed) * Self::SMOOTHING,
            None => seconds,
        };
        self.drawn = Some(smoothed);
        // How many frames must be shown for each drawn to reach the target.
        let needed = f64::from(target) * smoothed;
        let least = |needed: f64| (needed.ceil() as u8).clamp(2, most);
        let up = least(needed * Self::SLACK);
        if up > self.current {
            self.current = up;
            self.easy = 0;
            return self.current;
        }
        if least(needed * Self::ROOM) < self.current {
            self.easy += 1;
            if self.easy >= Self::PATIENCE {
                self.current -= 1;
                self.easy = 0;
            }
        } else {
            self.easy = 0;
        }
        self.current
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RTX_40: Limits = Limits {
        machine: 2,
        vendor_dynamic: false,
        direct3d: false,
        vsync: false,
        refresh: Some(144.0),
    };
    const RTX_50: Limits = Limits {
        machine: 6,
        ..RTX_40
    };

    #[test]
    fn modes_round_trip_through_their_names_and_numbers() {
        for mode in FrameGenerationMode::ALL {
            assert_eq!(FrameGenerationMode::named(mode.name()), Some(mode));
            assert_eq!(
                FrameGenerationMode::from_index(mode.index() as f32),
                Some(mode)
            );
        }
        // What a game written before there were multipliers writes and reads.
        assert_eq!(
            FrameGenerationMode::from_index(1.0),
            Some(FrameGenerationMode::DOUBLE)
        );
        assert_eq!(FrameGenerationMode::DOUBLE.index(), 1);
        assert_eq!(FrameGenerationMode::from_index(8.0), None);
        assert_eq!(FrameGenerationMode::from_index(-1.0), None);
        assert_eq!(FrameGenerationMode::from_index(2.5), None);
    }

    #[test]
    fn a_mode_the_machine_cannot_do_gives_the_most_it_can() {
        for asked in 2..=6 {
            let mode = FrameGenerationMode::Times(asked);
            assert_eq!(mode.resolve(RTX_40), Resolved::Times(2));
            assert_eq!(mode.resolve(RTX_50), Resolved::Times(asked));
        }
        assert_eq!(FrameGenerationMode::Off.resolve(RTX_50), Resolved::Off);
    }

    #[test]
    fn a_slow_display_with_vsync_caps_the_multiplier_as_nvidias_table_does() {
        let at = |refresh: f32, vsync: bool| {
            FrameGenerationMode::Times(6).resolve(Limits {
                vsync,
                refresh: Some(refresh),
                ..RTX_50
            })
        };
        assert_eq!(at(60.0, true), Resolved::Times(4));
        assert_eq!(at(59.94, true), Resolved::Times(4));
        assert_eq!(at(75.0, true), Resolved::Times(5));
        assert_eq!(at(120.0, true), Resolved::Times(6));
        assert_eq!(at(60.0, false), Resolved::Times(6), "without V-Sync no cap");
    }

    #[test]
    fn dynamic_is_nvidias_where_it_runs_and_the_engines_on_vulkan() {
        let dynamic = FrameGenerationMode::Dynamic;
        let nvidia = Limits {
            vendor_dynamic: true,
            direct3d: true,
            ..RTX_50
        };
        assert_eq!(dynamic.resolve(nvidia), Resolved::VendorDynamic);
        let old_driver = Limits {
            vendor_dynamic: false,
            ..nvidia
        };
        assert_eq!(dynamic.resolve(old_driver), Resolved::Times(6));
        assert_eq!(dynamic.resolve(RTX_50), Resolved::EngineDynamic { most: 6 });
        assert_eq!(dynamic.resolve(RTX_40), Resolved::Times(2));
    }

    fn ms(ms: f64) -> Duration {
        Duration::from_secs_f64(ms / 1000.0)
    }

    /// Scripted frame times against the multiplier worked out by hand: the least whole number
    /// of frames that reaches the target.
    #[test]
    fn the_controller_settles_on_the_least_multiplier_that_reaches_the_target() {
        for (frame_ms, target, wanted) in [
            (10.0, 144.0, 2), // 100 fps drawn: 1.44 -> 2
            (16.0, 144.0, 3), // 62.5: 2.30 -> 3
            (25.0, 144.0, 4), // 40: 3.60 -> 4
            (33.0, 144.0, 5), // 30.3: 4.75 -> 5
            (50.0, 240.0, 6), // 20: 12 -> the most there is
        ] {
            let mut controller = MultiplierController::default();
            let mut given = 0;
            for _ in 0..400 {
                given = controller.step(ms(frame_ms), target, 6);
            }
            assert_eq!(given, wanted, "{frame_ms} ms towards {target}");
        }
    }

    #[test]
    fn the_controller_rises_at_once_and_falls_after_a_while() {
        let mut controller = MultiplierController::default();
        for _ in 0..100 {
            assert_eq!(controller.step(ms(10.0), 144.0, 6), 2);
        }
        let mut rose = 0;
        while controller.step(ms(30.0), 144.0, 6) < 3 {
            rose += 1;
        }
        assert!(rose <= 5, "rose after {rose} frames");
        for _ in 0..100 {
            controller.step(ms(30.0), 144.0, 6);
        }
        assert_eq!(controller.step(ms(30.0), 144.0, 6), 5);
        let mut held = 0;
        while controller.step(ms(10.0), 144.0, 6) == 5 {
            held += 1;
        }
        assert!(held >= 30, "fell after {held} frames");
    }

    #[test]
    fn a_frame_time_on_an_edge_does_not_flip_the_multiplier() {
        let mut controller = MultiplierController::default();
        // 144 fps from 20.8 ms frames is 2.995: noise around it crosses 3 both ways.
        for _ in 0..100 {
            controller.step(ms(20.8), 144.0, 6);
        }
        let settled = controller.step(ms(20.8), 144.0, 6);
        let changes = (0..600)
            .map(|frame| {
                controller.step(ms(20.8 + if frame % 2 == 0 { 0.4 } else { -0.4 }), 144.0, 6)
            })
            .filter(|given| *given != settled)
            .count();
        assert_eq!(changes, 0);
        // A hitch is not a frame time.
        assert_eq!(controller.step(ms(900.0), 144.0, 6), settled);
    }
}

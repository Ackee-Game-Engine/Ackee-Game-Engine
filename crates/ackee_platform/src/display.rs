//! Window modes, the monitors a window can be on and the display modes each one offers (ABI
//! 1.20): what a game's display options are made of.
//!
//! The runner owns the window and the event loop, so it is the one that reads the monitors and
//! changes the mode. It keeps a [`DisplayInfo`] in the world for gameplay to read, and picks up
//! a [`PendingWindowMode`] at the end of the frame, as it does a requested size. A run without
//! a window (headless, a server, the editor's viewport) has neither, and gameplay is told so.
//!
//! What is here is plain data and the choices made from it -- which display mode is closest to
//! what was asked for, where a window sits on its monitor -- so that all of it is tested
//! without a window.

/// How the window covers the screen. `[window] mode` in `ackee.toml`, and what gameplay asks
/// for with `set_window_mode`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum WindowMode {
    /// A window with a title bar and borders, that can be moved and resized.
    #[default]
    Windowed,
    /// A window with no title bar or borders, at a size, centred on its monitor.
    BorderlessWindow,
    /// A borderless window covering its monitor at the desktop's own display mode: changing to
    /// it and away is instant, and other windows can be shown over it.
    BorderlessFullscreen,
    /// The monitor switched to a display mode of the game's choosing, with the window covering
    /// it. Where the platform refuses the mode, the window is borderless fullscreen instead.
    ExclusiveFullscreen,
}

/// How many frames a window shows for each one drawn (`[window] frame_generation`,
/// `--frame-generation`): more than two with DLSS Multi Frame Generation on a card that can,
/// and the most it can on any other.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum FrameGeneration {
    /// Only the frames drawn.
    #[default]
    Off,
    /// This many for each drawn, 2 to 6.
    Times(u8),
    /// As many as hold the display's refresh rate.
    Dynamic,
}

impl FrameGeneration {
    /// The name `[window] frame_generation` and `--frame-generation-mode` take.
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

    /// The setting [`FrameGeneration::name`] calls `name`; `on` is `2x`.
    pub fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "off" => Self::Off,
            "on" | "2x" => Self::Times(2),
            "3x" => Self::Times(3),
            "4x" => Self::Times(4),
            "5x" => Self::Times(5),
            "6x" => Self::Times(6),
            "dynamic" => Self::Dynamic,
            _ => return None,
        })
    }
}

/// What a window asks of the GPU driver's low latency mode (`[window] low_latency`,
/// `--low-latency`): NVIDIA Reflex where the machine has it, and nothing where it has not.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum LowLatency {
    /// The driver does not pace frames.
    #[default]
    Off,
    /// The driver starts each frame just in time for the GPU.
    On,
    /// As `On`, with the GPU's clocks kept up while it waits for the CPU.
    Boost,
}

impl LowLatency {
    /// Every setting, in the order the ABI numbers them (`ACKEE_LOW_LATENCY_*`).
    pub const ALL: [Self; 3] = [Self::Off, Self::On, Self::Boost];

    /// The setting's number: 0 off, 1 on, 2 on with boost.
    pub fn index(self) -> u32 {
        match self {
            Self::Off => 0,
            Self::On => 1,
            Self::Boost => 2,
        }
    }

    /// The name `[window] low_latency` and `--low-latency` take.
    pub fn name(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::On => "on",
            Self::Boost => "boost",
        }
    }

    /// The setting [`LowLatency::name`] calls `name`.
    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|setting| setting.name() == name)
    }
}

impl WindowMode {
    /// Every mode, in the order the ABI numbers them (`ACKEE_WINDOW_*`).
    pub const ALL: [Self; 4] = [
        Self::Windowed,
        Self::BorderlessWindow,
        Self::BorderlessFullscreen,
        Self::ExclusiveFullscreen,
    ];

    /// The mode's number in the ABI: 0 windowed, 1 borderless window, 2 borderless fullscreen,
    /// 3 exclusive fullscreen.
    pub fn index(self) -> u32 {
        match self {
            Self::Windowed => 0,
            Self::BorderlessWindow => 1,
            Self::BorderlessFullscreen => 2,
            Self::ExclusiveFullscreen => 3,
        }
    }

    pub fn from_index(index: u32) -> Option<Self> {
        Self::ALL.get(index as usize).copied()
    }

    /// The name `[window] mode` and `--window-mode` take.
    pub fn name(self) -> &'static str {
        match self {
            Self::Windowed => "windowed",
            Self::BorderlessWindow => "borderless_window",
            Self::BorderlessFullscreen => "borderless_fullscreen",
            Self::ExclusiveFullscreen => "fullscreen",
        }
    }

    /// A mode by its name; `exclusive_fullscreen` is `fullscreen` too.
    pub fn parse(text: &str) -> Option<Self> {
        match text.trim() {
            "exclusive_fullscreen" => Some(Self::ExclusiveFullscreen),
            text => Self::ALL.into_iter().find(|mode| mode.name() == text),
        }
    }

    /// Whether the window covers its whole monitor.
    pub fn fullscreen(self) -> bool {
        matches!(self, Self::BorderlessFullscreen | Self::ExclusiveFullscreen)
    }

    /// The mode Alt+Enter changes to: a fullscreen window goes back to a window, and a window
    /// goes to the fullscreen mode it was last in (`last_fullscreen`, borderless fullscreen
    /// where it has never been in one).
    pub fn toggled(self, last_fullscreen: Option<Self>) -> Self {
        if self.fullscreen() {
            Self::Windowed
        } else {
            last_fullscreen
                .filter(|mode| mode.fullscreen())
                .unwrap_or(Self::BorderlessFullscreen)
        }
    }
}

/// One of a monitor's display modes: its size in pixels and how often it refreshes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct DisplayMode {
    pub width: u32,
    pub height: u32,
    /// Refreshes a second, times a thousand: 59,940 is 59.94 Hz.
    pub refresh_millihertz: u32,
}

impl DisplayMode {
    pub fn new(width: u32, height: u32, refresh_millihertz: u32) -> Self {
        Self {
            width,
            height,
            refresh_millihertz,
        }
    }

    /// The refresh rate in hertz.
    pub fn refresh_hz(&self) -> f32 {
        self.refresh_millihertz as f32 / 1000.0
    }
}

/// A monitor, as the runner last read it.
#[derive(Debug, Clone, PartialEq)]
pub struct MonitorInfo {
    /// The name the platform gives it: the monitor's own (`DELL U2720Q`) where the platform can
    /// say, and otherwise the display's (`\\.\DISPLAY2` on Windows).
    pub name: String,
    /// Its top-left corner on the desktop, in physical pixels.
    pub position: (i32, i32),
    /// Its size in physical pixels: the desktop's display mode.
    pub size: (u32, u32),
    /// The desktop's refresh rate in millihertz, 0 where the platform does not say.
    pub refresh_millihertz: u32,
    /// Physical pixels to a logical one.
    pub scale_factor: f64,
    /// Whether it is the primary monitor.
    pub primary: bool,
    /// What exclusive fullscreen can switch it to: [`sorted_modes`]' order, each size and
    /// refresh once.
    pub modes: Vec<DisplayMode>,
}

/// What the window is doing, as the runner last saw it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WindowState {
    /// The mode in force: what was last asked for, or what it fell back to.
    pub mode: WindowMode,
    /// Which of [`DisplayInfo::monitors`] the window is on (its centre), where it is on one.
    pub monitor: Option<usize>,
    /// The window's inside, in physical pixels.
    pub size: (u32, u32),
    /// The refresh rate of the display mode in force on its monitor, in millihertz; 0 where it
    /// is not known.
    pub refresh_millihertz: u32,
}

/// The monitors and the window, kept in the world by the runner of a windowed game. A run
/// without a window has none, which is how gameplay is told there is nothing to change.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DisplayInfo {
    pub monitors: Vec<MonitorInfo>,
    pub window: WindowState,
}

/// What gameplay asks the window to become (ABI 1.20). Everything left out keeps what the
/// mode would otherwise take.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WindowModeRequest {
    pub mode: WindowMode,
    /// A place in [`DisplayInfo::monitors`]; `None` is the monitor the window is on.
    pub monitor: Option<usize>,
    /// In physical pixels. Windowed and borderless window: the window's inside (`None` keeps
    /// its size). Exclusive fullscreen: the display mode's (`None` is the desktop's). Borderless
    /// fullscreen takes its monitor's whatever this says.
    pub size: Option<(u32, u32)>,
    /// Exclusive fullscreen only: the display mode's refresh in millihertz. `None` is the
    /// desktop's where the size has it, and otherwise the fastest the size has.
    pub refresh_millihertz: Option<u32>,
}

impl WindowModeRequest {
    pub fn new(mode: WindowMode) -> Self {
        Self {
            mode,
            monitor: None,
            size: None,
            refresh_millihertz: None,
        }
    }
}

/// A window mode gameplay asked for, picked up by the runner at the end of the frame (ABI
/// 1.20). Like `PendingResolution` it is a resource of its own rather than a request in a
/// queue, so a frame that asks twice gets the last.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct PendingWindowMode(pub Option<WindowModeRequest>);

/// A monitor's display modes as a list to offer: each size and refresh once, smallest first,
/// and each size's refresh rates slowest first. Platforms list a mode once per colour depth
/// and scaling, which a player choosing a resolution has no use for.
pub fn sorted_modes(modes: impl IntoIterator<Item = DisplayMode>) -> Vec<DisplayMode> {
    let mut modes: Vec<DisplayMode> = modes
        .into_iter()
        .filter(|mode| mode.width > 0 && mode.height > 0)
        .collect();
    modes.sort_unstable();
    modes.dedup();
    modes
}

/// The display mode of `modes` closest to the size and refresh asked for: the size nearest in
/// pixels (an exact one where there is one), then of that size's modes the refresh nearest the
/// one asked for, or with none asked for the fastest. `None` only for an empty list.
pub fn closest_mode(
    modes: &[DisplayMode],
    size: (u32, u32),
    refresh_millihertz: Option<u32>,
) -> Option<DisplayMode> {
    let distance = |a: u32, b: u32| u64::from(a.abs_diff(b));
    let size = modes
        .iter()
        .min_by_key(|mode| {
            // Ties, between a size as much too wide as another is too tall, go to the larger.
            let off = distance(mode.width, size.0) + distance(mode.height, size.1);
            (
                off,
                std::cmp::Reverse(u64::from(mode.width) * u64::from(mode.height)),
            )
        })
        .map(|mode| (mode.width, mode.height))?;
    modes
        .iter()
        .filter(|mode| (mode.width, mode.height) == size)
        .min_by_key(|mode| match refresh_millihertz {
            // Ties go to the faster.
            Some(wanted) => (
                distance(mode.refresh_millihertz, wanted),
                std::cmp::Reverse(mode.refresh_millihertz),
            ),
            None => (0, std::cmp::Reverse(mode.refresh_millihertz)),
        })
        .copied()
}

/// A window's size that fits on a monitor of `monitor` pixels: the size asked for, no larger
/// than the monitor either way.
pub fn fit_on_monitor(size: (u32, u32), monitor: (u32, u32)) -> (u32, u32) {
    (
        size.0.clamp(1, monitor.0.max(1)),
        size.1.clamp(1, monitor.1.max(1)),
    )
}

/// Where a window of `size` goes to sit in the middle of a monitor at `position` of `monitor`
/// pixels: its top-left corner, in desktop pixels.
pub fn centred_on(position: (i32, i32), monitor: (u32, u32), size: (u32, u32)) -> (i32, i32) {
    let half = |space: u32, length: u32| (i64::from(space) - i64::from(length)).max(0) / 2;
    (
        (i64::from(position.0) + half(monitor.0, size.0)) as i32,
        (i64::from(position.1) + half(monitor.1, size.1)) as i32,
    )
}

/// Which of `monitors` a window whose middle is at `point` (desktop pixels) is on: the one that
/// holds the point, or the nearest where it is off every monitor.
pub fn monitor_at(monitors: &[MonitorInfo], point: (i32, i32)) -> Option<usize> {
    let distance = |monitor: &MonitorInfo| {
        let (x, y) = (i64::from(point.0), i64::from(point.1));
        let (left, top) = (i64::from(monitor.position.0), i64::from(monitor.position.1));
        let (right, bottom) = (
            left + i64::from(monitor.size.0),
            top + i64::from(monitor.size.1),
        );
        let dx = (left - x).max(0).max(x - right + 1);
        let dy = (top - y).max(0).max(y - bottom + 1);
        dx * dx + dy * dy
    };
    monitors
        .iter()
        .enumerate()
        .min_by_key(|(_, monitor)| distance(monitor))
        .map(|(index, _)| index)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mode(width: u32, height: u32, hz: u32) -> DisplayMode {
        DisplayMode::new(width, height, hz * 1000)
    }

    /// The names `ackee.toml` and the command line take, and the ABI's numbers, both ways.
    #[test]
    fn the_modes_have_names_and_numbers() {
        for (index, mode) in WindowMode::ALL.into_iter().enumerate() {
            assert_eq!(mode.index(), index as u32);
            assert_eq!(WindowMode::from_index(index as u32), Some(mode));
            assert_eq!(WindowMode::parse(mode.name()), Some(mode));
        }
        assert_eq!(WindowMode::from_index(4), None);
        assert_eq!(
            WindowMode::parse("exclusive_fullscreen"),
            Some(WindowMode::ExclusiveFullscreen)
        );
        assert_eq!(
            WindowMode::parse(" borderless_fullscreen "),
            Some(WindowMode::BorderlessFullscreen)
        );
        assert_eq!(WindowMode::parse("borderless"), None);
        assert_eq!(WindowMode::default(), WindowMode::Windowed);
        assert!(!WindowMode::BorderlessWindow.fullscreen());
        assert!(WindowMode::BorderlessFullscreen.fullscreen());
    }

    /// Alt+Enter: out of fullscreen to a window, and back into the fullscreen mode it left.
    #[test]
    fn alt_enter_goes_between_a_window_and_the_last_fullscreen_mode() {
        use WindowMode::*;
        assert_eq!(ExclusiveFullscreen.toggled(None), Windowed);
        assert_eq!(BorderlessFullscreen.toggled(None), Windowed);
        assert_eq!(Windowed.toggled(None), BorderlessFullscreen);
        assert_eq!(
            Windowed.toggled(Some(ExclusiveFullscreen)),
            ExclusiveFullscreen
        );
        assert_eq!(
            BorderlessWindow.toggled(Some(ExclusiveFullscreen)),
            ExclusiveFullscreen
        );
        // A window mode is never a fullscreen one to go back to.
        assert_eq!(Windowed.toggled(Some(Windowed)), BorderlessFullscreen);
    }

    /// Each size and refresh once (a platform lists one per colour depth), smallest first.
    #[test]
    fn modes_are_listed_once_each_in_order() {
        let listed = sorted_modes([
            mode(2560, 1440, 144),
            mode(1920, 1080, 60),
            mode(2560, 1440, 60),
            mode(1920, 1080, 60),
            mode(1280, 720, 60),
            mode(2560, 1440, 144),
            mode(0, 0, 60),
        ]);
        assert_eq!(
            listed,
            [
                mode(1280, 720, 60),
                mode(1920, 1080, 60),
                mode(2560, 1440, 60),
                mode(2560, 1440, 144),
            ]
        );
    }

    #[test]
    fn the_closest_mode_is_the_size_first_then_the_refresh() {
        let modes = sorted_modes([
            mode(1280, 720, 60),
            mode(1920, 1080, 60),
            mode(1920, 1080, 120),
            mode(1920, 1080, 144),
            DisplayMode::new(1920, 1080, 59_940),
            mode(2560, 1440, 60),
            mode(2560, 1440, 165),
        ]);
        // Exact: the refresh asked for, or the fastest with none asked for.
        assert_eq!(
            closest_mode(&modes, (1920, 1080), Some(120_000)),
            Some(mode(1920, 1080, 120))
        );
        assert_eq!(
            closest_mode(&modes, (1920, 1080), None),
            Some(mode(1920, 1080, 144))
        );
        // A refresh the size has not got: the nearest it has. 59.94 is nearer 60 than 60 is to
        // 59.94 only by name; 60 asked for is 60.
        assert_eq!(
            closest_mode(&modes, (1920, 1080), Some(60_000)),
            Some(mode(1920, 1080, 60))
        );
        assert_eq!(
            closest_mode(&modes, (1920, 1080), Some(59_900)),
            Some(DisplayMode::new(1920, 1080, 59_940))
        );
        assert_eq!(
            closest_mode(&modes, (2560, 1440), Some(144_000)),
            Some(mode(2560, 1440, 165))
        );
        // A size the monitor has not got: the nearest it has, then the refresh.
        assert_eq!(
            closest_mode(&modes, (1600, 900), Some(60_000)),
            // 1280x720 and 1920x1080 are both 500 pixels off: the larger.
            Some(mode(1920, 1080, 60))
        );
        assert_eq!(
            closest_mode(&modes, (3840, 2160), None),
            Some(mode(2560, 1440, 165))
        );
        assert_eq!(
            closest_mode(&modes, (640, 480), Some(75_000)),
            Some(mode(1280, 720, 60))
        );
        assert_eq!(closest_mode(&[], (1920, 1080), None), None);
    }

    #[test]
    fn a_window_fits_on_its_monitor_and_sits_in_the_middle() {
        assert_eq!(fit_on_monitor((1600, 900), (2560, 1440)), (1600, 900));
        assert_eq!(fit_on_monitor((2560, 1440), (1920, 1080)), (1920, 1080));
        assert_eq!(fit_on_monitor((0, 0), (1920, 1080)), (1, 1));
        assert_eq!(centred_on((0, 0), (1920, 1080), (1280, 720)), (320, 180));
        // A second monitor to the left of the first, a little higher.
        assert_eq!(
            centred_on((-2560, -200), (2560, 1440), (1920, 1080)),
            (-2240, -20)
        );
        // Larger than the monitor: at its corner.
        assert_eq!(centred_on((100, 50), (1280, 720), (1920, 1080)), (100, 50));
    }

    #[test]
    fn the_monitor_under_a_window_is_the_one_holding_its_middle() {
        let monitor = |x: i32, y: i32, width: u32, height: u32| MonitorInfo {
            name: String::new(),
            position: (x, y),
            size: (width, height),
            refresh_millihertz: 60_000,
            scale_factor: 1.0,
            primary: x == 0,
            modes: Vec::new(),
        };
        let monitors = [monitor(0, 0, 2560, 1440), monitor(2560, 0, 1920, 1080)];
        assert_eq!(monitor_at(&monitors, (1280, 720)), Some(0));
        assert_eq!(monitor_at(&monitors, (2559, 10)), Some(0));
        assert_eq!(monitor_at(&monitors, (2560, 10)), Some(1));
        assert_eq!(monitor_at(&monitors, (3000, 1300)), Some(1), "below it");
        assert_eq!(monitor_at(&monitors, (-50, 100)), Some(0), "left of both");
        assert_eq!(monitor_at(&[], (0, 0)), None);
    }
}

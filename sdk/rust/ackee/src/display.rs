//! The window's mode and the monitors (ABI 1.20): what a game's display options are made of.
//!
//! [`Context::window_mode`] says how the window covers the screen now, [`Context::monitors`]
//! lists the monitors it can be on and [`Context::display_modes`] what exclusive fullscreen can
//! switch each one to. [`Context::set_window_mode`] and [`Context::set_fullscreen_mode`] ask for
//! a change, which reaches the window at the end of the frame, like
//! [`Context::set_resolution`].
//!
//! Only the windowed player has a window. In a headless run, a server or the editor's viewport
//! (and on an engine older than 1.20) there is nothing to read or change: the reads answer
//! `None` or an empty list and the requests `false`.

use ackee_script_api::*;

use crate::Context;

/// How the window covers the screen.
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum WindowMode {
    /// A window with a title bar and borders, that can be moved and resized.
    #[default]
    Windowed = ACKEE_WINDOW_WINDOWED,
    /// A window with no title bar or borders, at a size, centred on its monitor.
    BorderlessWindow = ACKEE_WINDOW_BORDERLESS,
    /// A borderless window covering its monitor at the desktop's own display mode: changing to
    /// it and away is instant, and other windows can be shown over it.
    BorderlessFullscreen = ACKEE_WINDOW_BORDERLESS_FULLSCREEN,
    /// The monitor switched to a display mode of the game's, the window covering it. Where the
    /// platform refuses the mode, the window is borderless fullscreen instead.
    Fullscreen = ACKEE_WINDOW_FULLSCREEN,
}

impl WindowMode {
    /// Every mode, in the ABI's order.
    pub const ALL: [WindowMode; 4] = [
        WindowMode::Windowed,
        WindowMode::BorderlessWindow,
        WindowMode::BorderlessFullscreen,
        WindowMode::Fullscreen,
    ];

    pub fn from_raw(raw: u32) -> Option<Self> {
        Self::ALL.into_iter().find(|mode| *mode as u32 == raw)
    }

    /// Whether the window covers its whole monitor.
    pub fn is_fullscreen(self) -> bool {
        matches!(self, Self::BorderlessFullscreen | Self::Fullscreen)
    }
}

/// One of a monitor's display modes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct DisplayMode {
    pub width: u32,
    pub height: u32,
    /// Refreshes a second, times a thousand: 59,940 is 59.94 Hz.
    pub refresh_millihertz: u32,
}

impl DisplayMode {
    pub const fn new(width: u32, height: u32, refresh_millihertz: u32) -> Self {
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

/// A monitor the window can be on.
#[derive(Debug, Clone, PartialEq)]
pub struct Monitor {
    /// Its place in [`Context::monitors`], which is how the other calls name it.
    pub index: u32,
    /// The monitor's own name where the platform has it (`DELL U2720Q`), and otherwise the
    /// display's (`\\.\DISPLAY2` on Windows).
    pub name: String,
    /// Its top-left corner on the desktop, in physical pixels.
    pub position: (i32, i32),
    /// Its size in physical pixels: the desktop's display mode.
    pub size: (u32, u32),
    /// The desktop's refresh rate in millihertz; 0 where the platform does not say.
    pub refresh_millihertz: u32,
    /// Physical pixels to a logical one.
    pub scale_factor: f32,
    pub primary: bool,
    /// Whether the window is on it.
    pub has_window: bool,
}

/// How the window covers the screen now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WindowState {
    pub mode: WindowMode,
    /// The monitor it is on, as a place in [`Context::monitors`]; `None` where the platform
    /// cannot say.
    pub monitor: Option<u32>,
    /// The window's inside, in physical pixels.
    pub size: (u32, u32),
    /// The refresh rate of the display mode in force on its monitor, in millihertz; 0 where it
    /// is not known.
    pub refresh_millihertz: u32,
}

impl Context<'_> {
    /// Whether the host has the window mode and monitor calls.
    pub fn has_display_modes(&self) -> bool {
        self.api().abi_minor >= ACKEE_DISPLAY_MINOR
    }

    /// How the window covers the screen now. `None` without a window: a headless run, a
    /// server, the editor's viewport, or a host older than 1.20.
    pub fn window_mode(&self) -> Option<WindowState> {
        if !self.has_display_modes() {
            return None;
        }
        let mut out = AckeeWindowMode::default();
        // SAFETY: `out` is writable.
        if !unsafe { (self.api().window_mode_get)(self.raw.host, &mut out) } {
            return None;
        }
        Some(WindowState {
            mode: WindowMode::from_raw(out.mode)?,
            monitor: (out.monitor != ACKEE_MONITOR_CURRENT).then_some(out.monitor),
            size: (out.width, out.height),
            refresh_millihertz: out.refresh_millihertz,
        })
    }

    /// Asks for a window mode on a monitor (`None`: the one the window is on). The windowed
    /// modes take `size` in physical pixels (`None` keeps the window's), no larger than the
    /// monitor, and move into the middle of the monitor when it or the mode changes.
    /// Borderless fullscreen covers the monitor at the desktop's display mode. Exclusive
    /// fullscreen switches to the display mode nearest `size` (the desktop's with `None`) at
    /// the fastest refresh it has, or the desktop's at the desktop's size: use
    /// [`Context::set_fullscreen_mode`] to choose the refresh too.
    ///
    /// The change reaches the window at the end of the frame, so [`Context::window_mode`]
    /// still reads the old one this frame. `false` without a window, for a monitor that is not
    /// in [`Context::monitors`] or a size with a side of zero, and in a parallel tick.
    pub fn set_window_mode(
        &mut self,
        mode: WindowMode,
        monitor: Option<u32>,
        size: Option<(u32, u32)>,
    ) -> bool {
        let (width, height) = size.unwrap_or((0, 0));
        if size.is_some() && (width == 0 || height == 0) {
            return false;
        }
        self.ask_window_mode(AckeeWindowMode {
            mode: mode as u32,
            monitor: monitor.unwrap_or(ACKEE_MONITOR_CURRENT),
            width,
            height,
            refresh_millihertz: 0,
        })
    }

    /// Asks for exclusive fullscreen at a display mode on a monitor (`None`: the one the
    /// window is on): one of [`Context::display_modes`], or the nearest the monitor has to it.
    /// Where the platform refuses it, the window is borderless fullscreen instead, which
    /// [`Context::window_mode`] then says. Otherwise as [`Context::set_window_mode`].
    pub fn set_fullscreen_mode(&mut self, monitor: Option<u32>, mode: DisplayMode) -> bool {
        if mode.width == 0 || mode.height == 0 {
            return false;
        }
        self.ask_window_mode(AckeeWindowMode {
            mode: ACKEE_WINDOW_FULLSCREEN,
            monitor: monitor.unwrap_or(ACKEE_MONITOR_CURRENT),
            width: mode.width,
            height: mode.height,
            refresh_millihertz: mode.refresh_millihertz,
        })
    }

    fn ask_window_mode(&mut self, mode: AckeeWindowMode) -> bool {
        if !self.has_display_modes() {
            return false;
        }
        // SAFETY: `mode` is readable.
        unsafe { (self.api().window_mode_set)(self.raw.host, &mode) }
    }

    /// The monitors the window can be on, in the platform's order. Empty without a window.
    pub fn monitors(&self) -> Vec<Monitor> {
        if !self.has_display_modes() {
            return Vec::new();
        }
        // SAFETY: no pointers.
        let count = unsafe { (self.api().monitor_count)(self.raw.host) };
        (0..count)
            .filter_map(|index| {
                let mut out = AckeeMonitor::default();
                let mut length = 0usize;
                // SAFETY: `out` and `length` are writable; a null name asks for its length.
                let found = unsafe {
                    (self.api().monitor_get)(
                        self.raw.host,
                        index,
                        &mut out,
                        std::ptr::null_mut(),
                        0,
                        &mut length,
                    )
                };
                if !found {
                    return None;
                }
                let mut name = vec![0u8; length];
                // SAFETY: `name` holds `length` bytes.
                unsafe {
                    (self.api().monitor_get)(
                        self.raw.host,
                        index,
                        std::ptr::null_mut(),
                        name.as_mut_ptr().cast(),
                        name.len(),
                        std::ptr::null_mut(),
                    )
                };
                Some(Monitor {
                    index,
                    name: String::from_utf8_lossy(&name).into_owned(),
                    position: (out.x, out.y),
                    size: (out.width, out.height),
                    refresh_millihertz: out.refresh_millihertz,
                    scale_factor: out.scale_factor,
                    primary: out.flags & ACKEE_MONITOR_PRIMARY != 0,
                    has_window: out.flags & ACKEE_MONITOR_HAS_WINDOW != 0,
                })
            })
            .collect()
    }

    /// The display modes exclusive fullscreen can switch a monitor to: each size and refresh
    /// once, smallest first, and each size's refresh rates slowest first. Empty for a monitor
    /// that is not there, and without a window.
    pub fn display_modes(&self, monitor: u32) -> Vec<DisplayMode> {
        if !self.has_display_modes() {
            return Vec::new();
        }
        // SAFETY: no pointers.
        let count = unsafe { (self.api().display_mode_count)(self.raw.host, monitor) };
        (0..count)
            .filter_map(|index| {
                let mut out = AckeeDisplayMode::default();
                // SAFETY: `out` is writable.
                unsafe { (self.api().display_mode_get)(self.raw.host, monitor, index, &mut out) }
                    .then_some(DisplayMode::new(
                        out.width,
                        out.height,
                        out.refresh_millihertz,
                    ))
            })
            .collect()
    }
}

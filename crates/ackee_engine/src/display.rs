//! The window's mode and the monitors it can be on (ABI 1.20), for the windowed runner.
//!
//! The runner owns the window, so this is where a [`PendingWindowMode`] from gameplay becomes a
//! window with or without borders, at a size, on a monitor, or covering one -- borderless at the
//! desktop's display mode, or exclusive at a display mode of the game's. What the monitors are
//! and what the window is doing are kept in the world as a [`DisplayInfo`], read again where
//! they may have changed: when the window opens, changes its scale,
//! comes back into focus (a monitor plugged in meanwhile) and changes its mode.
//!
//! Three things are the runner's own rather than gameplay's:
//! - **Alt+Enter** goes between a window and the fullscreen mode last used, as on most PC games.
//! - **Exclusive fullscreen is let go while another window has the focus** (Alt+Tab): the
//!   desktop's display mode comes back and the window is minimised, and the game's display mode
//!   returns with the focus. A switched display mode left behind a game in the background would
//!   change every other window's.
//! - **A display mode the driver refuses** is borderless fullscreen instead. winit asserts that a
//!   switch succeeds, so on Windows the mode is tested first (`display_windows.rs`).

use std::time::{Duration, Instant};

use ackee_ecs::World;
use ackee_platform::display::{
    self, DisplayInfo, DisplayMode, MonitorInfo, PendingWindowMode, WindowMode, WindowModeRequest,
    WindowState,
};
use winit::dpi::{LogicalSize, PhysicalPosition, PhysicalSize};
use winit::event_loop::ActiveEventLoop;
use winit::monitor::{MonitorHandle, VideoModeHandle};
use winit::window::{Fullscreen, Window, WindowAttributes};

/// How long after a change of mode the window's focus is taken as the change's own doing rather
/// than the player's: switching a display mode can take the focus away for a moment.
const SETTLE: Duration = Duration::from_millis(1500);

/// The window's mode and the monitors, as the runner keeps them.
#[derive(Debug, Default)]
pub(crate) struct Displays {
    /// The monitors as last read, in [`DisplayInfo::monitors`]' order.
    handles: Vec<MonitorHandle>,
    monitors: Vec<MonitorInfo>,
    /// The mode in force.
    mode: WindowMode,
    /// The exclusive fullscreen display mode in force.
    exclusive: Option<DisplayMode>,
    /// The last fullscreen mode asked for, which Alt+Enter goes back to.
    last_fullscreen: Option<WindowModeRequest>,
    /// The window's size when it was last a window, to be one again at.
    windowed_size: Option<PhysicalSize<u32>>,
    /// Exclusive fullscreen let go while another window has the focus, to take back with it.
    suspended: Option<WindowModeRequest>,
    /// When the mode last changed.
    changed: Option<Instant>,
    /// Whether gameplay has the mouse captured, so a window that changed is captured again.
    pub(crate) captured: bool,
    /// Whether an Alt key is held, for Alt+Enter.
    alt: bool,
}

/// What winit's monitor is, as gameplay reads it. `names` are the monitors' own names, where
/// the platform has them (see [`MonitorNames`]).
fn monitor_info(
    monitor: &MonitorHandle,
    primary: bool,
    names: &MonitorNames,
    index: usize,
) -> MonitorInfo {
    let name = own_name(monitor, names)
        .or_else(|| monitor.name())
        .unwrap_or_else(|| format!("Monitor {}", index + 1));
    let position = monitor.position();
    let size = monitor.size();
    MonitorInfo {
        name,
        position: (position.x, position.y),
        size: (size.width, size.height),
        refresh_millihertz: monitor.refresh_rate_millihertz().unwrap_or(0),
        scale_factor: monitor.scale_factor(),
        primary,
        modes: display::sorted_modes(monitor.video_modes().map(|mode| {
            let size = mode.size();
            DisplayMode::new(size.width, size.height, mode.refresh_rate_millihertz())
        })),
    }
}

/// The monitors' own names: by Windows' GDI device name (`\\.\DISPLAY2`), and on macOS by the
/// Core Graphics display id, since winit's name for a Mac monitor is its model number and two of
/// one model share it.
#[cfg(not(target_os = "macos"))]
type MonitorNames = std::collections::HashMap<String, String>;
#[cfg(target_os = "macos")]
type MonitorNames = std::collections::HashMap<u32, String>;

/// The monitors' own names, where the platform has them.
fn monitor_names() -> MonitorNames {
    #[cfg(windows)]
    {
        crate::display_windows::monitor_names()
    }
    #[cfg(target_os = "macos")]
    {
        crate::display_macos::monitor_names()
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        MonitorNames::new()
    }
}

/// `monitor`'s own name in `names`.
fn own_name(monitor: &MonitorHandle, names: &MonitorNames) -> Option<String> {
    #[cfg(target_os = "macos")]
    {
        use winit::platform::macos::MonitorHandleExtMacOS;
        names.get(&monitor.native_id()).cloned()
    }
    #[cfg(not(target_os = "macos"))]
    {
        monitor
            .name()
            .and_then(|device| names.get(&device).cloned())
    }
}

/// Whether the platform would switch `monitor` to `mode`. Only Windows is asked; elsewhere a
/// mode winit lists is taken as one it can switch to.
fn mode_accepted(monitor: &MonitorHandle, mode: &VideoModeHandle) -> bool {
    #[cfg(windows)]
    {
        let size = mode.size();
        monitor.name().is_some_and(|device| {
            crate::display_windows::display_mode_accepted(
                &device,
                size.width,
                size.height,
                mode.bit_depth(),
                mode.refresh_rate_millihertz(),
            )
        })
    }
    #[cfg(not(windows))]
    {
        let _ = (monitor, mode);
        true
    }
}

/// The video mode of `monitor` that is `wanted`, at the deepest colour it is listed at.
fn video_mode(monitor: &MonitorHandle, wanted: DisplayMode) -> Option<VideoModeHandle> {
    monitor
        .video_modes()
        .filter(|mode| {
            let size = mode.size();
            DisplayMode::new(size.width, size.height, mode.refresh_rate_millihertz()) == wanted
        })
        .max_by_key(VideoModeHandle::bit_depth)
}

/// The display mode exclusive fullscreen takes on `monitor` for a request: the size and refresh
/// asked for, or the nearest the monitor has; the desktop's where the request leaves them out.
fn exclusive_mode(
    monitor: &MonitorHandle,
    modes: &[DisplayMode],
    request: &WindowModeRequest,
) -> Option<DisplayMode> {
    let desktop = monitor.size();
    let size = request.size.unwrap_or((desktop.width, desktop.height));
    // The desktop's refresh where the size is the desktop's and none was asked for: what the
    // player sees on the desktop is what they get, rather than the fastest a cable might carry.
    let refresh = request.refresh_millihertz.or_else(|| {
        (size == (desktop.width, desktop.height))
            .then(|| monitor.refresh_rate_millihertz())
            .flatten()
    });
    display::closest_mode(modes, size, refresh)
}

impl Displays {
    /// Reads the monitors again, and keeps them.
    pub(crate) fn read_monitors(&mut self, event_loop: &ActiveEventLoop) {
        let primary = event_loop.primary_monitor();
        let names = monitor_names();
        self.handles = event_loop.available_monitors().collect();
        self.monitors = self
            .handles
            .iter()
            .enumerate()
            .map(|(index, monitor)| {
                monitor_info(monitor, primary.as_ref() == Some(monitor), &names, index)
            })
            .collect();
        ackee_core::log::debug!(
            monitors = ?self.monitors.iter().map(|monitor| &monitor.name).collect::<Vec<_>>(),
            "monitors"
        );
    }

    /// Which of the monitors the window is on.
    fn current(&self, window: &Window) -> Option<usize> {
        let monitor = window.current_monitor();
        if let Some(index) = monitor
            .as_ref()
            .and_then(|monitor| self.handles.iter().position(|handle| handle == monitor))
        {
            return Some(index);
        }
        // A monitor winit does not name: the one under the window's middle.
        let position = window.outer_position().ok()?;
        let size = window.outer_size();
        let middle = (
            position.x + (size.width / 2) as i32,
            position.y + (size.height / 2) as i32,
        );
        display::monitor_at(&self.monitors, middle)
    }

    /// Puts what the monitors are and what the window is doing in the world.
    pub(crate) fn publish(&self, window: &Window, world: &mut World) {
        let monitor = self.current(window);
        let size = window.inner_size();
        let refresh_millihertz = match self.exclusive {
            Some(mode) => mode.refresh_millihertz,
            None => monitor
                .and_then(|index| self.monitors.get(index))
                .map_or(0, |monitor| monitor.refresh_millihertz),
        };
        let info = DisplayInfo {
            monitors: self.monitors.clone(),
            window: WindowState {
                mode: self.mode,
                monitor,
                size: (size.width, size.height),
                refresh_millihertz,
            },
        };
        if world.resource::<DisplayInfo>() != Some(&info) {
            world.insert_resource(info);
        }
    }

    /// The window's attributes for the mode `[window] mode` asks for, on the monitor `[window]
    /// monitor` names. The windowed modes are the configured size (logical pixels) centred on
    /// that monitor where one is named; exclusive fullscreen starts at the desktop's display
    /// mode, which a game's options then change.
    pub(crate) fn attributes(
        &mut self,
        event_loop: &ActiveEventLoop,
        config: &ackee_platform::WindowConfig,
        attributes: WindowAttributes,
    ) -> WindowAttributes {
        self.read_monitors(event_loop);
        let named = config
            .monitor
            .and_then(|index| self.handles.get(index as usize).cloned());
        let monitor = named
            .clone()
            .or_else(|| event_loop.primary_monitor())
            .or_else(|| self.handles.first().cloned());
        let logical = LogicalSize::new(config.width, config.height);
        let mut request = WindowModeRequest::new(config.mode);
        request.monitor = config
            .monitor
            .map(|index| index as usize)
            .filter(|index| *index < self.handles.len());
        match config.mode {
            WindowMode::Windowed | WindowMode::BorderlessWindow => {
                let borderless = config.mode == WindowMode::BorderlessWindow;
                let mut attributes = attributes
                    .with_decorations(!borderless)
                    .with_resizable(config.resizable && !borderless);
                // Centred on the monitor named, or for a borderless window on the one it opens
                // on: a borderless window the platform cascades has nothing to drag it by.
                let place = if borderless {
                    monitor.as_ref()
                } else {
                    named.as_ref()
                };
                match place {
                    Some(monitor) => {
                        let size = logical.to_physical::<u32>(monitor.scale_factor());
                        let monitor_size = monitor.size();
                        let (width, height) = display::fit_on_monitor(
                            (size.width, size.height),
                            (monitor_size.width, monitor_size.height),
                        );
                        let corner = monitor.position();
                        let (x, y) = display::centred_on(
                            (corner.x, corner.y),
                            (monitor_size.width, monitor_size.height),
                            (width, height),
                        );
                        attributes = attributes
                            .with_inner_size(PhysicalSize::new(width, height))
                            .with_position(PhysicalPosition::new(x, y));
                    }
                    None => attributes = attributes.with_inner_size(logical),
                }
                self.mode = config.mode;
                attributes
            }
            WindowMode::BorderlessFullscreen => {
                self.mode = WindowMode::BorderlessFullscreen;
                self.last_fullscreen = Some(request);
                attributes
                    .with_inner_size(logical)
                    .with_fullscreen(Some(Fullscreen::Borderless(monitor)))
            }
            WindowMode::ExclusiveFullscreen => {
                let index = monitor
                    .as_ref()
                    .and_then(|monitor| self.handles.iter().position(|h| h == monitor));
                let chosen = monitor.as_ref().zip(index).and_then(|(handle, index)| {
                    let mode = exclusive_mode(handle, &self.monitors[index].modes, &request)?;
                    let video = video_mode(handle, mode).filter(|v| mode_accepted(handle, v))?;
                    Some((mode, video))
                });
                let attributes = attributes.with_inner_size(logical);
                match chosen {
                    Some((mode, video)) => {
                        self.mode = WindowMode::ExclusiveFullscreen;
                        self.exclusive = Some(mode);
                        self.last_fullscreen = Some(request);
                        attributes.with_fullscreen(Some(Fullscreen::Exclusive(video)))
                    }
                    None => {
                        ackee_core::log::warn!(
                            "exclusive fullscreen is not available on this monitor; the window \
                             is borderless fullscreen"
                        );
                        self.mode = WindowMode::BorderlessFullscreen;
                        attributes.with_fullscreen(Some(Fullscreen::Borderless(monitor)))
                    }
                }
            }
        }
    }

    /// Notes that the window was created, so the focus it takes is not a change of the
    /// player's.
    pub(crate) fn opened(&mut self, window: &Window) {
        self.changed = Some(Instant::now());
        if !self.mode.fullscreen() {
            self.windowed_size = Some(window.inner_size());
        }
    }

    /// Puts the window in the mode asked for. The monitors are read again first, so a request
    /// never acts on a monitor that has gone; a monitor that is not in the list is the one the
    /// window is on.
    pub(crate) fn apply(
        &mut self,
        event_loop: &ActiveEventLoop,
        window: &Window,
        config: &ackee_platform::WindowConfig,
        request: WindowModeRequest,
    ) {
        self.read_monitors(event_loop);
        let from = self.current(window);
        let index = request
            .monitor
            .filter(|index| *index < self.handles.len())
            .or(from);
        let monitor = index
            .and_then(|index| self.handles.get(index).cloned())
            .or_else(|| window.current_monitor())
            .or_else(|| window.primary_monitor());
        // A window's size is kept while it is a window, to be one again at.
        if !self.mode.fullscreen() && self.suspended.is_none() {
            self.windowed_size = Some(window.inner_size());
        }
        let was = self.mode;
        self.suspended = None;
        self.exclusive = None;
        self.changed = Some(Instant::now());
        match request.mode {
            WindowMode::Windowed | WindowMode::BorderlessWindow => {
                let decorated = request.mode == WindowMode::Windowed;
                window.set_fullscreen(None);
                window.set_decorations(decorated);
                window.set_resizable(decorated && config.resizable);
                let default = || {
                    let scale = monitor.as_ref().map_or(1.0, MonitorHandle::scale_factor);
                    LogicalSize::new(config.width, config.height).to_physical::<u32>(scale)
                };
                let size = request
                    .size
                    .map(|(width, height)| PhysicalSize::new(width, height))
                    .or(self.windowed_size)
                    .unwrap_or_else(default);
                let size = match &monitor {
                    Some(monitor) => {
                        let room = monitor.size();
                        let (width, height) = display::fit_on_monitor(
                            (size.width, size.height),
                            (room.width, room.height),
                        );
                        PhysicalSize::new(width, height)
                    }
                    None => size,
                };
                let _ = window.request_inner_size(size);
                // Into the middle of its monitor when it changes monitor or mode; a window
                // resized where it is stays where it is.
                if let Some(monitor) = monitor
                    .as_ref()
                    .filter(|_| index != from || was != request.mode)
                {
                    // The frame of a decorated window, as it stands now; none while it was
                    // fullscreen, which only puts the title bar a little lower than the middle.
                    let inner = window.inner_size();
                    let outer = window.outer_size();
                    let frame = (
                        outer.width.saturating_sub(inner.width),
                        outer.height.saturating_sub(inner.height),
                    );
                    let corner = monitor.position();
                    let room = monitor.size();
                    let (x, y) = display::centred_on(
                        (corner.x, corner.y),
                        (room.width, room.height),
                        (size.width + frame.0, size.height + frame.1),
                    );
                    window.set_outer_position(PhysicalPosition::new(x, y));
                }
                self.mode = request.mode;
            }
            WindowMode::BorderlessFullscreen => {
                window.set_fullscreen(Some(Fullscreen::Borderless(monitor)));
                self.mode = WindowMode::BorderlessFullscreen;
                self.last_fullscreen = Some(request);
            }
            WindowMode::ExclusiveFullscreen => {
                let chosen = monitor.as_ref().zip(index).and_then(|(handle, index)| {
                    let mode = exclusive_mode(handle, &self.monitors[index].modes, &request)?;
                    let video = video_mode(handle, mode)?;
                    if !mode_accepted(handle, &video) {
                        ackee_core::log::warn!(
                            width = mode.width,
                            height = mode.height,
                            refresh_millihertz = mode.refresh_millihertz,
                            "the display refused the mode; the window is borderless fullscreen"
                        );
                        return None;
                    }
                    Some((mode, video))
                });
                match chosen {
                    Some((mode, video)) => {
                        window.set_fullscreen(Some(Fullscreen::Exclusive(video)));
                        self.mode = WindowMode::ExclusiveFullscreen;
                        self.exclusive = Some(mode);
                    }
                    None => {
                        window.set_fullscreen(Some(Fullscreen::Borderless(monitor)));
                        self.mode = WindowMode::BorderlessFullscreen;
                    }
                }
                self.last_fullscreen = Some(request);
            }
        }
        ackee_core::log::info!(
            mode = self.mode.name(),
            monitor = ?index,
            "window mode"
        );
    }

    /// Takes the request gameplay left this frame, if any.
    pub(crate) fn take_request(world: &mut World) -> Option<WindowModeRequest> {
        world
            .resource_mut::<PendingWindowMode>()
            .and_then(|pending| pending.0.take())
    }

    /// Keeps track of the Alt keys, and on Alt+Enter goes between a window and the last
    /// fullscreen mode. True where the key press was Alt+Enter's, which the game then does not
    /// see: Enter is what a menu takes as "choose".
    pub(crate) fn key(
        &mut self,
        event_loop: &ActiveEventLoop,
        window: &Window,
        config: &ackee_platform::WindowConfig,
        event: &winit::event::KeyEvent,
    ) -> bool {
        use winit::event::ElementState;
        use winit::keyboard::{KeyCode, PhysicalKey};
        let PhysicalKey::Code(code) = event.physical_key else {
            return false;
        };
        let pressed = event.state == ElementState::Pressed;
        match code {
            KeyCode::AltLeft | KeyCode::AltRight => {
                self.alt = pressed;
                false
            }
            KeyCode::Enter | KeyCode::NumpadEnter if self.alt => {
                if pressed && !event.repeat {
                    let mut request = match self
                        .mode
                        .toggled(self.last_fullscreen.map(|last| last.mode))
                    {
                        WindowMode::Windowed => WindowModeRequest::new(WindowMode::Windowed),
                        _ => self
                            .last_fullscreen
                            .unwrap_or(WindowModeRequest::new(WindowMode::BorderlessFullscreen)),
                    };
                    // On the monitor it is on now.
                    request.monitor = self.current(window);
                    self.apply(event_loop, window, config, request);
                }
                true
            }
            _ => false,
        }
    }

    /// The window lost or took the focus. Exclusive fullscreen is let go while another window
    /// has it (the desktop's display mode back, the window minimised), and taken back with it;
    /// a focus change straight after a change of mode is the change's own, and left alone.
    pub(crate) fn focused(
        &mut self,
        event_loop: &ActiveEventLoop,
        window: &Window,
        config: &ackee_platform::WindowConfig,
        focused: bool,
    ) {
        self.alt = false;
        let settled = self.changed.is_none_or(|at| at.elapsed() > SETTLE);
        if !focused && settled && self.mode == WindowMode::ExclusiveFullscreen {
            let request = self.last_fullscreen;
            // Borderless on the same monitor rather than a window: leaving exclusive fullscreen
            // gives the desktop its display mode back either way, and a window that was never
            // a window (it opened fullscreen) has no window's place to go back to.
            window.set_fullscreen(Some(Fullscreen::Borderless(window.current_monitor())));
            window.set_minimized(true);
            self.suspended = request;
            self.changed = Some(Instant::now());
            ackee_core::log::info!(
                "exclusive fullscreen let go while the window is in the background"
            );
        } else if focused {
            match self.suspended.take() {
                Some(request) => self.apply(event_loop, window, config, request),
                // A monitor plugged in or taken away meanwhile.
                None => self.read_monitors(event_loop),
            }
        }
    }

    /// Whether the window covers its monitor at a display mode of the game's.
    #[cfg(test)]
    fn exclusive(&self) -> Option<DisplayMode> {
        self.exclusive
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Nothing is in force until the window opens: windowed, as `[window]` defaults to.
    #[test]
    fn a_new_runner_has_a_window_and_no_display_mode() {
        let displays = Displays::default();
        assert_eq!(displays.mode, WindowMode::Windowed);
        assert_eq!(displays.exclusive(), None);
        assert!(displays.suspended.is_none() && !displays.captured);
        // The pending request is taken once.
        let mut world = World::new();
        assert_eq!(Displays::take_request(&mut world), None);
        let request = WindowModeRequest::new(WindowMode::BorderlessFullscreen);
        world.insert_resource(PendingWindowMode(Some(request)));
        assert_eq!(Displays::take_request(&mut world), Some(request));
        assert_eq!(Displays::take_request(&mut world), None);
    }
}

//! ABI 1.20 engine functions: the window's mode and the monitors.
//!
//! The windowed runner keeps a [`DisplayInfo`] in the world -- the monitors, each one's display
//! modes, and what the window is doing -- and picks up a [`PendingWindowMode`] at the end of the
//! frame (`ackee_engine::display`). These calls read the one and write the other. A run with no
//! window has no [`DisplayInfo`], and every call says so: false, or zero. Asking for a mode
//! changes what the whole game looks like, so it is refused in a parallel tick; the reads are
//! not.

use std::ffi::{c_char, c_void};

use ackee_ecs::World;
use ackee_platform::display::{
    DisplayInfo, DisplayMode, MonitorInfo, PendingWindowMode, WindowMode, WindowModeRequest,
};
use ackee_script_api::*;

use crate::api::{with_host, with_host_parallel_safe};

/// What the window is doing, as the ABI reads it; `None` without a window.
fn window_mode(world: &World) -> Option<AckeeWindowMode> {
    let info = world.resource::<DisplayInfo>()?;
    let window = info.window;
    Some(AckeeWindowMode {
        mode: window.mode.index(),
        monitor: window
            .monitor
            .map_or(ACKEE_MONITOR_CURRENT, |index| index as u32),
        width: window.size.0,
        height: window.size.1,
        refresh_millihertz: window.refresh_millihertz,
    })
}

/// The request an [`AckeeWindowMode`] makes, or `None` for one that is not a request: a mode
/// that is not one, a monitor that is not in the list, or a size with one side zero.
fn request(info: &DisplayInfo, asked: &AckeeWindowMode) -> Option<WindowModeRequest> {
    let mode = WindowMode::from_index(asked.mode)?;
    let monitor = match asked.monitor {
        ACKEE_MONITOR_CURRENT => None,
        index if (index as usize) < info.monitors.len() => Some(index as usize),
        _ => return None,
    };
    let size = match (asked.width, asked.height) {
        (0, 0) => None,
        (0, _) | (_, 0) => return None,
        size => Some(size),
    };
    Some(WindowModeRequest {
        mode,
        monitor,
        size,
        refresh_millihertz: (asked.refresh_millihertz > 0).then_some(asked.refresh_millihertz),
    })
}

/// Leaves a request for the runner, or false where there is no window or it is not one.
fn ask(world: &mut World, asked: &AckeeWindowMode) -> bool {
    let Some(request) = world
        .resource::<DisplayInfo>()
        .and_then(|info| request(info, asked))
    else {
        return false;
    };
    world.insert_resource(PendingWindowMode(Some(request)));
    true
}

/// A monitor as the ABI reads it.
fn monitor(info: &DisplayInfo, index: usize) -> Option<(AckeeMonitor, &MonitorInfo)> {
    let monitor = info.monitors.get(index)?;
    let mut flags = 0;
    if monitor.primary {
        flags |= ACKEE_MONITOR_PRIMARY;
    }
    if info.window.monitor == Some(index) {
        flags |= ACKEE_MONITOR_HAS_WINDOW;
    }
    let out = AckeeMonitor {
        x: monitor.position.0,
        y: monitor.position.1,
        width: monitor.size.0,
        height: monitor.size.1,
        refresh_millihertz: monitor.refresh_millihertz,
        scale_factor: monitor.scale_factor as f32,
        flags,
    };
    Some((out, monitor))
}

fn display_mode(world: &World, monitor: u32, index: u32) -> Option<DisplayMode> {
    let info = world.resource::<DisplayInfo>()?;
    info.monitors
        .get(monitor as usize)?
        .modes
        .get(index as usize)
        .copied()
}

pub(crate) unsafe extern "C" fn window_mode_get(
    host: *mut c_void,
    out: *mut AckeeWindowMode,
) -> bool {
    let Some(mode) = with_host_parallel_safe(host, None, |_, world| window_mode(world)) else {
        return false;
    };
    if !out.is_null() {
        // SAFETY: the module passes null or a writable `AckeeWindowMode`.
        unsafe { *out = mode };
    }
    true
}

pub(crate) unsafe extern "C" fn window_mode_set(
    host: *mut c_void,
    mode: *const AckeeWindowMode,
) -> bool {
    if mode.is_null() {
        return false;
    }
    // SAFETY: the module passes a readable `AckeeWindowMode`.
    let asked = unsafe { *mode };
    with_host(host, false, |_, world| ask(world, &asked))
}

pub(crate) unsafe extern "C" fn monitor_count(host: *mut c_void) -> u32 {
    with_host_parallel_safe(host, 0, |_, world| {
        world
            .resource::<DisplayInfo>()
            .map_or(0, |info| info.monitors.len() as u32)
    })
}

pub(crate) unsafe extern "C" fn monitor_get(
    host: *mut c_void,
    index: u32,
    out: *mut AckeeMonitor,
    name_out: *mut c_char,
    name_capacity: usize,
    out_name_len: *mut usize,
) -> bool {
    let found = with_host_parallel_safe(host, None, |_, world| {
        let info = world.resource::<DisplayInfo>()?;
        monitor(info, index as usize).map(|(out, monitor)| (out, monitor.name.clone()))
    });
    let Some((monitor, name)) = found else {
        return false;
    };
    if !out.is_null() {
        // SAFETY: the module passes null or a writable `AckeeMonitor`.
        unsafe { *out = monitor };
    }
    if !name_out.is_null() {
        let length = name.len().min(name_capacity);
        // SAFETY: the module passes a buffer of `name_capacity` bytes.
        unsafe { std::ptr::copy_nonoverlapping(name.as_ptr(), name_out.cast(), length) };
    }
    if !out_name_len.is_null() {
        // SAFETY: the module passes null or a writable `usize`.
        unsafe { *out_name_len = name.len() };
    }
    true
}

pub(crate) unsafe extern "C" fn display_mode_count(host: *mut c_void, monitor: u32) -> u32 {
    with_host_parallel_safe(host, 0, |_, world| {
        world
            .resource::<DisplayInfo>()
            .and_then(|info| info.monitors.get(monitor as usize))
            .map_or(0, |monitor| monitor.modes.len() as u32)
    })
}

pub(crate) unsafe extern "C" fn display_mode_get(
    host: *mut c_void,
    monitor: u32,
    index: u32,
    out: *mut AckeeDisplayMode,
) -> bool {
    let Some(mode) =
        with_host_parallel_safe(host, None, |_, world| display_mode(world, monitor, index))
    else {
        return false;
    };
    if !out.is_null() {
        // SAFETY: the module passes null or a writable `AckeeDisplayMode`.
        unsafe {
            *out = AckeeDisplayMode {
                width: mode.width,
                height: mode.height,
                refresh_millihertz: mode.refresh_millihertz,
            }
        };
    }
    true
}

#[cfg(test)]
mod tests {
    use ackee_platform::display::WindowState;

    use super::*;

    fn monitors() -> DisplayInfo {
        let modes = vec![
            DisplayMode::new(1280, 720, 60_000),
            DisplayMode::new(1920, 1080, 60_000),
            DisplayMode::new(1920, 1080, 144_000),
        ];
        DisplayInfo {
            monitors: vec![
                MonitorInfo {
                    name: "DELL U2720Q".into(),
                    position: (0, 0),
                    size: (1920, 1080),
                    refresh_millihertz: 144_000,
                    scale_factor: 1.5,
                    primary: true,
                    modes: modes.clone(),
                },
                MonitorInfo {
                    name: r"\\.\DISPLAY2".into(),
                    position: (-1280, 200),
                    size: (1280, 720),
                    refresh_millihertz: 60_000,
                    scale_factor: 1.0,
                    primary: false,
                    modes: modes[..1].to_vec(),
                },
            ],
            window: WindowState {
                mode: WindowMode::BorderlessFullscreen,
                monitor: Some(0),
                size: (1920, 1080),
                refresh_millihertz: 144_000,
            },
        }
    }

    fn asked(mode: u32, monitor: u32, width: u32, height: u32, hz: u32) -> AckeeWindowMode {
        AckeeWindowMode {
            mode,
            monitor,
            width,
            height,
            refresh_millihertz: hz,
        }
    }

    /// Without a window there is nothing to read and nowhere to send a request.
    #[test]
    fn a_run_without_a_window_has_no_mode_and_no_monitors() {
        let mut world = World::new();
        assert_eq!(window_mode(&world), None);
        assert!(!ask(
            &mut world,
            &asked(ACKEE_WINDOW_WINDOWED, ACKEE_MONITOR_CURRENT, 0, 0, 0)
        ));
        assert!(world.resource::<PendingWindowMode>().is_none());
        assert_eq!(display_mode(&world, 0, 0), None);
    }

    #[test]
    fn the_window_and_monitors_read_as_the_runner_left_them() {
        let mut world = World::new();
        world.insert_resource(monitors());
        assert_eq!(
            window_mode(&world),
            Some(asked(
                ACKEE_WINDOW_BORDERLESS_FULLSCREEN,
                0,
                1920,
                1080,
                144_000
            ))
        );
        let info = monitors();
        let (first, named) = monitor(&info, 0).unwrap();
        assert_eq!(named.name, "DELL U2720Q");
        assert_eq!(
            first,
            AckeeMonitor {
                x: 0,
                y: 0,
                width: 1920,
                height: 1080,
                refresh_millihertz: 144_000,
                scale_factor: 1.5,
                flags: ACKEE_MONITOR_PRIMARY | ACKEE_MONITOR_HAS_WINDOW,
            }
        );
        let (second, _) = monitor(&info, 1).unwrap();
        assert_eq!((second.x, second.y, second.flags), (-1280, 200, 0));
        assert!(monitor(&info, 2).is_none());
        assert_eq!(
            display_mode(&world, 0, 2),
            Some(DisplayMode::new(1920, 1080, 144_000))
        );
        assert_eq!(display_mode(&world, 0, 3), None);
        assert_eq!(display_mode(&world, 1, 1), None);
        assert_eq!(display_mode(&world, 2, 0), None);
        // A window on no monitor the platform names reads as the current one.
        let mut lost = monitors();
        lost.window.monitor = None;
        world.insert_resource(lost);
        assert_eq!(
            window_mode(&world).map(|mode| mode.monitor),
            Some(ACKEE_MONITOR_CURRENT)
        );
    }

    /// A request is left for the runner as asked; anything that is not one is refused and
    /// leaves nothing behind.
    #[test]
    fn a_request_is_checked_and_left_for_the_runner() {
        let mut world = World::new();
        world.insert_resource(monitors());
        let pending = |world: &World| world.resource::<PendingWindowMode>().and_then(|p| p.0);

        assert!(ask(
            &mut world,
            &asked(ACKEE_WINDOW_FULLSCREEN, 0, 1920, 1080, 144_000)
        ));
        assert_eq!(
            pending(&world),
            Some(WindowModeRequest {
                mode: WindowMode::ExclusiveFullscreen,
                monitor: Some(0),
                size: Some((1920, 1080)),
                refresh_millihertz: Some(144_000),
            })
        );
        // Zero size and refresh are left to the mode; the current monitor is `None`.
        assert!(ask(
            &mut world,
            &asked(ACKEE_WINDOW_BORDERLESS, ACKEE_MONITOR_CURRENT, 0, 0, 0)
        ));
        assert_eq!(
            pending(&world),
            Some(WindowModeRequest::new(WindowMode::BorderlessWindow))
        );
        assert!(ask(
            &mut world,
            &asked(ACKEE_WINDOW_WINDOWED, 1, 1280, 720, 0)
        ));
        assert_eq!(pending(&world).and_then(|r| r.monitor), Some(1));

        world.insert_resource(PendingWindowMode(None));
        for refused in [
            asked(4, ACKEE_MONITOR_CURRENT, 0, 0, 0),
            asked(ACKEE_WINDOW_WINDOWED, 2, 0, 0, 0),
            asked(ACKEE_WINDOW_WINDOWED, ACKEE_MONITOR_CURRENT, 1280, 0, 0),
            asked(ACKEE_WINDOW_FULLSCREEN, 0, 0, 1080, 60_000),
        ] {
            assert!(!ask(&mut world, &refused), "{refused:?}");
            assert_eq!(pending(&world), None, "{refused:?}");
        }
    }

    /// The ABI's numbers are the engine's.
    #[test]
    fn the_abi_numbers_the_modes_as_the_engine_does() {
        for (constant, mode) in [
            (ACKEE_WINDOW_WINDOWED, WindowMode::Windowed),
            (ACKEE_WINDOW_BORDERLESS, WindowMode::BorderlessWindow),
            (
                ACKEE_WINDOW_BORDERLESS_FULLSCREEN,
                WindowMode::BorderlessFullscreen,
            ),
            (ACKEE_WINDOW_FULLSCREEN, WindowMode::ExclusiveFullscreen),
        ] {
            assert_eq!(WindowMode::from_index(constant), Some(mode));
            assert_eq!(mode.index(), constant);
        }
    }

    /// The calls themselves, with no host: what a module gets from a pointer that is not one.
    #[test]
    fn every_call_answers_nothing_without_a_host() {
        let mut out = AckeeWindowMode::default();
        let mut monitor = AckeeMonitor::default();
        let mut mode = AckeeDisplayMode::default();
        let mut length = 7usize;
        let host = std::ptr::null_mut();
        // SAFETY: every pointer is valid or null, as the calls allow.
        unsafe {
            assert!(!window_mode_get(host, &mut out));
            assert!(!window_mode_set(host, &out));
            assert!(!window_mode_set(host, std::ptr::null()));
            assert_eq!(monitor_count(host), 0);
            assert!(!monitor_get(
                host,
                0,
                &mut monitor,
                std::ptr::null_mut(),
                0,
                &mut length
            ));
            assert_eq!(display_mode_count(host, 0), 0);
            assert!(!display_mode_get(host, 0, 0, &mut mode));
        }
        assert_eq!(length, 7, "nothing is written");
    }
}

# ADR 0073: Window modes and monitors

- **Status:** Accepted (ABI 1.20)
- **Date:** 2026-10-02

## Context
A PC game's display options are expected to offer a window, a borderless window, borderless
fullscreen and exclusive fullscreen, on any of the player's monitors, at a resolution and refresh
the monitor has, with a few seconds to take a change back before it is kept. Until now a game could
only ask the window for a size (`resolution_set`, ABI 1.11): the window was created decorated and
windowed by the runner and stayed so, and nothing told gameplay what monitors there were or what
they could display. Fogbound asked for all four modes, with borderless fullscreen as a new player's
default.

winit, which the runner drives, has the pieces -- `set_fullscreen` with `Fullscreen::Borderless`
and `Fullscreen::Exclusive`, decorations, positions, the monitors and their video modes -- with two
catches on Windows: it names a monitor by its GDI device (`\\.\DISPLAY2`), and it asserts that a
switch to an exclusive display mode succeeds, so a mode the driver refuses would bring the game down.

## Decision

### The runner owns the mode; gameplay asks, as for a size
`ackee_platform::display` holds the data and the choices made from it, all of it tested without a
window: `WindowMode` (`windowed`, `borderless_window`, `borderless_fullscreen`, `fullscreen`),
`DisplayMode`, `MonitorInfo`, the `DisplayInfo` resource and the `PendingWindowMode` request, with
`sorted_modes` (each size and refresh once, whatever colour depths the platform lists),
`closest_mode` (the nearest size in pixels, then the nearest refresh or the fastest), and where a
window fits and sits on its monitor.

The windowed runner (`ackee_engine::display`) keeps a `DisplayInfo` in the world -- the monitors and
what the window is doing -- and reads the monitors again where they may have changed: when the
window opens, changes its scale or its mode, and comes back into focus (a monitor plugged in
meanwhile). It picks up a `PendingWindowMode` at the end of the frame, beside the requested size,
and the surface follows the window's own resize event as it already did. A captured mouse is
captured again after any change of size, place or mode, since Windows confines it to the old
rectangle.

- **Windowed / borderless window:** out of fullscreen, decorations on or off, at the size asked for
  (or the window's last windowed size), no larger than the monitor, moved into the middle of the
  monitor when the monitor or the mode changes.
- **Borderless fullscreen:** `Fullscreen::Borderless` on the monitor, at the desktop's display mode.
- **Exclusive fullscreen:** the monitor's display mode nearest the size and refresh asked for (the
  desktop's where they are left out), at the deepest colour it is listed at. On Windows the mode is
  first tested with `ChangeDisplaySettingsExW(CDS_TEST)` (`display_windows.rs`); a mode the driver
  refuses is borderless fullscreen instead, logged, and `window_mode_get` says so.
- **Alt+Tab:** exclusive fullscreen is let go while another window has the focus -- the desktop's
  display mode back and the window minimised -- and taken back with the focus. A focus change in
  the first 1.5 s after a change of mode is the change's own and left alone.
- **Alt+Enter** goes between a window and the last fullscreen mode, on the monitor the window is on;
  the Enter is the window's, and the game does not see it (it is "choose" in a menu). DXGI's own
  Alt+Enter is already off (`DXGI_MWA_NO_ALT_ENTER`).

On Windows the monitors carry their own names from the display configuration API
(`DISPLAYCONFIG_TARGET_DEVICE_NAME`, `DELL U2720Q`), keeping winit's where a monitor reports none.

### `[window] mode` and `monitor`
`ackee.toml` takes `mode` (default `windowed`, so every other project is unchanged) and `monitor`
(a place in the platform's list from 0; left out, the platform's choice). `ackee run` passes them as
`--window-mode` and `--monitor`, `ackee package` copies them into `game.toml`, and the player reads
them from either. The windowed modes take `width` and `height` (logical pixels, as before);
borderless fullscreen takes the monitor's size, and exclusive fullscreen starts at the desktop's
display mode -- a game's options choose another. Headless runs, screenshots, `--simulate` and the
editor have no window and are unaffected.

### ABI 1.20
Six functions appended to `AckeeApi`, with `ACKEE_DISPLAY_MINOR`:

- `window_mode_get(host, *mut AckeeWindowMode) -> bool` and
  `window_mode_set(host, *const AckeeWindowMode) -> bool`. `AckeeWindowMode` is the mode
  (`ACKEE_WINDOW_*`), a monitor or `ACKEE_MONITOR_CURRENT`, a size and a refresh in millihertz; read,
  it is the window's inside and the refresh in force, and asked for, zeroes leave a value to the
  mode. A request is refused for a mode or monitor that is not one, a size with one side zero, and
  in a parallel tick.
- `monitor_count(host) -> u32` and `monitor_get(host, index, *mut AckeeMonitor, name, capacity,
  *mut usize) -> bool`: position, size, refresh, scale, `ACKEE_MONITOR_PRIMARY` and
  `ACKEE_MONITOR_HAS_WINDOW`, and the name with its full length, as `animation_event` returns text.
- `display_mode_count(host, monitor) -> u32` and `display_mode_get(host, monitor, index,
  *mut AckeeDisplayMode) -> bool`: each size and refresh once, smallest first.

Without a window every call answers false or zero. The Rust SDK adds `WindowMode`, `DisplayMode`,
`Monitor` and `WindowState` with `ctx.window_mode()`, `ctx.set_window_mode(mode, monitor, size)`,
`ctx.set_fullscreen_mode(monitor, mode)`, `ctx.monitors()` and `ctx.display_modes(monitor)`; the C++
SDK the same types and calls. Both answer nothing on an older host. A module built against 1.19 or
before loads unchanged.

Graph natives are not added: the graphics settings and the window's size have none either, and an
options menu is gameplay code.

### `motion_blur` by name
Alongside, the camera's motion blur becomes a named graphics setting, laid over the render-volume
blend like `bloom`: 0 off, or a strength on the scene's shutter up to 2 (the default shutter, 0.5,
where the scene has none; never past a full shutter), NaN handing it back to the scene. The renderer
already draws it from the velocity buffer with sensible defaults, so a scene that never set one gets
a sensible blur. Depth of field is not offered by name: its focus plane is the camera's `physical`
section, which a first-person camera without one would blur arbitrarily.

## Consequences
- A game can offer the four modes on any monitor at any mode the monitor lists, and read back what
  it got, including a refused exclusive mode.
- What the window does in a mode is the runner's, tested only by running it: the selection, the
  requests and the ABI are unit-tested (`ackee_platform::display`, `ackee_script_host::api_display`,
  the probes in both languages through `common::check_display`, `sdk_behavior.cpp`), and the window
  changes were checked by hand on Windows.
- winit 0.30 on Windows still asserts on a display mode change; the `CDS_TEST` check makes a refusal
  between the test and the switch the only way to reach it.
- The monitor list is a snapshot: an index names the list gameplay last read, and a monitor
  unplugged in between makes a request land on the window's current monitor.

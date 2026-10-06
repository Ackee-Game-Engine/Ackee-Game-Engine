//! What winit does not say about a monitor on Windows: the name printed on it, and whether a
//! display mode will be taken before the window asks for it.
//!
//! winit names a monitor by its GDI device (`\\.\DISPLAY2`), which is no name to put in front of
//! a player; the display configuration API maps each GDI device to the monitor's own name from
//! its EDID (`DELL U2720Q`). And winit asserts that a change to exclusive fullscreen succeeds,
//! so a display mode the driver refuses would bring the game down; `CDS_TEST` asks first.

#![expect(
    unsafe_code,
    reason = "the display configuration API and ChangeDisplaySettingsEx are Windows API calls"
)]

use std::collections::HashMap;

use windows::Win32::Devices::Display::{
    DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
    DISPLAYCONFIG_DEVICE_INFO_HEADER, DISPLAYCONFIG_MODE_INFO, DISPLAYCONFIG_PATH_INFO,
    DISPLAYCONFIG_SOURCE_DEVICE_NAME, DISPLAYCONFIG_TARGET_DEVICE_NAME, DisplayConfigGetDeviceInfo,
    GetDisplayConfigBufferSizes, QDC_ONLY_ACTIVE_PATHS, QueryDisplayConfig,
};
use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::Graphics::Gdi::{
    CDS_TEST, ChangeDisplaySettingsExW, DEVMODE_FIELD_FLAGS, DEVMODEW, DISP_CHANGE_SUCCESSFUL,
    DM_BITSPERPEL, DM_DISPLAYFREQUENCY, DM_PELSHEIGHT, DM_PELSWIDTH,
};
use windows::core::PCWSTR;

/// Text from a fixed, NUL-terminated UTF-16 buffer.
fn wide(buffer: &[u16]) -> String {
    let end = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
    String::from_utf16_lossy(&buffer[..end])
}

/// The monitors' own names, by the GDI device each is shown on (`\\.\DISPLAY2` to `DELL
/// U2720Q`). Empty where the API answers nothing; a monitor that reports no name of its own (a
/// laptop's panel often does not) is left out, and keeps winit's.
pub(crate) fn monitor_names() -> HashMap<String, String> {
    let mut names = HashMap::new();
    let (mut path_count, mut mode_count) = (0u32, 0u32);
    // SAFETY: both counts are writable.
    let sized = unsafe {
        GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut path_count, &mut mode_count)
    };
    if sized != ERROR_SUCCESS || path_count == 0 {
        return names;
    }
    let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); path_count as usize];
    let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); mode_count as usize];
    // SAFETY: the arrays hold as many elements as the counts say, and the API writes back how
    // many it filled.
    let queried = unsafe {
        QueryDisplayConfig(
            QDC_ONLY_ACTIVE_PATHS,
            &mut path_count,
            paths.as_mut_ptr(),
            &mut mode_count,
            modes.as_mut_ptr(),
            None,
        )
    };
    if queried != ERROR_SUCCESS {
        return names;
    }
    for path in paths.iter().take(path_count as usize) {
        let mut source = DISPLAYCONFIG_SOURCE_DEVICE_NAME {
            header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
                size: size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32,
                adapterId: path.sourceInfo.adapterId,
                id: path.sourceInfo.id,
            },
            ..Default::default()
        };
        let mut target = DISPLAYCONFIG_TARGET_DEVICE_NAME {
            header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                r#type: DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
                size: size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>() as u32,
                adapterId: path.targetInfo.adapterId,
                id: path.targetInfo.id,
            },
            ..Default::default()
        };
        // SAFETY: each packet starts with its header, whose size is the packet's own.
        let found = unsafe {
            DisplayConfigGetDeviceInfo(&mut source.header) == ERROR_SUCCESS.0 as i32
                && DisplayConfigGetDeviceInfo(&mut target.header) == ERROR_SUCCESS.0 as i32
        };
        let name = wide(&target.monitorFriendlyDeviceName);
        if found && !name.trim().is_empty() {
            names
                .entry(wide(&source.viewGdiDeviceName))
                .or_insert_with(|| name.trim().to_owned());
        }
    }
    names
}

/// Whether the driver would switch the GDI device `device` (`\\.\DISPLAY1`) to a display mode,
/// asked without switching it: the test `ChangeDisplaySettingsExW` makes with `CDS_TEST`, with
/// the fields winit itself sets when it switches.
pub(crate) fn display_mode_accepted(
    device: &str,
    width: u32,
    height: u32,
    bit_depth: u16,
    refresh_millihertz: u32,
) -> bool {
    let name: Vec<u16> = device.encode_utf16().chain(std::iter::once(0)).collect();
    let fields = DM_BITSPERPEL.0 | DM_PELSWIDTH.0 | DM_PELSHEIGHT.0 | DM_DISPLAYFREQUENCY.0;
    let mode = DEVMODEW {
        dmSize: size_of::<DEVMODEW>() as u16,
        dmFields: DEVMODE_FIELD_FLAGS(fields),
        dmBitsPerPel: u32::from(bit_depth),
        dmPelsWidth: width,
        dmPelsHeight: height,
        // Windows counts whole hertz; winit rounds the same way when it lists them.
        dmDisplayFrequency: (refresh_millihertz + 500) / 1000,
        ..Default::default()
    };
    // SAFETY: the name is NUL-terminated and the mode is a whole DEVMODEW whose size says so.
    let answer = unsafe {
        ChangeDisplaySettingsExW(PCWSTR(name.as_ptr()), Some(&mode), None, CDS_TEST, None)
    };
    answer == DISP_CHANGE_SUCCESSFUL
}

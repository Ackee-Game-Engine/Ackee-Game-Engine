//! What winit does not say about a monitor on macOS: the name printed on it (Phase 11).
//!
//! winit names a Mac's monitor `Monitor #<model number>`, which is no name to put in front of a
//! player; AppKit's `NSScreen` has the one System Settings shows ("Built-in Retina Display",
//! "DELL U2720Q"), and its device description the display id winit knows the monitor by.

use std::collections::HashMap;

use objc2::MainThreadMarker;
use objc2_app_kit::NSScreen;
use objc2_foundation::{NSNumber, NSString};

/// The monitors' own names, by their Core Graphics display id ([`winit`]'s `native_id`). Empty
/// off the main thread, where AppKit may not be asked, and for a screen with no name.
pub(crate) fn monitor_names() -> HashMap<u32, String> {
    let Some(main_thread) = MainThreadMarker::new() else {
        return HashMap::new();
    };
    let key = NSString::from_str("NSScreenNumber");
    NSScreen::screens(main_thread)
        .iter()
        .filter_map(|screen| {
            let number = screen.deviceDescription().objectForKey(&key)?;
            let id = number.downcast::<NSNumber>().ok()?.unsignedIntValue();
            let name = screen.localizedName().to_string();
            (!name.is_empty()).then_some((id, name))
        })
        .collect()
}

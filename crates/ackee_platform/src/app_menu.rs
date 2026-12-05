//! The application menu on macOS (Phase 100A1).
//!
//! winit gives every app a default menu whose Quit item sends `terminate:` to the
//! application, which ends the process at once: the editor's "save your changes?" question
//! never comes, and a game never gets its window's close request to save on. [`install`]
//! puts a menu of the same shape in its place, whose Quit asks the key window to close
//! (`performClose:`). winit reports that as `WindowEvent::CloseRequested`, so Cmd+Q goes
//! through the same path as the window's close button on every platform.
//!
//! The rest is what a Mac application has: About, Hide (Cmd+H), Hide Others, Show All,
//! a Window menu with Minimize (Cmd+M) and Zoom, and full screen (Ctrl+Cmd+F). Everything
//! else stays in the window's own menus, drawn by the editor as on Windows and Linux.
//!
//! Elsewhere [`install`] does nothing, so callers need no `cfg` of their own.

/// Puts Ackee's menu in the menu bar. `app_name` titles its items ("Quit Ackee Editor").
///
/// Call it from the event loop's `resumed` (or later): winit sets its default menu when the
/// application finishes launching, and this replaces it. Calling it again replaces it again.
pub fn install(app_name: &str) {
    #[cfg(target_os = "macos")]
    mac::install(app_name);
    #[cfg(not(target_os = "macos"))]
    let _ = app_name;
}

/// The items of the application menu, as (title, action, key, modifiers) in their order, or
/// `None` for a separator. Kept apart from the AppKit calls so a test on any platform can
/// read what the menu holds.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn app_items(app_name: &str) -> Vec<Option<MenuItem>> {
    vec![
        Some(MenuItem::new(
            format!("About {app_name}"),
            "orderFrontStandardAboutPanel:",
            "",
            Keys::Command,
        )),
        None,
        Some(MenuItem::new(
            format!("Hide {app_name}"),
            "hide:",
            "h",
            Keys::Command,
        )),
        Some(MenuItem::new(
            "Hide Others".into(),
            "hideOtherApplications:",
            "h",
            Keys::CommandOption,
        )),
        Some(MenuItem::new(
            "Show All".into(),
            "unhideAllApplications:",
            "",
            Keys::Command,
        )),
        None,
        // Not `terminate:`: the window is asked to close, and the game or the editor decides.
        Some(MenuItem::new(
            format!("Quit {app_name}"),
            "performClose:",
            "q",
            Keys::Command,
        )),
    ]
}

/// The Window menu's items, in the same form as [`app_items`].
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn window_items() -> Vec<Option<MenuItem>> {
    vec![
        Some(MenuItem::new(
            "Minimize".into(),
            "performMiniaturize:",
            "m",
            Keys::Command,
        )),
        Some(MenuItem::new(
            "Zoom".into(),
            "performZoom:",
            "",
            Keys::Command,
        )),
        None,
        Some(MenuItem::new(
            "Enter Full Screen".into(),
            "toggleFullScreen:",
            "f",
            Keys::CommandControl,
        )),
    ]
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Keys {
    Command,
    CommandOption,
    CommandControl,
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
#[derive(Debug, Clone, PartialEq, Eq)]
struct MenuItem {
    title: String,
    action: &'static str,
    key: &'static str,
    keys: Keys,
}

impl MenuItem {
    fn new(title: String, action: &'static str, key: &'static str, keys: Keys) -> Self {
        Self {
            title,
            action,
            key,
            keys,
        }
    }
}

#[cfg(target_os = "macos")]
#[expect(
    unsafe_code,
    reason = "AppKit takes a menu item's action as a raw selector (scripts/unsafe-allow.toml)"
)]
mod mac {
    use objc2::rc::Retained;
    use objc2::runtime::Sel;
    use objc2::{MainThreadMarker, MainThreadOnly};
    use objc2_app_kit::{NSApplication, NSEventModifierFlags, NSMenu, NSMenuItem};
    use objc2_foundation::NSString;

    use super::{Keys, MenuItem};

    pub(super) fn install(app_name: &str) {
        let Some(mtm) = MainThreadMarker::new() else {
            ackee_core::log::warn!("the application menu can only be set on the main thread");
            return;
        };
        let app = NSApplication::sharedApplication(mtm);

        let bar = NSMenu::new(mtm);
        let app_menu = submenu(mtm, &bar, "");
        fill(mtm, &app_menu, &super::app_items(app_name));
        // AppKit lists the running applications' windows under the menu it is told is the
        // Window menu, and adds its own items there (tiling, "Bring All to Front").
        let window_menu = submenu(mtm, &bar, "Window");
        fill(mtm, &window_menu, &super::window_items());
        app.setMainMenu(Some(&bar));
        app.setWindowsMenu(Some(&window_menu));
    }

    fn submenu(mtm: MainThreadMarker, bar: &NSMenu, title: &str) -> Retained<NSMenu> {
        let title = NSString::from_str(title);
        let menu = NSMenu::initWithTitle(NSMenu::alloc(mtm), &title);
        let item = NSMenuItem::new(mtm);
        item.setSubmenu(Some(&menu));
        bar.addItem(&item);
        menu
    }

    fn fill(mtm: MainThreadMarker, menu: &NSMenu, items: &[Option<MenuItem>]) {
        for item in items {
            let Some(item) = item else {
                menu.addItem(&NSMenuItem::separatorItem(mtm));
                continue;
            };
            let action = Sel::register(&std::ffi::CString::new(item.action).expect("no NUL"));
            let title = NSString::from_str(&item.title);
            let key = NSString::from_str(item.key);
            // SAFETY: every action is a standard AppKit responder method that takes a
            // single `sender` argument, and the item has no target, so AppKit sends it down
            // the responder chain to whichever object implements it.
            let entry = unsafe {
                NSMenuItem::initWithTitle_action_keyEquivalent(
                    NSMenuItem::alloc(mtm),
                    &title,
                    Some(action),
                    &key,
                )
            };
            let flags = match item.keys {
                Keys::Command => NSEventModifierFlags::Command,
                Keys::CommandOption => NSEventModifierFlags::Command | NSEventModifierFlags::Option,
                Keys::CommandControl => {
                    NSEventModifierFlags::Command | NSEventModifierFlags::Control
                }
            };
            entry.setKeyEquivalentModifierMask(flags);
            menu.addItem(&entry);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quit_asks_the_window_to_close_instead_of_ending_the_process() {
        let items = app_items("Ackee Editor");
        let quit = items
            .iter()
            .flatten()
            .find(|item| item.key == "q")
            .expect("Cmd+Q is in the menu");
        assert_eq!(quit.title, "Quit Ackee Editor");
        assert_eq!(quit.action, "performClose:");
        assert_eq!(quit.keys, Keys::Command);
        assert!(
            items
                .iter()
                .flatten()
                .all(|item| item.action != "terminate:"),
            "nothing in the menu ends the process behind the window's back"
        );
    }

    #[test]
    fn the_menus_hold_what_a_mac_application_has() {
        let titles: Vec<_> = app_items("Game")
            .into_iter()
            .map(|item| item.map(|i| i.title))
            .collect();
        assert_eq!(
            titles,
            [
                Some("About Game".to_owned()),
                None,
                Some("Hide Game".to_owned()),
                Some("Hide Others".to_owned()),
                Some("Show All".to_owned()),
                None,
                Some("Quit Game".to_owned()),
            ]
        );
        let window: Vec<_> = window_items()
            .into_iter()
            .flatten()
            .map(|i| i.key)
            .collect();
        assert_eq!(window, ["m", "", "f"]);
    }

    #[test]
    fn installing_off_the_main_thread_or_off_a_mac_does_nothing() {
        std::thread::spawn(|| install("Ackee")).join().unwrap();
    }
}

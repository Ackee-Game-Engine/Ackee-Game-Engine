//! The native macOS application menu.
//!
//! winit creates the `NSApplication` but leaves its menu bar empty, so a Mac build has no
//! application menu and none of the standard shortcuts the system expects an app to provide —
//! Cmd+Q above all. The editor's own commands stay in the egui menu bar inside the window (they
//! are drawn with the rest of the UI and follow the docked layout); this adds the two menus
//! macOS owns: the application menu and the Window menu.
//!
//! The editor's shortcuts are written with egui's `Modifiers::COMMAND`, which is Cmd here and
//! Ctrl elsewhere, so nothing else has to change for the Mac; [`crate::command_key`] labels them.

use objc2::rc::Retained;
use objc2::{MainThreadMarker, MainThreadOnly, sel};
use objc2_app_kit::{NSApplication, NSMenu, NSMenuItem};
use objc2_foundation::NSString;

/// Installs the application and Window menus. Call once, on the main thread, after the window
/// exists (the `NSApplication` winit shares is created by then).
pub fn install_menu_bar() {
    let Some(mtm) = MainThreadMarker::new() else {
        // Not the main thread: AppKit would be unsafe to touch, and a missing menu is survivable.
        return;
    };
    let app = NSApplication::sharedApplication(mtm);
    let menu_bar = NSMenu::new(mtm);

    // The first menu's own title is ignored: macOS shows the application's name there.
    let app_menu = NSMenu::new(mtm);
    app_menu.addItem(&item(
        mtm,
        "About Ackee Editor",
        sel!(orderFrontStandardAboutPanel:),
        "",
    ));
    app_menu.addItem(&NSMenuItem::separatorItem(mtm));
    app_menu.addItem(&item(mtm, "Hide Ackee Editor", sel!(hide:), "h"));
    app_menu.addItem(&item(mtm, "Hide Others", sel!(hideOtherApplications:), ""));
    app_menu.addItem(&item(mtm, "Show All", sel!(unhideAllApplications:), ""));
    app_menu.addItem(&NSMenuItem::separatorItem(mtm));
    app_menu.addItem(&item(mtm, "Quit Ackee Editor", sel!(terminate:), "q"));
    add_submenu(mtm, &menu_bar, "Ackee Editor", &app_menu);

    let window_menu = NSMenu::new(mtm);
    window_menu.addItem(&item(mtm, "Minimize", sel!(performMiniaturize:), "m"));
    window_menu.addItem(&item(mtm, "Zoom", sel!(performZoom:), ""));
    add_submenu(mtm, &menu_bar, "Window", &window_menu);
    // Lets macOS keep the window list under this menu up to date.
    app.setWindowsMenu(Some(&window_menu));

    app.setMainMenu(Some(&menu_bar));
}

/// A menu item sending `selector` up the responder chain, with an optional Cmd shortcut.
fn item(
    mtm: MainThreadMarker,
    title: &str,
    selector: objc2::runtime::Sel,
    key: &str,
) -> Retained<NSMenuItem> {
    let title = NSString::from_str(title);
    let key = NSString::from_str(key);
    // SAFETY: every selector here is a standard AppKit action on the responder chain.
    unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(
            NSMenuItem::alloc(mtm),
            &title,
            Some(selector),
            &key,
        )
    }
}

/// Adds a titled submenu to the menu bar.
fn add_submenu(mtm: MainThreadMarker, menu_bar: &NSMenu, title: &str, submenu: &NSMenu) {
    let title = NSString::from_str(title);
    submenu.setTitle(&title);
    let holder = NSMenuItem::new(mtm);
    holder.setTitle(&title);
    holder.setSubmenu(Some(submenu));
    menu_bar.addItem(&holder);
}

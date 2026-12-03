//! ⌘Q on macOS closes the window the way its close button does (Phase 11).
//!
//! winit's app menu quits with `terminate:`, as the Dock's Quit and logging out do, and winit
//! answers that by ending the event loop: the program gets no `CloseRequested`, so nothing it
//! does before closing (the editor asking about unsaved changes, a game saving its settings)
//! happens. Alt+F4 on Windows sends `CloseRequested`. [`route_quit_to_close`] makes the Mac do
//! the same: the application's delegate answers `applicationShouldTerminate:` by cancelling and
//! asking the window to close, which reaches the program as `CloseRequested`, and the program
//! then exits its event loop as it does for the close button.

#![expect(
    unsafe_code,
    reason = "adding a method to winit's application delegate is an Objective-C runtime call"
)]

use objc2::MainThreadMarker;
use objc2::runtime::{AnyObject, Sel};
use objc2::sel;
use objc2_app_kit::NSApplication;

/// `NSTerminateCancel` and `NSTerminateNow`.
const TERMINATE_CANCEL: usize = 0;
const TERMINATE_NOW: usize = 1;

/// Makes quitting close the window instead. Call once, after the event loop is made (which is
/// when winit gives the application its delegate) and on the main thread; elsewhere it does
/// nothing. Harmless to call again: the method is added once.
pub fn route_quit_to_close() {
    let Some(main_thread) = MainThreadMarker::new() else {
        return;
    };
    let app = NSApplication::sharedApplication(main_thread);
    let Some(delegate) = app.delegate() else {
        return;
    };
    let delegate: &AnyObject = AsRef::<AnyObject>::as_ref(&*delegate);
    let class = delegate.class();
    let imp: unsafe extern "C-unwind" fn(&AnyObject, Sel, *mut AnyObject) -> usize =
        should_terminate;
    // SAFETY: the class is the delegate's own, registered by winit; the implementation has the
    // signature its type encoding states (returns NSUInteger, takes self, _cmd and one object),
    // and `class_addMethod` leaves a class that already has the method unchanged.
    unsafe {
        objc2::ffi::class_addMethod(
            (class as *const objc2::runtime::AnyClass).cast_mut(),
            sel!(applicationShouldTerminate:),
            std::mem::transmute::<
                unsafe extern "C-unwind" fn(&AnyObject, Sel, *mut AnyObject) -> usize,
                objc2::runtime::Imp,
            >(imp),
            c"Q@:@".as_ptr(),
        );
    }
}

/// `-[delegate applicationShouldTerminate:]`: asks the first visible window to close and
/// cancels the termination, or lets it go on when there is no window to ask.
unsafe extern "C-unwind" fn should_terminate(
    _delegate: &AnyObject,
    _cmd: Sel,
    _sender: *mut AnyObject,
) -> usize {
    // SAFETY: AppKit calls the application delegate on the main thread.
    let main_thread = unsafe { MainThreadMarker::new_unchecked() };
    let app = NSApplication::sharedApplication(main_thread);
    let window = app.windows().iter().find(|window| window.isVisible());
    ackee_core::log::debug!(
        window = window.is_some(),
        "quit asked for: closing the window instead"
    );
    match window {
        Some(window) => {
            window.performClose(None);
            TERMINATE_CANCEL
        }
        None => TERMINATE_NOW,
    }
}

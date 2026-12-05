//! The system clipboard on iOS and iPadOS: UIKit's general pasteboard (Phase 100A17).
//!
//! `arboard` has no iOS backend, so [`crate::Clipboard`] reaches `UIPasteboard` here instead.
//! The pasteboard is looked up on each copy and paste, not kept, so the clipboard stays a plain
//! world resource that any thread may hold.
//!
//! A paste asks iOS for the text only when the pasteboard says it has some (`hasStrings`, which
//! shows the player nothing). Reading text another app copied makes iOS ask the player once
//! whether the game may paste it, as it does for every app.

use std::ffi::c_void;

use objc2::msg_send;
use objc2::rc::{Allocated, Retained};
use objc2::runtime::{AnyClass, AnyObject};

/// `NSUTF8StringEncoding`.
const UTF8: usize = 4;

/// UIKit's general pasteboard, reached by its class.
#[derive(Debug)]
pub(crate) struct Pasteboard {
    pasteboard: &'static AnyClass,
    string: &'static AnyClass,
}

impl Pasteboard {
    /// The pasteboard, where UIKit is loaded.
    pub(crate) fn new() -> Option<Self> {
        Some(Self {
            pasteboard: AnyClass::get(c"UIPasteboard")?,
            string: AnyClass::get(c"NSString")?,
        })
    }

    /// The text on the pasteboard, or `None` where it holds no text.
    pub(crate) fn text(&self) -> Option<String> {
        // SAFETY: `generalPasteboard` is UIPasteboard's class method returning the shared
        // pasteboard; `hasStrings` returns a BOOL and `string` an NSString or nil, read as an
        // NSString by `apple_pads::string` before the retained reference drops.
        unsafe {
            let general: Option<Retained<AnyObject>> =
                msg_send![self.pasteboard, generalPasteboard];
            let general = general?;
            let has: bool = msg_send![&*general, hasStrings];
            if !has {
                return None;
            }
            let text: Option<Retained<AnyObject>> = msg_send![&*general, string];
            text.map(|text| crate::apple_pads::string(&text))
        }
    }

    /// Puts `text` on the pasteboard.
    pub(crate) fn set_text(&self, text: &str) -> Result<(), &'static str> {
        // SAFETY: `initWithBytes:length:encoding:` is NSString's initializer, given a pointer to
        // `text.len()` bytes of UTF-8 that it copies, and returns nil where they do not decode;
        // `setString:` takes an NSString, which the pasteboard copies.
        unsafe {
            let general: Option<Retained<AnyObject>> =
                msg_send![self.pasteboard, generalPasteboard];
            let general = general.ok_or("UIKit gave no general pasteboard")?;
            let allocated: Allocated<AnyObject> = msg_send![self.string, alloc];
            let string: Option<Retained<AnyObject>> = msg_send![
                allocated,
                initWithBytes: text.as_ptr().cast::<c_void>(),
                length: text.len(),
                encoding: UTF8
            ];
            let string = string.ok_or("the text is not UTF-8")?;
            let _: () = msg_send![&*general, setString: &*string];
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs in the iOS Simulator: `xcrun simctl spawn booted <test binary> pasteboard`, then
    /// `xcrun simctl pbpaste booted` shows the last text. It replaces what the Simulator's
    /// pasteboard held. iOS gives a process that is not an app no text back from the
    /// pasteboard, so a paste here may read nothing; what it does read must be what was copied.
    #[test]
    fn text_goes_onto_the_pasteboard() {
        let pasteboard = Pasteboard::new().expect("UIKit is linked through winit");
        for text in ["日本 and more, émoji 🎮", "copied from the game"] {
            pasteboard
                .set_text(text)
                .expect("the pasteboard took the text");
            if let Some(pasted) = pasteboard.text() {
                assert_eq!(pasted, text);
            }
        }
    }
}

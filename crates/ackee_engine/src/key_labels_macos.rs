//! What the player's keyboard layout prints on its keys, from macOS (Phase 31c, Phase 11).
//!
//! A key code names a key by its place on a US keyboard, and winit gives that place as the Mac's
//! virtual key code (`kVK_ANSI_W`). The current keyboard layout's `uchr` data says which
//! character each such key types, through `UCKeyTranslate`, which is what the keycap shows: `Z`
//! at `KeyW` on a French keyboard. Only character keys are asked, as on Windows.

#![expect(
    unsafe_code,
    reason = "the Text Input Sources and UCKeyTranslate are Carbon C calls"
)]

use std::ffi::c_void;

use ackee_platform::KeyCode;
use winit::keyboard::PhysicalKey;
use winit::platform::scancode::PhysicalKeyExtScancode;

use crate::key_labels::CHARACTER_KEYS;

type CFTypeRef = *const c_void;
type CFStringRef = *const c_void;
type CFDataRef = *const c_void;
type TISInputSourceRef = *const c_void;
type OSStatus = i32;
type UniChar = u16;

#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    static kTISPropertyUnicodeKeyLayoutData: CFStringRef;
    fn TISCopyCurrentKeyboardLayoutInputSource() -> TISInputSourceRef;
    fn TISGetInputSourceProperty(source: TISInputSourceRef, key: CFStringRef) -> *const c_void;
    fn LMGetKbdType() -> u8;
    fn UCKeyTranslate(
        layout: *const c_void,
        virtual_key: u16,
        action: u16,
        modifier_state: u32,
        keyboard_type: u32,
        options: u32,
        dead_key_state: *mut u32,
        max_length: usize,
        actual_length: *mut usize,
        unicode: *mut UniChar,
    ) -> OSStatus;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFDataGetBytePtr(data: CFDataRef) -> *const u8;
    fn CFRelease(value: CFTypeRef);
}

/// `kUCKeyActionDisplay`: the character a key shows, not one it types in context.
const KEY_ACTION_DISPLAY: u16 = 3;
/// `kUCKeyTranslateNoDeadKeysBit`: a dead key gives its accent rather than waiting for a letter.
const NO_DEAD_KEYS: u32 = 1 << 0;

/// The active layout's label for each character key it types a character with. Empty where the
/// layout has no `uchr` data (some input methods for Chinese and Japanese), which leaves the
/// engine's names.
pub(crate) fn layout_labels() -> Vec<(KeyCode, String)> {
    // SAFETY: the call takes nothing and returns a source the caller owns (released below), or
    // null.
    let source = unsafe { TISCopyCurrentKeyboardLayoutInputSource() };
    if source.is_null() {
        return Vec::new();
    }
    // SAFETY: `source` is a live input source; the property is a CFData it owns (not retained
    // for the caller), valid while `source` is, or null.
    let data = unsafe { TISGetInputSourceProperty(source, kTISPropertyUnicodeKeyLayoutData) };
    let labels = match data.is_null() {
        true => Vec::new(),
        false => {
            // SAFETY: `data` is a CFData; its bytes live as long as it does, which outlasts this
            // use since `source` is released only afterwards.
            let layout = unsafe { CFDataGetBytePtr(data) }.cast::<c_void>();
            // SAFETY: takes and returns plain numbers.
            let keyboard_type = u32::from(unsafe { LMGetKbdType() });
            CHARACTER_KEYS
                .iter()
                .filter_map(|&key| {
                    let code = u16::try_from(PhysicalKey::Code(key).to_scancode()?).ok()?;
                    label(layout, code, keyboard_type).map(|label| (key, label))
                })
                .collect()
        }
    };
    // SAFETY: `source` came from a Copy call and is released once.
    unsafe { CFRelease(source) };
    labels
}

/// What `virtual_key` shows on the layout `layout` (a `UCKeyboardLayout`), upper-cased.
fn label(layout: *const c_void, virtual_key: u16, keyboard_type: u32) -> Option<String> {
    let mut dead_key_state = 0u32;
    let mut length = 0usize;
    let mut text = [0u16; 4];
    // SAFETY: `layout` is the layout's live `uchr` data; every out-pointer is to a local that
    // lives through the call, and `text` holds the `max_length` given.
    let status = unsafe {
        UCKeyTranslate(
            layout,
            virtual_key,
            KEY_ACTION_DISPLAY,
            0,
            keyboard_type,
            NO_DEAD_KEYS,
            &mut dead_key_state,
            text.len(),
            &mut length,
            text.as_mut_ptr(),
        )
    };
    if status != 0 || length == 0 {
        return None;
    }
    let typed = String::from_utf16(&text[..length.min(text.len())]).ok()?;
    if typed.chars().any(char::is_control) {
        return None;
    }
    Some(typed.to_uppercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every Mac has a keyboard layout; whatever it is, the letters it labels are letters, and
    /// asking twice gives the same answer.
    #[test]
    fn the_current_layout_labels_its_letters() {
        let labels = layout_labels();
        if labels.is_empty() {
            // An input method without `uchr` data: the engine's names stand.
            return;
        }
        assert!(labels.iter().all(|(_, label)| !label.is_empty()));
        assert_eq!(labels, layout_labels());
    }
}

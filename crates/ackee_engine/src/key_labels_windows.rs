//! What the player's keyboard layout prints on its keys, from Windows (Phase 31c).
//!
//! A key code names a key by its place on a US keyboard. Windows maps that place (its scan
//! code) to the virtual key the active layout puts there, and the virtual key to the character
//! it types, which is what the keycap shows: `Z` at `KeyW` on an AZERTY keyboard. Only
//! character keys are asked: the named ones (Enter, the arrows) keep the engine's names.

#![expect(
    unsafe_code,
    reason = "MapVirtualKeyW is a Windows API call with no pointers"
)]

use ackee_platform::KeyCode;

use crate::key_labels::CHARACTER_KEYS;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    MAPVK_VK_TO_CHAR, MAPVK_VSC_TO_VK, MapVirtualKeyW,
};
use winit::keyboard::PhysicalKey;
use winit::platform::scancode::PhysicalKeyExtScancode;

/// The active layout's label for each character key it types a character with.
pub(crate) fn layout_labels() -> Vec<(KeyCode, String)> {
    CHARACTER_KEYS
        .iter()
        .filter_map(|&key| {
            let scancode = PhysicalKey::Code(key).to_scancode()?;
            // SAFETY: MapVirtualKeyW takes and returns plain numbers.
            let virtual_key = unsafe { MapVirtualKeyW(scancode, MAPVK_VSC_TO_VK) };
            if virtual_key == 0 {
                return None;
            }
            // SAFETY: as above.
            let mapped = unsafe { MapVirtualKeyW(virtual_key, MAPVK_VK_TO_CHAR) };
            // The top bit marks a dead key (an accent waiting for its letter); the character
            // is still what the keycap shows.
            let character = char::from_u32(mapped & 0x7FFF_FFFF).filter(|c| !c.is_control())?;
            let label: String = character.to_uppercase().collect();
            Some((key, label))
        })
        .collect()
}

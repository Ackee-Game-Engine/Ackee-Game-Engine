//! The sky (ABI 1.33, Phase 50).
//!
//! A sky is an image or a `*.sky.ron` under the asset directory. Gameplay swaps it
//! ([`Context::sky_set`]), crossfades to another ([`Context::sky_blend`]), turns it
//! ([`Context::sky_rotation`]) and exposes it ([`Context::sky_exposure`]); each takes effect at
//! the end of the frame. `None` is no sky.
//!
//! On an engine older than 1.33 every call does nothing and answers `false`.

use ackee_script_api::*;

use crate::Context;

fn raw(path: Option<&str>) -> (*const std::ffi::c_char, usize) {
    match path {
        Some(path) => (path.as_ptr().cast(), path.len()),
        None => (std::ptr::null(), 0),
    }
}

impl Context<'_> {
    /// Whether the host has the ABI 1.33 calls.
    pub fn has_sky(&self) -> bool {
        self.api().abi_minor >= ACKEE_SKY_MINOR
    }

    /// Swaps the sky at once. Whether the request was taken.
    pub fn sky_set(&mut self, sky: Option<&str>) -> bool {
        let (path, length) = raw(sky);
        // SAFETY: `path` is valid for `length` bytes for the call.
        self.has_sky() && unsafe { (self.api().sky_set)(self.raw.host, path, length) }
    }

    /// Crossfades to another sky over `seconds` (at once for 0).
    pub fn sky_blend(&mut self, sky: Option<&str>, seconds: f32) -> bool {
        let (path, length) = raw(sky);
        // SAFETY: `path` is valid for `length` bytes for the call.
        self.has_sky() && unsafe { (self.api().sky_blend)(self.raw.host, path, length, seconds) }
    }

    /// Turns the sky and its lighting around +Y, in degrees.
    pub fn sky_rotation(&mut self, degrees: f32) {
        if self.has_sky() {
            // SAFETY: plain values.
            unsafe { (self.api().sky_rotation)(self.raw.host, degrees) };
        }
    }

    /// Scales the sky and its lighting by `ev` stops over the scene's `sky_intensity`.
    pub fn sky_exposure(&mut self, ev: f32) {
        if self.has_sky() {
            // SAFETY: plain values.
            unsafe { (self.api().sky_exposure)(self.raw.host, ev) };
        }
    }
}

impl Context<'_> {
    /// Whether the host has the ABI 1.49 sky calls: the image's weight and the night.
    pub fn has_sky_night(&self) -> bool {
        self.api().abi_minor >= ACKEE_SKY_NIGHT_MINOR
    }

    /// How much of the scene's sky image shows under the computed sky, 0 to 1, from the end of
    /// the frame (a render volume may still override it).
    pub fn sky_image_weight(&mut self, weight: f32) {
        if self.has_sky_night() {
            // SAFETY: plain values.
            unsafe { (self.api().sky_image_weight)(self.raw.host, weight) };
        }
    }

    /// The night over the computed sky, from the end of the frame: the Milky Way's brightness
    /// (0 to 4, 0 for none) and whether the moon is lit by its phase rather than drawn flat.
    pub fn sky_night(&mut self, milky_way: f32, moon_phase: bool) {
        if self.has_sky_night() {
            // SAFETY: plain values.
            unsafe { (self.api().sky_night_set)(self.raw.host, milky_way, moon_phase) };
        }
    }
}

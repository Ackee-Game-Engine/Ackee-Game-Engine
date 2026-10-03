//! Holding still and loading ahead (ABI 1.23, Phase 32): the game's clock paused or scaled, the
//! real frame time, and assets preloaded on the engine's I/O workers.
//!
//! **The clock.** [`Context::set_paused`] stops the game's clock from the next frame on: `dt`
//! is zero, no fixed ticks run, and physics, animators, particles, weather, wind, hair and
//! cloth hold still. `on_tick` still runs, for the pause menu, which animates by
//! [`Context::real_dt`]. [`Context::set_time_scale`] runs the clock slower or faster (0.5 is
//! half speed); the fixed tick keeps its length and runs as many times as the scaled time holds.
//! Both are refused in a network session, whose clock every peer shares.
//!
//! **Preloading.** [`Context::preload`] asks the engine to decode a prefab, a scene, a
//! character, a material, a model or an image -- and everything it names -- on its I/O workers,
//! so that spawning it later decodes nothing. [`Context::asset_state`] says how far each got,
//! and [`Context::preload_progress`] how far a list of them got, for a loading screen. A spawn
//! of something still preloading waits for it, so what a frame holds never depends on the disk;
//! preloads are kept until the scene that asked for them is replaced.
//!
//! Every call here is the same call in the C++ SDK (`ackee::Component::set_paused` and the
//! rest) with the same arithmetic, so a module in either language gets the same answers. On an
//! engine older than 1.23 the setters do nothing and say so (false), the clock reads as running
//! at scale 1, [`Context::real_dt`] is 0 and every asset is [`AssetState::None`].

use ackee_script_api::*;

use crate::Context;

/// How far a preload got ([`Context::asset_state`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AssetState {
    /// Nothing asked for it (or the engine predates preloading).
    None,
    /// Decoding on the engine's I/O workers.
    Loading,
    /// Decoded and in the engine's asset cache: spawning it loads nothing.
    Ready,
    /// It, or something it names, could not be read or decoded; the log says why.
    Failed,
}

impl AssetState {
    pub fn from_raw(raw: u32) -> Self {
        match raw {
            ACKEE_ASSET_LOADING => Self::Loading,
            ACKEE_ASSET_READY => Self::Ready,
            ACKEE_ASSET_FAILED => Self::Failed,
            _ => Self::None,
        }
    }

    /// Whether the preload is over, one way or the other.
    pub fn is_done(self) -> bool {
        matches!(self, Self::Ready | Self::Failed)
    }
}

impl Context<'_> {
    /// Whether the engine has the pause and the time scale (ABI 1.23).
    pub fn has_time_control(&self) -> bool {
        self.api().abi_minor >= ACKEE_TIME_CONTROL_MINOR
    }

    /// Pauses (true) or unpauses the game's clock from the next frame on. False where the
    /// engine refused: in a network session, in a parallel tick, or on an older engine.
    pub fn set_paused(&mut self, paused: bool) -> bool {
        if !self.has_time_control() {
            return false;
        }
        // SAFETY: calling an engine function with the engine-provided host pointer.
        unsafe { (self.api().time_set_paused)(self.raw.host, paused) == ACKEE_OK }
    }

    /// Whether the game's clock is paused.
    pub fn paused(&self) -> bool {
        // SAFETY: as above.
        self.has_time_control() && unsafe { (self.api().time_paused)(self.raw.host) }
    }

    /// Runs the game's clock at `scale` times real time from the next frame on: finite, in
    /// [0, 100]. False where the engine refused (a scale out of range, a network session, a
    /// parallel tick, an older engine); the scale is then as it was.
    pub fn set_time_scale(&mut self, scale: f32) -> bool {
        if !self.has_time_control() {
            return false;
        }
        // SAFETY: as above.
        unsafe { (self.api().time_set_scale)(self.raw.host, scale) == ACKEE_OK }
    }

    /// The game clock's scale: 1 is real time.
    pub fn time_scale(&self) -> f32 {
        if !self.has_time_control() {
            return 1.0;
        }
        // SAFETY: as above.
        unsafe { (self.api().time_scale)(self.raw.host) }
    }

    /// The real duration of the frame in seconds, whatever the pause and the scale say: what a
    /// pause menu animates by while `dt` is zero.
    pub fn real_dt(&self) -> f32 {
        if !self.has_time_control() {
            return 0.0;
        }
        // SAFETY: as above.
        unsafe { (self.api().time_real_delta)(self.raw.host) }
    }

    /// Whether the engine preloads assets (ABI 1.23).
    pub fn has_preload(&self) -> bool {
        self.api().abi_minor >= ACKEE_PRELOAD_MINOR
    }

    /// Asks the engine to preload each of `paths` (relative to the asset directory) on its I/O
    /// workers. Returns how many it took; a path already asked for counts, as asking again does
    /// nothing.
    pub fn preload(&mut self, paths: &[&str]) -> u32 {
        if !self.has_preload() {
            return 0;
        }
        let mut taken = 0;
        for path in paths {
            // SAFETY: `path` is valid for its length.
            let status = unsafe {
                (self.api().asset_preload)(self.raw.host, path.as_ptr().cast(), path.len())
            };
            taken += u32::from(status == ACKEE_OK);
        }
        taken
    }

    /// How far a preload of `path` got.
    pub fn asset_state(&self, path: &str) -> AssetState {
        if !self.has_preload() {
            return AssetState::None;
        }
        // SAFETY: `path` is valid for its length.
        AssetState::from_raw(unsafe {
            (self.api().asset_state)(self.raw.host, path.as_ptr().cast(), path.len())
        })
    }

    /// How much of a list of preloads is over (ready or failed), from 0 to 1: the share of the
    /// list, for a loading screen's bar. 1 for an empty list.
    pub fn preload_progress(&self, paths: &[&str]) -> f32 {
        if paths.is_empty() {
            return 1.0;
        }
        let done = paths
            .iter()
            .filter(|path| self.asset_state(path).is_done())
            .count() as u32;
        done as f32 / paths.len() as u32 as f32
    }
}

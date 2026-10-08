//! The mix, sound containers and music (ABI 1.27, Phase 40).
//!
//! A project names its own buses, ducking, snapshots and occlusion in `ackee.toml`; gameplay
//! finds a bus by name ([`Context::find_bus`]), filters buses and loops, blends snapshots, plays
//! sound containers (`*.sound.ron`: one name for a set of variations, chosen from the seeded
//! sound random numbers) and drives music on the beat (`*.music.ron`). Each call applies at the
//! end of the frame with every other audio change and is a line in the game report.
//!
//! On an engine older than 1.27 every call does nothing and answers `false`, `None` or a dead
//! [`Sound`].

use ackee_script_api::*;
use glam::Vec3;

use crate::{Bus, Context, Sound};

/// A mixer bus: one of the four fixed ones ([`Bus`]), or one the project adds, found by name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BusId(pub u32);

impl From<Bus> for BusId {
    fn from(bus: Bus) -> Self {
        Self(bus as u32)
    }
}

/// Where a musical change lands.
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Quantize {
    /// At once.
    Now = ACKEE_QUANTIZE_NOW,
    /// On the next beat of the music that can be heard.
    Beat = ACKEE_QUANTIZE_BEAT,
    /// On the next bar line.
    #[default]
    Bar = ACKEE_QUANTIZE_BAR,
}

impl Context<'_> {
    /// Whether the host has the ABI 1.27 calls: the mix, sound containers and music.
    pub fn has_heard(&self) -> bool {
        self.api().abi_minor >= ACKEE_HEARD_MINOR
    }

    /// The bus called `name`: one of the fixed four or one of the project's own
    /// (`[[audio.bus]]`); `None` for a name that is no bus.
    pub fn find_bus(&self, name: &str) -> Option<BusId> {
        if !self.has_heard() {
            return None;
        }
        // SAFETY: `name` is valid for its length.
        let index =
            unsafe { (self.api().audio_bus_find)(self.raw.host, name.as_ptr().cast(), name.len()) };
        u32::try_from(index).ok().map(BusId)
    }

    /// Sends `bus`'s filters towards a low-pass at `low_pass` Hz and a high-pass at
    /// `high_pass` Hz over `seconds` (20000 and up, and 0, are off). A snapshot playing applies
    /// on top.
    pub fn set_bus_filter(
        &mut self,
        bus: impl Into<BusId>,
        low_pass: f32,
        high_pass: f32,
        seconds: f32,
    ) -> bool {
        if !self.has_heard() {
            return false;
        }
        // SAFETY: no pointers.
        unsafe {
            (self.api().audio_bus_filter_set)(
                self.raw.host,
                bus.into().0,
                low_pass,
                high_pass,
                seconds,
            ) == ACKEE_OK
        }
    }

    /// Sends one of the project's snapshots (`[audio.snapshots.<name>]`) towards `weight` (0
    /// out, 1 all the way in) over `seconds`; `false` for a name the project has none of.
    pub fn blend_snapshot(&mut self, name: &str, weight: f32, seconds: f32) -> bool {
        if !self.has_heard() {
            return false;
        }
        // SAFETY: `name` is valid for its length.
        unsafe {
            (self.api().audio_snapshot_blend)(
                self.raw.host,
                name.as_ptr().cast(),
                name.len(),
                weight,
                seconds,
            ) == ACKEE_OK
        }
    }

    /// Sends a loop's or a positional sound's own filters towards `low_pass` and `high_pass`
    /// over `seconds`; occlusion's low-pass goes on top.
    pub fn set_sound_filter(
        &mut self,
        sound: Sound,
        low_pass: f32,
        high_pass: f32,
        seconds: f32,
    ) -> bool {
        if !self.has_heard() {
            return false;
        }
        // SAFETY: no pointers.
        unsafe {
            (self.api().sound_filter_set)(self.raw.host, sound.0, low_pass, high_pass, seconds)
                == ACKEE_OK
        }
    }

    /// Plays a voice of the sound container at `path` (a `*.sound.ron` asset) at `volume`
    /// times what it chooses; stopped like a loop, with [`Context::stop_loop`].
    pub fn play_container(&mut self, path: &str, volume: f32) -> Sound {
        if !self.has_heard() {
            return Sound(0);
        }
        // SAFETY: `path` is valid for its length.
        Sound(unsafe {
            (self.api().sound_container_play)(
                self.raw.host,
                path.as_ptr().cast(),
                path.len(),
                volume,
            )
        })
    }

    /// [`Context::play_container`] at a point, heard as the container's `spatial` says.
    pub fn play_container_at(&mut self, path: &str, position: Vec3, volume: f32) -> Sound {
        if !self.has_heard() {
            return Sound(0);
        }
        let position = AckeeVec3 {
            x: position.x,
            y: position.y,
            z: position.z,
        };
        // SAFETY: `path` is valid for its length; `position` is readable.
        Sound(unsafe {
            (self.api().sound_container_play_at)(
                self.raw.host,
                path.as_ptr().cast(),
                path.len(),
                &position,
                volume,
            )
        })
    }

    /// Plays the `*.music.ron` track at `path` on `at` of the one playing, fading that one out
    /// over `fade` seconds from there.
    pub fn play_music(&mut self, path: &str, at: Quantize, fade: f32) -> bool {
        if !self.has_heard() {
            return false;
        }
        // SAFETY: `path` is valid for its length.
        unsafe {
            (self.api().music_play)(
                self.raw.host,
                path.as_ptr().cast(),
                path.len(),
                at as u32,
                fade,
            ) == ACKEE_OK
        }
    }

    /// Plays a one-shot on `at` of the music, on the music's bus.
    pub fn music_stinger(&mut self, path: &str, at: Quantize, volume: f32) -> bool {
        if !self.has_heard() {
            return false;
        }
        // SAFETY: `path` is valid for its length.
        unsafe {
            (self.api().music_stinger)(
                self.raw.host,
                path.as_ptr().cast(),
                path.len(),
                at as u32,
                volume,
            ) == ACKEE_OK
        }
    }

    /// Sends the music's intensity towards `value` (0 to 1) over `seconds`.
    pub fn set_music_intensity(&mut self, value: f32, seconds: f32) {
        if self.has_heard() {
            // SAFETY: no pointers.
            unsafe { (self.api().music_intensity_set)(self.raw.host, value, seconds) }
        }
    }

    /// Fades the music out over `fade` seconds from `at` of what is playing.
    pub fn stop_music(&mut self, at: Quantize, fade: f32) {
        if self.has_heard() {
            // SAFETY: no pointers.
            unsafe { (self.api().music_stop)(self.raw.host, at as u32, fade) }
        }
    }
}

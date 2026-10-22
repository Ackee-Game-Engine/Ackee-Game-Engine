//! Reverb on a mixer bus (ABI 1.19).
//!
//! Every bus carries a reverb, off until something turns it up. A scene's `reverb_zone`s drive
//! the [`Bus::Ambience`] and [`Bus::Sfx`] buses from where the active camera stands;
//! [`Context::set_bus_reverb`] takes a bus from the zones and [`Context::clear_bus_reverb`]
//! gives it back. Both apply at the end of the frame with every other audio change and are
//! recorded in the game report.
//!
//! On an engine older than 1.19 both calls do nothing and answer `false`.

use ackee_script_api::*;

use crate::Context;

/// A mixer bus.
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Bus {
    /// The master, which carries the other three.
    Master = ACKEE_BUS_MASTER,
    /// The ambience beds.
    Ambience = ACKEE_BUS_AMBIENCE,
    /// One-shots and loops, unless another bus is named.
    Sfx = ACKEE_BUS_SFX,
    /// The music.
    Music = ACKEE_BUS_MUSIC,
}

/// A bus's reverb: how much, how long it rings, how dull its tail is and how late it starts.
///
/// The presets are the engine's own (`ackee_audio::ReverbPreset`), number for number.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Reverb {
    /// Dry to wet, 0 to 1, at equal power. 0 is no reverb.
    pub mix: f32,
    /// The decay, 0 to 0.98: 0.55 rings about 0.35 s, 0.88 about 1.7 s.
    pub feedback: f32,
    /// How much faster the highs die, 0 to 1.
    pub damping: f32,
    /// Seconds before the reverb starts, 0 to 0.25.
    pub pre_delay: f32,
}

impl Reverb {
    /// No reverb.
    pub const OFF: Reverb = Reverb::new(0.0, 0.5, 0.5, 0.0);
    /// A drift or a corridor: close walls, short and dull.
    pub const TUNNEL: Reverb = Reverb::new(0.25, 0.55, 0.6, 0.008);
    /// A timbered room: a lift station, a landing.
    pub const STATION: Reverb = Reverb::new(0.2, 0.45, 0.5, 0.012);
    /// A big room of rock: a stope, a hall.
    pub const STOPE: Reverb = Reverb::new(0.35, 0.75, 0.4, 0.025);
    /// A small stone room with a high roof.
    pub const CHAPEL: Reverb = Reverb::new(0.4, 0.85, 0.5, 0.02);
    /// Far walls and a long, bright tail.
    pub const CAVERN: Reverb = Reverb::new(0.45, 0.88, 0.3, 0.045);
    /// The presets in the engine's order (and a scene's `preset` numbering): tunnel, station,
    /// stope, chapel, cavern.
    pub const PRESETS: [Reverb; 5] = [
        Reverb::TUNNEL,
        Reverb::STATION,
        Reverb::STOPE,
        Reverb::CHAPEL,
        Reverb::CAVERN,
    ];

    pub const fn new(mix: f32, feedback: f32, damping: f32, pre_delay: f32) -> Self {
        Self {
            mix,
            feedback,
            damping,
            pre_delay,
        }
    }
}

impl Default for Reverb {
    fn default() -> Self {
        Self::OFF
    }
}

impl Context<'_> {
    /// Whether the host has the bus reverb calls.
    pub fn has_bus_reverb(&self) -> bool {
        self.api().abi_minor >= ACKEE_REVERB_MINOR
    }

    /// Sends `bus`'s reverb towards `reverb`, linearly over `seconds` (zero for at once), and
    /// keeps the scene's reverb zones off the bus until [`Context::clear_bus_reverb`].
    /// [`Reverb::OFF`] silences it and still holds the bus. Out-of-range numbers are clamped.
    /// `false` on a host without the call, or in a parallel tick.
    pub fn set_bus_reverb(&mut self, bus: Bus, reverb: Reverb, seconds: f32) -> bool {
        if !self.has_bus_reverb() {
            return false;
        }
        // SAFETY: no pointers.
        unsafe {
            (self.api().sound_set_reverb)(
                self.raw.host,
                bus as u32,
                reverb.mix,
                reverb.feedback,
                reverb.damping,
                reverb.pre_delay,
                seconds,
            ) == ACKEE_OK
        }
    }

    /// Whether the host has the ABI 1.26 calls: bus volumes, overlap queries and
    /// [`Context::resize_character`].
    pub fn has_shipshape(&self) -> bool {
        self.api().abi_minor >= ACKEE_SHIPSHAPE_MINOR
    }

    /// Sets `bus`'s volume (1 as mixed, 0 silent) at the end of the frame; the player's
    /// settings keep it, so it is set again at the next start: an options menu's slider.
    /// `false` on a host without the call.
    /// A project's own bus, found with [`Context::find_bus`], works too.
    pub fn set_bus_volume(&mut self, bus: impl Into<crate::BusId>, volume: f32) -> bool {
        if !self.has_shipshape() {
            return false;
        }
        // SAFETY: no pointers.
        unsafe {
            (self.api().audio_bus_volume_set)(self.raw.host, bus.into().0, volume) == ACKEE_OK
        }
    }

    /// `bus`'s volume as last set (1 until it is, and on a host without the call).
    pub fn bus_volume(&self, bus: impl Into<crate::BusId>) -> f32 {
        if !self.has_shipshape() {
            return 1.0;
        }
        // SAFETY: no pointers.
        unsafe { (self.api().audio_bus_volume_get)(self.raw.host, bus.into().0) }
    }

    /// Hands `bus`'s reverb back to the scene's reverb zones, easing over `seconds` to what
    /// they give it (nothing, for the master and music buses, which no zone drives).
    pub fn clear_bus_reverb(&mut self, bus: Bus, seconds: f32) -> bool {
        if !self.has_bus_reverb() {
            return false;
        }
        // SAFETY: no pointers.
        unsafe { (self.api().sound_clear_reverb)(self.raw.host, bus as u32, seconds) == ACKEE_OK }
    }
}

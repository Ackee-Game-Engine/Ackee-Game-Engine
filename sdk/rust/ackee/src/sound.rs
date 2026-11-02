//! Positional sounds (ABI 1.22): a sound at a point in the world, or on a moving entity,
//! heard from the active camera.
//!
//! [`Context::play_sound_at`] plays a sound at a point and returns its [`Sound`] handle; it is
//! panned by which side of the camera it is on and quieter with distance, as its [`Spatial`]
//! says, and plays on a bus like any other sound, so the bus's volume and reverb apply.
//! [`Context::attach_sound`] makes it follow an entity. A looping one is changed and stopped
//! with the loop calls ([`Context::set_loop_volume`], [`Context::stop_loop`]). Every one goes
//! in the game report's sound lines with its position.
//!
//! On an engine older than 1.22 nothing plays and the handle is zero.

use ackee_script_api::*;
use glam::Vec3;

use crate::{Bus, Context, Entity, Sound};

/// How a positional sound fades between its minimum and maximum distances.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Rolloff {
    /// The inverse-distance law of a real point source, eased to reach silence at the maximum.
    #[default]
    Inverse,
    /// Full volume at the minimum, falling in a straight line to silence at the maximum.
    Linear,
    /// Falling evenly in decibels, 0 dB at the minimum to -60 dB at the maximum, then silence
    /// (ABI 1.51; an older engine hears it as [`Rolloff::Inverse`]).
    Logarithmic,
    /// A curve the project draws (`[[audio.attenuation]]`), by the number
    /// [`Context::find_audio_curve`] gives (ABI 1.51; an older engine hears it as
    /// [`Rolloff::Inverse`]).
    Curve(u8),
}

impl Rolloff {
    /// The ABI's number for it (`ACKEE_ROLLOFF_*`).
    pub fn raw(self) -> u32 {
        match self {
            Rolloff::Inverse => ACKEE_ROLLOFF_INVERSE,
            Rolloff::Linear => ACKEE_ROLLOFF_LINEAR,
            Rolloff::Logarithmic => ACKEE_ROLLOFF_LOGARITHMIC,
            Rolloff::Curve(curve) => ACKEE_ROLLOFF_CURVE_BASE + u32::from(curve),
        }
    }
}

/// How a positional sound is heard.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Spatial {
    /// Metres within which it is at full volume.
    pub min_distance: f32,
    /// Metres beyond which it is silent.
    pub max_distance: f32,
    pub rolloff: Rolloff,
    /// The bus it plays on, whose volume and reverb it takes.
    pub bus: Bus,
    /// Loop until stopped, rather than play once.
    pub looping: bool,
}

impl Default for Spatial {
    /// One metre to fifty, inverse, on the effects bus, once: a footstep or a gunshot.
    fn default() -> Self {
        Self {
            min_distance: 1.0,
            max_distance: 50.0,
            rolloff: Rolloff::Inverse,
            bus: Bus::Sfx,
            looping: false,
        }
    }
}

impl Spatial {
    /// Heard from `min_distance` to `max_distance`, with the other settings the defaults.
    pub fn range(min_distance: f32, max_distance: f32) -> Self {
        Self {
            min_distance,
            max_distance,
            ..Self::default()
        }
    }

    /// The same settings, looping.
    pub fn looping(self) -> Self {
        Self {
            looping: true,
            ..self
        }
    }
}

impl Context<'_> {
    /// Whether the engine plays positional sounds (ABI 1.22).
    pub fn has_spatial_sound(&self) -> bool {
        self.api().abi_minor >= ACKEE_SPATIAL_SOUND_MINOR
    }

    /// Plays a sound at `position`, heard from the active camera, and returns its handle (zero
    /// when it did not start). `path` is relative to the asset directory.
    pub fn play_sound_at(
        &mut self,
        path: &str,
        position: Vec3,
        volume: f32,
        spatial: Spatial,
    ) -> Sound {
        if !self.has_spatial_sound() {
            return Sound(0);
        }
        let position = AckeeVec3 {
            x: position.x,
            y: position.y,
            z: position.z,
        };
        let raw = AckeeSoundSpatial {
            min_distance: spatial.min_distance,
            max_distance: spatial.max_distance,
            rolloff: spatial.rolloff.raw(),
            bus: spatial.bus as u32,
            flags: if spatial.looping { ACKEE_SOUND_LOOP } else { 0 },
        };
        // SAFETY: `path` is valid for its length; `position` and `raw` are readable.
        let handle = unsafe {
            (self.api().sound_play_at)(
                self.raw.host,
                path.as_ptr().cast(),
                path.len(),
                &position,
                volume,
                &raw,
            )
        };
        Sound(handle)
    }

    /// Makes a positional sound follow `entity`: where the entity is at the end of every frame.
    /// False for an entity that is not alive, a handle that is zero, or an older engine.
    pub fn attach_sound(&mut self, sound: Sound, entity: Entity) -> bool {
        if !self.has_spatial_sound() {
            return false;
        }
        // SAFETY: no pointers.
        unsafe { (self.api().sound_attach)(self.raw.host, sound.0, entity.0) == ACKEE_OK }
    }
}

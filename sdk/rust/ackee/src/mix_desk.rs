//! The mix desk (ABI 1.51, Phase 83): control buses, any sound on the beat, a positional
//! sound's shape, the project's attenuation curves, headphones and middleware.
//!
//! A project's `[[audio.control]]` buses move bus volumes and filters on the fixed tick:
//! [`Context::set_control`] sets a value bus, [`Context::gate_control`] opens or closes an
//! envelope's gate, [`Context::control`] reads any. [`Context::play_on_beat`] plays a sound on
//! the music's next beat or bar. [`Context::set_sound_shape`] makes a positional sound come
//! from a sphere, a box, a capsule or a cone; [`Rolloff::Logarithmic`] and a project curve
//! ([`Context::find_audio_curve`]) are more ways for one to fade. [`Context::set_headphones`]
//! turns binaural sound on, kept in the player's settings. Each change applies at the end of
//! the frame with the loops, in order, and (headphones and middleware apart) is a line in the
//! game report.
//!
//! Middleware (`[audio.middleware]`, FMOD or Wwise) is told about events and parameters
//! ([`Context::post_middleware_event`] and friends); nothing it does is in the game report.
//!
//! On an engine older than 1.51 every call does nothing and answers `false`, `None` or a dead
//! [`Sound`].

use ackee_script_api::*;
use glam::{Quat, Vec3};

use crate::music::BusId;
use crate::{Context, Entity, Quantize, Rolloff, Sound};

/// What a positional sound comes from ([`Context::set_sound_shape`]). Metres and degrees.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum SoundShape {
    /// A point: the shape a sound has until one is set.
    #[default]
    Point,
    /// A ball round the sound: full volume inside, heard from its surface outside.
    Sphere { radius: f32 },
    /// A box of half extents turned by a rotation, centred on the sound.
    Box { half_extents: Vec3, rotation: Quat },
    /// A segment `half_height` either way along the rotation's Y, `radius` round it.
    Capsule {
        radius: f32,
        half_height: f32,
        rotation: Quat,
    },
    /// A point facing `forward`: full volume within `inner_degrees` (the whole cone's angle),
    /// `outer_gain` (linear) beyond `outer_degrees`, eased between.
    Cone {
        forward: Vec3,
        inner_degrees: f32,
        outer_degrees: f32,
        outer_gain: f32,
    },
}

impl SoundShape {
    /// The shape as the ABI carries it.
    pub fn raw(self) -> AckeeSoundShape {
        let v3 = |v: Vec3| AckeeVec3 {
            x: v.x,
            y: v.y,
            z: v.z,
        };
        let quat = |q: Quat| AckeeQuat {
            x: q.x,
            y: q.y,
            z: q.z,
            w: q.w,
        };
        let mut raw = AckeeSoundShape {
            struct_size: size_of::<AckeeSoundShape>() as u32,
            kind: ACKEE_SOUND_SHAPE_POINT,
            radius: 0.0,
            half_height: 0.0,
            half_extents: v3(Vec3::ZERO),
            rotation: quat(Quat::IDENTITY),
            forward: v3(Vec3::NEG_Z),
            inner_degrees: 0.0,
            outer_degrees: 0.0,
            outer_gain: 1.0,
        };
        match self {
            SoundShape::Point => {}
            SoundShape::Sphere { radius } => {
                raw.kind = ACKEE_SOUND_SHAPE_SPHERE;
                raw.radius = radius;
            }
            SoundShape::Box {
                half_extents,
                rotation,
            } => {
                raw.kind = ACKEE_SOUND_SHAPE_BOX;
                raw.half_extents = v3(half_extents);
                raw.rotation = quat(rotation);
            }
            SoundShape::Capsule {
                radius,
                half_height,
                rotation,
            } => {
                raw.kind = ACKEE_SOUND_SHAPE_CAPSULE;
                raw.radius = radius;
                raw.half_height = half_height;
                raw.rotation = quat(rotation);
            }
            SoundShape::Cone {
                forward,
                inner_degrees,
                outer_degrees,
                outer_gain,
            } => {
                raw.kind = ACKEE_SOUND_SHAPE_CONE;
                raw.forward = v3(forward);
                raw.inner_degrees = inner_degrees;
                raw.outer_degrees = outer_degrees;
                raw.outer_gain = outer_gain;
            }
        }
        raw
    }
}

fn abi_str(text: &str) -> AckeeStr {
    AckeeStr {
        data: text.as_ptr().cast(),
        length: text.len(),
    }
}

fn abi_entity(entity: Option<Entity>) -> AckeeEntity {
    entity.map_or(AckeeEntity::default(), |e| e.0)
}

impl Context<'_> {
    /// Whether the host has the ABI 1.51 mix desk calls.
    pub fn has_mix_desk(&self) -> bool {
        self.api().abi_minor >= ACKEE_MIX_DESK_MINOR
    }

    /// Sets the value control bus `name` (`source = "value"`) at the end of the frame. False
    /// for a name that is no value control bus, a value that is not finite, and on an older
    /// host.
    pub fn set_control(&mut self, name: &str, value: f32) -> bool {
        self.has_mix_desk() && host_call!(self, audio_control_set, abi_str(name), value)
    }

    /// Opens (`on`) or closes the envelope control bus `name`'s gate at the end of the frame.
    /// False for a name that is no envelope control bus, and on an older host.
    pub fn gate_control(&mut self, name: &str, on: bool) -> bool {
        self.has_mix_desk() && host_call!(self, audio_control_gate, abi_str(name), on)
    }

    /// The control bus `name`'s value now (a set or a gate asked for this frame shows from the
    /// next); `None` for a name no control bus has, and on an older host.
    pub fn control(&self, name: &str) -> Option<f32> {
        if !self.has_mix_desk() {
            return None;
        }
        let value = host_call!(self, audio_control_get, abi_str(name));
        (!value.is_nan()).then_some(value)
    }

    /// Plays the sound at `path` once on `bus` at `volume`, starting on the music's next beat
    /// or bar (`at`), at once with no music; a dead [`Sound`] when it was refused or on an
    /// older host.
    pub fn play_on_beat(
        &mut self,
        bus: impl Into<BusId>,
        path: &str,
        volume: f32,
        at: Quantize,
    ) -> Sound {
        if !self.has_mix_desk() {
            return Sound(0);
        }
        let bus = bus.into().0;
        Sound(host_call!(
            self,
            sound_play_quantized,
            bus,
            abi_str(path),
            volume,
            at as u32
        ))
    }

    /// Gives a positional sound a shape at the end of the frame ([`SoundShape::Point`] makes it
    /// a point again). False for a dead sound, a value that is not finite, and on an older host.
    pub fn set_sound_shape(&mut self, sound: Sound, shape: SoundShape) -> bool {
        if !self.has_mix_desk() {
            return false;
        }
        let raw = shape.raw();
        host_call!(self, sound_shape_set, sound.0, &raw)
    }

    /// The rolloff that falls as the project's attenuation curve `name` draws
    /// (`[[audio.attenuation]]`); `None` for a name no curve has, and on an older host.
    pub fn find_audio_curve(&self, name: &str) -> Option<Rolloff> {
        if !self.has_mix_desk() {
            return None;
        }
        let curve = host_call!(self, audio_curve_find, abi_str(name));
        u8::try_from(curve).ok().map(Rolloff::Curve)
    }

    /// Binaural sound for headphones on or off, kept in the player's settings; positional
    /// sounds started from the end of the frame are heard through it. Nothing on an older host.
    pub fn set_headphones(&mut self, on: bool) {
        if self.has_mix_desk() {
            host_call!(self, audio_hrtf_set, on);
        }
    }

    /// Whether sound is binaural (the player's setting, else the project's); `false` on an
    /// older host.
    pub fn headphones(&self) -> bool {
        self.has_mix_desk() && host_call!(self, audio_hrtf_get)
    }

    /// Posts the middleware event `event` at the end of the frame, on `on` (an entity the
    /// engine then places as a middleware object every frame) or on no object. The engine's
    /// number for it, to stop it with; `None` without middleware, for an entity that is not
    /// alive, and on an older host. Not in the game report.
    pub fn post_middleware_event(&mut self, event: &str, on: Option<Entity>) -> Option<u32> {
        if !self.has_mix_desk() {
            return None;
        }
        let id = host_call!(self, audio_middleware_post, abi_str(event), abi_entity(on));
        (id != 0).then_some(id)
    }

    /// Stops a posted middleware event, fading over `fade` seconds.
    pub fn stop_middleware_event(&mut self, playing: u32, fade: f32) {
        if self.has_mix_desk() {
            host_call!(self, audio_middleware_stop, playing, fade);
        }
    }

    /// Sets the middleware parameter (FMOD) or RTPC (Wwise) `name` on `on`, or globally for
    /// `None`, at the end of the frame.
    pub fn set_middleware_parameter(&mut self, name: &str, value: f32, on: Option<Entity>) {
        if self.has_mix_desk() {
            host_call!(
                self,
                audio_middleware_parameter,
                abi_str(name),
                value,
                abi_entity(on)
            );
        }
    }
}

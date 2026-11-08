//! ABI 1.51 engine functions: the mix desk of Phase 83 (ADR 0108) from gameplay.
//!
//! Every change posts an [`AudioRequest`] of its own into the frame's
//! [`EngineRequests`](ackee_scene::EngineRequests), which the engine applies at the end of the
//! frame with the loops, in the order it was asked for (`ackee_engine::mix_desk::apply_request`);
//! the rows are `host`, so a parallel tick refuses them as it refuses 1.27's calls. What is
//! answered at once (whether a control bus is of the kind a call moves, a sound's handle, the
//! engine's number for a middleware event) comes from the record and the
//! [`MiddlewareIds`] counter, never from the device or the middleware, so a run answers the
//! same with and without them.

use ackee_ecs::{Entity, World};
use ackee_scene::{AudioRequest, MiddlewareIds, SoundShapeRequest};
use ackee_script_api::*;

use crate::api::HostState;
use crate::api_gameplay::requests;
use crate::from_abi_entity;

fn post(world: &mut World, request: AudioRequest) {
    requests(world).audio.push(request);
}

pub(crate) fn audio_control_set(
    _: &mut HostState,
    world: &mut World,
    name: &str,
    value: f32,
) -> bool {
    let known = world
        .resource::<ackee_audio::Audio>()
        .is_some_and(|audio| audio.modulation().is_value(name));
    if !known || !value.is_finite() {
        return false;
    }
    post(
        world,
        AudioRequest::ControlSet {
            name: name.to_owned(),
            value,
        },
    );
    true
}

pub(crate) fn audio_control_gate(
    _: &mut HostState,
    world: &mut World,
    name: &str,
    on: bool,
) -> bool {
    let known = world
        .resource::<ackee_audio::Audio>()
        .is_some_and(|audio| audio.modulation().is_envelope(name));
    if !known {
        return false;
    }
    post(
        world,
        AudioRequest::ControlGate {
            name: name.to_owned(),
            on,
        },
    );
    true
}

pub(crate) fn audio_control_get(_: &mut HostState, world: &mut World, name: &str) -> f32 {
    world
        .resource::<ackee_audio::Audio>()
        .and_then(|audio| audio.modulation().get(name).map(|bus| bus.value()))
        .unwrap_or(f32::NAN)
}

pub(crate) fn sound_play_quantized(
    _: &mut HostState,
    world: &mut World,
    bus: u32,
    path: &str,
    volume: f32,
    quantize: u32,
) -> u32 {
    let (Some(bus), Some(quantize)) = (
        crate::api_audio::bus(bus),
        crate::api_audio::quantize(quantize),
    ) else {
        return 0;
    };
    if path.is_empty() || !volume.is_finite() {
        return 0;
    }
    // From the audio's own counter, as a loop's handle is, so that ids stay one run of numbers.
    let Some(audio) = world.resource_mut::<ackee_audio::Audio>() else {
        return 0;
    };
    let handle = audio.next_handle().0;
    post(
        world,
        AudioRequest::Quantized {
            handle,
            bus,
            path: path.to_owned(),
            volume: volume.max(0.0),
            quantize,
        },
    );
    handle
}

/// The shape a module passed, as a request carries it; `None` for a kind that is none or a
/// value that is not finite. A rotation of all zeros is none.
pub(crate) fn sound_shape(shape: &AckeeSoundShape) -> Option<SoundShapeRequest> {
    let finite = |values: &[f32]| values.iter().all(|v| v.is_finite());
    let v3 = |v: AckeeVec3| [v.x, v.y, v.z];
    let rotation = |q: AckeeQuat| match [q.x, q.y, q.z, q.w] {
        [0.0, 0.0, 0.0, 0.0] => [0.0, 0.0, 0.0, 1.0],
        q => q,
    };
    let q = shape.rotation;
    let rotation_ok = finite(&[q.x, q.y, q.z, q.w]);
    match shape.kind {
        ACKEE_SOUND_SHAPE_POINT => Some(SoundShapeRequest::Point),
        ACKEE_SOUND_SHAPE_SPHERE => finite(&[shape.radius]).then_some(SoundShapeRequest::Sphere {
            radius: shape.radius.max(0.0),
        }),
        ACKEE_SOUND_SHAPE_BOX => {
            let half = v3(shape.half_extents);
            (finite(&half) && rotation_ok).then(|| SoundShapeRequest::Box {
                half_extents: half.map(f32::abs),
                rotation: rotation(q),
            })
        }
        ACKEE_SOUND_SHAPE_CAPSULE => (finite(&[shape.radius, shape.half_height]) && rotation_ok)
            .then(|| SoundShapeRequest::Capsule {
                radius: shape.radius.max(0.0),
                half_height: shape.half_height.abs(),
                rotation: rotation(q),
            }),
        ACKEE_SOUND_SHAPE_CONE => {
            let forward = v3(shape.forward);
            let angles = [shape.inner_degrees, shape.outer_degrees, shape.outer_gain];
            (finite(&forward) && finite(&angles)).then(|| SoundShapeRequest::Cone {
                forward,
                inner: shape.inner_degrees.clamp(0.0, 360.0),
                outer: shape.outer_degrees.clamp(0.0, 360.0),
                outer_gain: shape.outer_gain.max(0.0),
            })
        }
        _ => None,
    }
}

pub(crate) fn sound_shape_set(
    _: &mut HostState,
    world: &mut World,
    sound: u32,
    shape: AckeeSoundShape,
) -> bool {
    let Some(shape) = sound_shape(&shape).filter(|_| sound != 0) else {
        return false;
    };
    post(
        world,
        AudioRequest::Shape {
            handle: sound,
            shape,
        },
    );
    true
}

pub(crate) fn audio_curve_find(name: &str) -> i32 {
    ackee_audio::attenuation::curve_named(name).map_or(-1, i32::from)
}

pub(crate) fn audio_hrtf_set(_: &mut HostState, world: &mut World, on: bool) {
    // Kept in the player's settings at once, as `audio_bus_volume_set` keeps a bus's volume.
    if let Some(settings) = world.resource_mut::<ackee_scene::PlayerSettings>() {
        let value = if on { 1.0 } else { 0.0 };
        if settings.values.get(ackee_audio::HRTF_SETTING) != Some(&value) {
            settings
                .values
                .insert(ackee_audio::HRTF_SETTING.into(), value);
            settings.dirty = true;
        }
    }
    post(world, AudioRequest::Hrtf(on));
}

pub(crate) fn audio_hrtf_get(_: &mut HostState, world: &mut World) -> bool {
    world
        .resource::<ackee_scene::PlayerSettings>()
        .and_then(|settings| settings.values.get(ackee_audio::HRTF_SETTING).copied())
        .map(|value| value != 0.0)
        .or_else(|| world.resource::<ackee_audio::Audio>().map(|a| a.hrtf()))
        .unwrap_or(false)
}

/// The entity a middleware call names: `Some(None)` for null (no object), `None` for one that
/// is not alive.
fn middleware_entity(world: &World, entity: AckeeEntity) -> Option<Option<Entity>> {
    if entity == AckeeEntity::default() {
        return Some(None);
    }
    let entity = from_abi_entity(entity);
    world.is_alive(entity).then_some(Some(entity))
}

pub(crate) fn audio_middleware_post(
    _: &mut HostState,
    world: &mut World,
    event: &str,
    entity: AckeeEntity,
) -> u32 {
    let Some(entity) = middleware_entity(world, entity) else {
        return 0;
    };
    if event.is_empty() {
        return 0;
    }
    let Some(id) = world
        .resource_mut::<MiddlewareIds>()
        .map(MiddlewareIds::take)
    else {
        return 0;
    };
    post(
        world,
        AudioRequest::MiddlewarePost {
            id,
            event: event.to_owned(),
            entity,
        },
    );
    id
}

pub(crate) fn audio_middleware_stop(_: &mut HostState, world: &mut World, playing: u32, fade: f32) {
    if playing == 0 || world.resource::<MiddlewareIds>().is_none() {
        return;
    }
    let fade = if fade.is_finite() { fade.max(0.0) } else { 0.0 };
    post(world, AudioRequest::MiddlewareStop { id: playing, fade });
}

pub(crate) fn audio_middleware_parameter(
    _: &mut HostState,
    world: &mut World,
    name: &str,
    value: f32,
    entity: AckeeEntity,
) {
    let Some(entity) = middleware_entity(world, entity) else {
        return;
    };
    if name.is_empty() || !value.is_finite() || world.resource::<MiddlewareIds>().is_none() {
        return;
    }
    post(
        world,
        AudioRequest::MiddlewareParameter {
            name: name.to_owned(),
            value,
            entity,
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shape(kind: u32) -> AckeeSoundShape {
        AckeeSoundShape {
            struct_size: size_of::<AckeeSoundShape>() as u32,
            kind,
            radius: 2.0,
            half_height: -1.5,
            half_extents: AckeeVec3 {
                x: -1.0,
                y: 2.0,
                z: 3.0,
            },
            rotation: AckeeQuat {
                x: 0.0,
                y: 0.0,
                z: 0.0,
                w: 0.0,
            },
            forward: AckeeVec3 {
                x: 0.0,
                y: 0.0,
                z: -1.0,
            },
            inner_degrees: 60.0,
            outer_degrees: 400.0,
            outer_gain: 0.25,
        }
    }

    #[test]
    fn a_shape_is_what_its_kind_names_and_nothing_else_is_one() {
        assert_eq!(
            sound_shape(&shape(ACKEE_SOUND_SHAPE_POINT)),
            Some(SoundShapeRequest::Point)
        );
        assert_eq!(
            sound_shape(&shape(ACKEE_SOUND_SHAPE_SPHERE)),
            Some(SoundShapeRequest::Sphere { radius: 2.0 })
        );
        assert_eq!(
            sound_shape(&shape(ACKEE_SOUND_SHAPE_BOX)),
            Some(SoundShapeRequest::Box {
                half_extents: [1.0, 2.0, 3.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
            }),
            "half extents are sizes, and no rotation is none"
        );
        assert_eq!(
            sound_shape(&shape(ACKEE_SOUND_SHAPE_CAPSULE)),
            Some(SoundShapeRequest::Capsule {
                radius: 2.0,
                half_height: 1.5,
                rotation: [0.0, 0.0, 0.0, 1.0],
            })
        );
        assert_eq!(
            sound_shape(&shape(ACKEE_SOUND_SHAPE_CONE)),
            Some(SoundShapeRequest::Cone {
                forward: [0.0, 0.0, -1.0],
                inner: 60.0,
                outer: 360.0,
                outer_gain: 0.25,
            })
        );
        assert_eq!(sound_shape(&shape(5)), None);
        let mut bad = shape(ACKEE_SOUND_SHAPE_SPHERE);
        bad.radius = f32::NAN;
        assert_eq!(sound_shape(&bad), None);
    }
}

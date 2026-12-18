//! The rest of the scripting API as graph nodes (Phase 36b-36e): physics and ragdolls, the
//! hierarchy, input, the clock, scenes and assets, settings and the display, 3D sound, UI,
//! sprites and particles, terrain, characters, the camera, networking and navigation.
//!
//! Each node goes through the same `AckeeApi` call C++ and Rust code makes, as the nodes in
//! `natives_context` do, so a graph gets exactly what the SDKs get. An entity argument of 0 (a
//! pin's default) means the calling component's entity; a layer mask of 0 means every layer.

use std::ffi::{c_char, c_void};

use ackee_ecs::Entity;
use ackee_reflect::{FunctionFlags, PropertyValue, TypeDesc};
use ackee_script_api::{
    ACKEE_ASSET_FAILED, ACKEE_ASSET_READY, ACKEE_OK, AckeeCharacterMove, AckeeColor,
    AckeeDisplayMode, AckeeEntity, AckeeFootState, AckeeMonitor, AckeeNavHit, AckeeNavPoint,
    AckeeQuat, AckeeQueryItem, AckeeRagdollState, AckeeRayHit, AckeeRect, AckeeScatterPoint,
    AckeeSeason, AckeeShape, AckeeShapeHit, AckeeSoundSpatial, AckeeStatus, AckeeStormCell,
    AckeeStr, AckeeTransform, AckeeVec2, AckeeVec3, AckeeVehicleInput, AckeeVehicleState,
    AckeeVehicleWheel, AckeeWeatherSample, AckeeWindowMode,
};
use ackee_script_api::{
    ACKEE_CLOCK_SIMULATED, ACKEE_NAV_LINK_BIDIRECTIONAL, ACKEE_NAV_LINK_ENABLED,
    ACKEE_NAV_LINK_JOINED, AckeeClock, AckeeNavLink,
};
use ackee_script_api::{ACKEE_MOVE2D_GROUNDED, ACKEE_MOVE2D_MOVED, ACKEE_NO_TILE};
use ackee_script_api::{
    ACKEE_OBSERVE_ADDED, ACKEE_OBSERVE_CHANGED, ACKEE_OBSERVE_EVENT, ACKEE_OBSERVE_REMOVED,
};
use ackee_script_api::{
    ACKEE_PAD_CAP_ADAPTIVE_TRIGGERS, ACKEE_PAD_CAP_HD_HAPTICS, ACKEE_PAD_CAP_MOTION,
    AckeePadMotion, AckeePlayerInfo, AckeeTriggerEffect,
};
use ackee_script_api::{AckeeBinding, AckeeCrowdBands, AckeeImpostor};
use ackee_script_api::{AckeeSmartSlot, AckeeTableCell, AckeeTableRef, AckeeWorldOrigin};

use crate::api::HOST_API;
use crate::natives::{Native, latent, latent_cancel, results};
use crate::natives_context::{ContextFn, context, float, target, text, vec};
use crate::{from_abi_entity, to_abi_entity};

pub(crate) const PURE: FunctionFlags = FunctionFlags::PURE;
pub(crate) const IMPURE: FunctionFlags = FunctionFlags(0);

pub(crate) type Answer = Result<Option<PropertyValue>, String>;

pub(crate) fn entity() -> (&'static str, TypeDesc) {
    ("entity", TypeDesc::Entity)
}

pub(crate) fn v3(value: &PropertyValue) -> AckeeVec3 {
    let [x, y, z, _] = vec(value);
    AckeeVec3 { x, y, z }
}

/// A rotation pin's quaternion; an unset pin (all zeros) is the identity.
pub(crate) fn quat(value: &PropertyValue) -> AckeeQuat {
    match vec(value) {
        [0.0, 0.0, 0.0, 0.0] => AckeeQuat {
            x: 0.0,
            y: 0.0,
            z: 0.0,
            w: 1.0,
        },
        [x, y, z, w] => AckeeQuat { x, y, z, w },
    }
}

pub(crate) fn color(value: &PropertyValue) -> AckeeColor {
    let [r, g, b, a] = vec(value);
    AckeeColor { r, g, b, a }
}

/// A `vec4` pin as a rectangle: x, y, width, height.
pub(crate) fn rect(value: &PropertyValue) -> AckeeRect {
    let [x, y, width, height] = vec(value);
    AckeeRect {
        x,
        y,
        width,
        height,
    }
}

pub(crate) fn boolean(value: &PropertyValue) -> bool {
    matches!(value, PropertyValue::Bool(true))
}

pub(crate) fn int(value: &PropertyValue) -> i32 {
    match value {
        PropertyValue::I32(v) | PropertyValue::Enum(v) => *v,
        PropertyValue::U32(v) => i32::try_from(*v).unwrap_or(i32::MAX),
        _ => 0,
    }
}

/// An index, count or bit set: a negative `i32` is 0.
pub(crate) fn unsigned(value: &PropertyValue) -> u32 {
    match value {
        PropertyValue::U32(v) => *v,
        PropertyValue::I32(v) | PropertyValue::Enum(v) => u32::try_from(*v).unwrap_or(0),
        _ => 0,
    }
}

pub(crate) fn wide(value: &PropertyValue) -> u64 {
    match value {
        PropertyValue::U64(v) => *v,
        PropertyValue::U32(v) => u64::from(*v),
        _ => 0,
    }
}

pub(crate) fn number(value: &PropertyValue) -> f64 {
    match value {
        PropertyValue::F64(v) => *v,
        PropertyValue::F32(v) => f64::from(*v),
        _ => 0.0,
    }
}

/// A layer mask pin: 0 means every layer.
pub(crate) fn mask(value: &PropertyValue) -> u32 {
    match unsigned(value) {
        0 => u32::MAX,
        bits => bits,
    }
}

pub(crate) fn out_v2(v: AckeeVec2) -> PropertyValue {
    PropertyValue::Vec2([v.x, v.y])
}

pub(crate) fn out_v3(v: AckeeVec3) -> PropertyValue {
    PropertyValue::Vec3([v.x, v.y, v.z])
}

pub(crate) fn out_quat(q: AckeeQuat) -> PropertyValue {
    PropertyValue::Quat([q.x, q.y, q.z, q.w])
}

/// An array of entities from an ABI call that counts them (with no buffer) and then fills
/// one.
fn entity_array(fill: impl Fn(*mut AckeeEntity, u32) -> u32) -> PropertyValue {
    let count = fill(std::ptr::null_mut(), 0);
    let mut entities = vec![AckeeEntity::default(); count as usize];
    let written = fill(entities.as_mut_ptr(), count);
    entities.truncate(written.min(count) as usize);
    PropertyValue::Array(entities.into_iter().map(out_entity).collect())
}

fn out_entity(entity: AckeeEntity) -> PropertyValue {
    PropertyValue::Entity(from_abi_entity(entity).to_bits())
}

fn identity() -> AckeeTransform {
    let zero = AckeeVec3 {
        x: 0.0,
        y: 0.0,
        z: 0.0,
    };
    AckeeTransform {
        translation: zero,
        rotation: AckeeQuat {
            x: 0.0,
            y: 0.0,
            z: 0.0,
            w: 1.0,
        },
        scale: AckeeVec3 {
            x: 1.0,
            y: 1.0,
            z: 1.0,
        },
    }
}

/// Nothing to answer, or why the call was refused.
fn done(status: AckeeStatus, why: impl FnOnce() -> String) -> Answer {
    if status == ACKEE_OK {
        Ok(None)
    } else {
        Err(why())
    }
}

/// A string the engine writes into a buffer and answers the full length of, asked again with
/// a bigger buffer when it didn't fit.
fn read_text(mut call: impl FnMut(*mut c_char, usize) -> usize) -> String {
    let mut buffer = vec![0u8; 64];
    loop {
        let length = call(buffer.as_mut_ptr().cast(), buffer.len());
        if length <= buffer.len() {
            buffer.truncate(length);
            return String::from_utf8_lossy(&buffer).into_owned();
        }
        buffer.resize(length, 0);
    }
}

/// Calls an API function taking a name, for its plain answer.
///
/// # Safety
/// `host` must be a live callback's host pointer.
unsafe fn by_name<T>(
    host: *mut c_void,
    name: &str,
    f: unsafe extern "C" fn(*mut c_void, *const c_char, usize) -> T,
) -> T {
    // SAFETY: the name is valid for the call and `host` is live (caller contract).
    unsafe { f(host, name.as_ptr().cast(), name.len()) }
}

/// Every node of this module, in a stable order.
pub(crate) fn natives() -> Vec<Native> {
    let mut natives = Vec::new();
    natives.extend(physics());
    natives.extend(ragdolls());
    natives.extend(hierarchy());
    natives.extend(entities());
    natives.extend(components());
    natives.extend(input());
    natives.extend(gamepads());
    natives.extend(time());
    natives.extend(game());
    natives.extend(settings());
    natives.extend(audio());
    natives.extend(ui());
    natives.extend(sprites());
    natives.extend(terrain());
    natives.extend(characters());
    natives.extend(rendering());
    natives.extend(networking());
    natives.extend(navigation());
    natives.extend(actions());
    natives.extend(scenes());
    natives.extend(storefront());
    natives.extend(agents());
    natives.extend(vehicles());
    natives.extend(sky());
    natives.extend(terrain_gen());
    natives.extend(water());
    natives.extend(weather_map());
    natives.extend(frameworks());
    natives.extend(world_origin());
    natives.extend(two_d());
    natives.extend(ui_and_accessibility());
    natives.extend(local_players());
    natives.extend(staying_connected());
    natives.extend(destruction());
    natives.extend(render_extras());
    natives.extend(synths());
    natives.extend(full_body());
    natives.extend(reactivity());
    natives.extend(crowd_agents());
    natives.extend(follow_ups());
    natives.extend(mobile());
    natives.extend(scope_view());
    natives.extend(terrain_trees());
    natives.extend(joining());
    natives.extend(thermal_view());
    natives.extend(ui_triangles());
    natives
}

// ----- Physics (ABI 1.0, 1.5) ---------------------------------------------------------------

fn ray_hit_outputs() -> Vec<(&'static str, TypeDesc)> {
    vec![
        ("hit", TypeDesc::Bool),
        ("entity", TypeDesc::Entity),
        ("position", TypeDesc::Vec3),
        ("normal", TypeDesc::Vec3),
        ("distance", TypeDesc::F32),
    ]
}

fn ray_hit(hit: bool, out: &AckeeRayHit) -> Vec<(&'static str, PropertyValue)> {
    vec![
        ("hit", PropertyValue::Bool(hit)),
        (
            "entity",
            if hit {
                out_entity(out.entity)
            } else {
                PropertyValue::Entity(0)
            },
        ),
        ("position", out_v3(out.point)),
        ("normal", out_v3(out.normal)),
        ("distance", PropertyValue::F32(out.distance)),
    ]
}

fn physics() -> Vec<Native> {
    let ray_params = [
        ("origin", TypeDesc::Vec3),
        ("direction", TypeDesc::Vec3),
        ("max_distance", TypeDesc::F32),
        ("mask", TypeDesc::U32),
        ("ignore", TypeDesc::Entity),
    ];
    let shape_hit_outputs = {
        let mut outputs = ray_hit_outputs();
        outputs.push(("started_inside", TypeDesc::Bool));
        outputs
    };
    let mut bone_outputs = ray_hit_outputs();
    bone_outputs.push(("bone", TypeDesc::I32));
    vec![
        // 36b: the whole hit, where `raycast` answers only the entity. `ignore` is left out of
        // the test; 0 is the calling entity, so a character's own ray passes through it.
        context(
            "raycast_hit",
            PURE,
            &ray_params,
            Some(crate::natives::outputs_struct(
                "raycast_hit",
                &ray_hit_outputs(),
            )),
            |host, me, args| {
                let mut out = AckeeRayHit::default();
                // SAFETY: the vectors are readable and `out` writable.
                let hit = unsafe {
                    (HOST_API.raycast_layers)(
                        host,
                        &v3(&args[0]),
                        &v3(&args[1]),
                        float(&args[2]),
                        target(me, &args[4]),
                        mask(&args[3]),
                        &mut out,
                    )
                };
                Ok(Some(results(ray_hit(hit, &out))))
            },
        )
        .at("Physics|Queries", &["raycast_layers"]),
        context(
            "raycast_bone",
            PURE,
            &ray_params,
            Some(crate::natives::outputs_struct(
                "raycast_bone",
                &bone_outputs,
            )),
            |host, me, args| {
                let mut out = AckeeRayHit::default();
                let mut bone = -1;
                // SAFETY: the vectors are readable and both outputs writable.
                let hit = unsafe {
                    (HOST_API.raycast_bone)(
                        host,
                        &v3(&args[0]),
                        &v3(&args[1]),
                        float(&args[2]),
                        target(me, &args[4]),
                        mask(&args[3]),
                        &mut out,
                        &mut bone,
                    )
                };
                let mut values = ray_hit(hit, &out);
                values.push(("bone", PropertyValue::I32(if hit { bone } else { -1 })));
                Ok(Some(results(values)))
            },
        )
        .at("Physics|Queries", &["raycast_bone"]),
        context(
            "shape_cast",
            PURE,
            &[
                ("shape", TypeDesc::I32),
                ("radius", TypeDesc::F32),
                ("half_height", TypeDesc::F32),
                ("half_extents", TypeDesc::Vec3),
                ("position", TypeDesc::Vec3),
                ("rotation", TypeDesc::Quat),
                ("direction", TypeDesc::Vec3),
                ("max_distance", TypeDesc::F32),
                ("mask", TypeDesc::U32),
                ("ignore", TypeDesc::Entity),
            ],
            Some(crate::natives::outputs_struct(
                "shape_cast",
                &shape_hit_outputs,
            )),
            |host, me, args| {
                let shape = AckeeShape {
                    type_: unsigned(&args[0]),
                    radius: float(&args[1]),
                    half_height: float(&args[2]),
                    half_extents: v3(&args[3]),
                };
                let mut out = AckeeShapeHit::default();
                // SAFETY: every input is readable and `out` writable.
                let hit = unsafe {
                    (HOST_API.shape_cast)(
                        host,
                        &shape,
                        &v3(&args[4]),
                        &quat(&args[5]),
                        &v3(&args[6]),
                        float(&args[7]),
                        target(me, &args[9]),
                        mask(&args[8]),
                        &mut out,
                    )
                };
                let ray = AckeeRayHit {
                    entity: out.entity,
                    distance: out.distance,
                    point: out.point,
                    normal: out.normal,
                };
                let mut values = ray_hit(hit, &ray);
                values.push((
                    "started_inside",
                    PropertyValue::Bool(hit && out.started_inside),
                ));
                Ok(Some(results(values)))
            },
        )
        .at("Physics|Queries", &["shape_cast"]),
        context(
            "overlaps_in",
            PURE,
            &[entity(), ("mask", TypeDesc::U32)],
            Some(TypeDesc::Array(Box::new(TypeDesc::Entity))),
            |host, me, args| {
                let who = target(me, &args[0]);
                let layers = mask(&args[1]);
                // SAFETY: counting with no output buffer.
                let count = unsafe {
                    (HOST_API.overlaps_layers)(host, who, layers, std::ptr::null_mut(), 0)
                };
                let mut entities = vec![AckeeEntity::default(); count as usize];
                // SAFETY: the buffer holds `count` entities.
                let written = unsafe {
                    (HOST_API.overlaps_layers)(host, who, layers, entities.as_mut_ptr(), count)
                };
                entities.truncate(written.min(count) as usize);
                Ok(Some(PropertyValue::Array(
                    entities.into_iter().map(out_entity).collect(),
                )))
            },
        )
        .at("Physics|Queries", &["overlaps_layers"]),
        // ABI 1.26: overlaps without a sensor, a character's crouch and the buses' volumes.
        context(
            "overlap_sphere",
            PURE,
            &[
                ("center", TypeDesc::Vec3),
                ("radius", TypeDesc::F32),
                ("mask", TypeDesc::U32),
            ],
            Some(TypeDesc::Array(Box::new(TypeDesc::Entity))),
            |host, _, args| {
                let (center, radius, layers) = (v3(&args[0]), float(&args[1]), mask(&args[2]));
                Ok(Some(entity_array(|out, capacity| {
                    // SAFETY: `out` is null or holds `capacity` entities.
                    unsafe {
                        (HOST_API.overlap_sphere)(host, &center, radius, layers, out, capacity)
                    }
                })))
            },
        )
        .at("Physics|Queries", &["overlap_sphere"]),
        context(
            "overlap_box",
            PURE,
            &[
                ("center", TypeDesc::Vec3),
                ("half_extents", TypeDesc::Vec3),
                ("rotation", TypeDesc::Quat),
                ("mask", TypeDesc::U32),
            ],
            Some(TypeDesc::Array(Box::new(TypeDesc::Entity))),
            |host, _, args| {
                let (center, half, rotation) = (v3(&args[0]), v3(&args[1]), quat(&args[2]));
                let layers = mask(&args[3]);
                Ok(Some(entity_array(|out, capacity| {
                    // SAFETY: every input is readable; `out` is null or holds `capacity`.
                    unsafe {
                        (HOST_API.overlap_box)(
                            host, &center, &half, &rotation, layers, out, capacity,
                        )
                    }
                })))
            },
        )
        .at("Physics|Queries", &["overlap_box"]),
        context(
            "overlap_capsule",
            PURE,
            &[
                ("center", TypeDesc::Vec3),
                ("half_height", TypeDesc::F32),
                ("radius", TypeDesc::F32),
                ("rotation", TypeDesc::Quat),
                ("mask", TypeDesc::U32),
            ],
            Some(TypeDesc::Array(Box::new(TypeDesc::Entity))),
            |host, _, args| {
                let (center, half_height, radius) =
                    (v3(&args[0]), float(&args[1]), float(&args[2]));
                let (rotation, layers) = (quat(&args[3]), mask(&args[4]));
                Ok(Some(entity_array(|out, capacity| {
                    // SAFETY: every input is readable; `out` is null or holds `capacity`.
                    unsafe {
                        (HOST_API.overlap_capsule)(
                            host,
                            &center,
                            half_height,
                            radius,
                            &rotation,
                            layers,
                            out,
                            capacity,
                        )
                    }
                })))
            },
        )
        .at("Physics|Queries", &["overlap_capsule"]),
        context(
            "character_resize",
            IMPURE,
            &[entity(), ("half_height", TypeDesc::F32)],
            Some(TypeDesc::Bool),
            |host, me, args| {
                // SAFETY: context function contract.
                let done = unsafe {
                    (HOST_API.character_resize)(host, target(me, &args[0]), float(&args[1]))
                };
                Ok(Some(PropertyValue::Bool(done)))
            },
        )
        .at("Physics|Characters", &["character_resize"]),
        context(
            "audio_bus_volume_set",
            IMPURE,
            &[("bus", TypeDesc::I32), ("volume", TypeDesc::F32)],
            Some(TypeDesc::Bool),
            |host, _, args| {
                let bus = u32::try_from(int(&args[0])).unwrap_or(u32::MAX);
                // SAFETY: context function contract.
                let status = unsafe { (HOST_API.audio_bus_volume_set)(host, bus, float(&args[1])) };
                Ok(Some(PropertyValue::Bool(status == ACKEE_OK)))
            },
        )
        .at("Audio|Buses", &["audio_bus_volume_set"]),
        context(
            "audio_bus_volume_get",
            PURE,
            &[("bus", TypeDesc::I32)],
            Some(TypeDesc::F32),
            |host, _, args| {
                let bus = u32::try_from(int(&args[0])).unwrap_or(u32::MAX);
                // SAFETY: context function contract.
                let volume = unsafe { (HOST_API.audio_bus_volume_get)(host, bus) };
                Ok(Some(PropertyValue::F32(volume)))
            },
        )
        .at("Audio|Buses", &["audio_bus_volume_get"]),
        // ABI 1.27: the mix, sound containers and music (Phase 40).
        context(
            "audio_bus_find",
            PURE,
            &[("name", TypeDesc::String)],
            Some(TypeDesc::I32),
            |host, _, args| {
                let name = text(&args[0]);
                // SAFETY: the name is readable for the call.
                let bus =
                    unsafe { (HOST_API.audio_bus_find)(host, name.as_ptr().cast(), name.len()) };
                Ok(Some(PropertyValue::I32(bus)))
            },
        )
        .at("Audio|Buses", &["audio_bus_find"]),
        context(
            "audio_bus_filter_set",
            IMPURE,
            &[
                ("bus", TypeDesc::I32),
                ("low_pass", TypeDesc::F32),
                ("high_pass", TypeDesc::F32),
                ("seconds", TypeDesc::F32),
            ],
            Some(TypeDesc::Bool),
            |host, _, args| {
                let bus = u32::try_from(int(&args[0])).unwrap_or(u32::MAX);
                // SAFETY: context function contract.
                let status = unsafe {
                    (HOST_API.audio_bus_filter_set)(
                        host,
                        bus,
                        float(&args[1]),
                        float(&args[2]),
                        float(&args[3]),
                    )
                };
                Ok(Some(PropertyValue::Bool(status == ACKEE_OK)))
            },
        )
        .at("Audio|Buses", &["audio_bus_filter_set"]),
        context(
            "audio_snapshot_blend",
            IMPURE,
            &[
                ("name", TypeDesc::String),
                ("weight", TypeDesc::F32),
                ("seconds", TypeDesc::F32),
            ],
            Some(TypeDesc::Bool),
            |host, _, args| {
                let name = text(&args[0]);
                // SAFETY: the name is readable for the call.
                let status = unsafe {
                    (HOST_API.audio_snapshot_blend)(
                        host,
                        name.as_ptr().cast(),
                        name.len(),
                        float(&args[1]),
                        float(&args[2]),
                    )
                };
                Ok(Some(PropertyValue::Bool(status == ACKEE_OK)))
            },
        )
        .at("Audio|Buses", &["audio_snapshot_blend"]),
        context(
            "sound_filter_set",
            IMPURE,
            &[
                ("handle", TypeDesc::U32),
                ("low_pass", TypeDesc::F32),
                ("high_pass", TypeDesc::F32),
                ("seconds", TypeDesc::F32),
            ],
            None,
            |host, _, args| {
                // SAFETY: context function contract.
                let status = unsafe {
                    (HOST_API.sound_filter_set)(
                        host,
                        unsigned(&args[0]),
                        float(&args[1]),
                        float(&args[2]),
                        float(&args[3]),
                    )
                };
                done(status, || "the cutoffs are not numbers".into())
            },
        )
        .at("Audio|Loops", &["sound_filter_set"]),
        context(
            "sound_container_play",
            IMPURE,
            &[("path", TypeDesc::Asset), ("volume", TypeDesc::F32)],
            Some(TypeDesc::U32),
            |host, _, args| {
                let path = text(&args[0]);
                // SAFETY: the path is readable for the call.
                let handle = unsafe {
                    (HOST_API.sound_container_play)(
                        host,
                        path.as_ptr().cast(),
                        path.len(),
                        float(&args[1]),
                    )
                };
                Ok(Some(PropertyValue::U32(handle)))
            },
        )
        .at("Audio|Containers", &["sound_container_play"]),
        context(
            "sound_container_play_at",
            IMPURE,
            &[
                ("path", TypeDesc::Asset),
                ("position", TypeDesc::Vec3),
                ("volume", TypeDesc::F32),
            ],
            Some(TypeDesc::U32),
            |host, _, args| {
                let path = text(&args[0]);
                // SAFETY: the path and position are readable for the call.
                let handle = unsafe {
                    (HOST_API.sound_container_play_at)(
                        host,
                        path.as_ptr().cast(),
                        path.len(),
                        &v3(&args[1]),
                        float(&args[2]),
                    )
                };
                Ok(Some(PropertyValue::U32(handle)))
            },
        )
        .at("Audio|Containers", &["sound_container_play_at"]),
        context(
            "music_play",
            IMPURE,
            &[
                ("path", TypeDesc::Asset),
                ("quantize", TypeDesc::I32),
                ("fade", TypeDesc::F32),
            ],
            None,
            |host, _, args| {
                let path = text(&args[0]);
                let at = u32::try_from(int(&args[1])).unwrap_or(u32::MAX);
                // SAFETY: the path is readable for the call.
                let status = unsafe {
                    (HOST_API.music_play)(
                        host,
                        path.as_ptr().cast(),
                        path.len(),
                        at,
                        float(&args[2]),
                    )
                };
                done(status, || "quantize is 0 (now), 1 (beat) or 2 (bar)".into())
            },
        )
        .at("Audio|Music", &["music_play"]),
        context(
            "music_stinger",
            IMPURE,
            &[
                ("path", TypeDesc::Asset),
                ("quantize", TypeDesc::I32),
                ("volume", TypeDesc::F32),
            ],
            None,
            |host, _, args| {
                let path = text(&args[0]);
                let at = u32::try_from(int(&args[1])).unwrap_or(u32::MAX);
                // SAFETY: the path is readable for the call.
                let status = unsafe {
                    (HOST_API.music_stinger)(
                        host,
                        path.as_ptr().cast(),
                        path.len(),
                        at,
                        float(&args[2]),
                    )
                };
                done(status, || "quantize is 0 (now), 1 (beat) or 2 (bar)".into())
            },
        )
        .at("Audio|Music", &["music_stinger"]),
        context(
            "music_intensity_set",
            IMPURE,
            &[("value", TypeDesc::F32), ("seconds", TypeDesc::F32)],
            None,
            |host, _, args| {
                // SAFETY: context function contract.
                unsafe { (HOST_API.music_intensity_set)(host, float(&args[0]), float(&args[1])) };
                Ok(None)
            },
        )
        .at("Audio|Music", &["music_intensity_set"]),
        context(
            "music_stop",
            IMPURE,
            &[("quantize", TypeDesc::I32), ("fade", TypeDesc::F32)],
            None,
            |host, _, args| {
                let at = u32::try_from(int(&args[0])).unwrap_or(u32::MAX);
                // SAFETY: context function contract.
                unsafe { (HOST_API.music_stop)(host, at, float(&args[1])) };
                Ok(None)
            },
        )
        .at("Audio|Music", &["music_stop"]),
        context(
            "layer_mask",
            PURE,
            &[("layer", TypeDesc::String)],
            Some(TypeDesc::U32),
            |host, _, args| {
                // SAFETY: context function contract.
                let bits = unsafe { by_name(host, text(&args[0]), HOST_API.physics_layer_mask) };
                Ok(Some(PropertyValue::U32(bits)))
            },
        )
        .at("Physics|Queries", &["physics_layer_mask"]),
        context(
            "velocity",
            PURE,
            &[entity()],
            Some(TypeDesc::Vec3),
            |host, me, args| {
                let mut out = AckeeVec3::default();
                // SAFETY: `out` is writable.
                let status =
                    unsafe { (HOST_API.velocity_get)(host, target(me, &args[0]), &mut out) };
                done(status, || "the entity has no rigid body".into())?;
                Ok(Some(out_v3(out)))
            },
        )
        .at("Physics|Bodies", &["velocity_get"]),
        context(
            "set_velocity",
            IMPURE,
            &[entity(), ("velocity", TypeDesc::Vec3)],
            None,
            |host, me, args| {
                // SAFETY: the vector is readable.
                let status =
                    unsafe { (HOST_API.velocity_set)(host, target(me, &args[0]), &v3(&args[1])) };
                done(status, || "the entity has no dynamic rigid body".into())
            },
        )
        .at("Physics|Bodies", &["velocity_set"]),
        context(
            "angular_velocity",
            PURE,
            &[entity()],
            Some(TypeDesc::Vec3),
            |host, me, args| {
                let mut out = AckeeVec3::default();
                // SAFETY: `out` is writable.
                let status = unsafe {
                    (HOST_API.angular_velocity_get)(host, target(me, &args[0]), &mut out)
                };
                done(status, || "the entity has no rigid body".into())?;
                Ok(Some(out_v3(out)))
            },
        )
        .at("Physics|Bodies", &["angular_velocity_get"]),
        context(
            "set_angular_velocity",
            IMPURE,
            &[entity(), ("velocity", TypeDesc::Vec3)],
            None,
            |host, me, args| {
                // SAFETY: the vector is readable.
                let status = unsafe {
                    (HOST_API.angular_velocity_set)(host, target(me, &args[0]), &v3(&args[1]))
                };
                done(status, || "the entity has no dynamic rigid body".into())
            },
        )
        .at("Physics|Bodies", &["angular_velocity_set"]),
        context(
            "apply_impulse",
            IMPURE,
            &[entity(), ("impulse", TypeDesc::Vec3)],
            None,
            |host, me, args| {
                // SAFETY: the vector is readable.
                let status =
                    unsafe { (HOST_API.apply_impulse)(host, target(me, &args[0]), &v3(&args[1])) };
                done(status, || "the entity has no dynamic rigid body".into())
            },
        )
        .at("Physics|Forces", &["apply_impulse"]),
        context(
            "apply_impulse_at_point",
            IMPURE,
            &[
                entity(),
                ("impulse", TypeDesc::Vec3),
                ("point", TypeDesc::Vec3),
            ],
            None,
            |host, me, args| {
                // SAFETY: both vectors are readable.
                let status = unsafe {
                    (HOST_API.physics_apply_impulse_at_point)(
                        host,
                        target(me, &args[0]),
                        &v3(&args[1]),
                        &v3(&args[2]),
                    )
                };
                done(status, || "the entity has no dynamic rigid body".into())
            },
        )
        .at("Physics|Forces", &["physics_apply_impulse_at_point"]),
        context(
            "apply_torque_impulse",
            IMPURE,
            &[entity(), ("impulse", TypeDesc::Vec3)],
            None,
            |host, me, args| {
                // SAFETY: the vector is readable.
                let status = unsafe {
                    (HOST_API.physics_apply_torque_impulse)(
                        host,
                        target(me, &args[0]),
                        &v3(&args[1]),
                    )
                };
                done(status, || "the entity has no dynamic rigid body".into())
            },
        )
        .at("Physics|Forces", &["physics_apply_torque_impulse"]),
        context(
            "add_force",
            IMPURE,
            &[entity(), ("force", TypeDesc::Vec3)],
            None,
            |host, me, args| {
                // SAFETY: the vector is readable.
                let status = unsafe {
                    (HOST_API.physics_add_force)(host, target(me, &args[0]), &v3(&args[1]))
                };
                done(status, || "the entity has no dynamic rigid body".into())
            },
        )
        .at("Physics|Forces", &["physics_add_force"]),
        context(
            "add_force_at_point",
            IMPURE,
            &[
                entity(),
                ("force", TypeDesc::Vec3),
                ("point", TypeDesc::Vec3),
            ],
            None,
            |host, me, args| {
                // SAFETY: both vectors are readable.
                let status = unsafe {
                    (HOST_API.physics_add_force_at_point)(
                        host,
                        target(me, &args[0]),
                        &v3(&args[1]),
                        &v3(&args[2]),
                    )
                };
                done(status, || "the entity has no dynamic rigid body".into())
            },
        )
        .at("Physics|Forces", &["physics_add_force_at_point"]),
        context(
            "add_torque",
            IMPURE,
            &[entity(), ("torque", TypeDesc::Vec3)],
            None,
            |host, me, args| {
                // SAFETY: the vector is readable.
                let status = unsafe {
                    (HOST_API.physics_add_torque)(host, target(me, &args[0]), &v3(&args[1]))
                };
                done(status, || "the entity has no dynamic rigid body".into())
            },
        )
        .at("Physics|Forces", &["physics_add_torque"]),
        context(
            "joint_position",
            PURE,
            &[entity(), ("axis", TypeDesc::I32)],
            Some(TypeDesc::F32),
            |host, me, args| {
                let mut out = 0.0f32;
                // SAFETY: `out` is writable.
                let status = unsafe {
                    (HOST_API.joint_get_position)(
                        host,
                        target(me, &args[0]),
                        unsigned(&args[1]),
                        &mut out,
                    )
                };
                done(status, || "the entity has no joint on that axis".into())?;
                Ok(Some(PropertyValue::F32(out)))
            },
        )
        .at("Physics|Joints", &["joint_get_position"]),
        context(
            "set_joint_motor_target",
            IMPURE,
            &[
                entity(),
                ("axis", TypeDesc::I32),
                ("target_position", TypeDesc::F32),
                ("target_velocity", TypeDesc::F32),
            ],
            None,
            |host, me, args| {
                // SAFETY: context function contract.
                let status = unsafe {
                    (HOST_API.joint_set_motor_target)(
                        host,
                        target(me, &args[0]),
                        unsigned(&args[1]),
                        float(&args[2]),
                        float(&args[3]),
                    )
                };
                done(status, || "the entity has no motor on that axis".into())
            },
        )
        .at("Physics|Joints", &["joint_set_motor_target"]),
    ]
}

// ----- Ragdolls (ABI 1.6) -------------------------------------------------------------------

fn ragdolls() -> Vec<Native> {
    vec![
        context(
            "set_ragdoll_mode",
            IMPURE,
            &[
                entity(),
                ("mode", TypeDesc::I32),
                ("root_bone", TypeDesc::String),
                ("blend_seconds", TypeDesc::F32),
            ],
            None,
            |host, me, args| {
                let root = text(&args[2]);
                // SAFETY: the bone name is valid for the call.
                let status = unsafe {
                    (HOST_API.ragdoll_set_mode)(
                        host,
                        target(me, &args[0]),
                        unsigned(&args[1]),
                        root.as_ptr().cast(),
                        root.len(),
                        float(&args[3]),
                    )
                };
                done(status, || {
                    "the entity has no ragdoll, or no such bone".into()
                })
            },
        )
        .at("Physics|Ragdolls", &["ragdoll_set_mode"]),
        context(
            "ragdoll_state",
            PURE,
            &[entity()],
            Some(crate::natives::outputs_struct(
                "ragdoll_state",
                &[
                    ("mode", TypeDesc::I32),
                    ("bone_count", TypeDesc::I32),
                    ("blend", TypeDesc::F32),
                    ("getting_up", TypeDesc::Bool),
                ],
            )),
            |host, me, args| {
                let mut out = AckeeRagdollState::default();
                // SAFETY: `out` is writable.
                let status =
                    unsafe { (HOST_API.ragdoll_get_state)(host, target(me, &args[0]), &mut out) };
                done(status, || "the entity has no ragdoll".into())?;
                Ok(Some(results(vec![
                    ("mode", PropertyValue::I32(out.mode as i32)),
                    ("bone_count", PropertyValue::I32(out.bone_count as i32)),
                    ("blend", PropertyValue::F32(out.blend)),
                    ("getting_up", PropertyValue::Bool(out.getting_up)),
                ])))
            },
        )
        .at("Physics|Ragdolls", &["ragdoll_get_state"]),
        context(
            "ragdoll_apply_impulse",
            IMPURE,
            &[
                entity(),
                ("bone", TypeDesc::I32),
                ("impulse", TypeDesc::Vec3),
                ("point", TypeDesc::Vec3),
            ],
            None,
            |host, me, args| {
                // SAFETY: both vectors are readable.
                let status = unsafe {
                    (HOST_API.ragdoll_apply_impulse)(
                        host,
                        target(me, &args[0]),
                        unsigned(&args[1]),
                        &v3(&args[2]),
                        &v3(&args[3]),
                    )
                };
                done(status, || {
                    "the entity has no ragdoll bone with that index".into()
                })
            },
        )
        .at("Physics|Ragdolls", &["ragdoll_apply_impulse"]),
        context(
            "set_ragdoll_strength",
            IMPURE,
            &[
                entity(),
                ("strength", TypeDesc::F32),
                ("balance", TypeDesc::F32),
            ],
            None,
            |host, me, args| {
                // SAFETY: context function contract.
                let status = unsafe {
                    (HOST_API.ragdoll_set_strength)(
                        host,
                        target(me, &args[0]),
                        float(&args[1]),
                        float(&args[2]),
                    )
                };
                done(status, || "the entity has no ragdoll".into())
            },
        )
        .at("Physics|Ragdolls", &["ragdoll_set_strength"]),
        context(
            "ragdoll_bone_transform",
            PURE,
            &[entity(), ("bone", TypeDesc::I32)],
            Some(crate::natives::outputs_struct(
                "ragdoll_bone_transform",
                &[("position", TypeDesc::Vec3), ("rotation", TypeDesc::Quat)],
            )),
            |host, me, args| {
                let mut out = identity();
                // SAFETY: `out` is writable.
                let status = unsafe {
                    (HOST_API.ragdoll_get_bone_transform)(
                        host,
                        target(me, &args[0]),
                        unsigned(&args[1]),
                        &mut out,
                    )
                };
                done(status, || {
                    "the entity has no ragdoll bone with that index".into()
                })?;
                Ok(Some(results(vec![
                    ("position", out_v3(out.translation)),
                    ("rotation", out_quat(out.rotation)),
                ])))
            },
        )
        .at("Physics|Ragdolls", &["ragdoll_get_bone_transform"]),
        context(
            "ragdoll_bone_index",
            PURE,
            &[entity(), ("name", TypeDesc::String)],
            Some(TypeDesc::I32),
            |host, me, args| {
                let name = text(&args[1]);
                // SAFETY: the name is valid for the call.
                let index = unsafe {
                    (HOST_API.ragdoll_bone_index)(
                        host,
                        target(me, &args[0]),
                        name.as_ptr().cast(),
                        name.len(),
                    )
                };
                Ok(Some(PropertyValue::I32(index)))
            },
        )
        .at("Physics|Ragdolls", &["ragdoll_bone_index"]),
        context(
            "ragdoll_get_up",
            IMPURE,
            &[entity(), ("seconds", TypeDesc::F32)],
            None,
            |host, me, args| {
                // SAFETY: context function contract.
                let status = unsafe {
                    (HOST_API.ragdoll_get_up)(host, target(me, &args[0]), float(&args[1]))
                };
                done(status, || {
                    "the entity has no ragdoll down to get up from".into()
                })
            },
        )
        .at("Physics|Ragdolls", &["ragdoll_get_up"]),
    ]
}

// ----- Transform and hierarchy (ABI 1.3) ----------------------------------------------------

fn transform_outputs(name: &str) -> TypeDesc {
    crate::natives::outputs_struct(
        name,
        &[
            ("location", TypeDesc::Vec3),
            ("rotation", TypeDesc::Quat),
            ("scale", TypeDesc::Vec3),
        ],
    )
}

fn transform_results(t: &AckeeTransform) -> PropertyValue {
    results(vec![
        ("location", out_v3(t.translation)),
        ("rotation", out_quat(t.rotation)),
        ("scale", out_v3(t.scale)),
    ])
}

/// A transform from location, rotation and scale pins; an unset scale (all zeros) is one.
fn transform_from(
    location: &PropertyValue,
    rotation: &PropertyValue,
    scale: &PropertyValue,
) -> AckeeTransform {
    let scale = match v3(scale) {
        AckeeVec3 {
            x: 0.0,
            y: 0.0,
            z: 0.0,
        } => AckeeVec3 {
            x: 1.0,
            y: 1.0,
            z: 1.0,
        },
        s => s,
    };
    AckeeTransform {
        translation: v3(location),
        rotation: quat(rotation),
        scale,
    }
}

fn hierarchy() -> Vec<Native> {
    vec![
        context(
            "transform",
            PURE,
            &[entity()],
            Some(transform_outputs("transform")),
            |host, me, args| {
                let mut out = identity();
                // SAFETY: `out` is writable.
                let status =
                    unsafe { (HOST_API.get_transform)(host, target(me, &args[0]), &mut out) };
                done(status, || "the entity has no transform".into())?;
                Ok(Some(transform_results(&out)))
            },
        )
        .at("Transform", &["get_transform"]),
        context(
            "set_transform",
            IMPURE,
            &[
                entity(),
                ("location", TypeDesc::Vec3),
                ("rotation", TypeDesc::Quat),
                ("scale", TypeDesc::Vec3),
            ],
            None,
            |host, me, args| {
                let value = transform_from(&args[1], &args[2], &args[3]);
                // SAFETY: the transform is readable.
                let status =
                    unsafe { (HOST_API.set_transform)(host, target(me, &args[0]), &value) };
                done(status, || "the transform can't be set".into())
            },
        )
        .at("Transform", &["set_transform"]),
        context(
            "local_transform",
            PURE,
            &[entity()],
            Some(transform_outputs("local_transform")),
            |host, me, args| {
                let mut out = identity();
                // SAFETY: `out` is writable.
                let status =
                    unsafe { (HOST_API.get_local_transform)(host, target(me, &args[0]), &mut out) };
                done(status, || "the entity has no transform".into())?;
                Ok(Some(transform_results(&out)))
            },
        )
        .at("Transform|Hierarchy", &["get_local_transform"]),
        context(
            "set_local_transform",
            IMPURE,
            &[
                entity(),
                ("location", TypeDesc::Vec3),
                ("rotation", TypeDesc::Quat),
                ("scale", TypeDesc::Vec3),
            ],
            None,
            |host, me, args| {
                let value = transform_from(&args[1], &args[2], &args[3]);
                // SAFETY: the transform is readable.
                let status =
                    unsafe { (HOST_API.set_local_transform)(host, target(me, &args[0]), &value) };
                done(status, || "the local transform can't be set".into())
            },
        )
        .at("Transform|Hierarchy", &["set_local_transform"]),
        context(
            "parent",
            PURE,
            &[entity()],
            Some(TypeDesc::Entity),
            |host, me, args| {
                // SAFETY: context function contract.
                let parent = unsafe { (HOST_API.get_parent)(host, target(me, &args[0])) };
                Ok(Some(out_entity(parent)))
            },
        )
        .at("Transform|Hierarchy", &["get_parent"]),
        // A parent of 0 detaches: unlike other entity pins, it does not mean the caller,
        // since nothing can be its own parent.
        context(
            "set_parent",
            IMPURE,
            &[
                entity(),
                ("parent", TypeDesc::Entity),
                ("keep_world_transform", TypeDesc::Bool),
            ],
            None,
            |host, me, args| {
                let parent = match args[1] {
                    PropertyValue::Entity(bits) if bits != 0 => {
                        to_abi_entity(Entity::from_bits(bits))
                    }
                    _ => AckeeEntity::default(),
                };
                // SAFETY: context function contract.
                let status = unsafe {
                    (HOST_API.set_parent)(host, target(me, &args[0]), parent, boolean(&args[2]))
                };
                done(status, || {
                    "that parent would make a cycle or isn't alive".into()
                })
            },
        )
        .at("Transform|Hierarchy", &["set_parent"]),
        context(
            "child_count",
            PURE,
            &[entity()],
            Some(TypeDesc::I32),
            |host, me, args| {
                // SAFETY: context function contract.
                let count = unsafe { (HOST_API.child_count)(host, target(me, &args[0])) };
                Ok(Some(PropertyValue::I32(
                    i32::try_from(count).unwrap_or(i32::MAX),
                )))
            },
        )
        .at("Transform|Hierarchy", &["child_count"]),
        context(
            "child_at",
            PURE,
            &[entity(), ("index", TypeDesc::I32)],
            Some(TypeDesc::Entity),
            |host, me, args| {
                // SAFETY: context function contract.
                let child =
                    unsafe { (HOST_API.child_at)(host, target(me, &args[0]), unsigned(&args[1])) };
                Ok(Some(out_entity(child)))
            },
        )
        .at("Transform|Hierarchy", &["child_at"]),
    ]
}

// ----- Entities (ABI 1.0) -------------------------------------------------------------------

fn entities() -> Vec<Native> {
    vec![
        context(
            "spawn",
            IMPURE,
            &[],
            Some(TypeDesc::Entity),
            |host, _, _| {
                // SAFETY: context function contract.
                let entity = unsafe { (HOST_API.spawn)(host) };
                Ok(Some(out_entity(entity)))
            },
        )
        .at("Entities", &["spawn"]),
        // Unlike `entity.IsValid`, which only checks for a nonzero id, this asks the world. An
        // entity of 0 is the caller, which is alive while it runs.
        context(
            "is_alive",
            PURE,
            &[entity()],
            Some(TypeDesc::Bool),
            |host, me, args| {
                // SAFETY: context function contract.
                let alive = unsafe { (HOST_API.entity_is_alive)(host, target(me, &args[0])) };
                Ok(Some(PropertyValue::Bool(alive)))
            },
        )
        .at("Entities", &["entity_is_alive"]),
    ]
}

// ----- Components by type (ABI 1.25) --------------------------------------------------------

fn component_name() -> (&'static str, TypeDesc) {
    ("component", TypeDesc::String)
}

/// Calls an API function taking an entity and a component name.
///
/// # Safety
/// As for a context function.
unsafe fn on_component<T>(
    host: *mut c_void,
    entity: AckeeEntity,
    component: &str,
    f: unsafe extern "C" fn(*mut c_void, AckeeEntity, AckeeStr) -> T,
) -> T {
    let name = AckeeStr {
        data: component.as_ptr().cast(),
        length: component.len(),
    };
    // SAFETY: the name is valid for the call and `host` is live.
    unsafe { f(host, entity, name) }
}

/// Script components found, added and removed by their type's name (`module.Type`, or a
/// short name only one module uses).
fn components() -> Vec<Native> {
    vec![
        context(
            "has_component",
            PURE,
            &[entity(), component_name()],
            Some(TypeDesc::Bool),
            |host, me, args| {
                // SAFETY: context function contract.
                let has = unsafe {
                    on_component(
                        host,
                        target(me, &args[0]),
                        text(&args[1]),
                        HOST_API.component_has,
                    )
                };
                Ok(Some(PropertyValue::Bool(has)))
            },
        )
        .at("Entities|Components", &["component_has"]),
        // The entity again when it has the component, so the result can feed a `call.*`,
        // `get.*` or `set.*` node's Target; none otherwise.
        context(
            "get_component",
            PURE,
            &[entity(), component_name()],
            Some(TypeDesc::Entity),
            |host, me, args| {
                let entity = target(me, &args[0]);
                // SAFETY: context function contract.
                let has =
                    unsafe { on_component(host, entity, text(&args[1]), HOST_API.component_has) };
                Ok(Some(if has {
                    out_entity(entity)
                } else {
                    PropertyValue::Entity(0)
                }))
            },
        )
        .at("Entities|Components", &["component_has"]),
        context(
            "add_component",
            IMPURE,
            &[entity(), component_name()],
            None,
            |host, me, args| {
                // SAFETY: context function contract.
                let status = unsafe {
                    on_component(
                        host,
                        target(me, &args[0]),
                        text(&args[1]),
                        HOST_API.component_add,
                    )
                };
                if status == ACKEE_OK {
                    Ok(None)
                } else {
                    Err(format!("`{}` can't be added", text(&args[1])))
                }
            },
        )
        .at("Entities|Components", &["component_add"]),
        context(
            "remove_component",
            IMPURE,
            &[entity(), component_name()],
            None,
            |host, me, args| {
                // SAFETY: context function contract.
                let status = unsafe {
                    on_component(
                        host,
                        target(me, &args[0]),
                        text(&args[1]),
                        HOST_API.component_remove,
                    )
                };
                if status == ACKEE_OK {
                    Ok(None)
                } else {
                    Err(format!("`{}` isn't there to remove", text(&args[1])))
                }
            },
        )
        .at("Entities|Components", &["component_remove"]),
        context(
            "find_all_with_component",
            PURE,
            &[component_name()],
            Some(TypeDesc::Array(Box::new(TypeDesc::Entity))),
            |host, _, args| {
                let name = text(&args[0]);
                let abi = AckeeStr {
                    data: name.as_ptr().cast(),
                    length: name.len(),
                };
                let mut out = vec![AckeeEntity::default(); 64];
                loop {
                    // SAFETY: context function contract; `out` holds its length.
                    let count = unsafe {
                        (HOST_API.entities_with_component)(
                            host,
                            abi,
                            out.as_mut_ptr(),
                            out.len() as u32,
                        )
                    } as usize;
                    if count <= out.len() {
                        out.truncate(count);
                        break;
                    }
                    out.resize(count, AckeeEntity::default());
                }
                Ok(Some(PropertyValue::Array(
                    out.into_iter().map(out_entity).collect(),
                )))
            },
        )
        .at("Entities|Components", &["entities_with_component"]),
    ]
}

// ----- Keyboard and mouse (ABI 1.2, 1.12, 1.17, 1.22) ---------------------------------------

fn input() -> Vec<Native> {
    vec![
        context(
            "key_down",
            PURE,
            &[("key", TypeDesc::I32)],
            Some(TypeDesc::Bool),
            |host, _, args| {
                // SAFETY: context function contract.
                let down = unsafe { (HOST_API.key_down)(host, unsigned(&args[0])) };
                Ok(Some(PropertyValue::Bool(down)))
            },
        )
        .at("Input|Keyboard", &["key_down"]),
        context(
            "key_pressed",
            PURE,
            &[("key", TypeDesc::I32)],
            Some(TypeDesc::Bool),
            |host, _, args| {
                // SAFETY: context function contract.
                let pressed = unsafe { (HOST_API.key_pressed)(host, unsigned(&args[0])) };
                Ok(Some(PropertyValue::Bool(pressed)))
            },
        )
        .at("Input|Keyboard", &["key_pressed"]),
        context(
            "key_label",
            PURE,
            &[("key", TypeDesc::I32)],
            Some(TypeDesc::String),
            |host, _, args| {
                let key = unsigned(&args[0]);
                let label = read_text(|out, capacity| {
                    // SAFETY: the buffer is writable for `capacity` bytes.
                    unsafe { (HOST_API.input_key_label)(host, key, out, capacity) }
                });
                Ok(Some(PropertyValue::String(label)))
            },
        )
        .at("Input|Keyboard", &["input_key_label"]),
        context(
            "typed_text",
            PURE,
            &[],
            Some(TypeDesc::String),
            |host, _, _| {
                let typed = read_text(|out, capacity| {
                    // SAFETY: the buffer is writable for `capacity` bytes.
                    unsafe { (HOST_API.input_text)(host, out, capacity) }
                });
                Ok(Some(PropertyValue::String(typed)))
            },
        )
        .at("Input|Keyboard", &["input_text"]),
        context(
            "set_text_capture",
            IMPURE,
            &[("on", TypeDesc::Bool)],
            None,
            |host, _, args| {
                // SAFETY: context function contract.
                unsafe { (HOST_API.input_text_capture)(host, boolean(&args[0])) };
                Ok(None)
            },
        )
        .at("Input|Keyboard", &["input_text_capture"]),
        context(
            "mouse_position",
            PURE,
            &[],
            Some(crate::natives::outputs_struct(
                "mouse_position",
                &[("position", TypeDesc::Vec2), ("inside", TypeDesc::Bool)],
            )),
            |host, _, _| {
                let mut out = AckeeVec2::default();
                // SAFETY: `out` is writable.
                let inside = unsafe { (HOST_API.mouse_position)(host, &mut out) };
                Ok(Some(results(vec![
                    ("position", out_v2(out)),
                    ("inside", PropertyValue::Bool(inside)),
                ])))
            },
        )
        .at("Input|Mouse", &["mouse_position"]),
        context(
            "mouse_down",
            PURE,
            &[("button", TypeDesc::I32)],
            Some(TypeDesc::Bool),
            |host, _, args| {
                // SAFETY: context function contract.
                let down = unsafe { (HOST_API.mouse_down)(host, unsigned(&args[0])) };
                Ok(Some(PropertyValue::Bool(down)))
            },
        )
        .at("Input|Mouse", &["mouse_down"]),
        context(
            "mouse_pressed",
            PURE,
            &[("button", TypeDesc::I32)],
            Some(TypeDesc::Bool),
            |host, _, args| {
                // SAFETY: context function contract.
                let pressed = unsafe { (HOST_API.mouse_pressed)(host, unsigned(&args[0])) };
                Ok(Some(PropertyValue::Bool(pressed)))
            },
        )
        .at("Input|Mouse", &["mouse_pressed"]),
        context(
            "mouse_delta",
            PURE,
            &[],
            Some(TypeDesc::Vec2),
            |host, _, _| {
                let mut out = AckeeVec2::default();
                // SAFETY: `out` is writable.
                unsafe { (HOST_API.mouse_delta)(host, &mut out) };
                Ok(Some(out_v2(out)))
            },
        )
        .at("Input|Mouse", &["mouse_delta"]),
        context(
            "mouse_wheel",
            PURE,
            &[],
            Some(TypeDesc::Vec2),
            |host, _, _| {
                let mut out = AckeeVec2::default();
                // SAFETY: `out` is writable.
                unsafe { (HOST_API.mouse_wheel)(host, &mut out) };
                Ok(Some(out_v2(out)))
            },
        )
        .at("Input|Mouse", &["mouse_wheel"]),
        context(
            "set_mouse_capture",
            IMPURE,
            &[("captured", TypeDesc::Bool)],
            None,
            |host, _, args| {
                // SAFETY: context function contract.
                unsafe { (HOST_API.mouse_capture)(host, boolean(&args[0])) };
                Ok(None)
            },
        )
        .at("Input|Mouse", &["mouse_capture"]),
        context(
            "last_input_device",
            PURE,
            &[],
            Some(TypeDesc::I32),
            |host, _, _| {
                // SAFETY: context function contract.
                let device = unsafe { (HOST_API.last_input_device)(host) };
                Ok(Some(PropertyValue::I32(device as i32)))
            },
        )
        .at("Input|Actions", &["last_input_device"]),
        context(
            "binding_name",
            PURE,
            &[
                ("action", TypeDesc::String),
                ("device", TypeDesc::I32),
                ("index", TypeDesc::I32),
            ],
            Some(TypeDesc::String),
            |host, _, args| {
                let action = text(&args[0]);
                let (device, index) = (unsigned(&args[1]), unsigned(&args[2]));
                let name = read_text(|out, capacity| {
                    // SAFETY: the action is valid and the buffer writable for `capacity`.
                    unsafe {
                        (HOST_API.input_binding_name)(
                            host,
                            action.as_ptr().cast(),
                            action.len(),
                            device,
                            index,
                            out,
                            capacity,
                        )
                    }
                });
                Ok(Some(PropertyValue::String(name)))
            },
        )
        .at("Input|Actions", &["input_binding_name"]),
    ]
}

// ----- Gamepads (ABI 1.17) ------------------------------------------------------------------

fn gamepads() -> Vec<Native> {
    let pad = || ("pad", TypeDesc::I32);
    vec![
        context("pad_count", PURE, &[], Some(TypeDesc::I32), |host, _, _| {
            // SAFETY: context function contract.
            let count = unsafe { (HOST_API.pad_count)(host) };
            Ok(Some(PropertyValue::I32(count as i32)))
        })
        .at("Input|Gamepad", &["pad_count"]),
        context(
            "pad_connected",
            PURE,
            &[pad()],
            Some(TypeDesc::Bool),
            |host, _, args| {
                // SAFETY: context function contract.
                let connected = unsafe { (HOST_API.pad_connected)(host, unsigned(&args[0])) };
                Ok(Some(PropertyValue::Bool(connected)))
            },
        )
        .at("Input|Gamepad", &["pad_connected"]),
        context(
            "pad_button_down",
            PURE,
            &[pad(), ("button", TypeDesc::I32)],
            Some(TypeDesc::Bool),
            |host, _, args| {
                // SAFETY: context function contract.
                let down = unsafe {
                    (HOST_API.pad_button_down)(host, unsigned(&args[0]), unsigned(&args[1]))
                };
                Ok(Some(PropertyValue::Bool(down)))
            },
        )
        .at("Input|Gamepad", &["pad_button_down"]),
        context(
            "pad_button_pressed",
            PURE,
            &[pad(), ("button", TypeDesc::I32)],
            Some(TypeDesc::Bool),
            |host, _, args| {
                // SAFETY: context function contract.
                let pressed = unsafe {
                    (HOST_API.pad_button_pressed)(host, unsigned(&args[0]), unsigned(&args[1]))
                };
                Ok(Some(PropertyValue::Bool(pressed)))
            },
        )
        .at("Input|Gamepad", &["pad_button_pressed"]),
        context(
            "pad_button_released",
            PURE,
            &[pad(), ("button", TypeDesc::I32)],
            Some(TypeDesc::Bool),
            |host, _, args| {
                // SAFETY: context function contract.
                let released = unsafe {
                    (HOST_API.pad_button_released)(host, unsigned(&args[0]), unsigned(&args[1]))
                };
                Ok(Some(PropertyValue::Bool(released)))
            },
        )
        .at("Input|Gamepad", &["pad_button_released"]),
        context(
            "pad_axis",
            PURE,
            &[pad(), ("axis", TypeDesc::I32)],
            Some(TypeDesc::F32),
            |host, _, args| {
                // SAFETY: context function contract.
                let value =
                    unsafe { (HOST_API.pad_axis)(host, unsigned(&args[0]), unsigned(&args[1])) };
                Ok(Some(PropertyValue::F32(value)))
            },
        )
        .at("Input|Gamepad", &["pad_axis"]),
        context(
            "pad_stick",
            PURE,
            &[pad(), ("stick", TypeDesc::I32)],
            Some(TypeDesc::Vec2),
            |host, _, args| {
                let mut out = AckeeVec2::default();
                // SAFETY: `out` is writable.
                unsafe {
                    (HOST_API.pad_stick)(host, unsigned(&args[0]), unsigned(&args[1]), &mut out)
                };
                Ok(Some(out_v2(out)))
            },
        )
        .at("Input|Gamepad", &["pad_stick"]),
        context(
            "pad_family",
            PURE,
            &[pad()],
            Some(TypeDesc::I32),
            |host, _, args| {
                // SAFETY: context function contract.
                let family = unsafe { (HOST_API.pad_family)(host, unsigned(&args[0])) };
                Ok(Some(PropertyValue::I32(family as i32)))
            },
        )
        .at("Input|Gamepad", &["pad_family"]),
        context(
            "pad_rumble",
            IMPURE,
            &[
                pad(),
                ("strong", TypeDesc::F32),
                ("weak", TypeDesc::F32),
                ("seconds", TypeDesc::F32),
            ],
            Some(TypeDesc::Bool),
            |host, _, args| {
                // SAFETY: context function contract.
                let rumbled = unsafe {
                    (HOST_API.pad_rumble)(
                        host,
                        unsigned(&args[0]),
                        float(&args[1]),
                        float(&args[2]),
                        float(&args[3]),
                    )
                };
                Ok(Some(PropertyValue::Bool(rumbled)))
            },
        )
        .at("Input|Gamepad", &["pad_rumble"]),
        context(
            "set_pad_deadzones",
            IMPURE,
            &[
                ("stick_deadzone", TypeDesc::F32),
                ("trigger_threshold", TypeDesc::F32),
            ],
            None,
            |host, _, args| {
                // SAFETY: context function contract.
                unsafe { (HOST_API.pad_set_deadzones)(host, float(&args[0]), float(&args[1])) };
                Ok(None)
            },
        )
        .at("Input|Gamepad", &["pad_set_deadzones"]),
    ]
}

// ----- The clock (ABI 1.3, 1.23) ------------------------------------------------------------

fn time() -> Vec<Native> {
    vec![
        context(
            "fixed_tick",
            PURE,
            &[],
            Some(TypeDesc::U64),
            |host, _, _| {
                // SAFETY: context function contract.
                let tick = unsafe { (HOST_API.fixed_tick)(host) };
                Ok(Some(PropertyValue::U64(tick)))
            },
        )
        .at("Time", &["fixed_tick"]),
        context(
            "fixed_step_seconds",
            PURE,
            &[],
            Some(TypeDesc::F32),
            |host, _, _| {
                // SAFETY: context function contract.
                let step = unsafe { (HOST_API.fixed_step_seconds)(host) };
                Ok(Some(PropertyValue::F32(step)))
            },
        )
        .at("Time", &["fixed_step_seconds"]),
        context(
            "real_delta",
            PURE,
            &[],
            Some(TypeDesc::F32),
            |host, _, _| {
                // SAFETY: context function contract.
                let delta = unsafe { (HOST_API.time_real_delta)(host) };
                Ok(Some(PropertyValue::F32(delta)))
            },
        )
        .at("Time", &["time_real_delta"]),
        context(
            "clock",
            PURE,
            &[],
            Some(crate::natives::outputs_struct(
                "clock",
                &[
                    ("unix_seconds", TypeDesc::I64),
                    ("utc_offset_seconds", TypeDesc::I32),
                    ("simulated", TypeDesc::Bool),
                ],
            )),
            |host, _, _| {
                let mut clock = AckeeClock::default();
                // The engine function behind the row, through the row's mode (ADR 0125).
                crate::natives_abi151::parallel(host, false, |state, world| {
                    crate::api_time::clock_now(
                        state,
                        world,
                        ackee_abi_core::OptOut::to(Some(&mut clock)),
                    )
                });
                Ok(Some(results(vec![
                    ("unix_seconds", PropertyValue::I64(clock.unix_seconds)),
                    (
                        "utc_offset_seconds",
                        PropertyValue::I32(clock.utc_offset_seconds),
                    ),
                    (
                        "simulated",
                        PropertyValue::Bool(clock.flags & ACKEE_CLOCK_SIMULATED != 0),
                    ),
                ])))
            },
        )
        .at("Time", &["clock_now"]),
        context("paused", PURE, &[], Some(TypeDesc::Bool), |host, _, _| {
            // SAFETY: context function contract.
            let paused = unsafe { (HOST_API.time_paused)(host) };
            Ok(Some(PropertyValue::Bool(paused)))
        })
        .at("Time", &["time_paused"]),
        context(
            "time_scale",
            PURE,
            &[],
            Some(TypeDesc::F32),
            |host, _, _| {
                // SAFETY: context function contract.
                let scale = unsafe { (HOST_API.time_scale)(host) };
                Ok(Some(PropertyValue::F32(scale)))
            },
        )
        .at("Time", &["time_scale"]),
        // Refused in a networked session, where the server owns the clock.
        context(
            "set_paused",
            IMPURE,
            &[("paused", TypeDesc::Bool)],
            None,
            |host, _, args| {
                // SAFETY: context function contract.
                let status = unsafe { (HOST_API.time_set_paused)(host, boolean(&args[0])) };
                done(status, || {
                    "the clock can't be paused in a networked session".into()
                })
            },
        )
        .at("Time", &["time_set_paused"]),
        context(
            "set_time_scale",
            IMPURE,
            &[("scale", TypeDesc::F32)],
            None,
            |host, _, args| {
                // SAFETY: context function contract.
                let status = unsafe { (HOST_API.time_set_scale)(host, float(&args[0])) };
                done(status, || {
                    "the clock can't be scaled in a networked session, or the scale is negative"
                        .into()
                })
            },
        )
        .at("Time", &["time_set_scale"]),
    ]
}

// ----- Scenes, saves and assets (ABI 1.12, 1.13, 1.16, 1.23) -------------------------------

/// The preload's handle when the engine refused it: the node leaves by `Failed`.
const REFUSED: u64 = 1;

/// The preload's start: asks for the asset. The path says which one, so the handle only says
/// whether the engine took the request.
unsafe fn preload_start(host: *mut c_void, _: Entity, args: &[PropertyValue]) -> Answer {
    // SAFETY: context function contract.
    let status = unsafe { by_name(host, text(&args[0]), HOST_API.asset_preload) };
    Ok(Some(PropertyValue::U64(if status == ACKEE_OK {
        0
    } else {
        REFUSED
    })))
}

/// The preload's poll: done when the asset is ready or failed, or the request was refused.
unsafe fn preload_poll(host: *mut c_void, _: Entity, args: &[PropertyValue]) -> Answer {
    if wide(&args[0]) == REFUSED {
        return Ok(Some(results(vec![
            ("done", PropertyValue::Bool(true)),
            ("ok", PropertyValue::Bool(false)),
        ])));
    }
    // SAFETY: context function contract.
    let state = unsafe { by_name(host, text(&args[1]), HOST_API.asset_state) };
    let finished = matches!(state, ACKEE_ASSET_READY | ACKEE_ASSET_FAILED);
    Ok(Some(results(vec![
        ("done", PropertyValue::Bool(finished)),
        ("ok", PropertyValue::Bool(state == ACKEE_ASSET_READY)),
    ])))
}

fn game() -> Vec<Native> {
    let [preload, preload_poll] = latent(
        "preload",
        &[("path", TypeDesc::Asset)],
        &[],
        preload_start,
        preload_poll,
    );
    vec![
        // The scene is replaced at the end of the frame, and the graph with it, so this node
        // answers at once rather than waiting for a `Completed` its graph would never see.
        context(
            "load_scene",
            IMPURE,
            &[("path", TypeDesc::Asset)],
            None,
            |host, _, args| {
                // SAFETY: context function contract.
                let status = unsafe { by_name(host, text(&args[0]), HOST_API.scene_load) };
                done(status, || format!("`{}` can't be loaded", text(&args[0])))
            },
        )
        .at("Game|Scenes", &["scene_load"]),
        context("reload_scene", IMPURE, &[], None, |host, _, _| {
            // SAFETY: context function contract.
            unsafe { (HOST_API.scene_reload)(host) };
            Ok(None)
        })
        .at("Game|Scenes", &["scene_reload"]),
        context("quit", IMPURE, &[], None, |host, _, _| {
            // SAFETY: context function contract.
            unsafe { (HOST_API.quit)(host) };
            Ok(None)
        })
        .at("Game", &["quit"]),
        context(
            "save_peek",
            PURE,
            &[("slot", TypeDesc::String), ("name", TypeDesc::String)],
            Some(crate::natives::outputs_struct(
                "save_peek",
                &[("found", TypeDesc::Bool), ("value", TypeDesc::F64)],
            )),
            |host, _, args| {
                let (slot, name) = (text(&args[0]), text(&args[1]));
                let mut value = 0.0;
                // SAFETY: both names are valid for the call and `value` is writable.
                let found = unsafe {
                    (HOST_API.save_peek)(
                        host,
                        slot.as_ptr().cast(),
                        slot.len(),
                        name.as_ptr().cast(),
                        name.len(),
                        &mut value,
                    )
                };
                Ok(Some(results(vec![
                    ("found", PropertyValue::Bool(found)),
                    ("value", PropertyValue::F64(value)),
                ])))
            },
        )
        .at("Game|Saves", &["save_peek"]),
        preload.at("Game|Assets", &["asset_preload", "asset_state"]),
        preload_poll,
        context(
            "asset_state",
            PURE,
            &[("path", TypeDesc::Asset)],
            Some(TypeDesc::I32),
            |host, _, args| {
                // SAFETY: context function contract.
                let state = unsafe { by_name(host, text(&args[0]), HOST_API.asset_state) };
                Ok(Some(PropertyValue::I32(state as i32)))
            },
        )
        .at("Game|Assets", &["asset_state"]),
    ]
}

// ----- Settings and the display (ABI 1.11, 1.13, 1.20) ---------------------------------------

fn settings() -> Vec<Native> {
    vec![
        context(
            "graphics_setting",
            PURE,
            &[("name", TypeDesc::String)],
            Some(TypeDesc::F32),
            |host, _, args| {
                // SAFETY: context function contract.
                let value = unsafe { by_name(host, text(&args[0]), HOST_API.graphics_get) };
                Ok(Some(PropertyValue::F32(value)))
            },
        )
        .at("Settings|Graphics", &["graphics_get"]),
        context(
            "set_graphics_setting",
            IMPURE,
            &[("name", TypeDesc::String), ("value", TypeDesc::F32)],
            Some(TypeDesc::Bool),
            |host, _, args| {
                let name = text(&args[0]);
                // SAFETY: the name is valid for the call.
                let set = unsafe {
                    (HOST_API.graphics_set)(host, name.as_ptr().cast(), name.len(), float(&args[1]))
                };
                Ok(Some(PropertyValue::Bool(set)))
            },
        )
        .at("Settings|Graphics", &["graphics_set"]),
        context(
            "resolution",
            PURE,
            &[],
            Some(TypeDesc::Vec2),
            |host, _, _| {
                let mut out = AckeeVec2::default();
                // SAFETY: `out` is writable.
                unsafe { (HOST_API.resolution_get)(host, &mut out) };
                Ok(Some(out_v2(out)))
            },
        )
        .at("Settings|Display", &["resolution_get"]),
        context(
            "set_resolution",
            IMPURE,
            &[("width", TypeDesc::I32), ("height", TypeDesc::I32)],
            Some(TypeDesc::Bool),
            |host, _, args| {
                // SAFETY: context function contract.
                let set = unsafe {
                    (HOST_API.resolution_set)(host, unsigned(&args[0]), unsigned(&args[1]))
                };
                Ok(Some(PropertyValue::Bool(set)))
            },
        )
        .at("Settings|Display", &["resolution_set"]),
        context(
            "player_setting",
            PURE,
            &[("name", TypeDesc::String)],
            Some(crate::natives::outputs_struct(
                "player_setting",
                &[("found", TypeDesc::Bool), ("value", TypeDesc::F64)],
            )),
            |host, _, args| {
                let name = text(&args[0]);
                let mut value = 0.0;
                // SAFETY: the name is valid and `value` writable.
                let found = unsafe {
                    (HOST_API.setting_get)(host, name.as_ptr().cast(), name.len(), &mut value)
                };
                Ok(Some(results(vec![
                    ("found", PropertyValue::Bool(found)),
                    ("value", PropertyValue::F64(value)),
                ])))
            },
        )
        .at("Settings|Player", &["setting_get"]),
        context(
            "set_player_setting",
            IMPURE,
            &[("name", TypeDesc::String), ("value", TypeDesc::F64)],
            None,
            |host, _, args| {
                let name = text(&args[0]);
                // SAFETY: the name is valid for the call.
                unsafe {
                    (HOST_API.setting_set)(host, name.as_ptr().cast(), name.len(), number(&args[1]))
                };
                Ok(None)
            },
        )
        .at("Settings|Player", &["setting_set"]),
        context(
            "window_mode",
            PURE,
            &[],
            Some(crate::natives::outputs_struct(
                "window_mode",
                &[
                    ("known", TypeDesc::Bool),
                    ("mode", TypeDesc::I32),
                    ("monitor", TypeDesc::I32),
                    ("width", TypeDesc::I32),
                    ("height", TypeDesc::I32),
                    ("refresh_millihertz", TypeDesc::I32),
                ],
            )),
            |host, _, _| {
                let mut out = AckeeWindowMode::default();
                // SAFETY: `out` is writable.
                let known = unsafe { (HOST_API.window_mode_get)(host, &mut out) };
                Ok(Some(results(vec![
                    ("known", PropertyValue::Bool(known)),
                    ("mode", PropertyValue::I32(out.mode as i32)),
                    ("monitor", PropertyValue::I32(out.monitor as i32)),
                    ("width", PropertyValue::I32(out.width as i32)),
                    ("height", PropertyValue::I32(out.height as i32)),
                    (
                        "refresh_millihertz",
                        PropertyValue::I32(out.refresh_millihertz as i32),
                    ),
                ])))
            },
        )
        .at("Settings|Display", &["window_mode_get"]),
        context(
            "set_window_mode",
            IMPURE,
            &[
                ("mode", TypeDesc::I32),
                ("monitor", TypeDesc::I32),
                ("width", TypeDesc::I32),
                ("height", TypeDesc::I32),
                ("refresh_millihertz", TypeDesc::I32),
            ],
            Some(TypeDesc::Bool),
            |host, _, args| {
                let mode = AckeeWindowMode {
                    mode: unsigned(&args[0]),
                    monitor: unsigned(&args[1]),
                    width: unsigned(&args[2]),
                    height: unsigned(&args[3]),
                    refresh_millihertz: unsigned(&args[4]),
                };
                // SAFETY: the mode is readable.
                let set = unsafe { (HOST_API.window_mode_set)(host, &mode) };
                Ok(Some(PropertyValue::Bool(set)))
            },
        )
        .at("Settings|Display", &["window_mode_set"]),
        context(
            "monitor_count",
            PURE,
            &[],
            Some(TypeDesc::I32),
            |host, _, _| {
                // SAFETY: context function contract.
                let count = unsafe { (HOST_API.monitor_count)(host) };
                Ok(Some(PropertyValue::I32(count as i32)))
            },
        )
        .at("Settings|Display", &["monitor_count"]),
        context(
            "monitor",
            PURE,
            &[("index", TypeDesc::I32)],
            Some(crate::natives::outputs_struct(
                "monitor",
                &[
                    ("found", TypeDesc::Bool),
                    ("name", TypeDesc::String),
                    ("position", TypeDesc::Vec2),
                    ("width", TypeDesc::I32),
                    ("height", TypeDesc::I32),
                    ("refresh_millihertz", TypeDesc::I32),
                    ("scale_factor", TypeDesc::F32),
                    ("flags", TypeDesc::I32),
                ],
            )),
            |host, _, args| {
                let index = unsigned(&args[0]);
                let mut out = AckeeMonitor::default();
                let mut length = 0usize;
                // SAFETY: a null name buffer asks for the length; `out` is writable.
                let found = unsafe {
                    (HOST_API.monitor_get)(
                        host,
                        index,
                        &mut out,
                        std::ptr::null_mut(),
                        0,
                        &mut length,
                    )
                };
                let mut name = vec![0u8; length];
                if found && length > 0 {
                    // SAFETY: the buffer holds the length just reported.
                    unsafe {
                        (HOST_API.monitor_get)(
                            host,
                            index,
                            &mut out,
                            name.as_mut_ptr().cast(),
                            name.len(),
                            std::ptr::null_mut(),
                        )
                    };
                }
                Ok(Some(results(vec![
                    ("found", PropertyValue::Bool(found)),
                    (
                        "name",
                        PropertyValue::String(String::from_utf8_lossy(&name).into_owned()),
                    ),
                    (
                        "position",
                        PropertyValue::Vec2([out.x as f32, out.y as f32]),
                    ),
                    ("width", PropertyValue::I32(out.width as i32)),
                    ("height", PropertyValue::I32(out.height as i32)),
                    (
                        "refresh_millihertz",
                        PropertyValue::I32(out.refresh_millihertz as i32),
                    ),
                    ("scale_factor", PropertyValue::F32(out.scale_factor)),
                    ("flags", PropertyValue::I32(out.flags as i32)),
                ])))
            },
        )
        .at("Settings|Display", &["monitor_get"]),
        context(
            "display_mode_count",
            PURE,
            &[("monitor", TypeDesc::I32)],
            Some(TypeDesc::I32),
            |host, _, args| {
                // SAFETY: context function contract.
                let count = unsafe { (HOST_API.display_mode_count)(host, unsigned(&args[0])) };
                Ok(Some(PropertyValue::I32(count as i32)))
            },
        )
        .at("Settings|Display", &["display_mode_count"]),
        context(
            "display_mode",
            PURE,
            &[("monitor", TypeDesc::I32), ("index", TypeDesc::I32)],
            Some(crate::natives::outputs_struct(
                "display_mode",
                &[
                    ("found", TypeDesc::Bool),
                    ("width", TypeDesc::I32),
                    ("height", TypeDesc::I32),
                    ("refresh_millihertz", TypeDesc::I32),
                ],
            )),
            |host, _, args| {
                let mut out = AckeeDisplayMode::default();
                // SAFETY: `out` is writable.
                let found = unsafe {
                    (HOST_API.display_mode_get)(
                        host,
                        unsigned(&args[0]),
                        unsigned(&args[1]),
                        &mut out,
                    )
                };
                Ok(Some(results(vec![
                    ("found", PropertyValue::Bool(found)),
                    ("width", PropertyValue::I32(out.width as i32)),
                    ("height", PropertyValue::I32(out.height as i32)),
                    (
                        "refresh_millihertz",
                        PropertyValue::I32(out.refresh_millihertz as i32),
                    ),
                ])))
            },
        )
        .at("Settings|Display", &["display_mode_get"]),
    ]
}

// ----- Positional sound (ABI 1.22) ----------------------------------------------------------

fn audio() -> Vec<Native> {
    vec![
        context(
            "sound_play_at",
            IMPURE,
            &[
                ("path", TypeDesc::Asset),
                ("position", TypeDesc::Vec3),
                ("volume", TypeDesc::F32),
                ("min_distance", TypeDesc::F32),
                ("max_distance", TypeDesc::F32),
                ("rolloff", TypeDesc::I32),
                ("bus", TypeDesc::I32),
                ("looping", TypeDesc::Bool),
            ],
            Some(TypeDesc::U32),
            |host, _, args| {
                let path = text(&args[0]);
                let spatial = AckeeSoundSpatial {
                    min_distance: float(&args[3]),
                    max_distance: float(&args[4]),
                    rolloff: unsigned(&args[5]),
                    bus: unsigned(&args[6]),
                    flags: if boolean(&args[7]) {
                        ackee_script_api::ACKEE_SOUND_LOOP
                    } else {
                        0
                    },
                };
                // SAFETY: the path, position and settings are readable for the call.
                let handle = unsafe {
                    (HOST_API.sound_play_at)(
                        host,
                        path.as_ptr().cast(),
                        path.len(),
                        &v3(&args[1]),
                        float(&args[2]),
                        &spatial,
                    )
                };
                Ok(Some(PropertyValue::U32(handle)))
            },
        )
        .at("Audio|Positional", &["sound_play_at"]),
        context(
            "sound_attach",
            IMPURE,
            &[("handle", TypeDesc::U32), entity()],
            None,
            |host, me, args| {
                // SAFETY: context function contract.
                let status = unsafe {
                    (HOST_API.sound_attach)(host, unsigned(&args[0]), target(me, &args[1]))
                };
                done(status, || "no playing sound has that handle".into())
            },
        )
        .at("Audio|Positional", &["sound_attach"]),
    ]
}

// ----- UI (ABI 1.2, 1.22) --------------------------------------------------------------------

fn ui() -> Vec<Native> {
    vec![
        context(
            "ui_image",
            IMPURE,
            &[
                ("rect", TypeDesc::Vec4),
                ("color", TypeDesc::Color),
                ("path", TypeDesc::Asset),
            ],
            None,
            |host, _, args| {
                let path = text(&args[2]);
                // SAFETY: the rectangle, colour and path are readable for the call.
                let status = unsafe {
                    (HOST_API.ui_image)(
                        host,
                        &rect(&args[0]),
                        &color(&args[1]),
                        path.as_ptr().cast(),
                        path.len(),
                    )
                };
                done(status, || format!("`{path}` can't be drawn"))
            },
        )
        .at("UI", &["ui_image"]),
        context(
            "ui_font",
            IMPURE,
            &[("path", TypeDesc::Asset)],
            Some(TypeDesc::U32),
            |host, _, args| {
                // SAFETY: context function contract.
                let font = unsafe { by_name(host, text(&args[0]), HOST_API.ui_font) };
                Ok(Some(PropertyValue::U32(font)))
            },
        )
        .at("UI|Text", &["ui_font"]),
        context(
            "ui_text_box",
            IMPURE,
            &[
                ("font", TypeDesc::U32),
                ("position", TypeDesc::Vec2),
                ("size", TypeDesc::F32),
                ("max_width", TypeDesc::F32),
                ("color", TypeDesc::Color),
                ("align", TypeDesc::I32),
                ("text", TypeDesc::String),
            ],
            None,
            |host, _, args| {
                let [x, y, _, _] = vec(&args[1]);
                let value = text(&args[6]);
                // SAFETY: the colour and text are readable for the call.
                unsafe {
                    (HOST_API.ui_text_box)(
                        host,
                        unsigned(&args[0]),
                        x,
                        y,
                        float(&args[2]),
                        float(&args[3]),
                        &color(&args[4]),
                        unsigned(&args[5]),
                        value.as_ptr().cast(),
                        value.len(),
                    );
                }
                Ok(None)
            },
        )
        .at("UI|Text", &["ui_text_box"]),
        context(
            "ui_measure_text",
            PURE,
            &[
                ("font", TypeDesc::U32),
                ("size", TypeDesc::F32),
                ("text", TypeDesc::String),
                ("max_width", TypeDesc::F32),
            ],
            Some(TypeDesc::Vec2),
            |host, _, args| {
                let value = text(&args[2]);
                let mut out = AckeeVec2::default();
                // SAFETY: the text is readable and `out` writable.
                unsafe {
                    (HOST_API.ui_measure_text)(
                        host,
                        unsigned(&args[0]),
                        float(&args[1]),
                        value.as_ptr().cast(),
                        value.len(),
                        float(&args[3]),
                        &mut out,
                    );
                }
                Ok(Some(out_v2(out)))
            },
        )
        .at("UI|Text", &["ui_measure_text"]),
        // A zero rectangle clears the clip.
        context(
            "ui_set_clip",
            IMPURE,
            &[("rect", TypeDesc::Vec4)],
            None,
            |host, _, args| {
                let clip = rect(&args[0]);
                let none = clip.width <= 0.0 || clip.height <= 0.0;
                // SAFETY: the rectangle is readable, or null to clear the clip.
                unsafe {
                    (HOST_API.ui_set_clip)(host, if none { std::ptr::null() } else { &clip })
                };
                Ok(None)
            },
        )
        .at("UI", &["ui_set_clip"]),
    ]
}

// ----- Sprites, particles and clip playback (ABI 1.2) ----------------------------------------

fn sprites() -> Vec<Native> {
    vec![
        context(
            "sprite_play",
            IMPURE,
            &[entity(), ("animation", TypeDesc::String)],
            None,
            |host, me, args| {
                let name = text(&args[1]);
                // SAFETY: the name is valid for the call.
                let status = unsafe {
                    (HOST_API.sprite_play)(
                        host,
                        target(me, &args[0]),
                        name.as_ptr().cast(),
                        name.len(),
                    )
                };
                done(status, || {
                    format!("the entity has no sprite animation `{name}`")
                })
            },
        )
        .at("Sprites", &["sprite_play"]),
        context(
            "sprite_set_frame",
            IMPURE,
            &[entity(), ("frame", TypeDesc::I32)],
            None,
            |host, me, args| {
                // SAFETY: context function contract.
                let status = unsafe {
                    (HOST_API.sprite_set_frame)(host, target(me, &args[0]), unsigned(&args[1]))
                };
                done(status, || "the entity has no sprite".into())
            },
        )
        .at("Sprites", &["sprite_set_frame"]),
        context(
            "sprite_set_color",
            IMPURE,
            &[entity(), ("color", TypeDesc::Color)],
            None,
            |host, me, args| {
                // SAFETY: the colour is readable.
                let status = unsafe {
                    (HOST_API.sprite_set_color)(host, target(me, &args[0]), &color(&args[1]))
                };
                done(status, || "the entity has no sprite".into())
            },
        )
        .at("Sprites", &["sprite_set_color"]),
        context(
            "sprite_set_flip",
            IMPURE,
            &[
                entity(),
                ("flip_x", TypeDesc::Bool),
                ("flip_y", TypeDesc::Bool),
            ],
            None,
            |host, me, args| {
                // SAFETY: context function contract.
                let status = unsafe {
                    (HOST_API.sprite_set_flip)(
                        host,
                        target(me, &args[0]),
                        boolean(&args[1]),
                        boolean(&args[2]),
                    )
                };
                done(status, || "the entity has no sprite".into())
            },
        )
        .at("Sprites", &["sprite_set_flip"]),
        context(
            "particles_burst",
            IMPURE,
            &[entity(), ("count", TypeDesc::I32)],
            None,
            |host, me, args| {
                // SAFETY: context function contract.
                let status = unsafe {
                    (HOST_API.particles_burst)(host, target(me, &args[0]), unsigned(&args[1]))
                };
                done(status, || "the entity has no particle emitter".into())
            },
        )
        .at("Particles", &["particles_burst"]),
        context(
            "set_particles_emitting",
            IMPURE,
            &[entity(), ("emitting", TypeDesc::Bool)],
            None,
            |host, me, args| {
                // SAFETY: context function contract.
                let status = unsafe {
                    (HOST_API.particles_set_emitting)(host, target(me, &args[0]), boolean(&args[1]))
                };
                done(status, || "the entity has no particle emitter".into())
            },
        )
        .at("Particles", &["particles_set_emitting"]),
        context(
            "set_animation_speed",
            IMPURE,
            &[entity(), ("speed", TypeDesc::F32)],
            None,
            |host, me, args| {
                // SAFETY: context function contract.
                let status = unsafe {
                    (HOST_API.animation_set_speed)(host, target(me, &args[0]), float(&args[1]))
                };
                done(status, || "the entity has no animator".into())
            },
        )
        .at("Animation", &["animation_set_speed"]),
        context(
            "animation_time",
            PURE,
            &[entity()],
            Some(TypeDesc::F32),
            |host, me, args| {
                // SAFETY: context function contract.
                let time = unsafe { (HOST_API.animation_time)(host, target(me, &args[0])) };
                Ok(Some(PropertyValue::F32(time)))
            },
        )
        .at("Animation", &["animation_time"]),
    ]
}

// ----- Terrain (ABI 1.8) ---------------------------------------------------------------------

fn terrain() -> Vec<Native> {
    let xz = [("x", TypeDesc::F32), ("z", TypeDesc::F32)];
    vec![
        context(
            "terrain_height",
            PURE,
            &xz,
            Some(crate::natives::outputs_struct(
                "terrain_height",
                &[("found", TypeDesc::Bool), ("height", TypeDesc::F32)],
            )),
            |host, _, args| {
                let mut out = 0.0f32;
                // SAFETY: `out` is writable.
                let found = unsafe {
                    (HOST_API.terrain_height_at)(host, float(&args[0]), float(&args[1]), &mut out)
                };
                Ok(Some(results(vec![
                    ("found", PropertyValue::Bool(found)),
                    ("height", PropertyValue::F32(out)),
                ])))
            },
        )
        .at("Terrain", &["terrain_height_at"]),
        context(
            "terrain_normal",
            PURE,
            &xz,
            Some(crate::natives::outputs_struct(
                "terrain_normal",
                &[("found", TypeDesc::Bool), ("normal", TypeDesc::Vec3)],
            )),
            |host, _, args| {
                let mut out = AckeeVec3::default();
                // SAFETY: `out` is writable.
                let found = unsafe {
                    (HOST_API.terrain_normal_at)(host, float(&args[0]), float(&args[1]), &mut out)
                };
                Ok(Some(results(vec![
                    ("found", PropertyValue::Bool(found)),
                    ("normal", out_v3(out)),
                ])))
            },
        )
        .at("Terrain", &["terrain_normal_at"]),
        context(
            "terrain_layer",
            PURE,
            &xz,
            Some(crate::natives::outputs_struct(
                "terrain_layer",
                &[("index", TypeDesc::I32), ("name", TypeDesc::String)],
            )),
            |host, _, args| {
                let (x, z) = (float(&args[0]), float(&args[1]));
                let mut length = 0usize;
                // SAFETY: a null buffer asks for the name's length.
                let index = unsafe {
                    (HOST_API.terrain_layer_at)(host, x, z, std::ptr::null_mut(), 0, &mut length)
                };
                let mut name = vec![0u8; length];
                if index >= 0 && length > 0 {
                    // SAFETY: the buffer holds the length just reported.
                    unsafe {
                        (HOST_API.terrain_layer_at)(
                            host,
                            x,
                            z,
                            name.as_mut_ptr().cast(),
                            name.len(),
                            std::ptr::null_mut(),
                        )
                    };
                }
                Ok(Some(results(vec![
                    ("index", PropertyValue::I32(index)),
                    (
                        "name",
                        PropertyValue::String(String::from_utf8_lossy(&name).into_owned()),
                    ),
                ])))
            },
        )
        .at("Terrain", &["terrain_layer_at"]),
    ]
}

// ----- Characters (ABI 1.14, 1.24) -----------------------------------------------------------

fn characters() -> Vec<Native> {
    vec![
        context(
            "socket_transform",
            PURE,
            &[entity(), ("socket", TypeDesc::String)],
            Some(crate::natives::outputs_struct(
                "socket_transform",
                &[("position", TypeDesc::Vec3), ("rotation", TypeDesc::Quat)],
            )),
            |host, me, args| {
                let name = text(&args[1]);
                let mut position = AckeeVec3::default();
                let mut rotation = identity().rotation;
                // SAFETY: the name is valid and both outputs writable.
                let status = unsafe {
                    (HOST_API.socket_transform)(
                        host,
                        target(me, &args[0]),
                        name.as_ptr().cast(),
                        name.len(),
                        &mut position,
                        &mut rotation,
                    )
                };
                done(status, || format!("the entity has no socket `{name}`"))?;
                Ok(Some(results(vec![
                    ("position", out_v3(position)),
                    ("rotation", out_quat(rotation)),
                ])))
            },
        )
        .at("Characters|Sockets", &["socket_transform"]),
        // A foot name of "" is every foot; `features` is a set of `ACKEE_FOOT_*` bits.
        context(
            "set_foot_features",
            IMPURE,
            &[
                entity(),
                ("foot", TypeDesc::String),
                ("features", TypeDesc::I32),
                ("enabled", TypeDesc::Bool),
            ],
            None,
            |host, me, args| {
                let foot = text(&args[1]);
                // SAFETY: the name is valid for the call.
                let status = unsafe {
                    (HOST_API.foot_features_set)(
                        host,
                        target(me, &args[0]),
                        foot.as_ptr().cast(),
                        foot.len(),
                        unsigned(&args[2]),
                        boolean(&args[3]),
                    )
                };
                done(status, || {
                    format!("the rig has no foot `{foot}` with those features")
                })
            },
        )
        .at("Characters|IK", &["foot_features_set"]),
        context(
            "foot_state",
            PURE,
            &[entity(), ("foot", TypeDesc::String)],
            Some(crate::natives::outputs_struct(
                "foot_state",
                &[
                    ("pinned_at", TypeDesc::Vec3),
                    ("toe_roll", TypeDesc::F32),
                    ("stride_ratio", TypeDesc::F32),
                    ("features", TypeDesc::I32),
                    ("locked", TypeDesc::Bool),
                ],
            )),
            |host, me, args| {
                let foot = text(&args[1]);
                let mut out = AckeeFootState::default();
                // SAFETY: the name is valid and `out` writable.
                let status = unsafe {
                    (HOST_API.foot_state)(
                        host,
                        target(me, &args[0]),
                        foot.as_ptr().cast(),
                        foot.len(),
                        &mut out,
                    )
                };
                done(status, || format!("the rig has no foot `{foot}`"))?;
                Ok(Some(results(vec![
                    ("pinned_at", out_v3(out.pinned_at)),
                    ("toe_roll", PropertyValue::F32(out.toe_roll)),
                    ("stride_ratio", PropertyValue::F32(out.stride_ratio)),
                    ("features", PropertyValue::I32(out.features as i32)),
                    ("locked", PropertyValue::Bool(out.locked)),
                ])))
            },
        )
        .at("Characters|IK", &["foot_state"]),
    ]
}

// ----- The camera and materials (ABI 1.10) ---------------------------------------------------

fn rendering() -> Vec<Native> {
    vec![
        context(
            "set_camera_focus_distance",
            IMPURE,
            &[entity(), ("metres", TypeDesc::F32)],
            None,
            |host, me, args| {
                // SAFETY: context function contract.
                let status = unsafe {
                    (HOST_API.camera_set_focus_distance)(
                        host,
                        target(me, &args[0]),
                        float(&args[1]),
                    )
                };
                done(status, || "the entity has no physical camera".into())
            },
        )
        .at("Rendering|Camera", &["camera_set_focus_distance"]),
        context(
            "set_exposure_compensation",
            IMPURE,
            &[entity(), ("stops", TypeDesc::F32)],
            None,
            |host, me, args| {
                // SAFETY: context function contract.
                let status = unsafe {
                    (HOST_API.camera_set_exposure_compensation)(
                        host,
                        target(me, &args[0]),
                        float(&args[1]),
                    )
                };
                done(status, || "the entity has no camera".into())
            },
        )
        .at("Rendering|Camera", &["camera_set_exposure_compensation"]),
        context(
            "material_parameter",
            PURE,
            &[("name", TypeDesc::String)],
            Some(TypeDesc::Vec4),
            |host, _, args| {
                let name = text(&args[0]);
                let mut value = [0.0f32; 4];
                // SAFETY: the name is valid and the four floats writable.
                let status = unsafe {
                    (HOST_API.material_parameter_get)(
                        host,
                        name.as_ptr().cast(),
                        name.len(),
                        value.as_mut_ptr(),
                    )
                };
                done(status, || {
                    format!("there is no material parameter `{name}`")
                })?;
                Ok(Some(PropertyValue::Vec4(value)))
            },
        )
        .at("Rendering|Materials", &["material_parameter_get"]),
        context(
            "set_material_parameter",
            IMPURE,
            &[("name", TypeDesc::String), ("value", TypeDesc::Vec4)],
            None,
            |host, _, args| {
                let name = text(&args[0]);
                let value = vec(&args[1]);
                // SAFETY: the name is valid and the four floats readable.
                let status = unsafe {
                    (HOST_API.material_parameter_set)(
                        host,
                        name.as_ptr().cast(),
                        name.len(),
                        value.as_ptr(),
                    )
                };
                done(status, || {
                    format!("there is no material parameter `{name}`")
                })
            },
        )
        .at("Rendering|Materials", &["material_parameter_set"]),
    ]
}

// ----- Networking (ABI 1.7) ------------------------------------------------------------------

fn networking() -> Vec<Native> {
    vec![
        context("net_mode", PURE, &[], Some(TypeDesc::I32), |host, _, _| {
            // SAFETY: context function contract.
            let mode = unsafe { (HOST_API.net_mode)(host) };
            Ok(Some(PropertyValue::I32(mode as i32)))
        })
        .at("Networking", &["net_mode"]),
        context(
            "local_client",
            PURE,
            &[],
            Some(TypeDesc::U32),
            |host, _, _| {
                // SAFETY: context function contract.
                let client = unsafe { (HOST_API.net_local_client)(host) };
                Ok(Some(PropertyValue::U32(client)))
            },
        )
        .at("Networking", &["net_local_client"]),
        context(
            "net_owner",
            PURE,
            &[entity()],
            Some(TypeDesc::U32),
            |host, me, args| {
                // SAFETY: context function contract.
                let owner = unsafe { (HOST_API.net_owner)(host, target(me, &args[0])) };
                Ok(Some(PropertyValue::U32(owner)))
            },
        )
        .at("Networking", &["net_owner"]),
        context(
            "set_net_owner",
            IMPURE,
            &[entity(), ("owner", TypeDesc::U32)],
            None,
            |host, me, args| {
                // SAFETY: context function contract.
                let status = unsafe {
                    (HOST_API.net_set_owner)(host, target(me, &args[0]), unsigned(&args[1]))
                };
                done(status, || {
                    "only the server sets owners, of replicated entities".into()
                })
            },
        )
        .at("Networking", &["net_set_owner"]),
        context(
            "net_spawn",
            IMPURE,
            &[
                ("prefab", TypeDesc::Asset),
                ("position", TypeDesc::Vec3),
                ("owner", TypeDesc::U32),
            ],
            Some(TypeDesc::Entity),
            |host, _, args| {
                let prefab = text(&args[0]);
                let mut out = AckeeEntity::default();
                // SAFETY: the path and position are readable and `out` writable.
                let status = unsafe {
                    (HOST_API.net_spawn)(
                        host,
                        prefab.as_ptr().cast(),
                        prefab.len(),
                        &v3(&args[1]),
                        unsigned(&args[2]),
                        &mut out,
                    )
                };
                done(status, || {
                    format!("`{prefab}` can't be spawned here (servers spawn)")
                })?;
                Ok(Some(out_entity(out)))
            },
        )
        .at("Networking", &["net_spawn"]),
    ]
}

// ----- Navigation (ABI 1.18) -----------------------------------------------------------------

fn agent(value: &PropertyValue) -> i32 {
    int(value)
}

/// A path as the ABI's points, from an array pin of `vec3`s.
fn nav_points(value: &PropertyValue) -> Vec<AckeeNavPoint> {
    match value {
        PropertyValue::Array(points) => points
            .iter()
            .map(|p| AckeeNavPoint {
                position: v3(p),
                flags: 0,
                link: AckeeEntity::default(),
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// Finds a path: whether it reaches `to` (rather than ending at the nearest point that can be
/// reached), and its points (empty when there is no path at all).
///
/// # Safety
/// `host` must be a live callback's host pointer.
unsafe fn find_path(
    host: *mut c_void,
    agent: i32,
    from: &AckeeVec3,
    to: &AckeeVec3,
) -> (bool, Vec<AckeeVec3>) {
    let mut count = 0u32;
    // SAFETY: counting with no buffer.
    let reached = unsafe {
        (HOST_API.nav_find_path)(host, agent, from, to, std::ptr::null_mut(), 0, &mut count)
    };
    let mut points = vec![AckeeNavPoint::default(); count as usize];
    let mut written = 0u32;
    // SAFETY: the buffer holds `count` points.
    unsafe {
        (HOST_API.nav_find_path)(
            host,
            agent,
            from,
            to,
            points.as_mut_ptr(),
            count,
            &mut written,
        )
    };
    points.truncate(written.min(count) as usize);
    (
        reached == ackee_script_api::ACKEE_NAV_PATH_COMPLETE && !points.is_empty(),
        points.into_iter().map(|p| p.position).collect(),
    )
}

/// Where each latent `move_to` is: its path and the point it walks to next.
#[derive(Default)]
pub(crate) struct Moves {
    next_handle: u64,
    moves: std::collections::BTreeMap<u64, Move>,
}

struct Move {
    path: Vec<AckeeVec3>,
    next: usize,
    last_time: f64,
}

/// How many `move_to` walks are under way.
pub(crate) fn walks(world: &ackee_ecs::World) -> usize {
    world
        .resource::<Moves>()
        .map_or(0, |moves| moves.moves.len())
}

/// Moves every latent `move_to`'s path by `-delta` with the rest of the world (a floating
/// origin's rebase, Phase 55c), so a walk under way goes on to the same places.
pub fn shift_latent_moves(world: &mut ackee_ecs::World, delta: ackee_core::math::Vec3) {
    let Some(moves) = world.resource_mut::<Moves>() else {
        return;
    };
    for walk in moves.moves.values_mut() {
        for point in &mut walk.path {
            point.x -= delta.x;
            point.y -= delta.y;
            point.z -= delta.z;
        }
    }
}

/// `move_to`'s start: finds a path from the entity to the goal and remembers it.
unsafe fn move_to_start(host: *mut c_void, me: Entity, args: &[PropertyValue]) -> Answer {
    let who = target(me, &args[0]);
    let mut here = identity();
    // SAFETY: context function contract; `here` is writable.
    let status = unsafe { (HOST_API.get_transform)(host, who, &mut here) };
    done(status, || "the entity has no transform".into())?;
    // SAFETY: as above.
    let (reached, path) =
        unsafe { find_path(host, agent(&args[1]), &here.translation, &v3(&args[2])) };
    // SAFETY: context function contract.
    let now = unsafe { (HOST_API.time_elapsed)(host) };
    let handle = crate::api::with_host(host, 0, |_, world| {
        if world.resource::<Moves>().is_none() {
            world.insert_resource(Moves::default());
        }
        let moves = world.resource_mut::<Moves>().expect("inserted above");
        moves.next_handle += 1;
        let handle = moves.next_handle;
        let path = if reached { path } else { Vec::new() };
        moves.moves.insert(
            handle,
            Move {
                path,
                next: 1,
                last_time: now,
            },
        );
        handle
    });
    Ok(Some(PropertyValue::U64(handle)))
}

/// `move_to`'s poll: moves the character along its path for the time since the last poll, on
/// the ground plane (the controller keeps it on slopes and steps; falling is the game's, as it
/// is for any character it moves).
unsafe fn move_to_poll(host: *mut c_void, me: Entity, args: &[PropertyValue]) -> Answer {
    let finish = |ok: bool| {
        Ok(Some(results(vec![
            ("done", PropertyValue::Bool(true)),
            ("ok", PropertyValue::Bool(ok)),
        ])))
    };
    let handle = wide(&args[0]);
    let who = target(me, &args[1]);
    let (speed, acceptance) = (float(&args[4]).max(0.0), float(&args[5]).max(0.01));
    // SAFETY: context function contract.
    let now = unsafe { (HOST_API.time_elapsed)(host) };
    let step = crate::api::with_host(host, None, |_, world| {
        let moves = world.resource_mut::<Moves>()?;
        let entry = moves.moves.get_mut(&handle)?;
        let dt = (now - entry.last_time).max(0.0) as f32;
        entry.last_time = now;
        Some((entry.path.clone(), entry.next, dt))
    });
    let Some((path, mut next, dt)) = step else {
        return finish(false);
    };
    let forget = |host| {
        crate::api::with_host(host, (), |_, world| {
            if let Some(moves) = world.resource_mut::<Moves>() {
                moves.moves.remove(&handle);
            }
        });
    };
    if path.is_empty() {
        forget(host);
        return finish(false);
    }
    let mut here = identity();
    // SAFETY: `here` is writable.
    if unsafe { (HOST_API.get_transform)(host, who, &mut here) } != ACKEE_OK {
        forget(host);
        return finish(false);
    }
    let position = here.translation;
    let flat = |a: &AckeeVec3, b: &AckeeVec3| {
        let (x, z) = (b.x - a.x, b.z - a.z);
        (x, z, (x * x + z * z).sqrt())
    };
    while next < path.len() && flat(&position, &path[next]).2 <= acceptance && next + 1 < path.len()
    {
        next += 1;
    }
    let goal = &path[(next).min(path.len() - 1)];
    let (x, z, distance) = flat(&position, goal);
    if next >= path.len() - 1 && distance <= acceptance {
        forget(host);
        return finish(true);
    }
    // `move_character` takes this step's translation, not a velocity; the last step stops
    // at the point instead of passing it.
    let reach = (speed * dt).min(distance);
    let desired = if distance > 0.0 {
        AckeeVec3 {
            x: x / distance * reach,
            y: 0.0,
            z: z / distance * reach,
        }
    } else {
        AckeeVec3::default()
    };
    let mut out = AckeeCharacterMove::default();
    // SAFETY: the vector is readable and `out` writable.
    let status = unsafe { (HOST_API.move_character)(host, who, &desired, dt, &mut out) };
    if status != ACKEE_OK {
        forget(host);
        return finish(false);
    }
    crate::api::with_host(host, (), |_, world| {
        if let Some(entry) = world
            .resource_mut::<Moves>()
            .and_then(|m| m.moves.get_mut(&handle))
        {
            entry.next = next;
        }
    });
    Ok(Some(results(vec![
        ("done", PropertyValue::Bool(false)),
        ("ok", PropertyValue::Bool(false)),
    ])))
}

/// `move_to`'s cancel: forgets the path, so nothing walks it.
unsafe fn move_to_cancel(host: *mut c_void, _: Entity, args: &[PropertyValue]) -> Answer {
    let handle = wide(&args[0]);
    crate::api::with_host(host, (), |_, world| {
        if let Some(moves) = world.resource_mut::<Moves>() {
            moves.moves.remove(&handle);
        }
    });
    Ok(None)
}

/// `wait_for_animation_event`'s start: nothing to start, so handle 0.
unsafe fn wait_event_start(_: *mut c_void, _: Entity, _: &[PropertyValue]) -> Answer {
    Ok(Some(PropertyValue::U64(0)))
}

/// `wait_for_animation_event`'s poll: done once the entity's graph fires the named event.
unsafe fn wait_event_poll(host: *mut c_void, me: Entity, args: &[PropertyValue]) -> Answer {
    let who = target(me, &args[1]);
    let wanted = text(&args[2]);
    // SAFETY: context function contract.
    let fired = unsafe { crate::natives_context::fired(host, who, wanted) };
    Ok(Some(results(vec![
        ("done", PropertyValue::Bool(fired)),
        ("ok", PropertyValue::Bool(fired)),
    ])))
}

fn navigation() -> Vec<Native> {
    let agent_pin = || ("agent", TypeDesc::I32);
    let move_params = [
        entity(),
        agent_pin(),
        ("goal", TypeDesc::Vec3),
        ("speed", TypeDesc::F32),
        ("acceptance", TypeDesc::F32),
    ];
    let [move_to, move_to_poll] = latent("move_to", &move_params, &[], move_to_start, move_to_poll);
    let move_to_cancel = latent_cancel("move_to", &move_params, move_to_cancel);
    let [wait_event, wait_event_poll] = latent(
        "wait_for_animation_event",
        &[entity(), ("name", TypeDesc::String)],
        &[],
        wait_event_start,
        wait_event_poll,
    );
    vec![
        context(
            "nav_agent",
            PURE,
            &[("name", TypeDesc::String)],
            Some(TypeDesc::I32),
            |host, _, args| {
                // SAFETY: context function contract.
                let agent = unsafe { by_name(host, text(&args[0]), HOST_API.nav_agent) };
                Ok(Some(PropertyValue::I32(agent)))
            },
        )
        .at("Navigation", &["nav_agent"]),
        context(
            "find_path",
            PURE,
            &[
                agent_pin(),
                ("from", TypeDesc::Vec3),
                ("to", TypeDesc::Vec3),
            ],
            Some(crate::natives::outputs_struct(
                "find_path",
                &[
                    ("reached", TypeDesc::Bool),
                    ("points", TypeDesc::Array(Box::new(TypeDesc::Vec3))),
                    ("version", TypeDesc::U64),
                ],
            )),
            |host, _, args| {
                // SAFETY: context function contract.
                let (reached, points) =
                    unsafe { find_path(host, agent(&args[0]), &v3(&args[1]), &v3(&args[2])) };
                // SAFETY: context function contract.
                let version = unsafe { (HOST_API.nav_version)(host) };
                Ok(Some(results(vec![
                    ("reached", PropertyValue::Bool(reached)),
                    (
                        "points",
                        PropertyValue::Array(points.into_iter().map(out_v3).collect()),
                    ),
                    ("version", PropertyValue::U64(version)),
                ])))
            },
        )
        .at("Navigation", &["nav_find_path"]),
        context(
            "nearest_nav_point",
            PURE,
            &[
                agent_pin(),
                ("point", TypeDesc::Vec3),
                ("extents", TypeDesc::Vec3),
            ],
            Some(crate::natives::outputs_struct(
                "nearest_nav_point",
                &[("found", TypeDesc::Bool), ("point", TypeDesc::Vec3)],
            )),
            |host, _, args| {
                let mut out = AckeeVec3::default();
                // SAFETY: the vectors are readable and `out` writable.
                let found = unsafe {
                    (HOST_API.nav_nearest_point)(
                        host,
                        agent(&args[0]),
                        &v3(&args[1]),
                        &v3(&args[2]),
                        &mut out,
                    )
                };
                Ok(Some(results(vec![
                    ("found", PropertyValue::Bool(found)),
                    ("point", out_v3(out)),
                ])))
            },
        )
        .at("Navigation", &["nav_nearest_point"]),
        context(
            "random_nav_point",
            PURE,
            &[
                agent_pin(),
                ("center", TypeDesc::Vec3),
                ("radius", TypeDesc::F32),
                ("seed", TypeDesc::U64),
            ],
            Some(crate::natives::outputs_struct(
                "random_nav_point",
                &[("found", TypeDesc::Bool), ("point", TypeDesc::Vec3)],
            )),
            |host, _, args| {
                let mut out = AckeeVec3::default();
                // SAFETY: the centre is readable and `out` writable.
                let found = unsafe {
                    (HOST_API.nav_random_point)(
                        host,
                        agent(&args[0]),
                        &v3(&args[1]),
                        float(&args[2]),
                        wide(&args[3]),
                        &mut out,
                    )
                };
                Ok(Some(results(vec![
                    ("found", PropertyValue::Bool(found)),
                    ("point", out_v3(out)),
                ])))
            },
        )
        .at("Navigation", &["nav_random_point"]),
        context(
            "nav_raycast",
            PURE,
            &[
                agent_pin(),
                ("from", TypeDesc::Vec3),
                ("to", TypeDesc::Vec3),
            ],
            Some(crate::natives::outputs_struct(
                "nav_raycast",
                &[
                    ("blocked", TypeDesc::Bool),
                    ("point", TypeDesc::Vec3),
                    ("normal", TypeDesc::Vec3),
                    ("fraction", TypeDesc::F32),
                ],
            )),
            |host, _, args| {
                let mut out = AckeeNavHit::default();
                // SAFETY: both points are readable and `out` writable.
                let blocked = unsafe {
                    (HOST_API.nav_raycast)(
                        host,
                        agent(&args[0]),
                        &v3(&args[1]),
                        &v3(&args[2]),
                        &mut out,
                    )
                };
                Ok(Some(results(vec![
                    ("blocked", PropertyValue::Bool(blocked)),
                    ("point", out_v3(out.point)),
                    ("normal", out_v3(out.normal)),
                    ("fraction", PropertyValue::F32(out.fraction)),
                ])))
            },
        )
        .at("Navigation", &["nav_raycast"]),
        context(
            "nav_height",
            PURE,
            &[agent_pin(), ("point", TypeDesc::Vec3)],
            Some(crate::natives::outputs_struct(
                "nav_height",
                &[("found", TypeDesc::Bool), ("height", TypeDesc::F32)],
            )),
            |host, _, args| {
                let mut out = 0.0f32;
                // SAFETY: the point is readable and `out` writable.
                let found = unsafe {
                    (HOST_API.nav_height)(host, agent(&args[0]), &v3(&args[1]), &mut out)
                };
                Ok(Some(results(vec![
                    ("found", PropertyValue::Bool(found)),
                    ("height", PropertyValue::F32(out)),
                ])))
            },
        )
        .at("Navigation", &["nav_height"]),
        context(
            "nav_area",
            PURE,
            &[("name", TypeDesc::String)],
            Some(TypeDesc::I32),
            |host, _, args| {
                // SAFETY: context function contract.
                let area = unsafe { by_name(host, text(&args[0]), HOST_API.nav_area) };
                Ok(Some(PropertyValue::I32(area)))
            },
        )
        .at("Navigation", &["nav_area"]),
        context(
            "set_nav_area_cost",
            IMPURE,
            &[
                agent_pin(),
                ("area", TypeDesc::I32),
                ("cost", TypeDesc::F32),
            ],
            None,
            |host, _, args| {
                // SAFETY: context function contract.
                let status = unsafe {
                    (HOST_API.nav_set_area_cost)(
                        host,
                        agent(&args[0]),
                        int(&args[1]),
                        float(&args[2]),
                    )
                };
                done(status, || {
                    "no such agent or area, or a cost below one".into()
                })
            },
        )
        .at("Navigation", &["nav_set_area_cost"]),
        context(
            "set_nav_link_enabled",
            IMPURE,
            &[("link", TypeDesc::Entity), ("enabled", TypeDesc::Bool)],
            None,
            |host, me, args| {
                // SAFETY: context function contract.
                let status = unsafe {
                    (HOST_API.nav_set_link_enabled)(host, target(me, &args[0]), boolean(&args[1]))
                };
                done(status, || "the entity is no navigation link".into())
            },
        )
        .at("Navigation", &["nav_set_link_enabled"]),
        context(
            "nav_link",
            PURE,
            &[("link", TypeDesc::Entity)],
            Some(crate::natives::outputs_struct(
                "nav_link",
                &[
                    ("found", TypeDesc::Bool),
                    ("start", TypeDesc::Vec3),
                    ("end", TypeDesc::Vec3),
                    ("kind", TypeDesc::U32),
                    ("bidirectional", TypeDesc::Bool),
                    ("enabled", TypeDesc::Bool),
                    ("joined", TypeDesc::Bool),
                ],
            )),
            |host, me, args| {
                let mut link = AckeeNavLink::default();
                let who = target(me, &args[0]);
                // The engine function behind the row, through the row's mode (ADR 0125).
                let found = crate::natives_abi151::parallel(host, false, |state, world| {
                    crate::api_nav::nav_link(
                        state,
                        world,
                        who,
                        ackee_abi_core::OptOut::to(Some(&mut link)),
                    )
                });
                let has = |flag| PropertyValue::Bool(found && link.flags & flag != 0);
                Ok(Some(results(vec![
                    ("found", PropertyValue::Bool(found)),
                    ("start", out_v3(link.start)),
                    ("end", out_v3(link.end)),
                    ("kind", PropertyValue::U32(link.kind)),
                    ("bidirectional", has(ACKEE_NAV_LINK_BIDIRECTIONAL)),
                    ("enabled", has(ACKEE_NAV_LINK_ENABLED)),
                    ("joined", has(ACKEE_NAV_LINK_JOINED)),
                ])))
            },
        )
        .at("Navigation", &["nav_link"]),
        context(
            "nav_rebuild",
            IMPURE,
            &[("min", TypeDesc::Vec3), ("max", TypeDesc::Vec3)],
            None,
            |host, _, args| {
                // SAFETY: both corners are readable.
                let status = unsafe { (HOST_API.nav_rebuild)(host, &v3(&args[0]), &v3(&args[1])) };
                done(status, || "there is no navigation mesh to rebuild".into())
            },
        )
        .at("Navigation", &["nav_rebuild"]),
        context(
            "nav_version",
            PURE,
            &[],
            Some(TypeDesc::U64),
            |host, _, _| {
                // SAFETY: context function contract.
                let version = unsafe { (HOST_API.nav_version)(host) };
                Ok(Some(PropertyValue::U64(version)))
            },
        )
        .at("Navigation", &["nav_version"]),
        context(
            "nav_path_stale",
            PURE,
            &[
                agent_pin(),
                ("points", TypeDesc::Array(Box::new(TypeDesc::Vec3))),
                ("version", TypeDesc::U64),
            ],
            Some(TypeDesc::Bool),
            |host, _, args| {
                let points = nav_points(&args[1]);
                // SAFETY: the points are readable for their count.
                let stale = unsafe {
                    (HOST_API.nav_path_stale)(
                        host,
                        agent(&args[0]),
                        points.as_ptr(),
                        points.len() as u32,
                        wide(&args[2]),
                    )
                };
                Ok(Some(PropertyValue::Bool(stale)))
            },
        )
        .at("Navigation", &["nav_path_stale"]),
        move_to.at(
            "Navigation",
            &[
                "nav_find_path",
                "move_character",
                "get_transform",
                "time_elapsed",
            ],
        ),
        move_to_poll,
        move_to_cancel,
        wait_event.at(
            "Animation|Events",
            &["animation_event_count", "animation_event"],
        ),
        wait_event_poll,
    ]
}

// ----- Sequences, property clips and montages (ABI 1.28) -----------------------------------

use ackee_script_api::{
    ACKEE_MONTAGE_COMPLETED, ACKEE_MONTAGE_INTERRUPTED, ACKEE_MONTAGE_PLAYING,
    ACKEE_MONTAGE_STOPPED, ACKEE_MONTAGE_UNKNOWN,
};

fn handle_of(value: &PropertyValue) -> u32 {
    match value {
        PropertyValue::U64(v) => u32::try_from(*v).unwrap_or(0),
        other => unsigned(other),
    }
}

/// `play_sequence`'s start: the sequence's handle, 0 when it did not load.
unsafe fn sequence_start(host: *mut c_void, _: Entity, args: &[PropertyValue]) -> Answer {
    let path = text(&args[0]);
    // SAFETY: the path is readable for the call.
    let handle = unsafe { (HOST_API.sequence_play)(host, path.as_ptr().cast(), path.len()) };
    Ok(Some(PropertyValue::U64(u64::from(handle))))
}

/// `play_sequence`'s poll: done once it has stopped; failed when it never started.
unsafe fn sequence_poll(host: *mut c_void, _: Entity, args: &[PropertyValue]) -> Answer {
    let handle = handle_of(&args[0]);
    let (done, ok) = match handle {
        0 => (true, false),
        // SAFETY: context function contract.
        _ => (
            unsafe { (HOST_API.sequence_time)(host, handle) } < 0.0,
            true,
        ),
    };
    Ok(Some(results(vec![
        ("done", PropertyValue::Bool(done)),
        ("ok", PropertyValue::Bool(ok)),
    ])))
}

/// `play_montage`'s start: the montage's id, 0 when it could not play.
unsafe fn montage_start(host: *mut c_void, me: Entity, args: &[PropertyValue]) -> Answer {
    let (slot, montage, section) = (text(&args[1]), text(&args[2]), text(&args[3]));
    // SAFETY: the strings are readable for the call.
    let id = unsafe {
        (HOST_API.montage_play)(
            host,
            target(me, &args[0]),
            slot.as_ptr().cast(),
            slot.len(),
            montage.as_ptr().cast(),
            montage.len(),
            section.as_ptr().cast(),
            section.len(),
        )
    };
    Ok(Some(PropertyValue::U64(u64::from(id))))
}

/// `play_montage`'s poll: done when the montage ends, with whether it was cut short.
unsafe fn montage_poll(host: *mut c_void, me: Entity, args: &[PropertyValue]) -> Answer {
    let id = handle_of(&args[0]);
    let state = match id {
        0 => ACKEE_MONTAGE_UNKNOWN,
        // SAFETY: context function contract.
        _ => unsafe { (HOST_API.montage_state)(host, target(me, &args[1]), id) },
    };
    let (done, ok, interrupted) = match state {
        ACKEE_MONTAGE_PLAYING => (false, true, false),
        ACKEE_MONTAGE_COMPLETED => (true, true, false),
        ACKEE_MONTAGE_INTERRUPTED | ACKEE_MONTAGE_STOPPED => (true, true, true),
        _ => (true, false, false),
    };
    Ok(Some(results(vec![
        ("done", PropertyValue::Bool(done)),
        ("ok", PropertyValue::Bool(ok)),
        ("interrupted", PropertyValue::Bool(interrupted)),
    ])))
}

/// How long a montage a behaviour tree aborts takes to ease out, in seconds.
const MONTAGE_CANCEL_SECONDS: f32 = 0.2;

/// `play_montage`'s cancel: eases the slot's montage out, if it is still the one started.
unsafe fn montage_cancel(host: *mut c_void, me: Entity, args: &[PropertyValue]) -> Answer {
    let id = handle_of(&args[0]);
    let who = target(me, &args[1]);
    let slot = text(&args[2]);
    // SAFETY: context function contract; the slot string is readable for the call.
    unsafe {
        if id != 0 && (HOST_API.montage_state)(host, who, id) == ACKEE_MONTAGE_PLAYING {
            (HOST_API.montage_stop)(
                host,
                who,
                slot.as_ptr().cast(),
                slot.len(),
                MONTAGE_CANCEL_SECONDS,
            );
        }
    }
    Ok(None)
}

fn actions() -> Vec<Native> {
    let [play_sequence, play_sequence_poll] = latent(
        "play_sequence",
        &[("path", TypeDesc::Asset)],
        &[],
        sequence_start,
        sequence_poll,
    );
    let montage_params = [
        entity(),
        ("slot", TypeDesc::String),
        ("montage", TypeDesc::String),
        ("section", TypeDesc::String),
    ];
    let [play_montage, play_montage_poll] = latent(
        "play_montage",
        &montage_params,
        &[("interrupted", TypeDesc::Bool)],
        montage_start,
        montage_poll,
    );
    let play_montage_cancel = latent_cancel("play_montage", &montage_params, montage_cancel);
    vec![
        play_sequence.at("Sequences", &["sequence_play", "sequence_time"]),
        play_sequence_poll,
        // Starts one without waiting for it: its handle, 0 if it did not load.
        context(
            "start_sequence",
            IMPURE,
            &[("path", TypeDesc::Asset)],
            Some(TypeDesc::U32),
            |host, _, args| {
                let path = text(&args[0]);
                // SAFETY: the path is readable for the call.
                let handle =
                    unsafe { (HOST_API.sequence_play)(host, path.as_ptr().cast(), path.len()) };
                Ok(Some(PropertyValue::U32(handle)))
            },
        )
        .at("Sequences", &["sequence_play"]),
        context(
            "stop_sequence",
            IMPURE,
            &[("handle", TypeDesc::U32)],
            Some(TypeDesc::Bool),
            |host, _, args| {
                // SAFETY: context function contract.
                let stopped = unsafe { (HOST_API.sequence_stop)(host, unsigned(&args[0])) };
                Ok(Some(PropertyValue::Bool(stopped)))
            },
        )
        .at("Sequences", &["sequence_stop"]),
        context(
            "sequence_time",
            PURE,
            &[("handle", TypeDesc::U32)],
            Some(TypeDesc::F32),
            |host, _, args| {
                // SAFETY: context function contract.
                let time = unsafe { (HOST_API.sequence_time)(host, unsigned(&args[0])) };
                Ok(Some(PropertyValue::F32(time)))
            },
        )
        .at("Sequences", &["sequence_time"]),
        context(
            "play_property_clip",
            IMPURE,
            &[entity(), ("path", TypeDesc::Asset)],
            Some(TypeDesc::Bool),
            |host, me, args| {
                let path = text(&args[1]);
                // SAFETY: the path is readable for the call.
                let status = unsafe {
                    (HOST_API.property_clip_play)(
                        host,
                        target(me, &args[0]),
                        path.as_ptr().cast(),
                        path.len(),
                    )
                };
                Ok(Some(PropertyValue::Bool(status == ACKEE_OK)))
            },
        )
        .at("Sequences|Property clips", &["property_clip_play"]),
        context(
            "stop_property_clip",
            IMPURE,
            &[entity()],
            Some(TypeDesc::Bool),
            |host, me, args| {
                // SAFETY: context function contract.
                let stopped = unsafe { (HOST_API.property_clip_stop)(host, target(me, &args[0])) };
                Ok(Some(PropertyValue::Bool(stopped)))
            },
        )
        .at("Sequences|Property clips", &["property_clip_stop"]),
        play_montage.at("Animation|Montages", &["montage_play", "montage_state"]),
        play_montage_poll,
        play_montage_cancel,
        context(
            "stop_montage",
            IMPURE,
            &[
                entity(),
                ("slot", TypeDesc::String),
                ("seconds", TypeDesc::F32),
            ],
            Some(TypeDesc::Bool),
            |host, me, args| {
                let slot = text(&args[1]);
                // SAFETY: the slot is readable for the call.
                let stopped = unsafe {
                    (HOST_API.montage_stop)(
                        host,
                        target(me, &args[0]),
                        slot.as_ptr().cast(),
                        slot.len(),
                        float(&args[2]),
                    )
                };
                Ok(Some(PropertyValue::Bool(stopped)))
            },
        )
        .at("Animation|Montages", &["montage_stop"]),
        context(
            "jump_montage",
            IMPURE,
            &[
                entity(),
                ("slot", TypeDesc::String),
                ("section", TypeDesc::String),
            ],
            Some(TypeDesc::Bool),
            |host, me, args| {
                let (slot, section) = (text(&args[1]), text(&args[2]));
                // SAFETY: the strings are readable for the call.
                let jumped = unsafe {
                    (HOST_API.montage_jump)(
                        host,
                        target(me, &args[0]),
                        slot.as_ptr().cast(),
                        slot.len(),
                        section.as_ptr().cast(),
                        section.len(),
                    )
                };
                Ok(Some(PropertyValue::Bool(jumped)))
            },
        )
        .at("Animation|Montages", &["montage_jump"]),
        context(
            "montage_state",
            PURE,
            &[entity(), ("id", TypeDesc::U32)],
            Some(TypeDesc::I32),
            |host, me, args| {
                // SAFETY: context function contract.
                let state = unsafe {
                    (HOST_API.montage_state)(host, target(me, &args[0]), unsigned(&args[1]))
                };
                Ok(Some(PropertyValue::I32(state as i32)))
            },
        )
        .at("Animation|Montages", &["montage_state"]),
    ]
}

// ----- Additive scenes and scene changes (ABI 1.29) -----------------------------------------

use ackee_script_api::{ACKEE_SCENE_LOADED, ACKEE_SCENE_NONE, ACKEE_SCENE_PENDING};

/// `add_scene`'s start: the scene's handle, 0 when it could not be added.
unsafe fn scene_add_start(host: *mut c_void, _: Entity, args: &[PropertyValue]) -> Answer {
    let path = text(&args[0]);
    // SAFETY: the path is readable for the call.
    let handle = unsafe { (HOST_API.scene_add)(host, path.as_ptr().cast(), path.len()) };
    Ok(Some(PropertyValue::U64(u64::from(handle))))
}

/// `add_scene`'s poll: done once its entities are in the world; failed when it was never
/// added or did not load.
unsafe fn scene_add_poll(host: *mut c_void, _: Entity, args: &[PropertyValue]) -> Answer {
    let handle = handle_of(&args[0]);
    let state = match handle {
        0 => ACKEE_SCENE_NONE,
        // SAFETY: context function contract.
        _ => unsafe { (HOST_API.scene_added_state)(host, handle) },
    };
    let (done, ok) = match state {
        ACKEE_SCENE_PENDING => (false, true),
        ACKEE_SCENE_LOADED => (true, true),
        _ => (true, false),
    };
    Ok(Some(results(vec![
        ("done", PropertyValue::Bool(done)),
        ("ok", PropertyValue::Bool(ok)),
        ("handle", PropertyValue::U32(handle)),
    ])))
}

fn scenes() -> Vec<Native> {
    let [add_scene, add_scene_poll] = latent(
        "add_scene",
        &[("path", TypeDesc::Asset)],
        &[("handle", TypeDesc::U32)],
        scene_add_start,
        scene_add_poll,
    );
    vec![
        add_scene.at("Game|Scenes", &["scene_add", "scene_added_state"]),
        add_scene_poll,
        context(
            "remove_scene",
            IMPURE,
            &[("handle", TypeDesc::U32)],
            Some(TypeDesc::Bool),
            |host, _, args| {
                // SAFETY: context function contract.
                let removed = unsafe { (HOST_API.scene_remove)(host, unsigned(&args[0])) };
                Ok(Some(PropertyValue::Bool(removed)))
            },
        )
        .at("Game|Scenes", &["scene_remove"]),
        context(
            "scene_added",
            PURE,
            &[("handle", TypeDesc::U32)],
            Some(TypeDesc::Bool),
            |host, _, args| {
                // SAFETY: context function contract.
                let state = unsafe { (HOST_API.scene_added_state)(host, unsigned(&args[0])) };
                Ok(Some(PropertyValue::Bool(state == ACKEE_SCENE_LOADED)))
            },
        )
        .at("Game|Scenes", &["scene_added_state"]),
        context(
            "change_scene",
            IMPURE,
            &[("path", TypeDesc::Asset)],
            Some(TypeDesc::Bool),
            |host, _, args| {
                let path = text(&args[0]);
                // SAFETY: the path is readable for the call.
                let status =
                    unsafe { (HOST_API.scene_change)(host, path.as_ptr().cast(), path.len()) };
                Ok(Some(PropertyValue::Bool(status == ACKEE_OK)))
            },
        )
        .at("Game|Scenes", &["scene_change"]),
        context(
            "scene_change_progress",
            PURE,
            &[],
            Some(TypeDesc::F32),
            |host, _, _| {
                // SAFETY: context function contract.
                let progress = unsafe { (HOST_API.scene_change_progress)(host) };
                Ok(Some(PropertyValue::F32(progress)))
            },
        )
        .at("Game|Scenes", &["scene_change_progress"]),
    ]
}

// ----- Platform services, lobbies and the relay (ABI 1.30) ---------------------------------

/// A text pin's bytes as an ABI call takes them.
fn call_text<T>(value: &PropertyValue, f: impl FnOnce(*const std::ffi::c_char, usize) -> T) -> T {
    let text = text(value);
    f(text.as_ptr().cast(), text.len())
}

fn storefront() -> Vec<Native> {
    vec![
        context(
            "unlock_achievement",
            IMPURE,
            &[("id", TypeDesc::String)],
            Some(TypeDesc::Bool),
            |host, _, args| {
                // SAFETY: the text is readable for the call.
                let newly = call_text(&args[0], |p, n| unsafe {
                    (HOST_API.achievement_unlock)(host, p, n)
                });
                Ok(Some(PropertyValue::Bool(newly)))
            },
        )
        .at("Game|Platform", &["achievement_unlock"]),
        context(
            "achievement_unlocked",
            PURE,
            &[("id", TypeDesc::String)],
            Some(TypeDesc::Bool),
            |host, _, args| {
                // SAFETY: as above.
                let unlocked = call_text(&args[0], |p, n| unsafe {
                    (HOST_API.achievement_unlocked)(host, p, n)
                });
                Ok(Some(PropertyValue::Bool(unlocked)))
            },
        )
        .at("Game|Platform", &["achievement_unlocked"]),
        context(
            "set_stat",
            IMPURE,
            &[("name", TypeDesc::String), ("value", TypeDesc::F64)],
            Some(TypeDesc::Bool),
            |host, _, args| {
                let value = number(&args[1]);
                // SAFETY: as above.
                let set = call_text(&args[0], |p, n| unsafe {
                    (HOST_API.stat_set)(host, p, n, value)
                });
                Ok(Some(PropertyValue::Bool(set)))
            },
        )
        .at("Game|Platform", &["stat_set"]),
        context(
            "get_stat",
            PURE,
            &[("name", TypeDesc::String)],
            Some(TypeDesc::F64),
            |host, _, args| {
                let mut value = 0.0;
                // SAFETY: as above, and a writable value.
                call_text(&args[0], |p, n| unsafe {
                    (HOST_API.stat_get)(host, p, n, &mut value)
                });
                Ok(Some(PropertyValue::F64(value)))
            },
        )
        .at("Game|Platform", &["stat_get"]),
        context(
            "submit_score",
            IMPURE,
            &[("board", TypeDesc::String), ("score", TypeDesc::I64)],
            None,
            |host, _, args| {
                let score = match &args[1] {
                    PropertyValue::I64(v) => *v,
                    other => i64::from(int(other)),
                };
                // SAFETY: as above.
                call_text(&args[0], |p, n| unsafe {
                    (HOST_API.leaderboard_submit)(host, p, n, score)
                });
                Ok(None)
            },
        )
        .at("Game|Platform", &["leaderboard_submit"]),
        context(
            "set_presence",
            IMPURE,
            &[("key", TypeDesc::String), ("value", TypeDesc::String)],
            None,
            |host, _, args| {
                let (key, value) = (text(&args[0]), text(&args[1]));
                // SAFETY: both texts are readable for the call.
                unsafe {
                    (HOST_API.presence_set)(
                        host,
                        key.as_ptr().cast(),
                        key.len(),
                        value.as_ptr().cast(),
                        value.len(),
                    );
                }
                Ok(None)
            },
        )
        .at("Game|Platform", &["presence_set"]),
        context(
            "overlay_active",
            PURE,
            &[],
            Some(TypeDesc::Bool),
            |host, _, _| {
                // SAFETY: context function contract.
                Ok(Some(PropertyValue::Bool(unsafe {
                    (HOST_API.overlay_active)(host)
                })))
            },
        )
        .at("Game|Platform", &["overlay_active"]),
        context(
            "dlc_owned",
            PURE,
            &[("app_id", TypeDesc::U32)],
            Some(TypeDesc::Bool),
            |host, _, args| {
                // SAFETY: context function contract.
                let owned = unsafe { (HOST_API.dlc_owned)(host, unsigned(&args[0])) };
                Ok(Some(PropertyValue::Bool(owned)))
            },
        )
        .at("Game|Platform", &["dlc_owned"]),
        context(
            "open_store",
            IMPURE,
            &[("app_id", TypeDesc::U32), ("add_to_cart", TypeDesc::Bool)],
            Some(TypeDesc::Bool),
            |host, _, args| {
                let cart = boolean(&args[1]);
                // SAFETY: context function contract.
                let opened = unsafe { (HOST_API.store_open)(host, unsigned(&args[0]), cart) };
                Ok(Some(PropertyValue::Bool(opened)))
            },
        )
        .at("Game|Platform", &["store_open"]),
        context(
            "take_dlc_installed",
            IMPURE,
            &[],
            Some(TypeDesc::U32),
            |host, _, _| {
                // SAFETY: context function contract.
                let app_id = unsafe { (HOST_API.dlc_take_installed)(host) };
                Ok(Some(PropertyValue::U32(app_id)))
            },
        )
        .at("Game|Platform", &["dlc_take_installed"]),
        context(
            "create_lobby",
            IMPURE,
            &[("max_members", TypeDesc::U32), ("public", TypeDesc::Bool)],
            Some(TypeDesc::U64),
            |host, _, args| {
                let public = boolean(&args[1]);
                // SAFETY: context function contract.
                let id = unsafe { (HOST_API.lobby_create)(host, unsigned(&args[0]), public) };
                Ok(Some(PropertyValue::U64(id)))
            },
        )
        .at("Game|Lobbies", &["lobby_create"]),
        context(
            "join_lobby",
            IMPURE,
            &[("lobby", TypeDesc::U64)],
            Some(TypeDesc::Bool),
            |host, _, args| {
                // SAFETY: context function contract.
                let joined = unsafe { (HOST_API.lobby_join)(host, wide(&args[0])) };
                Ok(Some(PropertyValue::Bool(joined)))
            },
        )
        .at("Game|Lobbies", &["lobby_join"]),
        context("leave_lobby", IMPURE, &[], None, |host, _, _| {
            // SAFETY: context function contract.
            unsafe { (HOST_API.lobby_leave)(host) };
            Ok(None)
        })
        .at("Game|Lobbies", &["lobby_leave"]),
        context(
            "invite_to_lobby",
            IMPURE,
            &[],
            Some(TypeDesc::Bool),
            |host, _, _| {
                // SAFETY: context function contract.
                Ok(Some(PropertyValue::Bool(unsafe {
                    (HOST_API.lobby_invite)(host)
                })))
            },
        )
        .at("Game|Lobbies", &["lobby_invite"]),
        context(
            "take_lobby_invite",
            IMPURE,
            &[],
            Some(TypeDesc::U64),
            |host, _, _| {
                // SAFETY: context function contract.
                Ok(Some(PropertyValue::U64(unsafe {
                    (HOST_API.lobby_take_invite)(host)
                })))
            },
        )
        .at("Game|Lobbies", &["lobby_take_invite"]),
        context(
            "host_over_relay",
            IMPURE,
            &[],
            Some(TypeDesc::Bool),
            |host, _, _| {
                // SAFETY: context function contract.
                Ok(Some(PropertyValue::Bool(
                    unsafe { (HOST_API.net_host_relay)(host) } == ACKEE_OK,
                )))
            },
        )
        .at("Game|Lobbies", &["net_host_relay"]),
        context(
            "join_over_relay",
            IMPURE,
            &[],
            Some(TypeDesc::Bool),
            |host, _, _| {
                // SAFETY: context function contract.
                Ok(Some(PropertyValue::Bool(
                    unsafe { (HOST_API.net_join_relay)(host) } == ACKEE_OK,
                )))
            },
        )
        .at("Game|Lobbies", &["net_join_relay"]),
    ]
}

// ----- Blackboards, behaviour trees, perception and queries (ABI 1.31) ---------------------

/// A blackboard read node: the entity and key, answering the value (its type's zero when the
/// key is missing or of another type).
fn blackboard_read(
    name: &'static str,
    ty: TypeDesc,
    read: crate::natives_context::ContextFn,
    call: &'static [&'static str],
) -> Native {
    context(
        name,
        PURE,
        &[entity(), ("key", TypeDesc::String)],
        Some(ty),
        read,
    )
    .at("AI|Blackboard", call)
}

/// A blackboard write node: the entity, key and value, answering whether it was written.
fn blackboard_write(
    name: &'static str,
    ty: TypeDesc,
    write: crate::natives_context::ContextFn,
    call: &'static [&'static str],
) -> Native {
    context(
        name,
        IMPURE,
        &[entity(), ("key", TypeDesc::String), ("value", ty)],
        Some(TypeDesc::Bool),
        write,
    )
    .at("AI|Blackboard", call)
}

fn agents() -> Vec<Native> {
    vec![
        blackboard_read(
            "blackboard_bool",
            TypeDesc::Bool,
            |host, me, args| {
                let mut value = false;
                // SAFETY: the key is readable and `value` writable for the call.
                call_text(&args[1], |p, n| unsafe {
                    (HOST_API.blackboard_get_bool)(host, target(me, &args[0]), p, n, &mut value)
                });
                Ok(Some(PropertyValue::Bool(value)))
            },
            &["blackboard_get_bool"],
        ),
        blackboard_read(
            "blackboard_int",
            TypeDesc::I32,
            |host, me, args| {
                let mut value = 0;
                // SAFETY: as above.
                call_text(&args[1], |p, n| unsafe {
                    (HOST_API.blackboard_get_int)(host, target(me, &args[0]), p, n, &mut value)
                });
                Ok(Some(PropertyValue::I32(value)))
            },
            &["blackboard_get_int"],
        ),
        blackboard_read(
            "blackboard_float",
            TypeDesc::F32,
            |host, me, args| {
                let mut value = 0.0;
                // SAFETY: as above.
                call_text(&args[1], |p, n| unsafe {
                    (HOST_API.blackboard_get_float)(host, target(me, &args[0]), p, n, &mut value)
                });
                Ok(Some(PropertyValue::F32(value)))
            },
            &["blackboard_get_float"],
        ),
        blackboard_read(
            "blackboard_vector",
            TypeDesc::Vec3,
            |host, me, args| {
                let mut value = AckeeVec3::default();
                // SAFETY: as above.
                call_text(&args[1], |p, n| unsafe {
                    (HOST_API.blackboard_get_vector)(host, target(me, &args[0]), p, n, &mut value)
                });
                Ok(Some(out_v3(value)))
            },
            &["blackboard_get_vector"],
        ),
        blackboard_read(
            "blackboard_entity",
            TypeDesc::Entity,
            |host, me, args| {
                let mut value = AckeeEntity::default();
                // SAFETY: as above.
                call_text(&args[1], |p, n| unsafe {
                    (HOST_API.blackboard_get_entity)(host, target(me, &args[0]), p, n, &mut value)
                });
                Ok(Some(out_entity(value)))
            },
            &["blackboard_get_entity"],
        ),
        blackboard_read(
            "blackboard_name",
            TypeDesc::String,
            |host, me, args| {
                let who = target(me, &args[0]);
                let key = text(&args[1]);
                let name = read_text(|out, capacity| {
                    let mut written = 0;
                    // SAFETY: the key is readable, `out` writable for `capacity` bytes.
                    let found = unsafe {
                        (HOST_API.blackboard_get_name)(
                            host,
                            who,
                            key.as_ptr().cast(),
                            key.len(),
                            out,
                            capacity,
                            &mut written,
                        )
                    };
                    if found { written } else { 0 }
                });
                Ok(Some(PropertyValue::String(name)))
            },
            &["blackboard_get_name"],
        ),
        blackboard_write(
            "set_blackboard_bool",
            TypeDesc::Bool,
            |host, me, args| {
                let value = boolean(&args[2]);
                // SAFETY: the key is readable for the call.
                let set = call_text(&args[1], |p, n| unsafe {
                    (HOST_API.blackboard_set_bool)(host, target(me, &args[0]), p, n, value)
                });
                Ok(Some(PropertyValue::Bool(set)))
            },
            &["blackboard_set_bool"],
        ),
        blackboard_write(
            "set_blackboard_int",
            TypeDesc::I32,
            |host, me, args| {
                let value = int(&args[2]);
                // SAFETY: as above.
                let set = call_text(&args[1], |p, n| unsafe {
                    (HOST_API.blackboard_set_int)(host, target(me, &args[0]), p, n, value)
                });
                Ok(Some(PropertyValue::Bool(set)))
            },
            &["blackboard_set_int"],
        ),
        blackboard_write(
            "set_blackboard_float",
            TypeDesc::F32,
            |host, me, args| {
                let value = float(&args[2]);
                // SAFETY: as above.
                let set = call_text(&args[1], |p, n| unsafe {
                    (HOST_API.blackboard_set_float)(host, target(me, &args[0]), p, n, value)
                });
                Ok(Some(PropertyValue::Bool(set)))
            },
            &["blackboard_set_float"],
        ),
        blackboard_write(
            "set_blackboard_vector",
            TypeDesc::Vec3,
            |host, me, args| {
                let value = v3(&args[2]);
                // SAFETY: as above, and a readable vector.
                let set = call_text(&args[1], |p, n| unsafe {
                    (HOST_API.blackboard_set_vector)(host, target(me, &args[0]), p, n, &value)
                });
                Ok(Some(PropertyValue::Bool(set)))
            },
            &["blackboard_set_vector"],
        ),
        blackboard_write(
            "set_blackboard_entity",
            TypeDesc::Entity,
            |host, me, args| {
                // The value pin's none is none, not the agent: a key is cleared with it.
                let value = match &args[2] {
                    PropertyValue::Entity(bits) => to_abi_entity(Entity::from_bits(*bits)),
                    _ => AckeeEntity::default(),
                };
                // SAFETY: as above.
                let set = call_text(&args[1], |p, n| unsafe {
                    (HOST_API.blackboard_set_entity)(host, target(me, &args[0]), p, n, value)
                });
                Ok(Some(PropertyValue::Bool(set)))
            },
            &["blackboard_set_entity"],
        ),
        blackboard_write(
            "set_blackboard_name",
            TypeDesc::String,
            |host, me, args| {
                let (key, value) = (text(&args[1]), text(&args[2]));
                // SAFETY: both texts are readable for the call.
                let set = unsafe {
                    (HOST_API.blackboard_set_name)(
                        host,
                        target(me, &args[0]),
                        key.as_ptr().cast(),
                        key.len(),
                        value.as_ptr().cast(),
                        value.len(),
                    )
                };
                Ok(Some(PropertyValue::Bool(set)))
            },
            &["blackboard_set_name"],
        ),
        context(
            "clear_blackboard_key",
            IMPURE,
            &[entity(), ("key", TypeDesc::String)],
            Some(TypeDesc::Bool),
            |host, me, args| {
                // SAFETY: the key is readable for the call.
                let cleared = call_text(&args[1], |p, n| unsafe {
                    (HOST_API.blackboard_clear)(host, target(me, &args[0]), p, n)
                });
                Ok(Some(PropertyValue::Bool(cleared)))
            },
        )
        .at("AI|Blackboard", &["blackboard_clear"]),
        context(
            "blackboard_is_set",
            PURE,
            &[entity(), ("key", TypeDesc::String)],
            Some(TypeDesc::Bool),
            |host, me, args| {
                // SAFETY: as above.
                let set = call_text(&args[1], |p, n| unsafe {
                    (HOST_API.blackboard_is_set)(host, target(me, &args[0]), p, n)
                });
                Ok(Some(PropertyValue::Bool(set)))
            },
        )
        .at("AI|Blackboard", &["blackboard_is_set"]),
        context(
            "start_behaviour",
            IMPURE,
            &[entity(), ("tree", TypeDesc::Asset)],
            Some(TypeDesc::Bool),
            |host, me, args| {
                // SAFETY: the path is readable for the call.
                let started = call_text(&args[1], |p, n| unsafe {
                    (HOST_API.behaviour_start)(host, target(me, &args[0]), p, n)
                });
                Ok(Some(PropertyValue::Bool(started)))
            },
        )
        .at("AI|Behaviour", &["behaviour_start"]),
        context(
            "set_behaviour_running",
            IMPURE,
            &[entity(), ("running", TypeDesc::Bool)],
            Some(TypeDesc::Bool),
            |host, me, args| {
                // SAFETY: context function contract.
                let had = unsafe {
                    (HOST_API.behaviour_set_running)(host, target(me, &args[0]), boolean(&args[1]))
                };
                Ok(Some(PropertyValue::Bool(had)))
            },
        )
        .at("AI|Behaviour", &["behaviour_set_running"]),
        context(
            "behaviour_running",
            PURE,
            &[entity()],
            Some(TypeDesc::Bool),
            |host, me, args| {
                // SAFETY: context function contract.
                let running = unsafe { (HOST_API.behaviour_running)(host, target(me, &args[0])) };
                Ok(Some(PropertyValue::Bool(running)))
            },
        )
        .at("AI|Behaviour", &["behaviour_running"]),
        context(
            "behaviour_task",
            PURE,
            &[entity()],
            Some(TypeDesc::String),
            |host, me, args| {
                let who = target(me, &args[0]);
                // SAFETY: `out` is writable for `capacity` bytes.
                let name = read_text(|out, capacity| unsafe {
                    (HOST_API.behaviour_task)(host, who, out, capacity)
                });
                Ok(Some(PropertyValue::String(name)))
            },
        )
        .at("AI|Behaviour", &["behaviour_task"]),
        context(
            "finish_behaviour_task",
            IMPURE,
            &[
                entity(),
                ("task", TypeDesc::String),
                ("succeeded", TypeDesc::Bool),
            ],
            Some(TypeDesc::Bool),
            |host, me, args| {
                let succeeded = boolean(&args[2]);
                // SAFETY: the name is readable for the call.
                let finished = call_text(&args[1], |p, n| unsafe {
                    (HOST_API.behaviour_finish_task)(host, target(me, &args[0]), p, n, succeeded)
                });
                Ok(Some(PropertyValue::Bool(finished)))
            },
        )
        .at("AI|Behaviour", &["behaviour_finish_task"]),
        context(
            "report_noise",
            IMPURE,
            &[
                ("position", TypeDesc::Vec3),
                ("loudness", TypeDesc::F32),
                ("instigator", TypeDesc::Entity),
            ],
            None,
            |host, me, args| {
                let position = v3(&args[0]);
                // SAFETY: a readable vector.
                unsafe {
                    (HOST_API.perception_noise)(
                        host,
                        &position,
                        float(&args[1]),
                        target(me, &args[2]),
                    );
                }
                Ok(None)
            },
        )
        .at("AI|Perception", &["perception_noise"]),
        context(
            "report_damage",
            IMPURE,
            &[
                ("victim", TypeDesc::Entity),
                ("instigator", TypeDesc::Entity),
                ("amount", TypeDesc::F32),
            ],
            None,
            |host, me, args| {
                // SAFETY: context function contract.
                unsafe {
                    (HOST_API.perception_damage)(
                        host,
                        target(me, &args[0]),
                        target(me, &args[1]),
                        float(&args[2]),
                    );
                }
                Ok(None)
            },
        )
        .at("AI|Perception", &["perception_damage"]),
        context(
            "perception_target",
            PURE,
            &[entity()],
            Some(TypeDesc::Entity),
            |host, me, args| {
                // SAFETY: context function contract.
                let found = unsafe { (HOST_API.perception_target)(host, target(me, &args[0])) };
                Ok(Some(out_entity(found)))
            },
        )
        .at("AI|Perception", &["perception_target"]),
        context(
            "perception_sense",
            PURE,
            &[entity(), ("source", TypeDesc::Entity)],
            Some(TypeDesc::I32),
            |host, me, args| {
                let source = match &args[1] {
                    PropertyValue::Entity(bits) => to_abi_entity(Entity::from_bits(*bits)),
                    _ => AckeeEntity::default(),
                };
                // SAFETY: context function contract.
                let sense =
                    unsafe { (HOST_API.perception_sense)(host, target(me, &args[0]), source) };
                Ok(Some(PropertyValue::I32(sense as i32)))
            },
        )
        .at("AI|Perception", &["perception_sense"]),
        context(
            "forget_perception",
            IMPURE,
            &[entity()],
            Some(TypeDesc::Bool),
            |host, me, args| {
                // SAFETY: context function contract.
                let had = unsafe { (HOST_API.perception_forget)(host, target(me, &args[0])) };
                Ok(Some(PropertyValue::Bool(had)))
            },
        )
        .at("AI|Perception", &["perception_forget"]),
        context(
            "env_query",
            PURE,
            &[entity(), ("query", TypeDesc::Asset)],
            Some(crate::natives::outputs_struct(
                "env_query",
                &[
                    ("found", TypeDesc::Bool),
                    ("points", TypeDesc::Array(Box::new(TypeDesc::Vec3))),
                    ("scores", TypeDesc::Array(Box::new(TypeDesc::F32))),
                ],
            )),
            |host, me, args| {
                let (found, items) = run_query(host, target(me, &args[0]), text(&args[1]));
                Ok(Some(results(vec![
                    ("found", PropertyValue::Bool(found)),
                    (
                        "points",
                        PropertyValue::Array(items.iter().map(|i| out_v3(i.position)).collect()),
                    ),
                    (
                        "scores",
                        PropertyValue::Array(
                            items.iter().map(|i| PropertyValue::F32(i.score)).collect(),
                        ),
                    ),
                ])))
            },
        )
        .at("AI|Queries", &["env_query"]),
        context(
            "env_query_best",
            PURE,
            &[entity(), ("query", TypeDesc::Asset)],
            Some(crate::natives::outputs_struct(
                "env_query_best",
                &[("found", TypeDesc::Bool), ("point", TypeDesc::Vec3)],
            )),
            |host, me, args| {
                let (_, items) = run_query(host, target(me, &args[0]), text(&args[1]));
                let best = items.first();
                Ok(Some(results(vec![
                    ("found", PropertyValue::Bool(best.is_some())),
                    (
                        "point",
                        best.map_or(PropertyValue::Vec3([0.0; 3]), |i| out_v3(i.position)),
                    ),
                ])))
            },
        )
        .at("AI|Queries", &["env_query"]),
    ]
}

/// Runs a query: whether it loaded, and its points best first.
fn run_query(host: *mut c_void, who: AckeeEntity, path: &str) -> (bool, Vec<AckeeQueryItem>) {
    let mut count = 0;
    // SAFETY: the path is readable; asking with no room only counts.
    let loaded = unsafe {
        (HOST_API.env_query)(
            host,
            who,
            path.as_ptr().cast(),
            path.len(),
            std::ptr::null_mut(),
            0,
            &mut count,
        )
    };
    if !loaded {
        return (false, Vec::new());
    }
    let mut items = vec![AckeeQueryItem::default(); count as usize];
    // SAFETY: as above, with room for `count` items.
    unsafe {
        (HOST_API.env_query)(
            host,
            who,
            path.as_ptr().cast(),
            path.len(),
            items.as_mut_ptr(),
            count,
            &mut count,
        );
    }
    items.truncate(count as usize);
    (true, items)
}

// ----- The sky (ABI 1.33) ------------------------------------------------------------------

fn sky() -> Vec<Native> {
    vec![
        context(
            "sky_set",
            IMPURE,
            &[("sky", TypeDesc::Asset)],
            Some(TypeDesc::Bool),
            |host, _, args| {
                // SAFETY: context function contract.
                let taken = unsafe { by_name(host, text(&args[0]), HOST_API.sky_set) };
                Ok(Some(PropertyValue::Bool(taken)))
            },
        )
        .at("Rendering|Sky", &["sky_set"]),
        context(
            "sky_blend",
            IMPURE,
            &[("sky", TypeDesc::Asset), ("seconds", TypeDesc::F32)],
            Some(TypeDesc::Bool),
            |host, _, args| {
                let name = text(&args[0]);
                // SAFETY: the name is valid for the call and `host` is live.
                let taken = unsafe {
                    (HOST_API.sky_blend)(host, name.as_ptr().cast(), name.len(), float(&args[1]))
                };
                Ok(Some(PropertyValue::Bool(taken)))
            },
        )
        .at("Rendering|Sky", &["sky_blend"]),
        context(
            "sky_rotation",
            IMPURE,
            &[("degrees", TypeDesc::F32)],
            None,
            |host, _, args| {
                // SAFETY: context function contract.
                unsafe { (HOST_API.sky_rotation)(host, float(&args[0])) };
                Ok(None)
            },
        )
        .at("Rendering|Sky", &["sky_rotation"]),
        context(
            "sky_exposure",
            IMPURE,
            &[("ev", TypeDesc::F32)],
            None,
            |host, _, args| {
                // SAFETY: context function contract.
                unsafe { (HOST_API.sky_exposure)(host, float(&args[0])) };
                Ok(None)
            },
        )
        .at("Rendering|Sky", &["sky_exposure"]),
    ]
}

// ----- Water (ABI 1.35) --------------------------------------------------------------------

fn water() -> Vec<Native> {
    vec![
        context(
            "water_height_at",
            PURE,
            &[("location", TypeDesc::Vec3)],
            Some(crate::natives::outputs_struct(
                "water_height_at",
                &[("found", TypeDesc::Bool), ("height", TypeDesc::F32)],
            )),
            |host, _, args| {
                let p = v3(&args[0]);
                let mut out = 0.0f32;
                // SAFETY: `out` is writable.
                let found = unsafe { (HOST_API.water_height_at)(host, p.x, p.z, &mut out) };
                Ok(Some(results(vec![
                    ("found", PropertyValue::Bool(found)),
                    ("height", PropertyValue::F32(out)),
                ])))
            },
        )
        .at("Water", &["water_height_at"]),
        context(
            "water_depth_at",
            PURE,
            &[("location", TypeDesc::Vec3)],
            Some(crate::natives::outputs_struct(
                "water_depth_at",
                &[("found", TypeDesc::Bool), ("depth", TypeDesc::F32)],
            )),
            |host, _, args| {
                let p = v3(&args[0]);
                let mut out = 0.0f32;
                // SAFETY: `out` is writable.
                let found = unsafe { (HOST_API.water_depth_at)(host, p.x, p.z, &mut out) };
                Ok(Some(results(vec![
                    ("found", PropertyValue::Bool(found)),
                    ("depth", PropertyValue::F32(out)),
                ])))
            },
        )
        .at("Water", &["water_depth_at"]),
        context(
            "water_flow_at",
            PURE,
            &[("location", TypeDesc::Vec3)],
            Some(crate::natives::outputs_struct(
                "water_flow_at",
                &[("found", TypeDesc::Bool), ("flow", TypeDesc::Vec3)],
            )),
            |host, _, args| {
                let p = v3(&args[0]);
                let mut out = AckeeVec3::default();
                // SAFETY: `out` is writable.
                let found = unsafe { (HOST_API.water_flow_at)(host, p.x, p.z, &mut out) };
                Ok(Some(results(vec![
                    ("found", PropertyValue::Bool(found)),
                    ("flow", out_v3(out)),
                ])))
            },
        )
        .at("Water", &["water_flow_at"]),
        context(
            "set_buoyancy",
            IMPURE,
            &[
                entity(),
                ("density", TypeDesc::F32),
                ("linear_drag", TypeDesc::F32),
                ("angular_drag", TypeDesc::F32),
            ],
            Some(TypeDesc::Bool),
            |host, me, args| {
                // SAFETY: context function contract.
                let set = unsafe {
                    (HOST_API.buoyancy_set)(
                        host,
                        target(me, &args[0]),
                        float(&args[1]),
                        float(&args[2]),
                        float(&args[3]),
                    )
                };
                Ok(Some(PropertyValue::Bool(set)))
            },
        )
        .at("Water", &["buoyancy_set"]),
        context(
            "in_water",
            PURE,
            &[entity()],
            Some(TypeDesc::Bool),
            |host, me, args| {
                // SAFETY: context function contract.
                let wet = unsafe { (HOST_API.in_water)(host, target(me, &args[0])) };
                Ok(Some(PropertyValue::Bool(wet)))
            },
        )
        .at("Water", &["in_water"]),
    ]
}

// ----- The weather over the world (ABI 1.36) ------------------------------------------------

fn weather_map() -> Vec<Native> {
    vec![
        context(
            "weather_at",
            PURE,
            &[("location", TypeDesc::Vec3)],
            Some(crate::natives::outputs_struct(
                "weather_at",
                &[
                    ("found", TypeDesc::Bool),
                    ("cloud_cover", TypeDesc::F32),
                    ("cloud_type", TypeDesc::F32),
                    ("precipitation", TypeDesc::F32),
                    ("temperature", TypeDesc::F32),
                    ("humidity", TypeDesc::F32),
                    ("wind_direction", TypeDesc::F32),
                    ("wind_speed", TypeDesc::F32),
                    ("fog_density", TypeDesc::F32),
                    ("lightning_rate", TypeDesc::F32),
                    ("visibility", TypeDesc::F32),
                    ("kind", TypeDesc::I32),
                ],
            )),
            |host, _, args| {
                let p = v3(&args[0]);
                let mut out = AckeeWeatherSample::default();
                // SAFETY: `out` is writable.
                let found = unsafe {
                    (HOST_API.weather_at)(
                        host,
                        AckeeVec3 {
                            x: p.x,
                            y: p.y,
                            z: p.z,
                        },
                        &mut out,
                    )
                };
                Ok(Some(results(vec![
                    ("found", PropertyValue::Bool(found)),
                    ("cloud_cover", PropertyValue::F32(out.cloud_cover)),
                    ("cloud_type", PropertyValue::F32(out.cloud_type)),
                    ("precipitation", PropertyValue::F32(out.precipitation)),
                    ("temperature", PropertyValue::F32(out.temperature)),
                    ("humidity", PropertyValue::F32(out.humidity)),
                    ("wind_direction", PropertyValue::F32(out.wind_direction)),
                    ("wind_speed", PropertyValue::F32(out.wind_speed)),
                    ("fog_density", PropertyValue::F32(out.fog_density)),
                    ("lightning_rate", PropertyValue::F32(out.lightning_rate)),
                    ("visibility", PropertyValue::F32(out.visibility)),
                    ("kind", PropertyValue::I32(out.kind as i32)),
                ])))
            },
        )
        .at("Weather|Map", &["weather_at"]),
        context(
            "spawn_storm",
            IMPURE,
            &[
                ("location", TypeDesc::Vec3),
                ("radius", TypeDesc::F32),
                ("precipitation", TypeDesc::F32),
                ("lightning_rate", TypeDesc::F32),
                ("wind", TypeDesc::F32),
                ("seconds", TypeDesc::F32),
            ],
            Some(TypeDesc::I64),
            |host, _, args| {
                let p = v3(&args[0]);
                // A storm that builds over a sixth of its life, holds for half and fades.
                let life = float(&args[5]).max(1.0);
                let cell = AckeeStormCell {
                    radius: float(&args[1]),
                    precipitation: float(&args[2]),
                    lightning_rate: float(&args[3]),
                    wind: float(&args[4]),
                    grow: life / 6.0,
                    hold: life / 2.0,
                    decay: life / 3.0,
                    drift: 1.0,
                    chill: 4.0,
                };
                // SAFETY: `cell` is readable.
                let id = unsafe { (HOST_API.weather_storm_spawn)(host, p.x, p.z, &cell) };
                Ok(Some(PropertyValue::I64(id as i64)))
            },
        )
        .at("Weather|Map", &["weather_storm_spawn"]),
        context(
            "storm_count",
            PURE,
            &[],
            Some(TypeDesc::I32),
            |host, _, _| {
                // SAFETY: a null output with no capacity only counts.
                let count = unsafe { (HOST_API.weather_storms)(host, std::ptr::null_mut(), 0) };
                Ok(Some(PropertyValue::I32(count as i32)))
            },
        )
        .at("Weather|Map", &["weather_storms"]),
        context(
            "set_forecast",
            IMPURE,
            &[("forecast", TypeDesc::Asset)],
            Some(TypeDesc::Bool),
            |host, _, args| {
                let path = text(&args[0]);
                // SAFETY: the path is valid for the call and `host` is live.
                let set = unsafe {
                    (HOST_API.weather_forecast_set)(host, path.as_ptr().cast(), path.len())
                };
                Ok(Some(PropertyValue::Bool(set)))
            },
        )
        .at("Weather|Map", &["weather_forecast_set"]),
        context(
            "season",
            PURE,
            &[],
            Some(crate::natives::outputs_struct(
                "season",
                &[
                    ("found", TypeDesc::Bool),
                    ("season", TypeDesc::I32),
                    ("progress", TypeDesc::F32),
                    ("warmth", TypeDesc::F32),
                ],
            )),
            |host, _, _| {
                let mut out = AckeeSeason::default();
                // SAFETY: `out` is writable.
                let found = unsafe { (HOST_API.season_get)(host, &mut out) };
                Ok(Some(results(vec![
                    ("found", PropertyValue::Bool(found)),
                    ("season", PropertyValue::I32(out.season as i32)),
                    ("progress", PropertyValue::F32(out.progress)),
                    ("warmth", PropertyValue::F32(out.warmth)),
                ])))
            },
        )
        .at("Weather|Map", &["season_get"]),
    ]
}

// ----- Procedural terrain (ABI 1.34) -------------------------------------------------------

fn terrain_gen() -> Vec<Native> {
    vec![
        context(
            "terrain_biome_at",
            PURE,
            &[("location", TypeDesc::Vec3)],
            Some(crate::natives::outputs_struct(
                "terrain_biome_at",
                &[
                    ("found", TypeDesc::Bool),
                    ("biome", TypeDesc::I32),
                    ("name", TypeDesc::String),
                ],
            )),
            |host, _, args| {
                let at = v3(&args[0]);
                let mut name = [0u8; 64];
                let mut length = 0usize;
                // SAFETY: `name` has room for 64 bytes and `length` is writable.
                let index = unsafe {
                    (HOST_API.terrain_biome_at)(
                        host,
                        at.x,
                        at.z,
                        name.as_mut_ptr().cast(),
                        name.len(),
                        &mut length,
                    )
                };
                let name = String::from_utf8_lossy(&name[..length.min(name.len())]).into_owned();
                Ok(Some(results(vec![
                    ("found", PropertyValue::Bool(index >= 0)),
                    ("biome", PropertyValue::I32(index)),
                    ("name", PropertyValue::String(name)),
                ])))
            },
        )
        .at("Terrain|Biomes", &["terrain_biome_at"]),
        context(
            "terrain_scatter_near",
            PURE,
            &[
                ("layer", TypeDesc::String),
                ("location", TypeDesc::Vec3),
                ("radius", TypeDesc::F32),
            ],
            Some(crate::natives::outputs_struct(
                "terrain_scatter_near",
                &[
                    ("count", TypeDesc::I32),
                    ("points", TypeDesc::Array(Box::new(TypeDesc::Vec3))),
                ],
            )),
            |host, _, args| {
                let layer = text(&args[0]);
                let center = v3(&args[1]);
                let radius = float(&args[2]);
                // SAFETY: the name is valid for the call; asking with no room only counts.
                let count = unsafe {
                    (HOST_API.terrain_scatter_near)(
                        host,
                        layer.as_ptr().cast(),
                        layer.len(),
                        center,
                        radius,
                        std::ptr::null_mut(),
                        0,
                    )
                };
                let mut points = vec![AckeeScatterPoint::default(); count as usize];
                // SAFETY: as above, with room for `count` points.
                unsafe {
                    (HOST_API.terrain_scatter_near)(
                        host,
                        layer.as_ptr().cast(),
                        layer.len(),
                        center,
                        radius,
                        points.as_mut_ptr(),
                        count,
                    )
                };
                Ok(Some(results(vec![
                    ("count", PropertyValue::I32(count as i32)),
                    (
                        "points",
                        PropertyValue::Array(points.iter().map(|p| out_v3(p.position)).collect()),
                    ),
                ])))
            },
        )
        .at("Terrain|Scatter", &["terrain_scatter_near"]),
    ]
}

// ----- Vehicles (ABI 1.32) -----------------------------------------------------------------

fn vehicles() -> Vec<Native> {
    vec![
        context(
            "set_vehicle_input",
            IMPURE,
            &[
                entity(),
                ("throttle", TypeDesc::F32),
                ("brake", TypeDesc::F32),
                ("steer", TypeDesc::F32),
                ("handbrake", TypeDesc::Bool),
            ],
            Some(TypeDesc::Bool),
            |host, me, args| {
                let input = AckeeVehicleInput {
                    throttle: float(&args[1]),
                    brake: float(&args[2]),
                    steer: float(&args[3]),
                    handbrake: boolean(&args[4]),
                };
                // SAFETY: a readable input.
                let set =
                    unsafe { (HOST_API.vehicle_set_input)(host, target(me, &args[0]), &input) };
                Ok(Some(PropertyValue::Bool(set)))
            },
        )
        .at("Physics|Vehicles", &["vehicle_set_input"]),
        context(
            "vehicle_state",
            PURE,
            &[entity()],
            Some(crate::natives::outputs_struct(
                "vehicle_state",
                &[
                    ("found", TypeDesc::Bool),
                    ("gear", TypeDesc::I32),
                    ("rpm", TypeDesc::F32),
                    ("speed", TypeDesc::F32),
                    ("steer", TypeDesc::F32),
                    ("wheels_on_ground", TypeDesc::I32),
                ],
            )),
            |host, me, args| {
                let mut out = AckeeVehicleState::default();
                // SAFETY: `out` is writable.
                let found =
                    unsafe { (HOST_API.vehicle_state)(host, target(me, &args[0]), &mut out) };
                Ok(Some(results(vec![
                    ("found", PropertyValue::Bool(found)),
                    ("gear", PropertyValue::I32(out.gear)),
                    ("rpm", PropertyValue::F32(out.rpm)),
                    ("speed", PropertyValue::F32(out.speed)),
                    ("steer", PropertyValue::F32(out.steer)),
                    (
                        "wheels_on_ground",
                        PropertyValue::I32(out.wheels_on_ground as i32),
                    ),
                ])))
            },
        )
        .at("Physics|Vehicles", &["vehicle_state"]),
        context(
            "vehicle_wheel",
            PURE,
            &[entity(), ("wheel", TypeDesc::I32)],
            Some(crate::natives::outputs_struct(
                "vehicle_wheel",
                &[
                    ("found", TypeDesc::Bool),
                    ("location", TypeDesc::Vec3),
                    ("rotation", TypeDesc::Quat),
                    ("contact", TypeDesc::Bool),
                    ("sliding", TypeDesc::Bool),
                    ("slip", TypeDesc::F32),
                    ("load", TypeDesc::F32),
                ],
            )),
            |host, me, args| {
                let mut out = AckeeVehicleWheel::default();
                let wheel = u32::try_from(int(&args[1])).unwrap_or(u32::MAX);
                // SAFETY: `out` is writable.
                let found = unsafe {
                    (HOST_API.vehicle_wheel)(host, target(me, &args[0]), wheel, &mut out)
                };
                Ok(Some(results(vec![
                    ("found", PropertyValue::Bool(found)),
                    ("location", out_v3(out.position)),
                    ("rotation", out_quat(out.rotation)),
                    ("contact", PropertyValue::Bool(out.contact)),
                    ("sliding", PropertyValue::Bool(out.sliding)),
                    ("slip", PropertyValue::F32(out.slip)),
                    ("load", PropertyValue::F32(out.load)),
                ])))
            },
        )
        .at("Physics|Vehicles", &["vehicle_wheel"]),
    ]
}

// ----- Gameplay frameworks (ABI 1.37) ---------------------------------------------------------

/// An effect id from an `i64` pin.
fn effect_id(value: &PropertyValue) -> u64 {
    match value {
        PropertyValue::I64(v) => *v as u64,
        other => wide(other),
    }
}

/// Calls an API function taking an entity and a name.
///
/// # Safety
/// `host` must be a live callback's host pointer.
unsafe fn entity_named<T>(
    host: *mut c_void,
    entity: AckeeEntity,
    name: &str,
    f: unsafe extern "C" fn(*mut c_void, AckeeEntity, *const c_char, usize) -> T,
) -> T {
    // SAFETY: the name is valid for the call and `host` is live (caller contract).
    unsafe { f(host, entity, name.as_ptr().cast(), name.len()) }
}

/// A table cell's reference, borrowing the pins' strings.
fn table_ref<'a>(path: &'a str, key: &'a str, column: &'a str) -> AckeeTableRef {
    AckeeTableRef {
        path: path.as_ptr().cast(),
        path_length: path.len(),
        key: key.as_ptr().cast(),
        key_length: key.len(),
        column: column.as_ptr().cast(),
        column_length: column.len(),
    }
}

fn frameworks() -> Vec<Native> {
    vec![
        context(
            "add_tag",
            IMPURE,
            &[entity(), ("tag", TypeDesc::String)],
            Some(TypeDesc::Bool),
            |host, me, args| {
                // SAFETY: context function contract.
                let answer = unsafe {
                    entity_named(host, target(me, &args[0]), text(&args[1]), HOST_API.tag_add)
                };
                Ok(Some(PropertyValue::Bool(answer)))
            },
        )
        .at("Gameplay|Tags", &["tag_add"]),
        context(
            "remove_tag",
            IMPURE,
            &[entity(), ("tag", TypeDesc::String)],
            Some(TypeDesc::Bool),
            |host, me, args| {
                // SAFETY: context function contract.
                let answer = unsafe {
                    entity_named(
                        host,
                        target(me, &args[0]),
                        text(&args[1]),
                        HOST_API.tag_remove,
                    )
                };
                Ok(Some(PropertyValue::Bool(answer)))
            },
        )
        .at("Gameplay|Tags", &["tag_remove"]),
        context(
            "has_tag",
            PURE,
            &[entity(), ("tag", TypeDesc::String)],
            Some(TypeDesc::Bool),
            |host, me, args| {
                // SAFETY: context function contract.
                let answer = unsafe {
                    entity_named(host, target(me, &args[0]), text(&args[1]), HOST_API.tag_has)
                };
                Ok(Some(PropertyValue::Bool(answer)))
            },
        )
        .at("Gameplay|Tags", &["tag_has"]),
        context(
            "get_attribute",
            PURE,
            &[entity(), ("attribute", TypeDesc::String)],
            Some(crate::natives::outputs_struct(
                "get_attribute",
                &[("found", TypeDesc::Bool), ("value", TypeDesc::F32)],
            )),
            |host, me, args| {
                let name = text(&args[1]);
                let mut out = 0.0f32;
                // SAFETY: the name is valid for the call and `out` is writable.
                let found = unsafe {
                    (HOST_API.attribute_get)(
                        host,
                        target(me, &args[0]),
                        name.as_ptr().cast(),
                        name.len(),
                        &mut out,
                    )
                };
                Ok(Some(results(vec![
                    ("found", PropertyValue::Bool(found)),
                    ("value", PropertyValue::F32(out)),
                ])))
            },
        )
        .at("Gameplay|Attributes", &["attribute_get"]),
        context(
            "get_attribute_base",
            PURE,
            &[entity(), ("attribute", TypeDesc::String)],
            Some(crate::natives::outputs_struct(
                "get_attribute_base",
                &[("found", TypeDesc::Bool), ("value", TypeDesc::F32)],
            )),
            |host, me, args| {
                let name = text(&args[1]);
                let mut out = 0.0f32;
                // SAFETY: the name is valid for the call and `out` is writable.
                let found = unsafe {
                    (HOST_API.attribute_base)(
                        host,
                        target(me, &args[0]),
                        name.as_ptr().cast(),
                        name.len(),
                        &mut out,
                    )
                };
                Ok(Some(results(vec![
                    ("found", PropertyValue::Bool(found)),
                    ("value", PropertyValue::F32(out)),
                ])))
            },
        )
        .at("Gameplay|Attributes", &["attribute_base"]),
        context(
            "set_attribute_base",
            IMPURE,
            &[
                entity(),
                ("attribute", TypeDesc::String),
                ("value", TypeDesc::F32),
            ],
            Some(TypeDesc::Bool),
            |host, me, args| {
                let name = text(&args[1]);
                // SAFETY: the name is valid for the call and `host` is live.
                let set = unsafe {
                    (HOST_API.attribute_set_base)(
                        host,
                        target(me, &args[0]),
                        name.as_ptr().cast(),
                        name.len(),
                        float(&args[2]),
                    )
                };
                Ok(Some(PropertyValue::Bool(set)))
            },
        )
        .at("Gameplay|Attributes", &["attribute_set_base"]),
        context(
            "apply_effect",
            IMPURE,
            &[
                entity(),
                ("effect", TypeDesc::Asset),
                ("predicted", TypeDesc::Bool),
            ],
            Some(TypeDesc::I64),
            |host, me, args| {
                let path = text(&args[1]);
                // SAFETY: the path is valid for the call and `host` is live.
                let id = unsafe {
                    (HOST_API.effect_apply)(
                        host,
                        target(me, &args[0]),
                        path.as_ptr().cast(),
                        path.len(),
                        boolean(&args[2]),
                    )
                };
                Ok(Some(PropertyValue::I64(id as i64)))
            },
        )
        .at("Gameplay|Effects", &["effect_apply"]),
        context(
            "remove_effect",
            IMPURE,
            &[entity(), ("effect", TypeDesc::I64)],
            Some(TypeDesc::Bool),
            |host, me, args| {
                // SAFETY: `host` is live.
                let removed = unsafe {
                    (HOST_API.effect_remove)(host, target(me, &args[0]), effect_id(&args[1]))
                };
                Ok(Some(PropertyValue::Bool(removed)))
            },
        )
        .at("Gameplay|Effects", &["effect_remove"]),
        context(
            "settle_effect",
            IMPURE,
            &[
                entity(),
                ("effect", TypeDesc::I64),
                ("accepted", TypeDesc::Bool),
            ],
            Some(TypeDesc::Bool),
            |host, me, args| {
                // SAFETY: `host` is live.
                let settled = unsafe {
                    (HOST_API.effect_settle)(
                        host,
                        target(me, &args[0]),
                        effect_id(&args[1]),
                        boolean(&args[2]),
                    )
                };
                Ok(Some(PropertyValue::Bool(settled)))
            },
        )
        .at("Gameplay|Effects", &["effect_settle"]),
        context(
            "table_number",
            PURE,
            &[
                ("table", TypeDesc::Asset),
                ("row", TypeDesc::String),
                ("column", TypeDesc::String),
            ],
            Some(crate::natives::outputs_struct(
                "table_number",
                &[
                    ("found", TypeDesc::Bool),
                    ("value", TypeDesc::F64),
                    ("whole", TypeDesc::I64),
                ],
            )),
            |host, _, args| {
                let cell = table_ref(text(&args[0]), text(&args[1]), text(&args[2]));
                let mut out = AckeeTableCell::default();
                // SAFETY: `cell` borrows the pins' strings and `out` is writable.
                let found = unsafe { (HOST_API.table_get)(host, &cell, &mut out) };
                Ok(Some(results(vec![
                    ("found", PropertyValue::Bool(found && out.kind != 4)),
                    ("value", PropertyValue::F64(out.float_value)),
                    ("whole", PropertyValue::I64(out.int_value)),
                ])))
            },
        )
        .at("Gameplay|Tables", &["table_get"]),
        context(
            "table_text",
            PURE,
            &[
                ("table", TypeDesc::Asset),
                ("row", TypeDesc::String),
                ("column", TypeDesc::String),
            ],
            Some(TypeDesc::String),
            |host, _, args| {
                let cell = table_ref(text(&args[0]), text(&args[1]), text(&args[2]));
                let value = read_text(|out, capacity| {
                    // SAFETY: `cell` borrows the pins' strings; `out` holds `capacity` bytes.
                    unsafe { (HOST_API.table_text)(host, &cell, out, capacity as u32) as usize }
                });
                Ok(Some(PropertyValue::String(value)))
            },
        )
        .at("Gameplay|Tables", &["table_text"]),
        context(
            "table_rows",
            PURE,
            &[("table", TypeDesc::Asset)],
            Some(TypeDesc::Array(Box::new(TypeDesc::String))),
            |host, _, args| {
                let path = text(&args[0]);
                // SAFETY: `host` is live.
                let count = unsafe { by_name(host, path, HOST_API.table_rows) };
                let keys = (0..count)
                    .map(|index| {
                        PropertyValue::String(read_text(|out, capacity| {
                            // SAFETY: the path is valid; `out` holds `capacity` bytes.
                            unsafe {
                                (HOST_API.table_row_key)(
                                    host,
                                    path.as_ptr().cast(),
                                    path.len(),
                                    index,
                                    out,
                                    capacity as u32,
                                ) as usize
                            }
                        }))
                    })
                    .collect();
                Ok(Some(PropertyValue::Array(keys)))
            },
        )
        .at("Gameplay|Tables", &["table_rows", "table_row_key"]),
        context(
            "find_smart_object",
            PURE,
            &[
                ("query", TypeDesc::String),
                ("location", TypeDesc::Vec3),
                ("radius", TypeDesc::F32),
            ],
            Some(crate::natives::outputs_struct(
                "find_smart_object",
                &[
                    ("found", TypeDesc::Bool),
                    ("object", TypeDesc::Entity),
                    ("slot", TypeDesc::I32),
                    ("position", TypeDesc::Vec3),
                    ("yaw", TypeDesc::F32),
                ],
            )),
            |host, _, args| {
                let query = text(&args[0]);
                let mut out = AckeeSmartSlot::default();
                // SAFETY: the query is valid for the call and `out` holds one slot.
                let count = unsafe {
                    (HOST_API.smart_object_find)(
                        host,
                        query.as_ptr().cast(),
                        query.len(),
                        v3(&args[1]),
                        float(&args[2]),
                        &mut out,
                        1,
                    )
                };
                Ok(Some(results(vec![
                    ("found", PropertyValue::Bool(count > 0)),
                    (
                        "object",
                        if count > 0 {
                            out_entity(out.object)
                        } else {
                            PropertyValue::Entity(0)
                        },
                    ),
                    ("slot", PropertyValue::I32(out.slot as i32)),
                    ("position", out_v3(out.position)),
                    ("yaw", PropertyValue::F32(out.yaw)),
                ])))
            },
        )
        .at("Gameplay|Smart Objects", &["smart_object_find"]),
        context(
            "claim_slot",
            IMPURE,
            &[
                ("object", TypeDesc::Entity),
                ("slot", TypeDesc::I32),
                entity(),
            ],
            Some(TypeDesc::Bool),
            |host, me, args| {
                // SAFETY: `host` is live.
                let claimed = unsafe {
                    (HOST_API.smart_object_claim)(
                        host,
                        target(me, &args[0]),
                        unsigned(&args[1]),
                        target(me, &args[2]),
                    )
                };
                Ok(Some(PropertyValue::Bool(claimed)))
            },
        )
        .at("Gameplay|Smart Objects", &["smart_object_claim"]),
        context(
            "release_slot",
            IMPURE,
            &[
                ("object", TypeDesc::Entity),
                ("slot", TypeDesc::I32),
                entity(),
            ],
            Some(TypeDesc::Bool),
            |host, me, args| {
                // SAFETY: `host` is live.
                let released = unsafe {
                    (HOST_API.smart_object_release)(
                        host,
                        target(me, &args[0]),
                        unsigned(&args[1]),
                        target(me, &args[2]),
                    )
                };
                Ok(Some(PropertyValue::Bool(released)))
            },
        )
        .at("Gameplay|Smart Objects", &["smart_object_release"]),
        context(
            "push_input_context",
            IMPURE,
            &[("context", TypeDesc::String)],
            Some(TypeDesc::Bool),
            |host, _, args| {
                // SAFETY: `host` is live.
                let done = unsafe { by_name(host, text(&args[0]), HOST_API.input_context_push) };
                Ok(Some(PropertyValue::Bool(done)))
            },
        )
        .at("Input|Contexts", &["input_context_push"]),
        context(
            "pop_input_context",
            IMPURE,
            &[("context", TypeDesc::String)],
            Some(TypeDesc::Bool),
            |host, _, args| {
                // SAFETY: `host` is live.
                let done = unsafe { by_name(host, text(&args[0]), HOST_API.input_context_pop) };
                Ok(Some(PropertyValue::Bool(done)))
            },
        )
        .at("Input|Contexts", &["input_context_pop"]),
        context(
            "input_vector",
            PURE,
            &[("name", TypeDesc::String)],
            Some(TypeDesc::Vec2),
            |host, _, args| {
                // SAFETY: `host` is live.
                let v = unsafe { by_name(host, text(&args[0]), HOST_API.input_vector) };
                Ok(Some(out_v2(v)))
            },
        )
        .at("Input|Contexts", &["input_vector"]),
        context(
            "rebind_action",
            IMPURE,
            &[("context", TypeDesc::String), ("action", TypeDesc::String)],
            Some(TypeDesc::Bool),
            |host, _, args| {
                let (context, action) = (text(&args[0]), text(&args[1]));
                // SAFETY: the strings are valid for the call and `host` is live.
                let done = unsafe {
                    (HOST_API.input_rebind)(
                        host,
                        context.as_ptr().cast(),
                        context.len(),
                        action.as_ptr().cast(),
                        action.len(),
                    )
                };
                Ok(Some(PropertyValue::Bool(done)))
            },
        )
        .at("Input|Contexts", &["input_rebind"]),
        context(
            "reset_binding",
            IMPURE,
            &[("context", TypeDesc::String), ("action", TypeDesc::String)],
            Some(TypeDesc::Bool),
            |host, _, args| {
                let (context, action) = (text(&args[0]), text(&args[1]));
                // SAFETY: the strings are valid for the call and `host` is live.
                let done = unsafe {
                    (HOST_API.input_rebind_reset)(
                        host,
                        context.as_ptr().cast(),
                        context.len(),
                        action.as_ptr().cast(),
                        action.len(),
                    )
                };
                Ok(Some(PropertyValue::Bool(done)))
            },
        )
        .at("Input|Contexts", &["input_rebind_reset"]),
    ]
}

// ----- A floating origin (ABI 1.38) -----------------------------------------------------------

fn world_origin() -> Vec<Native> {
    vec![
        context(
            "world_origin",
            PURE,
            &[],
            Some(crate::natives::outputs_struct(
                "world_origin",
                &[
                    ("floating", TypeDesc::Bool),
                    ("x", TypeDesc::F64),
                    ("y", TypeDesc::F64),
                    ("z", TypeDesc::F64),
                    ("epoch", TypeDesc::I64),
                ],
            )),
            |host, _, _| {
                let mut out = AckeeWorldOrigin::default();
                // SAFETY: `out` is writable.
                let floating = unsafe { (HOST_API.world_origin_get)(host, &mut out) };
                Ok(Some(results(vec![
                    ("floating", PropertyValue::Bool(floating)),
                    ("x", PropertyValue::F64(out.x)),
                    ("y", PropertyValue::F64(out.y)),
                    ("z", PropertyValue::F64(out.z)),
                    ("epoch", PropertyValue::I64(out.epoch as i64)),
                ])))
            },
        )
        .at("World|Origin", &["world_origin_get"]),
        context(
            "rebase_world_origin",
            IMPURE,
            &[
                ("x", TypeDesc::F64),
                ("y", TypeDesc::F64),
                ("z", TypeDesc::F64),
            ],
            Some(TypeDesc::Bool),
            |host, _, args| {
                // SAFETY: `host` is live.
                let asked = unsafe {
                    (HOST_API.world_origin_rebase)(
                        host,
                        number(&args[0]),
                        number(&args[1]),
                        number(&args[2]),
                    )
                };
                Ok(Some(PropertyValue::Bool(asked)))
            },
        )
        .at("World|Origin", &["world_origin_rebase"]),
    ]
}

// ----- 2D (ABI 1.39) ----------------------------------------------------------------------------

fn two_d() -> Vec<Native> {
    vec![
        context(
            "body2d_velocity",
            PURE,
            &[entity()],
            Some(crate::natives::outputs_struct(
                "body2d_velocity",
                &[
                    ("found", TypeDesc::Bool),
                    ("linear", TypeDesc::Vec2),
                    ("angular", TypeDesc::F32),
                ],
            )),
            |host, me, args| {
                let mut out = AckeeVec3::default();
                // SAFETY: `out` is writable.
                let found =
                    unsafe { (HOST_API.body2d_velocity)(host, target(me, &args[0]), &mut out) };
                Ok(Some(results(vec![
                    ("found", PropertyValue::Bool(found)),
                    ("linear", out_v2(AckeeVec2 { x: out.x, y: out.y })),
                    ("angular", PropertyValue::F32(out.z)),
                ])))
            },
        )
        .at("2D|Physics", &["body2d_velocity"]),
        context(
            "set_body2d_velocity",
            IMPURE,
            &[
                entity(),
                ("linear", TypeDesc::Vec2),
                ("angular", TypeDesc::F32),
            ],
            Some(TypeDesc::Bool),
            |host, me, args| {
                let [x, y, ..] = vec(&args[1]);
                let velocity = AckeeVec3 {
                    x,
                    y,
                    z: float(&args[2]),
                };
                // SAFETY: the vector is readable.
                let set = unsafe {
                    (HOST_API.body2d_set_velocity)(host, target(me, &args[0]), &velocity)
                };
                Ok(Some(PropertyValue::Bool(set)))
            },
        )
        .at("2D|Physics", &["body2d_set_velocity"]),
        context(
            "body2d_impulse",
            IMPURE,
            &[entity(), ("impulse", TypeDesc::Vec2)],
            Some(TypeDesc::Bool),
            |host, me, args| {
                let [x, y, ..] = vec(&args[1]);
                // SAFETY: `host` is live.
                let pushed = unsafe { (HOST_API.body2d_impulse)(host, target(me, &args[0]), x, y) };
                Ok(Some(PropertyValue::Bool(pushed)))
            },
        )
        .at("2D|Physics", &["body2d_impulse"]),
        context(
            "raycast_2d",
            PURE,
            &[
                ("origin", TypeDesc::Vec2),
                ("direction", TypeDesc::Vec2),
                ("max_distance", TypeDesc::F32),
                ("ignore", TypeDesc::Entity),
            ],
            Some(crate::natives::outputs_struct(
                "raycast_2d",
                &ray_hit_outputs(),
            )),
            |host, me, args| {
                let ([ox, oy, ..], [dx, dy, ..]) = (vec(&args[0]), vec(&args[1]));
                let mut out = AckeeRayHit::default();
                // SAFETY: `out` is writable.
                let hit = unsafe {
                    (HOST_API.raycast_2d)(
                        host,
                        ox,
                        oy,
                        dx,
                        dy,
                        float(&args[2]),
                        target(me, &args[3]),
                        &mut out,
                    )
                };
                Ok(Some(results(ray_hit(hit, &out))))
            },
        )
        .at("2D|Physics", &["raycast_2d"]),
        context(
            "move_character_2d",
            IMPURE,
            &[entity(), ("translation", TypeDesc::Vec2)],
            Some(crate::natives::outputs_struct(
                "move_character_2d",
                &[("moved", TypeDesc::Bool), ("grounded", TypeDesc::Bool)],
            )),
            |host, me, args| {
                let [x, y, ..] = vec(&args[1]);
                // SAFETY: `host` is live.
                let answer =
                    unsafe { (HOST_API.character2d_move)(host, target(me, &args[0]), x, y) };
                Ok(Some(results(vec![
                    (
                        "moved",
                        PropertyValue::Bool(answer & ACKEE_MOVE2D_MOVED != 0),
                    ),
                    (
                        "grounded",
                        PropertyValue::Bool(answer & ACKEE_MOVE2D_GROUNDED != 0),
                    ),
                ])))
            },
        )
        .at("2D|Physics", &["character2d_move"]),
        context(
            "get_tile",
            PURE,
            &[
                entity(),
                ("layer", TypeDesc::String),
                ("x", TypeDesc::I32),
                ("y", TypeDesc::I32),
            ],
            Some(TypeDesc::I32),
            |host, me, args| {
                let layer = text(&args[1]);
                // SAFETY: the name is valid for the call.
                let tile = unsafe {
                    (HOST_API.tile_get)(
                        host,
                        target(me, &args[0]),
                        layer.as_ptr().cast(),
                        layer.len(),
                        int(&args[2]),
                        int(&args[3]),
                    )
                };
                // An empty cell is -1.
                Ok(Some(PropertyValue::I32(if tile == ACKEE_NO_TILE {
                    -1
                } else {
                    tile as i32
                })))
            },
        )
        .at("2D|Tiles", &["tile_get"]),
        context(
            "set_tile",
            IMPURE,
            &[
                entity(),
                ("layer", TypeDesc::String),
                ("x", TypeDesc::I32),
                ("y", TypeDesc::I32),
                ("tile", TypeDesc::I32),
            ],
            Some(TypeDesc::Bool),
            |host, me, args| {
                let layer = text(&args[1]);
                // A negative tile empties the cell.
                let tile = u32::try_from(int(&args[4])).unwrap_or(ACKEE_NO_TILE);
                // SAFETY: the name is valid for the call.
                let set = unsafe {
                    (HOST_API.tile_set)(
                        host,
                        target(me, &args[0]),
                        layer.as_ptr().cast(),
                        layer.len(),
                        int(&args[2]),
                        int(&args[3]),
                        tile,
                    )
                };
                Ok(Some(PropertyValue::Bool(set)))
            },
        )
        .at("2D|Tiles", &["tile_set"]),
        context(
            "paint_terrain",
            IMPURE,
            &[
                entity(),
                ("layer", TypeDesc::String),
                ("terrain", TypeDesc::String),
                ("x", TypeDesc::I32),
                ("y", TypeDesc::I32),
            ],
            Some(TypeDesc::Bool),
            |host, me, args| {
                let (layer, terrain) = (text(&args[1]), text(&args[2]));
                // SAFETY: the names are valid for the call.
                let painted = unsafe {
                    (HOST_API.tile_paint_terrain)(
                        host,
                        target(me, &args[0]),
                        layer.as_ptr().cast(),
                        layer.len(),
                        terrain.as_ptr().cast(),
                        terrain.len(),
                        int(&args[3]),
                        int(&args[4]),
                    )
                };
                Ok(Some(PropertyValue::Bool(painted)))
            },
        )
        .at("2D|Tiles", &["tile_paint_terrain"]),
        context(
            "play_skeleton_2d",
            IMPURE,
            &[entity(), ("clip", TypeDesc::String)],
            Some(TypeDesc::Bool),
            |host, me, args| {
                // SAFETY: context function contract.
                let played = unsafe {
                    entity_named(
                        host,
                        target(me, &args[0]),
                        text(&args[1]),
                        HOST_API.skeleton2d_play,
                    )
                };
                Ok(Some(PropertyValue::Bool(played)))
            },
        )
        .at("2D|Skeletons", &["skeleton2d_play"]),
        context(
            "set_light_2d",
            IMPURE,
            &[
                entity(),
                ("color", TypeDesc::Vec3),
                ("intensity", TypeDesc::F32),
                ("radius", TypeDesc::F32),
            ],
            Some(TypeDesc::Bool),
            |host, me, args| {
                // SAFETY: the colour is readable.
                let set = unsafe {
                    (HOST_API.light2d_set)(
                        host,
                        target(me, &args[0]),
                        &v3(&args[1]),
                        float(&args[2]),
                        float(&args[3]),
                    )
                };
                Ok(Some(PropertyValue::Bool(set)))
            },
        )
        .at("2D|Lights", &["light2d_set"]),
    ]
}

// ----- UI and accessibility (ABI 1.40) --------------------------------------------------------

pub(crate) fn v2(value: &PropertyValue) -> AckeeVec2 {
    let [x, y, ..] = vec(value);
    AckeeVec2 { x, y }
}

fn ui_and_accessibility() -> Vec<Native> {
    vec![
        context(
            "ui_rounded_rect",
            IMPURE,
            &[
                ("rect", TypeDesc::Vec4),
                ("radius", TypeDesc::F32),
                ("color", TypeDesc::Color),
            ],
            None,
            |host, _, args| {
                // SAFETY: the values are readable for the call.
                unsafe {
                    (HOST_API.ui_rounded_rect)(
                        host,
                        &rect(&args[0]),
                        float(&args[1]),
                        &color(&args[2]),
                    )
                };
                Ok(None)
            },
        )
        .at("UI|Draw", &["ui_rounded_rect"]),
        context(
            "ui_border",
            IMPURE,
            &[
                ("rect", TypeDesc::Vec4),
                ("width", TypeDesc::F32),
                ("radius", TypeDesc::F32),
                ("color", TypeDesc::Color),
            ],
            None,
            |host, _, args| {
                // SAFETY: the values are readable for the call.
                unsafe {
                    (HOST_API.ui_border)(
                        host,
                        &rect(&args[0]),
                        float(&args[1]),
                        float(&args[2]),
                        &color(&args[3]),
                    )
                };
                Ok(None)
            },
        )
        .at("UI|Draw", &["ui_border"]),
        context(
            "ui_linear_gradient",
            IMPURE,
            &[
                ("rect", TypeDesc::Vec4),
                ("angle", TypeDesc::F32),
                ("from", TypeDesc::Color),
                ("to", TypeDesc::Color),
            ],
            None,
            |host, _, args| {
                // SAFETY: the values are readable for the call.
                unsafe {
                    (HOST_API.ui_linear_gradient)(
                        host,
                        &rect(&args[0]),
                        float(&args[1]),
                        &color(&args[2]),
                        &color(&args[3]),
                    )
                };
                Ok(None)
            },
        )
        .at("UI|Draw", &["ui_linear_gradient"]),
        context(
            "ui_radial_gradient",
            IMPURE,
            &[
                ("rect", TypeDesc::Vec4),
                ("inner", TypeDesc::Color),
                ("outer", TypeDesc::Color),
            ],
            None,
            |host, _, args| {
                // SAFETY: the values are readable for the call.
                unsafe {
                    (HOST_API.ui_radial_gradient)(
                        host,
                        &rect(&args[0]),
                        &color(&args[1]),
                        &color(&args[2]),
                    )
                };
                Ok(None)
            },
        )
        .at("UI|Draw", &["ui_radial_gradient"]),
        context(
            "ui_nine_slice",
            IMPURE,
            &[
                ("rect", TypeDesc::Vec4),
                ("path", TypeDesc::Asset),
                ("slice", TypeDesc::Vec4),
                ("borders", TypeDesc::Vec4),
                ("color", TypeDesc::Color),
            ],
            None,
            |host, _, args| {
                let path = text(&args[1]);
                // SAFETY: the values and the path are readable for the call.
                unsafe {
                    (HOST_API.ui_nine_slice)(
                        host,
                        &rect(&args[0]),
                        path.as_ptr().cast(),
                        path.len(),
                        &rect(&args[2]),
                        &rect(&args[3]),
                        &color(&args[4]),
                    )
                };
                Ok(None)
            },
        )
        .at("UI|Draw", &["ui_nine_slice"]),
        context(
            "ui_quad",
            IMPURE,
            &[
                ("center", TypeDesc::Vec2),
                ("size", TypeDesc::Vec2),
                ("rotation", TypeDesc::F32),
                ("color", TypeDesc::Color),
                ("path", TypeDesc::Asset),
                ("uv", TypeDesc::Vec4),
            ],
            None,
            |host, _, args| {
                let path = text(&args[4]);
                // SAFETY: the values and the path are readable for the call.
                unsafe {
                    (HOST_API.ui_quad)(
                        host,
                        &v2(&args[0]),
                        &v2(&args[1]),
                        float(&args[2]),
                        &color(&args[3]),
                        path.as_ptr().cast(),
                        path.len(),
                        &rect(&args[5]),
                    )
                };
                Ok(None)
            },
        )
        .at("UI|Draw", &["ui_quad"]),
        context(
            "ui_rich_text",
            IMPURE,
            &[
                ("position", TypeDesc::Vec2),
                ("size", TypeDesc::F32),
                ("color", TypeDesc::Color),
                ("align", TypeDesc::U32),
                ("text", TypeDesc::String),
            ],
            None,
            |host, _, args| {
                let value = text(&args[4]);
                // SAFETY: the values and the text are readable for the call.
                unsafe {
                    (HOST_API.ui_rich_text)(
                        host,
                        &v2(&args[0]),
                        float(&args[1]),
                        &color(&args[2]),
                        unsigned(&args[3]),
                        0,
                        0,
                        value.as_ptr().cast(),
                        value.len(),
                    )
                };
                Ok(None)
            },
        )
        .at("UI|Draw", &["ui_rich_text"]),
        context(
            "text_get",
            PURE,
            &[("key", TypeDesc::String), ("count", TypeDesc::I32)],
            Some(TypeDesc::String),
            |host, _, args| {
                let key = text(&args[0]);
                let count = int(&args[1]).to_string();
                let (name, value) = ("count", count.as_str());
                let pair = [
                    AckeeStr {
                        data: name.as_ptr().cast(),
                        length: name.len(),
                    },
                    AckeeStr {
                        data: value.as_ptr().cast(),
                        length: value.len(),
                    },
                ];
                let answer = read_text(|out, capacity| {
                    // SAFETY: the key and the pair are readable, `out` holds `capacity` bytes.
                    unsafe {
                        (HOST_API.text_get)(
                            host,
                            key.as_ptr().cast(),
                            key.len(),
                            pair.as_ptr(),
                            1,
                            out,
                            capacity,
                        )
                    }
                });
                Ok(Some(PropertyValue::String(answer)))
            },
        )
        .at("Text|Strings", &["text_get"]),
        context("locale", PURE, &[], Some(TypeDesc::String), |host, _, _| {
            // SAFETY: `out` holds `capacity` bytes.
            let locale =
                read_text(|out, capacity| unsafe { (HOST_API.locale_get)(host, out, capacity) });
            Ok(Some(PropertyValue::String(locale)))
        })
        .at("Text|Strings", &["locale_get"]),
        context(
            "show_caption",
            IMPURE,
            &[
                ("speaker", TypeDesc::String),
                ("text", TypeDesc::String),
                ("seconds", TypeDesc::F32),
            ],
            Some(TypeDesc::Bool),
            |host, _, args| {
                let (speaker, value) = (text(&args[0]), text(&args[1]));
                // SAFETY: both strings are readable for the call.
                let shown = unsafe {
                    (HOST_API.caption_show)(
                        host,
                        speaker.as_ptr().cast(),
                        speaker.len(),
                        value.as_ptr().cast(),
                        value.len(),
                        float(&args[2]),
                    )
                };
                Ok(Some(PropertyValue::Bool(shown)))
            },
        )
        .at("Accessibility|Captions", &["caption_show"]),
        context(
            "ui_world_target",
            IMPURE,
            &[("canvas", TypeDesc::Entity)],
            Some(TypeDesc::Bool),
            |host, _, args| {
                let entity = match &args[0] {
                    PropertyValue::Entity(0) => AckeeEntity::default(),
                    other => target_raw(other),
                };
                // SAFETY: `host` is live.
                let set = unsafe { (HOST_API.ui_world_target)(host, entity) };
                Ok(Some(PropertyValue::Bool(set)))
            },
        )
        .at("UI|World", &["ui_world_target"]),
        context(
            "ui_world_hit",
            PURE,
            &[entity()],
            Some(crate::natives::outputs_struct(
                "ui_world_hit",
                &[("hit", TypeDesc::Bool), ("position", TypeDesc::Vec2)],
            )),
            |host, me, args| {
                let mut out = AckeeVec2::default();
                // SAFETY: `out` is writable.
                let hit = unsafe { (HOST_API.ui_world_hit)(host, target(me, &args[0]), &mut out) };
                Ok(Some(results(vec![
                    ("hit", PropertyValue::Bool(hit)),
                    ("position", out_v2(out)),
                ])))
            },
        )
        .at("UI|World", &["ui_world_hit"]),
    ]
}

/// An entity pin as the ABI's entity, without the "0 is me" rule `target` applies.
fn target_raw(value: &PropertyValue) -> AckeeEntity {
    match value {
        PropertyValue::Entity(bits) => to_abi_entity(ackee_ecs::Entity::from_bits(*bits)),
        _ => AckeeEntity::default(),
    }
}

// ----- Local players and the pads' extras (ABI 1.41) ------------------------------------------

fn local_players() -> Vec<Native> {
    let player = || ("player", TypeDesc::I32);
    let pad = || ("pad", TypeDesc::I32);
    vec![
        context(
            "players_set_joining",
            IMPURE,
            &[("on", TypeDesc::Bool)],
            None,
            |host, _, args| {
                // SAFETY: context function contract.
                unsafe { (HOST_API.players_set_joining)(host, boolean(&args[0])) };
                Ok(None)
            },
        )
        .at("Input|Players", &["players_set_joining"]),
        context(
            "player_count",
            PURE,
            &[],
            Some(TypeDesc::I32),
            |host, _, _| {
                // SAFETY: context function contract.
                let count = unsafe { (HOST_API.player_count)(host) };
                Ok(Some(PropertyValue::I32(count as i32)))
            },
        )
        .at("Input|Players", &["player_count"]),
        context(
            "player_info",
            PURE,
            &[player()],
            Some(crate::natives::outputs_struct(
                "player_info",
                &[
                    ("found", TypeDesc::Bool),
                    ("pad", TypeDesc::I32),
                    ("family", TypeDesc::I32),
                    ("lost", TypeDesc::Bool),
                ],
            )),
            |host, _, args| {
                let mut out = AckeePlayerInfo::default();
                // SAFETY: `out` is writable.
                let found = unsafe { (HOST_API.player_info)(host, unsigned(&args[0]), &mut out) };
                Ok(Some(results(vec![
                    ("found", PropertyValue::Bool(found)),
                    ("pad", PropertyValue::I32(out.pad as i32)),
                    ("family", PropertyValue::I32(out.family as i32)),
                    ("lost", PropertyValue::Bool(out.lost)),
                ])))
            },
        )
        .at("Input|Players", &["player_info"]),
        context(
            "remove_player",
            IMPURE,
            &[player()],
            Some(TypeDesc::Bool),
            |host, _, args| {
                // SAFETY: context function contract.
                let removed = unsafe { (HOST_API.player_remove)(host, unsigned(&args[0])) };
                Ok(Some(PropertyValue::Bool(removed)))
            },
        )
        .at("Input|Players", &["player_remove"]),
        context(
            "player_action_down",
            PURE,
            &[player(), ("action", TypeDesc::String)],
            Some(TypeDesc::Bool),
            |host, _, args| {
                let (p, name) = (unsigned(&args[0]), text(&args[1]));
                // SAFETY: the name is readable for the call.
                let down = unsafe {
                    (HOST_API.player_action_down)(host, p, name.as_ptr().cast(), name.len())
                };
                Ok(Some(PropertyValue::Bool(down)))
            },
        )
        .at("Input|Players", &["player_action_down"]),
        context(
            "player_action_pressed",
            PURE,
            &[player(), ("action", TypeDesc::String)],
            Some(TypeDesc::Bool),
            |host, _, args| {
                let (p, name) = (unsigned(&args[0]), text(&args[1]));
                // SAFETY: the name is readable for the call.
                let pressed = unsafe {
                    (HOST_API.player_action_pressed)(host, p, name.as_ptr().cast(), name.len())
                };
                Ok(Some(PropertyValue::Bool(pressed)))
            },
        )
        .at("Input|Players", &["player_action_pressed"]),
        context(
            "player_axis",
            PURE,
            &[player(), ("axis", TypeDesc::String)],
            Some(TypeDesc::F32),
            |host, _, args| {
                let (p, name) = (unsigned(&args[0]), text(&args[1]));
                // SAFETY: the name is readable for the call.
                let value =
                    unsafe { (HOST_API.player_axis)(host, p, name.as_ptr().cast(), name.len()) };
                Ok(Some(PropertyValue::F32(value)))
            },
        )
        .at("Input|Players", &["player_axis"]),
        context(
            "player_vector",
            PURE,
            &[player(), ("name", TypeDesc::String)],
            Some(TypeDesc::Vec2),
            |host, _, args| {
                let (p, name) = (unsigned(&args[0]), text(&args[1]));
                let mut out = AckeeVec2::default();
                // SAFETY: the name is readable and `out` writable for the call.
                unsafe {
                    (HOST_API.player_vector)(host, p, name.as_ptr().cast(), name.len(), &mut out)
                };
                Ok(Some(out_v2(out)))
            },
        )
        .at("Input|Players", &["player_vector"]),
        context(
            "player_push_context",
            IMPURE,
            &[player(), ("context", TypeDesc::String)],
            Some(TypeDesc::Bool),
            |host, _, args| {
                let name = text(&args[1]);
                // SAFETY: the name is readable for the call.
                let pushed = unsafe {
                    (HOST_API.player_context_push)(
                        host,
                        unsigned(&args[0]),
                        name.as_ptr().cast(),
                        name.len(),
                    )
                };
                Ok(Some(PropertyValue::Bool(pushed)))
            },
        )
        .at("Input|Players", &["player_context_push"]),
        context(
            "player_pop_context",
            IMPURE,
            &[player(), ("context", TypeDesc::String)],
            Some(TypeDesc::Bool),
            |host, _, args| {
                let name = text(&args[1]);
                // SAFETY: the name is readable for the call.
                let popped = unsafe {
                    (HOST_API.player_context_pop)(
                        host,
                        unsigned(&args[0]),
                        name.as_ptr().cast(),
                        name.len(),
                    )
                };
                Ok(Some(PropertyValue::Bool(popped)))
            },
        )
        .at("Input|Players", &["player_context_pop"]),
        context(
            "player_rebind",
            IMPURE,
            &[
                player(),
                ("context", TypeDesc::String),
                ("action", TypeDesc::String),
            ],
            Some(TypeDesc::Bool),
            |host, _, args| {
                let (context_name, action) = (text(&args[1]), text(&args[2]));
                // SAFETY: both names are readable for the call.
                let rebound = unsafe {
                    (HOST_API.player_rebind)(
                        host,
                        unsigned(&args[0]),
                        context_name.as_ptr().cast(),
                        context_name.len(),
                        action.as_ptr().cast(),
                        action.len(),
                    )
                };
                Ok(Some(PropertyValue::Bool(rebound)))
            },
        )
        .at("Input|Players", &["player_rebind"]),
        context(
            "player_rumble",
            IMPURE,
            &[
                player(),
                ("strong", TypeDesc::F32),
                ("weak", TypeDesc::F32),
                ("seconds", TypeDesc::F32),
            ],
            Some(TypeDesc::Bool),
            |host, _, args| {
                // SAFETY: context function contract.
                let rumbled = unsafe {
                    (HOST_API.player_rumble)(
                        host,
                        unsigned(&args[0]),
                        float(&args[1]),
                        float(&args[2]),
                        float(&args[3]),
                    )
                };
                Ok(Some(PropertyValue::Bool(rumbled)))
            },
        )
        .at("Input|Players", &["player_rumble"]),
        context(
            "pad_capabilities",
            PURE,
            &[pad()],
            Some(crate::natives::outputs_struct(
                "pad_capabilities",
                &[
                    ("motion", TypeDesc::Bool),
                    ("adaptive_triggers", TypeDesc::Bool),
                    ("hd_haptics", TypeDesc::Bool),
                ],
            )),
            |host, _, args| {
                // SAFETY: context function contract.
                let bits = unsafe { (HOST_API.pad_capabilities)(host, unsigned(&args[0])) };
                Ok(Some(results(vec![
                    (
                        "motion",
                        PropertyValue::Bool(bits & ACKEE_PAD_CAP_MOTION != 0),
                    ),
                    (
                        "adaptive_triggers",
                        PropertyValue::Bool(bits & ACKEE_PAD_CAP_ADAPTIVE_TRIGGERS != 0),
                    ),
                    (
                        "hd_haptics",
                        PropertyValue::Bool(bits & ACKEE_PAD_CAP_HD_HAPTICS != 0),
                    ),
                ])))
            },
        )
        .at("Input|Gamepad", &["pad_capabilities"]),
        context(
            "pad_motion",
            PURE,
            &[pad()],
            Some(crate::natives::outputs_struct(
                "pad_motion",
                &[
                    ("found", TypeDesc::Bool),
                    ("gyro", TypeDesc::Vec3),
                    ("accel", TypeDesc::Vec3),
                ],
            )),
            |host, _, args| {
                let mut out = AckeePadMotion::default();
                // SAFETY: `out` is writable.
                let found = unsafe { (HOST_API.pad_motion)(host, unsigned(&args[0]), &mut out) };
                Ok(Some(results(vec![
                    ("found", PropertyValue::Bool(found)),
                    ("gyro", out_v3(out.gyro)),
                    ("accel", out_v3(out.accel)),
                ])))
            },
        )
        .at("Input|Gamepad", &["pad_motion"]),
        context(
            "pad_trigger_effect",
            IMPURE,
            &[
                pad(),
                ("right", TypeDesc::Bool),
                ("kind", TypeDesc::I32),
                ("start", TypeDesc::F32),
                ("end", TypeDesc::F32),
                ("strength", TypeDesc::F32),
                ("frequency", TypeDesc::F32),
            ],
            Some(TypeDesc::Bool),
            |host, _, args| {
                let effect = AckeeTriggerEffect {
                    kind: unsigned(&args[2]),
                    start: float(&args[3]),
                    end: float(&args[4]),
                    strength: float(&args[5]),
                    frequency: float(&args[6]),
                };
                // SAFETY: the effect is readable for the call.
                let set = unsafe {
                    (HOST_API.pad_trigger_effect)(
                        host,
                        unsigned(&args[0]),
                        boolean(&args[1]),
                        &effect,
                    )
                };
                Ok(Some(PropertyValue::Bool(set)))
            },
        )
        .at("Input|Gamepad", &["pad_trigger_effect"]),
        context(
            "pad_haptic",
            IMPURE,
            &[
                pad(),
                ("right", TypeDesc::Bool),
                ("strength", TypeDesc::F32),
                ("seconds", TypeDesc::F32),
            ],
            Some(TypeDesc::Bool),
            |host, _, args| {
                // SAFETY: context function contract.
                let pulsed = unsafe {
                    (HOST_API.pad_haptic)(
                        host,
                        unsigned(&args[0]),
                        boolean(&args[1]),
                        float(&args[2]),
                        float(&args[3]),
                    )
                };
                Ok(Some(PropertyValue::Bool(pulsed)))
            },
        )
        .at("Input|Gamepad", &["pad_haptic"]),
        context(
            "steam_deck",
            PURE,
            &[],
            Some(TypeDesc::Bool),
            |host, _, _| {
                // SAFETY: context function contract.
                let deck = unsafe { (HOST_API.steam_deck)(host) };
                Ok(Some(PropertyValue::Bool(deck)))
            },
        )
        .at("Input|Gamepad", &["steam_deck"]),
        // ABI 1.53, through the row's own mode as ABI 1.51's nodes call (no `unsafe`).
        context(
            "pad_steam_input",
            PURE,
            &[pad()],
            Some(TypeDesc::Bool),
            |host, _, args| {
                let pad = unsigned(&args[0]);
                let steam = crate::natives_abi151::parallel(host, false, |state, world| {
                    crate::api_players::pad_steam_input(state, world, pad)
                });
                Ok(Some(PropertyValue::Bool(steam)))
            },
        )
        .at("Input|Gamepad", &["pad_steam_input"]),
    ]
}

/// ABI 1.42 (Phase 61): voice chat and whether the connection is coming back.
fn staying_connected() -> Vec<Native> {
    let client = || ("client", TypeDesc::I32);
    vec![
        context(
            "voice_set_mode",
            IMPURE,
            &[("mode", TypeDesc::I32)],
            Some(TypeDesc::Bool),
            |host, _, args| {
                // SAFETY: context function contract.
                let set = unsafe { (HOST_API.voice_set_mode)(host, unsigned(&args[0])) };
                Ok(Some(PropertyValue::Bool(set)))
            },
        )
        .at("Networking|Voice", &["voice_set_mode"]),
        context(
            "voice_set_push_to_talk",
            IMPURE,
            &[("held", TypeDesc::Bool)],
            None,
            |host, _, args| {
                // SAFETY: context function contract.
                unsafe { (HOST_API.voice_set_push_to_talk)(host, boolean(&args[0])) };
                Ok(None)
            },
        )
        .at("Networking|Voice", &["voice_set_push_to_talk"]),
        context(
            "voice_set_muted",
            IMPURE,
            &[("muted", TypeDesc::Bool)],
            None,
            |host, _, args| {
                // SAFETY: context function contract.
                unsafe { (HOST_API.voice_set_muted)(host, boolean(&args[0])) };
                Ok(None)
            },
        )
        .at("Networking|Voice", &["voice_set_muted"]),
        context(
            "voice_mute_player",
            IMPURE,
            &[client(), ("muted", TypeDesc::Bool)],
            None,
            |host, _, args| {
                // SAFETY: context function contract.
                unsafe {
                    (HOST_API.voice_mute_player)(host, unsigned(&args[0]), boolean(&args[1]));
                };
                Ok(None)
            },
        )
        .at("Networking|Voice", &["voice_mute_player"]),
        context(
            "voice_set_volume",
            IMPURE,
            &[client(), ("volume", TypeDesc::F32)],
            None,
            |host, _, args| {
                // SAFETY: context function contract.
                unsafe { (HOST_API.voice_set_volume)(host, unsigned(&args[0]), float(&args[1])) };
                Ok(None)
            },
        )
        .at("Networking|Voice", &["voice_set_volume"]),
        context(
            "voice_set_range",
            IMPURE,
            &[("metres", TypeDesc::F32)],
            None,
            |host, _, args| {
                // SAFETY: context function contract.
                unsafe { (HOST_API.voice_set_range)(host, float(&args[0])) };
                Ok(None)
            },
        )
        .at("Networking|Voice", &["voice_set_range"]),
        context(
            "voice_talking",
            PURE,
            &[client()],
            Some(TypeDesc::Bool),
            |host, _, args| {
                // SAFETY: context function contract.
                let talking = unsafe { (HOST_API.voice_talking)(host, unsigned(&args[0])) };
                Ok(Some(PropertyValue::Bool(talking)))
            },
        )
        .at("Networking|Voice", &["voice_talking"]),
        context(
            "voice_sending",
            PURE,
            &[],
            Some(TypeDesc::Bool),
            |host, _, _| {
                // SAFETY: context function contract.
                let sending = unsafe { (HOST_API.voice_sending)(host) };
                Ok(Some(PropertyValue::Bool(sending)))
            },
        )
        .at("Networking|Voice", &["voice_sending"]),
        context(
            "net_reconnecting",
            PURE,
            &[],
            Some(TypeDesc::Bool),
            |host, _, _| {
                // SAFETY: context function contract.
                let trying = unsafe { (HOST_API.net_reconnecting)(host) };
                Ok(Some(PropertyValue::Bool(trying)))
            },
        )
        .at("Networking", &["net_reconnecting"]),
    ]
}

/// ABI 1.45 (Phase 64): synths.
fn synths() -> Vec<Native> {
    vec![
        context(
            "play_synth",
            IMPURE,
            &[("path", TypeDesc::Asset), ("volume", TypeDesc::F32)],
            Some(TypeDesc::U32),
            |host, _, args| {
                let path = text(&args[0]);
                // SAFETY: the path is readable for the call.
                let synth = unsafe {
                    (HOST_API.synth_play)(host, path.as_ptr().cast(), path.len(), float(&args[1]))
                };
                Ok(Some(PropertyValue::U32(synth)))
            },
        )
        .at("Audio|Synths", &["synth_play"]),
        context(
            "play_synth_at",
            IMPURE,
            &[
                ("path", TypeDesc::Asset),
                ("position", TypeDesc::Vec3),
                ("volume", TypeDesc::F32),
            ],
            Some(TypeDesc::U32),
            |host, _, args| {
                let path = text(&args[0]);
                let at = v3(&args[1]);
                // SAFETY: the path and the point are readable for the call.
                let synth = unsafe {
                    (HOST_API.synth_play_at)(
                        host,
                        path.as_ptr().cast(),
                        path.len(),
                        &at,
                        float(&args[2]),
                    )
                };
                Ok(Some(PropertyValue::U32(synth)))
            },
        )
        .at("Audio|Synths", &["synth_play_at"]),
        context(
            "set_synth_parameter",
            IMPURE,
            &[
                ("synth", TypeDesc::U32),
                ("parameter", TypeDesc::String),
                ("value", TypeDesc::F32),
            ],
            Some(TypeDesc::Bool),
            |host, _, args| {
                let name = text(&args[1]);
                // SAFETY: the name is readable for the call.
                let set = unsafe {
                    (HOST_API.synth_set)(
                        host,
                        unsigned(&args[0]),
                        name.as_ptr().cast(),
                        name.len(),
                        float(&args[2]),
                    )
                };
                Ok(Some(PropertyValue::Bool(set)))
            },
        )
        .at("Audio|Synths", &["synth_set"]),
        context(
            "synth_parameter",
            PURE,
            &[("synth", TypeDesc::U32), ("parameter", TypeDesc::String)],
            Some(crate::natives::outputs_struct(
                "synth_parameter",
                &[("found", TypeDesc::Bool), ("value", TypeDesc::F32)],
            )),
            |host, _, args| {
                let name = text(&args[1]);
                let mut value = 0.0f32;
                // SAFETY: the name is readable and the float writable.
                let found = unsafe {
                    (HOST_API.synth_get)(
                        host,
                        unsigned(&args[0]),
                        name.as_ptr().cast(),
                        name.len(),
                        &mut value,
                    )
                };
                Ok(Some(results(vec![
                    ("found", PropertyValue::Bool(found)),
                    ("value", PropertyValue::F32(value)),
                ])))
            },
        )
        .at("Audio|Synths", &["synth_get"]),
        context(
            "fire_synth_trigger",
            IMPURE,
            &[("synth", TypeDesc::U32), ("trigger", TypeDesc::String)],
            Some(TypeDesc::Bool),
            |host, _, args| {
                let name = text(&args[1]);
                // SAFETY: the name is readable for the call.
                let fired = unsafe {
                    (HOST_API.synth_trigger)(
                        host,
                        unsigned(&args[0]),
                        name.as_ptr().cast(),
                        name.len(),
                    )
                };
                Ok(Some(PropertyValue::Bool(fired)))
            },
        )
        .at("Audio|Synths", &["synth_trigger"]),
        context(
            "set_synth_position",
            IMPURE,
            &[("synth", TypeDesc::U32), ("position", TypeDesc::Vec3)],
            Some(TypeDesc::Bool),
            |host, _, args| {
                let at = v3(&args[1]);
                // SAFETY: the point is readable for the call.
                let moved = unsafe { (HOST_API.synth_set_position)(host, unsigned(&args[0]), &at) };
                Ok(Some(PropertyValue::Bool(moved)))
            },
        )
        .at("Audio|Synths", &["synth_set_position"]),
        context(
            "stop_synth",
            IMPURE,
            &[("synth", TypeDesc::U32), ("fade", TypeDesc::F32)],
            Some(TypeDesc::Bool),
            |host, _, args| {
                // SAFETY: context function contract.
                let stopped =
                    unsafe { (HOST_API.synth_stop)(host, unsigned(&args[0]), float(&args[1])) };
                Ok(Some(PropertyValue::Bool(stopped)))
            },
        )
        .at("Audio|Synths", &["synth_stop"]),
        context(
            "synth_playing",
            PURE,
            &[("synth", TypeDesc::U32)],
            Some(TypeDesc::Bool),
            |host, _, args| {
                // SAFETY: context function contract.
                let playing = unsafe { (HOST_API.synth_playing)(host, unsigned(&args[0])) };
                Ok(Some(PropertyValue::Bool(playing)))
            },
        )
        .at("Audio|Synths", &["synth_playing"]),
    ]
}

/// ABI 1.46 (Phase 65): full-body IK.
fn full_body() -> Vec<Native> {
    vec![
        context(
            "set_effector",
            IMPURE,
            &[
                entity(),
                ("effector", TypeDesc::String),
                ("position", TypeDesc::Vec3),
                ("weight", TypeDesc::F32),
            ],
            Some(TypeDesc::Bool),
            |host, me, args| {
                let name = text(&args[1]);
                let at = v3(&args[2]);
                // SAFETY: the name and the point are readable for the call; a null rotation
                // keeps the joint's own.
                let set = unsafe {
                    (HOST_API.fbik_set_effector)(
                        host,
                        target(me, &args[0]),
                        name.as_ptr().cast(),
                        name.len(),
                        &at,
                        std::ptr::null(),
                        float(&args[3]),
                    )
                };
                Ok(Some(PropertyValue::Bool(set)))
            },
        )
        .at("Animation|Full Body IK", &["fbik_set_effector"]),
        context(
            "set_effector_rotated",
            IMPURE,
            &[
                entity(),
                ("effector", TypeDesc::String),
                ("position", TypeDesc::Vec3),
                ("rotation", TypeDesc::Quat),
                ("weight", TypeDesc::F32),
            ],
            Some(TypeDesc::Bool),
            |host, me, args| {
                let name = text(&args[1]);
                let at = v3(&args[2]);
                let rotation = quat(&args[3]);
                // SAFETY: the name, the point and the rotation are readable for the call.
                let set = unsafe {
                    (HOST_API.fbik_set_effector)(
                        host,
                        target(me, &args[0]),
                        name.as_ptr().cast(),
                        name.len(),
                        &at,
                        &rotation,
                        float(&args[4]),
                    )
                };
                Ok(Some(PropertyValue::Bool(set)))
            },
        )
        .at("Animation|Full Body IK", &["fbik_set_effector"]),
        context(
            "pin_effector",
            IMPURE,
            &[
                entity(),
                ("effector", TypeDesc::String),
                ("weight", TypeDesc::F32),
            ],
            Some(TypeDesc::Bool),
            |host, me, args| {
                let name = text(&args[1]);
                // SAFETY: the name is readable for the call.
                let pinned = unsafe {
                    (HOST_API.fbik_pin_effector)(
                        host,
                        target(me, &args[0]),
                        name.as_ptr().cast(),
                        name.len(),
                        float(&args[2]),
                    )
                };
                Ok(Some(PropertyValue::Bool(pinned)))
            },
        )
        .at("Animation|Full Body IK", &["fbik_pin_effector"]),
        context(
            "clear_effector",
            IMPURE,
            &[entity(), ("effector", TypeDesc::String)],
            Some(TypeDesc::Bool),
            |host, me, args| {
                let name = text(&args[1]);
                // SAFETY: the name is readable for the call.
                let cleared = unsafe {
                    (HOST_API.fbik_clear_effector)(
                        host,
                        target(me, &args[0]),
                        name.as_ptr().cast(),
                        name.len(),
                    )
                };
                Ok(Some(PropertyValue::Bool(cleared)))
            },
        )
        .at("Animation|Full Body IK", &["fbik_clear_effector"]),
        context(
            "set_ik_joint",
            IMPURE,
            &[
                entity(),
                ("joint", TypeDesc::String),
                ("stiffness", TypeDesc::F32),
                ("max_degrees", TypeDesc::F32),
            ],
            Some(TypeDesc::Bool),
            |host, me, args| {
                let name = text(&args[1]);
                // SAFETY: the name is readable for the call.
                let set = unsafe {
                    (HOST_API.fbik_set_joint)(
                        host,
                        target(me, &args[0]),
                        name.as_ptr().cast(),
                        name.len(),
                        float(&args[2]),
                        float(&args[3]),
                    )
                };
                Ok(Some(PropertyValue::Bool(set)))
            },
        )
        .at("Animation|Full Body IK", &["fbik_set_joint"]),
        context(
            "set_ik_body",
            IMPURE,
            &[
                entity(),
                ("body_pull", TypeDesc::F32),
                ("lean", TypeDesc::F32),
            ],
            Some(TypeDesc::Bool),
            |host, me, args| {
                // SAFETY: context function contract.
                let set = unsafe {
                    (HOST_API.fbik_set_body)(
                        host,
                        target(me, &args[0]),
                        float(&args[1]),
                        float(&args[2]),
                    )
                };
                Ok(Some(PropertyValue::Bool(set)))
            },
        )
        .at("Animation|Full Body IK", &["fbik_set_body"]),
        context(
            "effector_error",
            PURE,
            &[entity(), ("effector", TypeDesc::String)],
            Some(crate::natives::outputs_struct(
                "effector_error",
                &[("solved", TypeDesc::Bool), ("error", TypeDesc::F32)],
            )),
            |host, me, args| {
                let name = text(&args[1]);
                let mut error = 0.0f32;
                // SAFETY: the name is readable and the float writable.
                let solved = unsafe {
                    (HOST_API.fbik_effector_error)(
                        host,
                        target(me, &args[0]),
                        name.as_ptr().cast(),
                        name.len(),
                        &mut error,
                    )
                };
                Ok(Some(results(vec![
                    ("solved", PropertyValue::Bool(solved)),
                    ("error", PropertyValue::F32(error)),
                ])))
            },
        )
        .at("Animation|Full Body IK", &["fbik_effector_error"]),
    ]
}

/// ABI 1.47 (Phase 66): required components and observers.
fn reactivity() -> Vec<Native> {
    let mut natives = vec![
        context(
            "require_component",
            IMPURE,
            &[
                ("component", TypeDesc::String),
                ("required", TypeDesc::String),
            ],
            Some(TypeDesc::Bool),
            |host, _, args| {
                let component = text(&args[0]);
                let required = text(&args[1]);
                // SAFETY: both names are readable for the call.
                let set = unsafe {
                    (HOST_API.component_require)(
                        host,
                        component.as_ptr().cast(),
                        component.len(),
                        required.as_ptr().cast(),
                        required.len(),
                    )
                };
                Ok(Some(PropertyValue::Bool(set)))
            },
        )
        .at("Gameplay|Reactivity", &["component_require"]),
    ];
    natives.extend([
        observe_node(
            "observe_added",
            "subject",
            observe_with::<ACKEE_OBSERVE_ADDED>,
        ),
        observe_node(
            "observe_changed",
            "subject",
            observe_with::<ACKEE_OBSERVE_CHANGED>,
        ),
        observe_node(
            "observe_removed",
            "subject",
            observe_with::<ACKEE_OBSERVE_REMOVED>,
        ),
        observe_node(
            "observe_event",
            "event",
            observe_with::<ACKEE_OBSERVE_EVENT>,
        ),
        context(
            "stop_observing",
            IMPURE,
            &[("observer", TypeDesc::U32)],
            Some(TypeDesc::Bool),
            |host, _, args| {
                // SAFETY: context function contract.
                let stopped = unsafe { (HOST_API.observer_remove)(host, unsigned(&args[0])) };
                Ok(Some(PropertyValue::Bool(stopped)))
            },
        )
        .at("Gameplay|Reactivity", &["observer_remove"]),
        context(
            "trigger_event",
            IMPURE,
            &[entity(), ("event", TypeDesc::String)],
            Some(TypeDesc::Bool),
            |host, me, args| {
                let event = text(&args[1]);
                // SAFETY: the name is readable for the call.
                let triggered = unsafe {
                    (HOST_API.event_trigger)(
                        host,
                        target(me, &args[0]),
                        event.as_ptr().cast(),
                        event.len(),
                    )
                };
                Ok(Some(PropertyValue::Bool(triggered)))
            },
        )
        .at("Gameplay|Reactivity", &["event_trigger"]),
    ]);
    natives
}

/// An observer node of one kind: the observing entity (0 is the caller's), its component and
/// function, and the component or event watched (`subject`). Answers the observer's id, 0 when
/// refused.
fn observe_node(name: &str, subject: &str, call: ContextFn) -> Native {
    context(
        name,
        IMPURE,
        &[
            entity(),
            ("component", TypeDesc::String),
            ("function", TypeDesc::String),
            (subject, TypeDesc::String),
        ],
        Some(TypeDesc::U32),
        call,
    )
    .at("Gameplay|Reactivity", &["observer_add"])
}

/// The body of an [`observe_node`] of the kind `KIND` (an `ACKEE_OBSERVE_*` constant).
///
/// # Safety
/// As for [`ContextFn`].
unsafe fn observe_with<const KIND: u32>(
    host: *mut c_void,
    me: Entity,
    args: &[PropertyValue],
) -> Answer {
    let component = text(&args[1]);
    let function = text(&args[2]);
    let subject = text(&args[3]);
    // SAFETY: the names are readable for the call.
    let id = unsafe {
        (HOST_API.observer_add)(
            host,
            target(me, &args[0]),
            component.as_ptr().cast(),
            component.len(),
            function.as_ptr().cast(),
            function.len(),
            KIND,
            subject.as_ptr().cast(),
            subject.len(),
        )
    };
    Ok(Some(PropertyValue::U32(id)))
}

/// ABI 1.48 (Phase 67): the agents of crowds that walk. Places are relative to the crowd's
/// entity; their y is ignored on the way in and 0 on the way out.
fn crowd_agents() -> Vec<Native> {
    vec![
        context(
            "crowd_agent_count",
            PURE,
            &[entity()],
            Some(TypeDesc::I32),
            |host, me, args| {
                // SAFETY: context function contract.
                let count = unsafe { (HOST_API.crowd_agent_count)(host, target(me, &args[0])) };
                Ok(Some(PropertyValue::I32(count as i32)))
            },
        )
        .at("Gameplay|Crowds", &["crowd_agent_count"]),
        context(
            "crowd_arrived_count",
            PURE,
            &[entity()],
            Some(TypeDesc::I32),
            |host, me, args| {
                // SAFETY: context function contract.
                let count = unsafe { (HOST_API.crowd_arrived_count)(host, target(me, &args[0])) };
                Ok(Some(PropertyValue::I32(count as i32)))
            },
        )
        .at("Gameplay|Crowds", &["crowd_arrived_count"]),
        context(
            "add_crowd_agent",
            IMPURE,
            &[
                entity(),
                ("position", TypeDesc::Vec3),
                ("goal", TypeDesc::Vec3),
            ],
            Some(TypeDesc::I32),
            |host, me, args| {
                let (position, goal) = (v3(&args[1]), v3(&args[2]));
                // SAFETY: both places are readable for the call.
                let agent = unsafe {
                    (HOST_API.crowd_agent_add)(host, target(me, &args[0]), &position, &goal)
                };
                Ok(Some(PropertyValue::I32(
                    if agent == ackee_script_api::ACKEE_NO_CROWD_AGENT {
                        -1
                    } else {
                        agent as i32
                    },
                )))
            },
        )
        .at("Gameplay|Crowds", &["crowd_agent_add"]),
        context(
            "remove_crowd_agent",
            IMPURE,
            &[entity(), ("agent", TypeDesc::U32)],
            Some(TypeDesc::Bool),
            |host, me, args| {
                // SAFETY: context function contract.
                let removed = unsafe {
                    (HOST_API.crowd_agent_remove)(host, target(me, &args[0]), unsigned(&args[1]))
                };
                Ok(Some(PropertyValue::Bool(removed)))
            },
        )
        .at("Gameplay|Crowds", &["crowd_agent_remove"]),
        context(
            "set_crowd_agent_goal",
            IMPURE,
            &[entity(), ("agent", TypeDesc::U32), ("goal", TypeDesc::Vec3)],
            Some(TypeDesc::Bool),
            |host, me, args| {
                let goal = v3(&args[2]);
                // SAFETY: the goal is readable for the call.
                let set = unsafe {
                    (HOST_API.crowd_agent_set_goal)(
                        host,
                        target(me, &args[0]),
                        unsigned(&args[1]),
                        &goal,
                    )
                };
                Ok(Some(PropertyValue::Bool(set)))
            },
        )
        .at("Gameplay|Crowds", &["crowd_agent_set_goal"]),
        context(
            "crowd_agent",
            PURE,
            &[entity(), ("agent", TypeDesc::U32)],
            Some(crate::natives::outputs_struct(
                "crowd_agent",
                &[
                    ("found", TypeDesc::Bool),
                    ("position", TypeDesc::Vec3),
                    ("velocity", TypeDesc::Vec3),
                    ("goal", TypeDesc::Vec3),
                    ("arrived", TypeDesc::Bool),
                    ("band", TypeDesc::I32),
                ],
            )),
            |host, me, args| {
                let mut out = ackee_script_api::AckeeCrowdAgent::default();
                // SAFETY: `out` is writable.
                let found = unsafe {
                    (HOST_API.crowd_agent)(host, target(me, &args[0]), unsigned(&args[1]), &mut out)
                };
                let place = |v: AckeeVec3| PropertyValue::Vec3([v.x, v.y, v.z]);
                Ok(Some(results(vec![
                    ("found", PropertyValue::Bool(found)),
                    ("position", place(out.position)),
                    ("velocity", place(out.velocity)),
                    ("goal", place(out.goal)),
                    ("arrived", PropertyValue::Bool(out.arrived != 0)),
                    ("band", PropertyValue::I32(out.band as i32)),
                ])))
            },
        )
        .at("Gameplay|Crowds", &["crowd_agent"]),
    ]
}

/// A crowd member from a node's six member inputs.
fn crowd_member(args: &[PropertyValue]) -> ackee_script_api::AckeeVatMember {
    ackee_script_api::AckeeVatMember {
        position: v3(&args[0]),
        yaw: float(&args[1]),
        scale: float(&args[2]),
        clip: unsigned(&args[3]),
        time: float(&args[4]),
        speed: float(&args[5]),
    }
}

/// ABI 1.44 (Phase 63): crowds drawn from vertex animation textures and the game's post
/// effects.
fn render_extras() -> Vec<Native> {
    let member_inputs = [
        ("position", TypeDesc::Vec3),
        ("yaw", TypeDesc::F32),
        ("scale", TypeDesc::F32),
        ("clip", TypeDesc::U32),
        ("time", TypeDesc::F32),
        ("speed", TypeDesc::F32),
    ];
    let mut set_inputs = vec![entity(), ("member", TypeDesc::U32)];
    set_inputs.extend(member_inputs.clone());
    let mut add_inputs = vec![entity()];
    add_inputs.extend(member_inputs);
    vec![
        context(
            "crowd_member_count",
            PURE,
            &[entity()],
            Some(TypeDesc::I32),
            |host, me, args| {
                // SAFETY: context function contract.
                let count = unsafe { (HOST_API.vat_member_count)(host, target(me, &args[0])) };
                Ok(Some(PropertyValue::I32(count as i32)))
            },
        )
        .at("Rendering|Crowds", &["vat_member_count"]),
        context(
            "crowd_member",
            PURE,
            &[entity(), ("member", TypeDesc::U32)],
            Some(crate::natives::outputs_struct(
                "crowd_member",
                &[
                    ("found", TypeDesc::Bool),
                    ("position", TypeDesc::Vec3),
                    ("yaw", TypeDesc::F32),
                    ("scale", TypeDesc::F32),
                    ("clip", TypeDesc::I32),
                    ("time", TypeDesc::F32),
                    ("speed", TypeDesc::F32),
                ],
            )),
            |host, me, args| {
                let mut out = ackee_script_api::AckeeVatMember::default();
                // SAFETY: `out` is writable.
                let found = unsafe {
                    (HOST_API.vat_member)(host, target(me, &args[0]), unsigned(&args[1]), &mut out)
                };
                Ok(Some(results(vec![
                    ("found", PropertyValue::Bool(found)),
                    (
                        "position",
                        PropertyValue::Vec3([out.position.x, out.position.y, out.position.z]),
                    ),
                    ("yaw", PropertyValue::F32(out.yaw)),
                    ("scale", PropertyValue::F32(out.scale)),
                    ("clip", PropertyValue::I32(out.clip as i32)),
                    ("time", PropertyValue::F32(out.time)),
                    ("speed", PropertyValue::F32(out.speed)),
                ])))
            },
        )
        .at("Rendering|Crowds", &["vat_member"]),
        context(
            "set_crowd_member",
            IMPURE,
            &set_inputs,
            Some(TypeDesc::Bool),
            |host, me, args| {
                let member = crowd_member(&args[2..]);
                // SAFETY: `member` is readable for the call.
                let set = unsafe {
                    (HOST_API.vat_set_member)(
                        host,
                        target(me, &args[0]),
                        unsigned(&args[1]),
                        &member,
                    )
                };
                Ok(Some(PropertyValue::Bool(set)))
            },
        )
        .at("Rendering|Crowds", &["vat_set_member"]),
        context(
            "add_crowd_member",
            IMPURE,
            &add_inputs,
            Some(TypeDesc::I32),
            |host, me, args| {
                let member = crowd_member(&args[1..]);
                // SAFETY: `member` is readable for the call.
                let index =
                    unsafe { (HOST_API.vat_add_member)(host, target(me, &args[0]), &member) };
                Ok(Some(PropertyValue::I32(
                    if index == ackee_script_api::ACKEE_NO_MEMBER {
                        -1
                    } else {
                        index as i32
                    },
                )))
            },
        )
        .at("Rendering|Crowds", &["vat_add_member"]),
        context(
            "play_crowd_clip",
            IMPURE,
            &[
                entity(),
                ("member", TypeDesc::U32),
                ("clip", TypeDesc::String),
                ("time", TypeDesc::F32),
                ("speed", TypeDesc::F32),
            ],
            Some(TypeDesc::Bool),
            |host, me, args| {
                let clip = text(&args[2]);
                // SAFETY: the clip's name is readable for the call.
                let played = unsafe {
                    (HOST_API.vat_play)(
                        host,
                        target(me, &args[0]),
                        unsigned(&args[1]),
                        clip.as_ptr().cast(),
                        clip.len(),
                        float(&args[3]),
                        float(&args[4]),
                    )
                };
                Ok(Some(PropertyValue::Bool(played)))
            },
        )
        .at("Rendering|Crowds", &["vat_play"]),
        context(
            "set_post_effect_parameter",
            IMPURE,
            &[
                ("effect", TypeDesc::String),
                ("parameter", TypeDesc::String),
                ("value", TypeDesc::Vec4),
            ],
            Some(TypeDesc::Bool),
            |host, _, args| {
                let (effect, parameter) = (text(&args[0]), text(&args[1]));
                let [x, y, z, w] = vec(&args[2]);
                // SAFETY: the names are readable for the call.
                let set = unsafe {
                    (HOST_API.post_effect_set)(
                        host,
                        effect.as_ptr().cast(),
                        effect.len(),
                        parameter.as_ptr().cast(),
                        parameter.len(),
                        x,
                        y,
                        z,
                        w,
                    )
                };
                Ok(Some(PropertyValue::Bool(set)))
            },
        )
        .at("Rendering|Post Effects", &["post_effect_set"]),
        context(
            "post_effect_parameter",
            PURE,
            &[
                ("effect", TypeDesc::String),
                ("parameter", TypeDesc::String),
            ],
            Some(crate::natives::outputs_struct(
                "post_effect_parameter",
                &[("found", TypeDesc::Bool), ("value", TypeDesc::Vec4)],
            )),
            |host, _, args| {
                let (effect, parameter) = (text(&args[0]), text(&args[1]));
                let mut value = [0.0f32; 4];
                // SAFETY: the names are readable and the four floats writable.
                let found = unsafe {
                    (HOST_API.post_effect_get)(
                        host,
                        effect.as_ptr().cast(),
                        effect.len(),
                        parameter.as_ptr().cast(),
                        parameter.len(),
                        value.as_mut_ptr(),
                    )
                };
                Ok(Some(results(vec![
                    ("found", PropertyValue::Bool(found)),
                    ("value", PropertyValue::Vec4(value)),
                ])))
            },
        )
        .at("Rendering|Post Effects", &["post_effect_get"]),
        context(
            "enable_post_effect",
            IMPURE,
            &[("effect", TypeDesc::String), ("enabled", TypeDesc::Bool)],
            Some(TypeDesc::Bool),
            |host, _, args| {
                let effect = text(&args[0]);
                // SAFETY: the name is readable for the call.
                let done = unsafe {
                    (HOST_API.post_effect_enable)(
                        host,
                        effect.as_ptr().cast(),
                        effect.len(),
                        boolean(&args[1]),
                    )
                };
                Ok(Some(PropertyValue::Bool(done)))
            },
        )
        .at("Rendering|Post Effects", &["post_effect_enable"]),
    ]
}

/// ABI 1.43 (Phase 62): blows, how broken a destructible is, and soft bodies.
fn destruction() -> Vec<Native> {
    vec![
        context(
            "destruction_damage_at",
            IMPURE,
            &[
                ("point", TypeDesc::Vec3),
                ("radius", TypeDesc::F32),
                ("amount", TypeDesc::F32),
            ],
            Some(TypeDesc::I32),
            |host, _, args| {
                // SAFETY: context function contract.
                let broke = unsafe {
                    (HOST_API.destruction_damage_at)(
                        host,
                        v3(&args[0]),
                        float(&args[1]),
                        float(&args[2]),
                    )
                };
                Ok(Some(PropertyValue::I32(broke as i32)))
            },
        )
        .at("Physics|Destruction", &["destruction_damage_at"]),
        context(
            "destructible_damage",
            IMPURE,
            &[
                entity(),
                ("point", TypeDesc::Vec3),
                ("radius", TypeDesc::F32),
                ("amount", TypeDesc::F32),
            ],
            Some(TypeDesc::I32),
            |host, me, args| {
                // SAFETY: context function contract.
                let broke = unsafe {
                    (HOST_API.destructible_damage)(
                        host,
                        target(me, &args[0]),
                        v3(&args[1]),
                        float(&args[2]),
                        float(&args[3]),
                    )
                };
                Ok(Some(PropertyValue::I32(broke as i32)))
            },
        )
        .at("Physics|Destruction", &["destructible_damage"]),
        context(
            "destructible_shatter",
            IMPURE,
            &[entity()],
            Some(TypeDesc::I32),
            |host, me, args| {
                // SAFETY: context function contract.
                let broke = unsafe { (HOST_API.destructible_shatter)(host, target(me, &args[0])) };
                Ok(Some(PropertyValue::I32(broke as i32)))
            },
        )
        .at("Physics|Destruction", &["destructible_shatter"]),
        context(
            "destructible_state",
            PURE,
            &[entity()],
            Some(crate::natives::outputs_struct(
                "destructible_state",
                &[
                    ("found", TypeDesc::Bool),
                    ("pieces", TypeDesc::I32),
                    ("pieces_off", TypeDesc::I32),
                    ("connections", TypeDesc::I32),
                    ("broken", TypeDesc::I32),
                ],
            )),
            |host, me, args| {
                let mut out = ackee_script_api::AckeeDestructibleState::default();
                // SAFETY: `out` is writable.
                let found =
                    unsafe { (HOST_API.destructible_state)(host, target(me, &args[0]), &mut out) };
                Ok(Some(results(vec![
                    ("found", PropertyValue::Bool(found)),
                    ("pieces", PropertyValue::I32(out.pieces as i32)),
                    ("pieces_off", PropertyValue::I32(out.pieces_off as i32)),
                    ("connections", PropertyValue::I32(out.connections as i32)),
                    ("broken", PropertyValue::I32(out.broken as i32)),
                ])))
            },
        )
        .at("Physics|Destruction", &["destructible_state"]),
        context(
            "destructible_hash",
            PURE,
            &[entity()],
            Some(TypeDesc::I64),
            |host, me, args| {
                // SAFETY: context function contract.
                let hash = unsafe { (HOST_API.destructible_hash)(host, target(me, &args[0])) };
                Ok(Some(PropertyValue::I64(hash as i64)))
            },
        )
        .at("Physics|Destruction", &["destructible_hash"]),
        context(
            "soft_body_impulse",
            IMPURE,
            &[
                entity(),
                ("point", TypeDesc::Vec3),
                ("radius", TypeDesc::F32),
                ("impulse", TypeDesc::Vec3),
            ],
            Some(TypeDesc::Bool),
            |host, me, args| {
                // SAFETY: context function contract.
                let pushed = unsafe {
                    (HOST_API.soft_body_impulse)(
                        host,
                        target(me, &args[0]),
                        v3(&args[1]),
                        float(&args[2]),
                        v3(&args[3]),
                    )
                };
                Ok(Some(PropertyValue::Bool(pushed)))
            },
        )
        .at("Physics|Soft Bodies", &["soft_body_impulse"]),
        context(
            "soft_body_volume",
            PURE,
            &[entity()],
            Some(TypeDesc::F32),
            |host, me, args| {
                // SAFETY: context function contract.
                let ratio = unsafe { (HOST_API.soft_body_volume)(host, target(me, &args[0])) };
                Ok(Some(PropertyValue::F32(ratio)))
            },
        )
        .at("Physics|Soft Bodies", &["soft_body_volume"]),
        context(
            "soft_body_set_compliance",
            IMPURE,
            &[entity(), ("edge", TypeDesc::F32), ("volume", TypeDesc::F32)],
            Some(TypeDesc::Bool),
            |host, me, args| {
                // SAFETY: context function contract.
                let set = unsafe {
                    (HOST_API.soft_body_set_compliance)(
                        host,
                        target(me, &args[0]),
                        float(&args[1]),
                        float(&args[2]),
                    )
                };
                Ok(Some(PropertyValue::Bool(set)))
            },
        )
        .at("Physics|Soft Bodies", &["soft_body_set_compliance"]),
    ]
}

/// An array pin's items as `i32`s.
fn ints(value: &PropertyValue) -> Vec<i32> {
    match value {
        PropertyValue::Array(items) => items.iter().map(int).collect(),
        _ => Vec::new(),
    }
}

/// An array pin's items as `f32`s.
fn floats(value: &PropertyValue) -> Vec<f32> {
    match value {
        PropertyValue::Array(items) => items.iter().map(float).collect(),
        _ => Vec::new(),
    }
}

/// An equaliser node's inputs after its first (the bus or the sound): the band, the
/// frequency, the gain, the Q and the seconds.
fn eq_inputs(first: (&'static str, TypeDesc)) -> Vec<(&'static str, TypeDesc)> {
    vec![
        first,
        ("band", TypeDesc::I32),
        ("frequency", TypeDesc::F32),
        ("gain_db", TypeDesc::F32),
        ("q", TypeDesc::F32),
        ("seconds", TypeDesc::F32),
    ]
}

/// ABI 1.49: what the phases since 1.44 left for a call -- host migration, the store's reason,
/// deleting a save, the sky's image and night, the equalisers, the lens drops, an action's
/// bindings, widgets for a screen reader, a world canvas's depth test, crowds' bands,
/// impostors and an entity's particles.
fn follow_ups() -> Vec<Native> {
    let context_action = || [("context", TypeDesc::String), ("action", TypeDesc::String)];
    let int_array = || TypeDesc::Array(Box::new(TypeDesc::I32));
    let float_array = || TypeDesc::Array(Box::new(TypeDesc::F32));
    let mut set_bindings = context_action().to_vec();
    set_bindings.extend([
        ("kinds", int_array()),
        ("codes", int_array()),
        ("directions", int_array()),
        ("thresholds", float_array()),
    ]);
    vec![
        context(
            "set_host_migration",
            IMPURE,
            &[("on", TypeDesc::Bool)],
            Some(TypeDesc::Bool),
            |host, _, args| {
                // SAFETY: context function contract.
                let took = unsafe { (HOST_API.net_set_host_migration)(host, boolean(&args[0])) };
                Ok(Some(PropertyValue::Bool(took)))
            },
        )
        .at("Networking", &["net_set_host_migration"]),
        context(
            "host_migration",
            PURE,
            &[],
            Some(TypeDesc::Bool),
            |host, _, _| {
                // SAFETY: context function contract.
                let on = unsafe { (HOST_API.net_host_migration)(host) };
                Ok(Some(PropertyValue::Bool(on)))
            },
        )
        .at("Networking", &["net_host_migration"]),
        context(
            "platform_services_reason",
            PURE,
            &[],
            Some(TypeDesc::String),
            |host, _, _| {
                let reason = read_text(|out, capacity| {
                    // SAFETY: `out` has room for `capacity` bytes.
                    unsafe { (HOST_API.platform_services_reason)(host, out, capacity) }
                });
                Ok(Some(PropertyValue::String(reason)))
            },
        )
        .at("Game|Platform", &["platform_services_reason"]),
        context(
            "delete_save",
            IMPURE,
            &[("slot", TypeDesc::String)],
            Some(TypeDesc::Bool),
            |host, _, args| {
                // SAFETY: context function contract.
                let deleted = unsafe { by_name(host, text(&args[0]), HOST_API.save_delete) };
                Ok(Some(PropertyValue::Bool(deleted)))
            },
        )
        .at("Game|Saves", &["save_delete"]),
        context(
            "sky_image_weight",
            IMPURE,
            &[("weight", TypeDesc::F32)],
            None,
            |host, _, args| {
                // SAFETY: context function contract.
                unsafe { (HOST_API.sky_image_weight)(host, float(&args[0])) };
                Ok(None)
            },
        )
        .at("Rendering|Sky", &["sky_image_weight"]),
        context(
            "sky_night",
            IMPURE,
            &[("milky_way", TypeDesc::F32), ("moon_phase", TypeDesc::Bool)],
            None,
            |host, _, args| {
                // SAFETY: context function contract.
                unsafe { (HOST_API.sky_night_set)(host, float(&args[0]), boolean(&args[1])) };
                Ok(None)
            },
        )
        .at("Rendering|Sky", &["sky_night_set"]),
        context(
            "set_bus_eq",
            IMPURE,
            &eq_inputs(("bus", TypeDesc::I32)),
            None,
            |host, _, args| {
                // SAFETY: context function contract.
                let status = unsafe {
                    (HOST_API.audio_bus_eq_set)(
                        host,
                        unsigned(&args[0]),
                        unsigned(&args[1]),
                        float(&args[2]),
                        float(&args[3]),
                        float(&args[4]),
                        float(&args[5]),
                    )
                };
                done(status, || {
                    "no such bus or band, or a value that is not finite".into()
                })
            },
        )
        .at("Audio|Buses", &["audio_bus_eq_set"]),
        context(
            "set_sound_eq",
            IMPURE,
            &eq_inputs(("sound", TypeDesc::U32)),
            None,
            |host, _, args| {
                // SAFETY: context function contract.
                let status = unsafe {
                    (HOST_API.sound_eq_set)(
                        host,
                        unsigned(&args[0]),
                        unsigned(&args[1]),
                        float(&args[2]),
                        float(&args[3]),
                        float(&args[4]),
                        float(&args[5]),
                    )
                };
                done(status, || {
                    "no such sound or band, or a value that is not finite".into()
                })
            },
        )
        .at("Audio|Loops", &["sound_eq_set"]),
        context(
            "set_lens_drops",
            IMPURE,
            &[("enabled", TypeDesc::Bool)],
            None,
            |host, _, args| {
                // SAFETY: context function contract.
                unsafe { (HOST_API.weather_lens_drops_set)(host, boolean(&args[0])) };
                Ok(None)
            },
        )
        .at("Weather", &["weather_lens_drops_set"]),
        context(
            "lens_drops",
            PURE,
            &[],
            Some(TypeDesc::Bool),
            |host, _, _| {
                // SAFETY: context function contract.
                let on = unsafe { (HOST_API.weather_lens_drops_get)(host) };
                Ok(Some(PropertyValue::Bool(on)))
            },
        )
        .at("Weather", &["weather_lens_drops_get"]),
        context(
            "input_bindings",
            PURE,
            &context_action(),
            Some(crate::natives::outputs_struct(
                "input_bindings",
                &[
                    ("count", TypeDesc::I32),
                    ("kinds", int_array()),
                    ("codes", int_array()),
                    ("directions", int_array()),
                    ("thresholds", float_array()),
                ],
            )),
            |host, _, args| {
                let (context, action) = (text(&args[0]), text(&args[1]));
                let call = |out: *mut AckeeBinding, capacity: u32| {
                    // SAFETY: both names are readable and `out` has room for `capacity`.
                    unsafe {
                        (HOST_API.input_bindings_get)(
                            host,
                            context.as_ptr().cast(),
                            context.len(),
                            action.as_ptr().cast(),
                            action.len(),
                            out,
                            capacity,
                        )
                    }
                };
                let count = call(std::ptr::null_mut(), 0);
                let mut bindings = vec![AckeeBinding::default(); count as usize];
                let written = call(bindings.as_mut_ptr(), count).min(count);
                bindings.truncate(written as usize);
                let column = |f: fn(&AckeeBinding) -> PropertyValue| {
                    PropertyValue::Array(bindings.iter().map(f).collect())
                };
                Ok(Some(results(vec![
                    ("count", PropertyValue::I32(bindings.len() as i32)),
                    ("kinds", column(|b| PropertyValue::I32(b.kind as i32))),
                    ("codes", column(|b| PropertyValue::I32(b.code as i32))),
                    (
                        "directions",
                        column(|b| PropertyValue::I32(b.direction as i32)),
                    ),
                    ("thresholds", column(|b| PropertyValue::F32(b.threshold))),
                ])))
            },
        )
        .at("Input|Contexts", &["input_bindings_get"]),
        context(
            "set_input_bindings",
            IMPURE,
            &set_bindings,
            Some(TypeDesc::Bool),
            |host, _, args| {
                let (context, action) = (text(&args[0]), text(&args[1]));
                let (kinds, codes) = (ints(&args[2]), ints(&args[3]));
                let (directions, thresholds) = (ints(&args[4]), floats(&args[5]));
                let at = |items: &[i32], i: usize| items.get(i).map_or(0, |&v| v.max(0) as u32);
                let bindings: Vec<AckeeBinding> = (0..kinds.len())
                    .map(|i| AckeeBinding {
                        kind: at(&kinds, i),
                        code: at(&codes, i),
                        direction: at(&directions, i),
                        threshold: thresholds.get(i).copied().unwrap_or(0.0),
                    })
                    .collect();
                // SAFETY: both names and the bindings are readable for the call.
                let set = unsafe {
                    (HOST_API.input_bindings_set)(
                        host,
                        context.as_ptr().cast(),
                        context.len(),
                        action.as_ptr().cast(),
                        action.len(),
                        bindings.as_ptr(),
                        bindings.len() as u32,
                    )
                };
                Ok(Some(PropertyValue::Bool(set)))
            },
        )
        .at("Input|Contexts", &["input_bindings_set"]),
        context(
            "ui_accessible",
            IMPURE,
            &[
                ("role", TypeDesc::I32),
                ("label", TypeDesc::String),
                ("focused", TypeDesc::Bool),
            ],
            None,
            |host, _, args| {
                let label = text(&args[1]);
                // SAFETY: the label is readable for the call.
                unsafe {
                    (HOST_API.ui_accessible)(
                        host,
                        unsigned(&args[0]),
                        label.as_ptr().cast(),
                        label.len(),
                        boolean(&args[2]),
                    );
                }
                Ok(None)
            },
        )
        .at("Accessibility|Screen Readers", &["ui_accessible"]),
        context(
            "set_world_canvas_depth_test",
            IMPURE,
            &[entity(), ("depth_test", TypeDesc::Bool)],
            Some(TypeDesc::Bool),
            |host, me, args| {
                // SAFETY: context function contract.
                let set = unsafe {
                    (HOST_API.ui_world_canvas_depth_test)(
                        host,
                        target(me, &args[0]),
                        boolean(&args[1]),
                    )
                };
                Ok(Some(PropertyValue::Bool(set)))
            },
        )
        .at("UI|World", &["ui_world_canvas_depth_test"]),
        context(
            "set_crowd_bands",
            IMPURE,
            &[
                entity(),
                ("near_distance", TypeDesc::F32),
                ("mid_distance", TypeDesc::F32),
                ("cull_distance", TypeDesc::F32),
            ],
            Some(TypeDesc::Bool),
            |host, me, args| {
                let bands = AckeeCrowdBands {
                    near_distance: float(&args[1]),
                    mid_distance: float(&args[2]),
                    cull_distance: float(&args[3]),
                };
                // SAFETY: the bands are readable for the call.
                let set = unsafe { (HOST_API.crowd_bands_set)(host, target(me, &args[0]), &bands) };
                Ok(Some(PropertyValue::Bool(set)))
            },
        )
        .at("Rendering|Crowds", &["crowd_bands_set"]),
        context(
            "crowd_bands",
            PURE,
            &[entity()],
            Some(crate::natives::outputs_struct(
                "crowd_bands",
                &[
                    ("found", TypeDesc::Bool),
                    ("near_distance", TypeDesc::F32),
                    ("mid_distance", TypeDesc::F32),
                    ("cull_distance", TypeDesc::F32),
                ],
            )),
            |host, me, args| {
                let mut out = AckeeCrowdBands::default();
                // SAFETY: `out` is writable.
                let found =
                    unsafe { (HOST_API.crowd_bands_get)(host, target(me, &args[0]), &mut out) };
                Ok(Some(results(vec![
                    ("found", PropertyValue::Bool(found)),
                    ("near_distance", PropertyValue::F32(out.near_distance)),
                    ("mid_distance", PropertyValue::F32(out.mid_distance)),
                    ("cull_distance", PropertyValue::F32(out.cull_distance)),
                ])))
            },
        )
        .at("Rendering|Crowds", &["crowd_bands_get"]),
        context(
            "set_impostor",
            IMPURE,
            &[
                entity(),
                ("distance", TypeDesc::F32),
                ("fade", TypeDesc::F32),
                ("frames", TypeDesc::I32),
                ("resolution", TypeDesc::I32),
                ("hemisphere", TypeDesc::Bool),
                ("shadows", TypeDesc::Bool),
            ],
            Some(TypeDesc::Bool),
            |host, me, args| {
                let impostor = AckeeImpostor {
                    distance: float(&args[1]),
                    fade: float(&args[2]),
                    frames: unsigned(&args[3]),
                    resolution: unsigned(&args[4]),
                    hemisphere: u32::from(boolean(&args[5])),
                    shadows: u32::from(boolean(&args[6])),
                };
                // SAFETY: the impostor is readable for the call.
                let set = unsafe { (HOST_API.impostor_set)(host, target(me, &args[0]), &impostor) };
                Ok(Some(PropertyValue::Bool(set)))
            },
        )
        .at("Rendering|Impostors", &["impostor_set"]),
        context(
            "clear_impostor",
            IMPURE,
            &[entity()],
            Some(TypeDesc::Bool),
            |host, me, args| {
                // SAFETY: context function contract.
                let cleared = unsafe { (HOST_API.impostor_clear)(host, target(me, &args[0])) };
                Ok(Some(PropertyValue::Bool(cleared)))
            },
        )
        .at("Rendering|Impostors", &["impostor_clear"]),
        context(
            "particle_count",
            PURE,
            &[entity()],
            Some(TypeDesc::I32),
            |host, me, args| {
                // SAFETY: context function contract.
                let count = unsafe { (HOST_API.particle_count)(host, target(me, &args[0])) };
                Ok(Some(PropertyValue::I32(count as i32)))
            },
        )
        .at("Particles", &["particle_count"]),
        context(
            "particle_state_hash",
            PURE,
            &[entity()],
            Some(TypeDesc::U64),
            |host, me, args| {
                // SAFETY: context function contract.
                let hash = unsafe { (HOST_API.particle_state_hash)(host, target(me, &args[0])) };
                Ok(Some(PropertyValue::U64(hash)))
            },
        )
        .at("Particles", &["particle_state_hash"]),
    ]
}

/// ABI 1.54 (Phase 100A20): touch and the phone as a platform, through the rows' own modes as
/// ABI 1.51's nodes call (no `unsafe`). On a desktop they answer as a desktop does.
fn mobile() -> Vec<Native> {
    use crate::natives_abi151::{host as host_mode, parallel};
    use ackee_abi_core::OptOut;
    use ackee_script_api::{
        ACKEE_LIFECYCLE_ACTIVE, ACKEE_ORIENTATION_LANDSCAPE_LEFT, ACKEE_PERMISSION_UNAVAILABLE,
        AckeeGesture, AckeeInsets, AckeeTouch, AckeeVec3,
    };
    vec![
        context(
            "touch_count",
            PURE,
            &[],
            Some(TypeDesc::I32),
            |host, _, _| {
                let count = parallel(host, 0, crate::api_mobile::touch_count);
                Ok(Some(PropertyValue::I32(count as i32)))
            },
        )
        .at("Input|Touch", &["touch_count"]),
        context(
            "touch",
            PURE,
            &[("index", TypeDesc::I32)],
            Some(crate::natives::outputs_struct(
                "touch",
                &[
                    ("found", TypeDesc::Bool),
                    ("id", TypeDesc::I64),
                    ("position", TypeDesc::Vec2),
                    ("start", TypeDesc::Vec2),
                    ("pressure", TypeDesc::F32),
                ],
            )),
            |host, _, args| {
                let index = unsigned(&args[0]);
                let mut touch = AckeeTouch {
                    pressure: -1.0,
                    ..Default::default()
                };
                let found = parallel(host, false, |state, world| {
                    crate::api_mobile::touch(state, world, index, OptOut::to(Some(&mut touch)))
                });
                Ok(Some(results(vec![
                    ("found", PropertyValue::Bool(found)),
                    ("id", PropertyValue::I64(touch.id as i64)),
                    ("position", out_v2(touch.position)),
                    ("start", out_v2(touch.start)),
                    ("pressure", PropertyValue::F32(touch.pressure)),
                ])))
            },
        )
        .at("Input|Touch", &["touch"]),
        context(
            "gesture",
            PURE,
            &[("index", TypeDesc::I32)],
            Some(crate::natives::outputs_struct(
                "gesture",
                &[
                    ("found", TypeDesc::Bool),
                    ("kind", TypeDesc::I32),
                    ("position", TypeDesc::Vec2),
                    ("direction", TypeDesc::Vec2),
                    ("value", TypeDesc::F32),
                ],
            )),
            |host, _, args| {
                let index = unsigned(&args[0]);
                let mut gesture = AckeeGesture::default();
                let found = parallel(host, false, |state, world| {
                    crate::api_mobile::gesture_next(
                        state,
                        world,
                        index,
                        OptOut::to(Some(&mut gesture)),
                    )
                });
                Ok(Some(results(vec![
                    ("found", PropertyValue::Bool(found)),
                    (
                        "kind",
                        PropertyValue::I32(if found { gesture.kind as i32 } else { -1 }),
                    ),
                    ("position", out_v2(gesture.position)),
                    ("direction", out_v2(gesture.direction)),
                    ("value", PropertyValue::F32(gesture.value)),
                ])))
            },
        )
        .at("Input|Touch", &["gesture_next"]),
        context(
            "safe_area",
            PURE,
            &[],
            Some(crate::natives::outputs_struct(
                "safe_area",
                &[
                    ("left", TypeDesc::F32),
                    ("top", TypeDesc::F32),
                    ("right", TypeDesc::F32),
                    ("bottom", TypeDesc::F32),
                ],
            )),
            |host, _, _| {
                let mut insets = AckeeInsets::default();
                parallel(host, false, |state, world| {
                    crate::api_mobile::safe_area(state, world, OptOut::to(Some(&mut insets)))
                });
                Ok(Some(results(vec![
                    ("left", PropertyValue::F32(insets.left)),
                    ("top", PropertyValue::F32(insets.top)),
                    ("right", PropertyValue::F32(insets.right)),
                    ("bottom", PropertyValue::F32(insets.bottom)),
                ])))
            },
        )
        .at("Platform|Mobile", &["safe_area"]),
        context(
            "device_orientation",
            PURE,
            &[],
            Some(TypeDesc::I32),
            |host, _, _| {
                let orientation = parallel(
                    host,
                    ACKEE_ORIENTATION_LANDSCAPE_LEFT,
                    crate::api_mobile::orientation,
                );
                Ok(Some(PropertyValue::I32(orientation as i32)))
            },
        )
        .at("Platform|Mobile", &["orientation"]),
        context(
            "set_orientation",
            IMPURE,
            &[("lock", TypeDesc::I32)],
            Some(TypeDesc::Bool),
            |host, _, args| {
                let lock = unsigned(&args[0]);
                let set = host_mode(host, false, |state, world| {
                    crate::api_mobile::set_orientation(state, world, lock)
                });
                Ok(Some(PropertyValue::Bool(set)))
            },
        )
        .at("Platform|Mobile", &["set_orientation"]),
        context(
            "sensor",
            PURE,
            &[("sensor", TypeDesc::I32)],
            Some(crate::natives::outputs_struct(
                "sensor",
                &[("found", TypeDesc::Bool), ("value", TypeDesc::Vec3)],
            )),
            |host, _, args| {
                let sensor = unsigned(&args[0]);
                let mut value = AckeeVec3::default();
                let found = parallel(host, false, |state, world| {
                    crate::api_mobile::sensor_read(
                        state,
                        world,
                        sensor,
                        OptOut::to(Some(&mut value)),
                    )
                });
                Ok(Some(results(vec![
                    ("found", PropertyValue::Bool(found)),
                    ("value", out_v3(value)),
                ])))
            },
        )
        .at("Platform|Mobile", &["sensor_read"]),
        context(
            "haptic",
            IMPURE,
            &[("kind", TypeDesc::I32), ("intensity", TypeDesc::F32)],
            Some(TypeDesc::Bool),
            |host, _, args| {
                let (kind, intensity) = (unsigned(&args[0]), number(&args[1]) as f32);
                let played = host_mode(host, false, |state, world| {
                    crate::api_mobile::haptic_play(state, world, kind, intensity)
                });
                Ok(Some(PropertyValue::Bool(played)))
            },
        )
        .at("Platform|Mobile", &["haptic_play"]),
        context(
            "request_permission",
            IMPURE,
            &[("permission", TypeDesc::I32)],
            Some(TypeDesc::I32),
            |host, _, args| {
                let permission = unsigned(&args[0]);
                let state = host_mode(host, ACKEE_PERMISSION_UNAVAILABLE, |state, world| {
                    crate::api_mobile::permission_request(state, world, permission)
                });
                Ok(Some(PropertyValue::I32(state as i32)))
            },
        )
        .at("Platform|Mobile", &["permission_request"]),
        context(
            "permission_state",
            PURE,
            &[("permission", TypeDesc::I32)],
            Some(TypeDesc::I32),
            |host, _, args| {
                let permission = unsigned(&args[0]);
                let state = parallel(host, ACKEE_PERMISSION_UNAVAILABLE, |state, world| {
                    crate::api_mobile::permission_state(state, world, permission)
                });
                Ok(Some(PropertyValue::I32(state as i32)))
            },
        )
        .at("Platform|Mobile", &["permission_state"]),
        context(
            "app_lifecycle",
            PURE,
            &[],
            Some(TypeDesc::I32),
            |host, _, _| {
                let lifecycle = parallel(
                    host,
                    ACKEE_LIFECYCLE_ACTIVE,
                    crate::api_mobile::app_lifecycle_state,
                );
                Ok(Some(PropertyValue::I32(lifecycle as i32)))
            },
        )
        .at("Platform|Mobile", &["app_lifecycle_state"]),
        context(
            "request_products",
            IMPURE,
            &[("ids", TypeDesc::String)],
            Some(TypeDesc::Bool),
            |host, _, args| {
                let ids = text(&args[0]);
                let asked = host_mode(host, false, |state, world| {
                    crate::api_purchases::purchase_products(state, world, ids)
                });
                Ok(Some(PropertyValue::Bool(asked)))
            },
        )
        .at("Platform|Purchases", &["purchase_products"]),
        context(
            "buy_product",
            IMPURE,
            &[("product", TypeDesc::String)],
            Some(TypeDesc::Bool),
            |host, _, args| {
                let product = text(&args[0]);
                let asked = host_mode(host, false, |state, world| {
                    crate::api_purchases::purchase_buy(state, world, product)
                });
                Ok(Some(PropertyValue::Bool(asked)))
            },
        )
        .at("Platform|Purchases", &["purchase_buy"]),
        context(
            "restore_purchases",
            IMPURE,
            &[],
            Some(TypeDesc::Bool),
            |host, _, _| {
                let asked = host_mode(host, false, crate::api_purchases::purchase_restore);
                Ok(Some(PropertyValue::Bool(asked)))
            },
        )
        .at("Platform|Purchases", &["purchase_restore"]),
        context(
            "finish_purchase",
            IMPURE,
            &[("transaction", TypeDesc::String)],
            Some(TypeDesc::Bool),
            |host, _, args| {
                let transaction = text(&args[0]);
                let asked = host_mode(host, false, |state, world| {
                    crate::api_purchases::purchase_finish(state, world, transaction)
                });
                Ok(Some(PropertyValue::Bool(asked)))
            },
        )
        .at("Platform|Purchases", &["purchase_finish"]),
        // What the store said next (`ACKEE_PURCHASE_*`), or -1 for nothing.
        context(
            "next_purchase_event",
            IMPURE,
            &[],
            Some(TypeDesc::I32),
            |host, _, _| {
                let kind = host_mode(host, None, |_, world| crate::api_purchases::next(world));
                let kind = kind.map_or(-1, |event| event.kind as i32);
                Ok(Some(PropertyValue::I32(kind)))
            },
        )
        .at("Platform|Purchases", &["purchase_next"]),
        context(
            "purchase_text",
            PURE,
            &[("field", TypeDesc::I32)],
            Some(TypeDesc::String),
            |host, _, args| {
                let field = unsigned(&args[0]);
                let text = parallel(host, String::new(), |_, world| {
                    crate::api_purchases::text(world, field).to_owned()
                });
                Ok(Some(PropertyValue::String(text)))
            },
        )
        .at("Platform|Purchases", &["purchase_text"]),
    ]
}

// ----- A scope's lens (ABI 1.55, ADR 0154) ---------------------------------------------------

fn scope_view() -> Vec<Native> {
    use crate::natives_abi151::host as host_mode;
    use ackee_render::ScopeView;
    vec![
        context(
            "set_scope_view",
            IMPURE,
            &[
                ("fov_degrees", TypeDesc::F32),
                ("center", TypeDesc::Vec2),
                ("radius", TypeDesc::F32),
                ("feather", TypeDesc::F32),
            ],
            Some(TypeDesc::Bool),
            |host, _, args| {
                let [x, y, _, _] = vec(&args[1]);
                let view = ScopeView {
                    fov_degrees: float(&args[0]),
                    center: ackee_core::math::Vec2::new(x, y),
                    radius: float(&args[2]),
                    feather: float(&args[3]),
                };
                let shown = host_mode(host, false, |_, world| {
                    crate::api_scope::set_scope_view(world, Some(view))
                });
                Ok(Some(PropertyValue::Bool(shown)))
            },
        )
        .at("Rendering|Camera", &["scope_view_set"]),
        context(
            "clear_scope_view",
            IMPURE,
            &[],
            Some(TypeDesc::Bool),
            |host, _, _| {
                let off = host_mode(host, false, |_, world| {
                    crate::api_scope::set_scope_view(world, None)
                });
                Ok(Some(PropertyValue::Bool(off)))
            },
        )
        .at("Rendering|Camera", &["scope_view_set"]),
    ]
}

// ----- Painted trees that fall (ABI 1.57, ADR 0156) --------------------------------------------

fn terrain_trees() -> Vec<Native> {
    use crate::api_terrain_trees::{TerrainTree, fell_trees, tree_at, trees_felled};
    use crate::natives_abi151::{host as host_mode, parallel as parallel_mode};
    const TREE: [(&str, TypeDesc); 5] = [
        ("found", TypeDesc::Bool),
        ("layer", TypeDesc::I32),
        ("position", TypeDesc::Vec3),
        ("scale", TypeDesc::F32),
        ("direction", TypeDesc::Vec3),
    ];
    fn outputs(tree: Option<TerrainTree>) -> PropertyValue {
        let raw = tree.map(|tree| crate::api_terrain_trees::to_abi(&tree));
        let found = raw.is_some();
        let raw = raw.unwrap_or_default();
        results(vec![
            ("found", PropertyValue::Bool(found)),
            (
                "layer",
                PropertyValue::I32(if found { raw.layer as i32 } else { -1 }),
            ),
            ("position", out_v3(raw.position)),
            ("scale", PropertyValue::F32(raw.scale)),
            ("direction", out_v3(raw.direction)),
        ])
    }
    fn point(value: &PropertyValue) -> ackee_core::math::Vec3 {
        let [x, y, z, _] = vec(value);
        ackee_core::math::Vec3::new(x, y, z)
    }
    vec![
        context(
            "terrain_tree_at",
            PURE,
            &[("point", TypeDesc::Vec3), ("radius", TypeDesc::F32)],
            Some(crate::natives::outputs_struct("terrain_tree_at", &TREE)),
            |host, _, args| {
                let tree = parallel_mode(host, None, |_, world| {
                    tree_at(world, point(&args[0]), float(&args[1]))
                });
                Ok(Some(outputs(tree)))
            },
        )
        .at("Terrain", &["terrain_tree_at"]),
        context(
            "terrain_fell_trees",
            IMPURE,
            &[
                ("center", TypeDesc::Vec3),
                ("radius", TypeDesc::F32),
                ("direction", TypeDesc::Vec3),
                ("strength", TypeDesc::F32),
            ],
            Some(TypeDesc::I32),
            |host, _, args| {
                let felled = host_mode(host, 0, |_, world| {
                    fell_trees(
                        world,
                        point(&args[0]),
                        float(&args[1]),
                        point(&args[2]),
                        float(&args[3]),
                    )
                });
                Ok(Some(PropertyValue::I32(felled as i32)))
            },
        )
        .at("Terrain", &["terrain_fell_trees"]),
        context(
            "terrain_tree_felled",
            PURE,
            &[("index", TypeDesc::I32)],
            Some(crate::natives::outputs_struct("terrain_tree_felled", &TREE)),
            |host, _, args| {
                let tree = parallel_mode(host, None, |_, world| {
                    let index = usize::try_from(int(&args[0])).ok()?;
                    trees_felled(world).get(index).copied()
                });
                Ok(Some(outputs(tree)))
            },
        )
        .at("Terrain", &["terrain_tree_felled"]),
    ]
}

// ----- Joining, hosting and leaving (ABI 1.57, ADR 0158) ----------------------------------------

fn joining() -> Vec<Native> {
    use crate::api_joining;
    use crate::natives_abi151::{host as host_mode, read_text};
    vec![
        context(
            "net_connect",
            IMPURE,
            &[("address", TypeDesc::String), ("token", TypeDesc::String)],
            Some(TypeDesc::Bool),
            |host, _, args| {
                let (address, token) = (text(&args[0]), text(&args[1]));
                let started = host_mode(host, false, |state, world| {
                    api_joining::net_connect(state, world, address, Some(token))
                });
                Ok(Some(PropertyValue::Bool(started)))
            },
        )
        .at("Networking", &["net_connect"]),
        context(
            "net_disconnect",
            IMPURE,
            &[],
            Some(TypeDesc::Bool),
            |host, _, _| {
                let leaves = host_mode(host, false, api_joining::net_disconnect);
                Ok(Some(PropertyValue::Bool(leaves)))
            },
        )
        .at("Networking", &["net_disconnect"]),
        context(
            "net_listen",
            IMPURE,
            &[("port", TypeDesc::I32), ("open", TypeDesc::Bool)],
            Some(TypeDesc::Bool),
            |host, _, args| {
                let (port, open) = (unsigned(&args[0]), boolean(&args[1]));
                let started = host_mode(host, false, |state, world| {
                    api_joining::net_listen(state, world, port, open)
                });
                Ok(Some(PropertyValue::Bool(started)))
            },
        )
        .at("Networking", &["net_listen"]),
        context("net_state", PURE, &[], Some(TypeDesc::I32), |host, _, _| {
            let state = host_mode(host, 0, api_joining::net_state);
            Ok(Some(PropertyValue::I32(state as i32)))
        })
        .at("Networking", &["net_state"]),
        context(
            "net_token_issue",
            IMPURE,
            &[("subject", TypeDesc::I32), ("seconds", TypeDesc::I32)],
            Some(TypeDesc::String),
            |host, _, args| {
                let (subject, seconds) = (unsigned(&args[0]), unsigned(&args[1]));
                let token = read_text(|out| {
                    host_mode(host, 0, |state, world| {
                        api_joining::net_token_issue(state, world, u64::from(subject), seconds, out)
                    })
                });
                Ok(Some(PropertyValue::String(token)))
            },
        )
        .at("Networking", &["net_token_issue"]),
    ]
}

// ----- A thermal imager's picture (ABI 1.57, ADR 0159) ------------------------------------------

fn thermal_view() -> Vec<Native> {
    use crate::natives_abi151::host as host_mode;
    use ackee_render::ThermalView;
    vec![
        context(
            "set_thermal_view",
            IMPURE,
            &[
                ("white_hot", TypeDesc::Bool),
                ("gain", TypeDesc::F32),
                ("noise", TypeDesc::F32),
                ("resolution", TypeDesc::F32),
            ],
            Some(TypeDesc::Bool),
            |host, _, args| {
                let view = ThermalView {
                    white_hot: boolean(&args[0]),
                    gain: float(&args[1]),
                    noise: float(&args[2]),
                    resolution: float(&args[3]),
                };
                let shown = host_mode(host, false, |_, world| {
                    crate::api_thermal::set_thermal_view(world, Some(view))
                });
                Ok(Some(PropertyValue::Bool(shown)))
            },
        )
        .at("Rendering|Camera", &["thermal_view_set"]),
        context(
            "clear_thermal_view",
            IMPURE,
            &[],
            Some(TypeDesc::Bool),
            |host, _, _| {
                let off = host_mode(host, false, |_, world| {
                    crate::api_thermal::set_thermal_view(world, None)
                });
                Ok(Some(PropertyValue::Bool(off)))
            },
        )
        .at("Rendering|Camera", &["thermal_view_set"]),
    ]
}

// ----- Triangles in the UI (ABI 1.58, ADR 0160) -------------------------------------------------

fn ui_triangles() -> Vec<Native> {
    use crate::natives_abi151::host as host_mode;
    vec![
        context(
            "ui_triangles",
            IMPURE,
            &[
                ("points", TypeDesc::Array(Box::new(TypeDesc::Vec2))),
                ("colors", TypeDesc::Array(Box::new(TypeDesc::Color))),
            ],
            None,
            |host, _, args| {
                fn list<T>(value: &PropertyValue, each: fn(&PropertyValue) -> T) -> Vec<T> {
                    match value {
                        PropertyValue::Array(items) => items.iter().map(each).collect(),
                        _ => Vec::new(),
                    }
                }
                let (points, colors) = (list(&args[0], v2), list(&args[1], color));
                host_mode(host, (), |state, world| {
                    crate::api_ui::ui_triangles(state, world, (&points, &colors))
                });
                Ok(None)
            },
        )
        .at("UI|Draw", &["ui_triangles"]),
    ]
}

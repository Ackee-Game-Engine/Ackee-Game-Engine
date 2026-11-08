//! ABI 1.44 (Phase 63): crowds drawn from vertex animation textures and the game's post
//! effects, answered by the engine through [`RenderExtrasApi`].

use crate::api::HostState;
use ackee_abi_core::OptOut;

use ackee_ecs::World;
use ackee_script_api::*;

use crate::{CrowdMember, RenderExtrasApi, ScriptHost, from_abi_entity};

fn with_extras<T>(
    state: &mut HostState,
    world: &mut World,
    default: T,
    f: impl FnOnce(&dyn RenderExtrasApi, &mut World) -> T,
) -> T {
    match state.script_host().and_then(ScriptHost::render_extras_api) {
        Some(api) => f(api, world),
        None => default,
    }
}

fn from_abi(member: &AckeeVatMember) -> CrowdMember {
    CrowdMember {
        position: [member.position.x, member.position.y, member.position.z],
        yaw: member.yaw,
        scale: member.scale,
        clip: member.clip,
        time: member.time,
        speed: member.speed,
    }
}

pub(crate) fn vat_member_count(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
) -> u32 {
    with_extras(state, world, 0, |api, world| {
        api.member_count(world, from_abi_entity(entity))
    })
}

pub(crate) fn vat_member(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    member: u32,
    out: OptOut<'_, AckeeVatMember>,
) -> bool {
    let found = with_extras(state, world, None, |api, world| {
        api.member(world, from_abi_entity(entity), member)
    });
    match found {
        Some(m) => {
            out.set(AckeeVatMember {
                position: AckeeVec3 {
                    x: m.position[0],
                    y: m.position[1],
                    z: m.position[2],
                },
                yaw: m.yaw,
                scale: m.scale,
                clip: m.clip,
                time: m.time,
                speed: m.speed,
            });
            true
        }
        None => false,
    }
}

pub(crate) fn vat_set_member(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    member: u32,
    value: AckeeVatMember,
) -> bool {
    let value = from_abi(&value);
    with_extras(state, world, false, |api, world| {
        api.set_member(world, from_abi_entity(entity), member, value)
    })
}

pub(crate) fn vat_add_member(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    value: AckeeVatMember,
) -> u32 {
    let value = from_abi(&value);
    with_extras(state, world, None, |api, world| {
        api.add_member(world, from_abi_entity(entity), value)
    })
    .unwrap_or(ACKEE_NO_MEMBER)
}

pub(crate) fn vat_play(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    member: u32,
    clip: &str,
    time: f32,
    speed: f32,
) -> bool {
    with_extras(state, world, false, |api, world| {
        api.play(world, from_abi_entity(entity), member, clip, time, speed)
    })
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn post_effect_set(
    state: &mut HostState,
    world: &mut World,
    effect: &str,
    parameter: &str,
    x: f32,
    y: f32,
    z: f32,
    w: f32,
) -> bool {
    with_extras(state, world, false, |api, world| {
        api.post_set(world, effect, parameter, [x, y, z, w])
    })
}

pub(crate) fn post_effect_get(
    state: &mut HostState,
    world: &mut World,
    effect: &str,
    parameter: &str,
    out: OptOut<'_, [f32; 4]>,
) -> bool {
    let value = with_extras(state, world, None, |api, world| {
        api.post_get(world, effect, parameter)
    });
    match value {
        Some(value) => {
            out.set(value);
            true
        }
        None => false,
    }
}

pub(crate) fn post_effect_enable(
    state: &mut HostState,
    world: &mut World,
    effect: &str,
    enabled: bool,
) -> bool {
    with_extras(state, world, false, |api, world| {
        api.post_enable(world, effect, enabled)
    })
}

// ----- ABI 1.49 (Phases 41, 51g and 67c) ---------------------------------------------------------

pub(crate) fn crowd_bands_set(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    bands: AckeeCrowdBands,
) -> bool {
    let bands = &bands;
    let values = [bands.near_distance, bands.mid_distance, bands.cull_distance];
    let ordered = values.iter().all(|v| v.is_finite() && *v >= 0.0)
        && bands.mid_distance >= bands.near_distance;
    if !ordered {
        return false;
    }
    with_extras(state, world, false, |api, world| {
        api.set_crowd_bands(world, from_abi_entity(entity), values)
    })
}

pub(crate) fn crowd_bands_get(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    out: OptOut<'_, AckeeCrowdBands>,
) -> bool {
    let Some([near_distance, mid_distance, cull_distance]) =
        with_extras(state, world, None, |api, world| {
            api.crowd_bands(world, from_abi_entity(entity))
        })
    else {
        return false;
    };
    out.set(AckeeCrowdBands {
        near_distance,
        mid_distance,
        cull_distance,
    });
    true
}

pub(crate) fn impostor_set(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    raw: AckeeImpostor,
) -> bool {
    let raw = &raw;
    let usable = raw.distance.is_finite()
        && raw.distance >= 0.0
        && raw.fade.is_finite()
        && raw.fade >= 0.0
        && raw.frames > 0
        && raw.resolution > 0;
    if !usable {
        return false;
    }
    let desc = ackee_scene::render_extras::ImpostorDesc {
        distance: raw.distance,
        fade: raw.fade,
        frames: raw.frames,
        resolution: raw.resolution,
        hemisphere: raw.hemisphere != 0,
        shadows: raw.shadows != 0,
    };
    with_extras(state, world, false, |api, world| {
        api.set_impostor(world, from_abi_entity(entity), desc)
    })
}

pub(crate) fn impostor_clear(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
) -> bool {
    with_extras(state, world, false, |api, world| {
        api.clear_impostor(world, from_abi_entity(entity))
    })
}

pub(crate) fn particle_count(state: &mut HostState, world: &mut World, entity: AckeeEntity) -> u32 {
    with_extras(state, world, None, |api, world| {
        api.particles(world, from_abi_entity(entity))
    })
    .map_or(0, |(count, _)| count)
}

pub(crate) fn particle_state_hash(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
) -> u64 {
    with_extras(state, world, None, |api, world| {
        api.particles(world, from_abi_entity(entity))
    })
    .map_or(0, |(_, hash)| hash)
}

// ----- ABI 1.51 (Phase 74c): material parameters on one entity --------------------------------

fn status(ok: bool) -> AckeeStatus {
    if ok { ACKEE_OK } else { ACKEE_ERROR }
}

pub(crate) fn material_entity_parameter_set(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    name: &str,
    value: [f32; 4],
) -> AckeeStatus {
    let entity = from_abi_entity(entity);
    status(with_extras(state, world, false, |api, world| {
        api.set_material_parameter(world, entity, name, value)
    }))
}

pub(crate) fn material_entity_parameter_get(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    name: &str,
    value: ackee_abi_core::Out<'_, [f32; 4]>,
) -> AckeeStatus {
    let entity = from_abi_entity(entity);
    match with_extras(state, world, None, |api, world| {
        api.material_parameter(world, entity, name)
    }) {
        Some(found) => {
            value.write(found);
            ACKEE_OK
        }
        None => ACKEE_ERROR,
    }
}

pub(crate) fn material_entity_parameters_clear(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
) -> AckeeStatus {
    let entity = from_abi_entity(entity);
    status(with_extras(state, world, false, |api, world| {
        api.clear_material_parameters(world, entity)
    }))
}

// ----- ABI 1.51 (Phases 76d and 76f): effects' data channels ---------------------------------

pub(crate) fn fx_channel_write(
    state: &mut HostState,
    world: &mut World,
    channel: &str,
    event: AckeeChannelEvent,
) -> bool {
    let (p, n) = (event.position, event.normal);
    if ![p.x, p.y, p.z, n.x, n.y, n.z, event.strength]
        .iter()
        .all(|v| v.is_finite())
    {
        return false;
    }
    let event = crate::ChannelEventValues {
        position: [p.x, p.y, p.z],
        normal: [n.x, n.y, n.z],
        strength: event.strength.clamp(0.0, 1.0),
    };
    with_extras(state, world, false, |api, world| {
        api.fx_channel_write(world, channel, event)
    })
}

pub(crate) fn fx_channel_stats(
    state: &mut HostState,
    world: &mut World,
    channel: &str,
    out: OptOut<'_, [u64; 5]>,
) -> bool {
    match with_extras(state, world, None, |api, world| {
        api.fx_channel_stats(world, channel)
    }) {
        Some(stats) => {
            out.set(stats);
            true
        }
        None => false,
    }
}

// probe_classify: where each updating probe should sit, and whether it counts at all.
//
// A probe that lands inside a wall traces nothing but back faces: everything it could report
// is the inside of the world. A thread per probe reads that probe's rays and decides.
//
//  - More than a quarter of the rays met a back face: the probe is inside geometry. It stops
//    contributing until an update finds otherwise (this is recomputed from the rays every
//    time, so a probe that is uncovered comes back on its own).
//  - Otherwise it steps away from whatever is too close, and drifts back toward its grid
//    position when nothing is. The offset is clamped to under half the spacing, so a probe
//    never leaves its own cell — the weights that read it are trilinear between cells, and
//    they stop meaning anything if it does.
//
// The rays were traced from the offset the probe had at its last update, which is what makes
// this converge over a few updates instead of swinging back and forth.

import package::common::probes::{
    PROBES_PER_CASCADE, PROBE_CASCADES, PROBE_RAYS, PROBE_UPDATE_FRACTION, ProbeFrame, probe_at,
    probe_ray_direction, probe_ray_rotation, probe_state_texel
};

@group(0) @binding(0) var<uniform> probes: ProbeFrame;
@group(0) @binding(1) var rays: texture_2d<f32>;
@group(0) @binding(2) var history: texture_2d<f32>;
@group(0) @binding(3) var state: texture_storage_2d<rgba16float, write>;

// A probe inside geometry sees back faces in this share of its rays.
const PROBE_INSIDE_SHARE: f32 = 0.25;
// How far a probe may move from its grid position, as a share of the spacing.
const PROBE_MAX_OFFSET: f32 = 0.45;
// How much of its offset a probe gives up when nothing is too close.
const PROBE_DRIFT: f32 = 0.05;

@compute @workgroup_size(64)
fn cs_classify(@builtin(global_invocation_id) id: vec3<u32>) {
    let updating = PROBES_PER_CASCADE * PROBE_CASCADES / PROBE_UPDATE_FRACTION;
    if id.x >= updating {
        return;
    }
    let flat = id.x * PROBE_UPDATE_FRACTION + probes.params.x % PROBE_UPDATE_FRACTION;
    let cascade = flat / PROBES_PER_CASCADE;
    let probe = probe_at(flat % PROBES_PER_CASCADE);
    let spacing = probes.cascades[cascade].w;
    let at = vec2<i32>(probe_state_texel(cascade, probe));
    var offset = textureLoad(history, at, 0).xyz;

    let rotation = probe_ray_rotation(probes.params.x);
    var backfaces = 0u;
    // The nearest surface the probe can see, and the nearest one it is behind.
    var closest_front = 1e9;
    var front_direction = vec3<f32>(0.0);
    var closest_back = 1e9;
    var back_direction = vec3<f32>(0.0);
    for (var ray = 0u; ray < PROBE_RAYS; ray++) {
        let sample = textureLoad(rays, vec2<i32>(i32(ray), i32(id.x)), 0);
        let direction = probe_ray_direction(ray, PROBE_RAYS, rotation);
        let distance = abs(sample.a);
        if sample.a < 0.0 {
            backfaces++;
            if distance < closest_back {
                closest_back = distance;
                back_direction = direction;
            }
        } else if distance < closest_front {
            closest_front = distance;
            front_direction = direction;
        }
    }
    // Move first, then judge what the move left: a probe sitting in a floor is inside
    // geometry this update and out in the open at its next one.
    let room = spacing * PROBE_MAX_OFFSET;
    if closest_back < room {
        // A back face this close means the probe is inside that surface. The open side is
        // beyond it, so it goes *through*, the way the ray went.
        offset += back_direction * (closest_back + room * 0.5);
    } else if closest_front < room {
        // A surface this close in front would wall the probe into a corner; back away.
        offset -= front_direction * (room - closest_front);
    } else {
        // Nothing near: give the offset up, so a probe stops carrying an old detour around.
        offset *= 1.0 - PROBE_DRIFT;
    }
    let travelled = length(offset);
    if travelled > room {
        offset *= room / travelled;
    }
    // A probe that still sees the inside of the world from where it stands counts for
    // nothing. This is decided from the rays every update, so a probe that is uncovered --
    // or that has just moved out of a floor -- comes back on its own.
    let inside = f32(backfaces) > f32(PROBE_RAYS) * PROBE_INSIDE_SHARE;
    textureStore(state, at, vec4<f32>(offset, select(1.0, 0.0, inside)));
}

// probe_rays: the light each updating probe can see, a thread per ray.
//
// A ray leaves the probe, marches the voxel clipmap, and writes what it met: the radiance of
// the voxel, or the sky when it left the clipmap without meeting anything. The distance comes
// with it, negative when the ray met the *back* of a surface — which is how a probe inside
// geometry gives itself away.

import package::common::lighting::sh_irradiance;
import package::common::voxel::{VoxelFrame, voxel_trace};
import package::common::probes::{
    PROBES_PER_CASCADE, PROBE_CASCADES, PROBE_COUNTS, PROBE_RAYS, PROBE_UPDATE_FRACTION,
    ProbeFrame, probe_at, probe_position, probe_ray_direction, probe_ray_rotation,
    probe_state_texel
};
import package::common::frame::frame;

@group(1) @binding(0) var<uniform> voxel_frame: VoxelFrame;
@group(1) @binding(1) var voxel_albedo: texture_3d<f32>;
@group(1) @binding(2) var voxel_normal: texture_3d<f32>;
@group(1) @binding(3) var voxel_radiance: texture_3d<f32>;

@group(2) @binding(0) var<uniform> probes: ProbeFrame;
@group(2) @binding(1) var rays: texture_storage_2d<rgba16float, write>;
// Where each probe moved to at its last update, and whether it counts at all.
@group(2) @binding(2) var state: texture_2d<f32>;

@compute @workgroup_size(64)
fn cs_rays(@builtin(global_invocation_id) id: vec3<u32>) {
    let updating = PROBES_PER_CASCADE * PROBE_CASCADES / PROBE_UPDATE_FRACTION;
    if id.x >= PROBE_RAYS || id.y >= updating {
        return;
    }
    // The probes of a frame are every eighth one, so a row of the ray texture is a probe.
    let flat = id.y * PROBE_UPDATE_FRACTION + probes.params.x % PROBE_UPDATE_FRACTION;
    let cascade = flat / PROBES_PER_CASCADE;
    let probe = probe_at(flat % PROBES_PER_CASCADE);
    let spacing = probes.cascades[cascade].w;
    let moved = textureLoad(state, vec2<i32>(probe_state_texel(cascade, probe)), 0).xyz;
    let origin = probe_position(probes, cascade, probe) + moved;
    let direction = probe_ray_direction(id.x, PROBE_RAYS, probe_ray_rotation(probes.params.x));
    // A probe sits in open space, but the voxel it is in may hold a surface all the same, so
    // the ray starts a voxel along its own direction.
    let step = voxel_frame.cascades[0].w;
    let hit = voxel_trace(
        voxel_frame,
        voxel_albedo,
        voxel_radiance,
        origin + direction * step,
        direction,
        spacing * f32(PROBE_COUNTS.x),
        512,
    );
    var radiance = hit.radiance;
    var distance = hit.distance;
    if !hit.hit {
        // Nothing in the way: the probe sees the sky, the same irradiance the shading would
        // give a surface facing that way.
        radiance = max(sh_irradiance(direction), vec3<f32>(0.0)) * frame.environment.x;
        if frame.environment.x <= 0.0 {
            radiance = frame.ambient_color.rgb;
        }
        distance = spacing * f32(PROBE_COUNTS.x);
    } else {
        // A ray that met the back of a surface is inside geometry; the blend pass leaves its
        // radiance out and the probe counts how many of them there were.
        let normal = textureLoad(voxel_normal, hit.texel, 0).xyz;
        if dot(normal, direction) > 0.0 {
            distance = -distance;
        }
    }
    textureStore(rays, vec2<i32>(i32(id.x), i32(id.y)), vec4<f32>(radiance, distance));
}

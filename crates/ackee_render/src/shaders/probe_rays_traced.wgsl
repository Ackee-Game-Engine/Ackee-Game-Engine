// probe_rays_traced: what an updating probe can see, traced against the scene's acceleration
// structures instead of marched through the voxel clipmap (ddgi.rs, Phase 13's probe_rays.wgsl
// is the other half of the pair).
//
// The probes' whole shape is unchanged -- the same Fibonacci directions turned by the same
// frame-hashed rotation, the same radiance and distance written into the same ray texture, the
// same negative distance for a back face. Only what a ray meets changes: a triangle of the real
// scene rather than a voxel of an approximation of it. That is worth doing because the clipmap
// is what the phase's convergence test found the error in: its surfaces are thicker than the
// triangles they stand for and its injection shades a voxel out along its normal, which cost
// about a tenth of the energy. A traced probe has neither problem, and no clipmap to rebuild.
//
// It does have one the clipmap has not: a probe sees only what is inside the ray distance and
// in the TLAS, which leaves grass and particles out. The clipmap has them, so a scene that
// leans on them keeps `ACKEE_RAY_TRACING=off`.

#include "common/lighting.wgsl"
#include "common/ray_scene.wgsl"
#include "common/probes.wgsl"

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
    // The same reach the marched probe has: the cascade it belongs to, corner to corner.
    let reach = spacing * f32(PROBE_COUNTS.x);

    // The ray starts a little *behind* the probe, and its distance is measured from the probe
    // itself. A probe lying exactly on a surface -- one on the floor of a room, which is the
    // case relocation exists for -- would otherwise start on the triangle and miss it, where
    // the clipmap, whose surfaces have thickness, has it right there.
    let back = 0.02;
    let hit = ray_trace(origin - direction * back, direction, 0.0, reach + back);
    var radiance: vec3<f32>;
    var distance = reach;
    if hit.hit {
        // A probe's ray carries the light leaving the surface toward it -- one bounce, with
        // the probes' own light standing in for the rest, which is what makes the grid
        // converge over frames rather than in one.
        let surface = ray_hit_surface(hit, direction, 0.0);
        radiance = shade_hit(surface, direction);
        distance = max(hit.t - back, 0.0);
        // A ray that met the *back* of a surface says the probe is inside geometry. The
        // triangle's own normal answers that, not the shading one, which a normal map bends.
        if !hit.front_facing {
            distance = -distance;
        }
    } else {
        // Nothing in the way: the probe sees the sky, the same irradiance the shading would
        // give a surface facing that way.
        radiance = max(sh_irradiance(direction), vec3<f32>(0.0)) * frame.environment.x;
        if frame.environment.x <= 0.0 {
            radiance = frame.ambient_color.rgb;
        }
    }
    textureStore(rays, vec2<i32>(i32(id.x), i32(id.y)), vec4<f32>(radiance, distance));
}

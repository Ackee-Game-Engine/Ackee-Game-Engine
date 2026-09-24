// Volumetric fog: the light that never reaches a surface because the air took it first
// (fog.rs).
//
// The frustum is cut into a grid of froxels -- frustum voxels, 160 x 90 x 64 of them -- laid
// out square in depth so the near ones, which fill most of the screen, are thin. Two compute
// passes fill it:
//
//   - `cs_scatter` works out what is in each froxel: how dense the air is there, what colour
//     it scatters, and how much light arrives at it from the sun (through the same shadow
//     cascades the surfaces use) and from every point and spot light whose range reaches it
//     (through the same shadow maps). This is where god rays come from: a froxel in shadow
//     scatters nothing, and the beam between two shadows is the light that does.
//   - `cs_integrate` walks each column from the camera outwards, accumulating what has
//     scattered in and what is left of the light behind it.
//
// The shading then reads one texel of the integrated volume and blends: what a surface sends
// out, dimmed by everything in front of it, plus everything that scattered in on the way.
//
// The scattering volume is reprojected from the last frame and blended with it. That trades a
// froxel's worth of lag for a great deal of noise, because the jitter that hides the grid
// would otherwise flicker. The jitter is a Halton sequence on the frame counter, so a replay
// of the same frames gives the same fog.
//
// Where the camera has not moved, the history is not reprojected at all: a froxel's last value
// is the texel it is written to, and it is read there. Reprojecting would be the identity
// worked out the long way -- a world point unprojected through the jittered matrix and
// projected again through last frame's -- and the long way is not repeatable on every GPU:
// the same inputs have come back a few ulps apart from one run to the next (RTX 4070, Vulkan),
// and a blend of nine parts history rounded to half floats every frame keeps a one-ulp change
// for good and spreads it. That was the seasons row's "does not repeat" at frames 405 and
// 660, a pixel in a thousand a level or two out, while every input to the pass was identical.

#include "common/lighting.wgsl"

struct FogParams {
    // The camera's view-projection, and its inverse, for turning a froxel into a world point.
    inverse_view_proj: mat4x4<f32>,
    // Last frame's, for finding where a froxel was.
    previous_view_proj: mat4x4<f32>,
    // xyz: the camera in world space, w: how far the froxels reach, in world units
    camera: vec4<f32>,
    // x: density at the height below, y: that height, z: how fast density falls with height,
    // w: how forward the fog scatters
    fog: vec4<f32>,
    // rgb: what the fog scatters (its albedo), w: how much of last frame to keep
    albedo: vec4<f32>,
    // xyz: the jitter inside a froxel this frame, w: the camera's near plane
    jitter: vec4<f32>,
    // x: how many fog volumes there are, y: 1 when the history is worth reading, z: 1 when the
    // camera has not moved since last frame, so the history is read in place
    counts: vec4<u32>,
};

// A box or a sphere of thicker (or thinner) air.
struct FogVolume {
    // The world-to-local transform, so a box is a box whatever it is turned to.
    world_to_local: mat4x4<f32>,
    // xyz: half extents (a sphere uses x as its radius), w: 0 box, 1 sphere
    shape: vec4<f32>,
    // x: density, y: height falloff, z: how forward it scatters, w: how far it fades in
    fog: vec4<f32>,
    // rgb: what it scatters, w: unused
    albedo: vec4<f32>,
};

@group(1) @binding(0) var<uniform> fog: FogParams;
@group(1) @binding(1) var<storage, read> fog_volumes: array<FogVolume>;
@group(1) @binding(2) var scatter_volume: texture_storage_3d<rgba16float, write>;
@group(1) @binding(3) var scatter_history: texture_3d<f32>;
@group(1) @binding(4) var fog_sampler: sampler;

const FROXELS_X: u32 = 160u;
const FROXELS_Y: u32 = 90u;
const FROXELS_Z: u32 = 64u;

// How far into the frustum a slice sits, from 0 at the camera to 1 at the fog's reach. Squared,
// so the near slices -- which cover most of the screen and most of what the eye notices -- are
// thin and the far ones are thick.
fn slice_depth(slice: f32) -> f32 {
    let t = slice / f32(FROXELS_Z);
    return t * t * fog.camera.w;
}

// The world point a froxel centre stands for.
fn froxel_world(coord: vec3<f32>) -> vec3<f32> {
    let uv = vec2<f32>(coord.x / f32(FROXELS_X), coord.y / f32(FROXELS_Y));
    let ndc = vec2<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
    let far = fog.inverse_view_proj * vec4<f32>(ndc, 1.0, 1.0);
    let direction = normalize(far.xyz / far.w - fog.camera.xyz);
    // The slice's distance is measured along the camera's axis, and the ray is not the axis.
    let along = max(dot(direction, frame.camera_forward.xyz), 1e-3);
    return fog.camera.xyz + direction * (slice_depth(coord.z) / along);
}

// The air at a world point: how much of it there is, what colour it scatters, and how forward.
struct Air {
    density: f32,
    albedo: vec3<f32>,
    anisotropy: f32,
};

// Whether this point takes its fog volumes from its cluster's list (clustered/mod.rs) rather
// than walking every one. Where the renderer binned them (not under an orthographic camera,
// whose grid is not a frustum), and only inside the grid: the froxels reach further than a
// short far plane, and a point past it is clamped into the last slice, whose box does not hold
// it. Short of the far plane by a thousandth, so rounding in the slice arithmetic never puts a
// point on the wrong side of it; a point that walks every volume gets the same air either way.
fn fog_volumes_clustered(position: vec3<f32>) -> bool {
#ifdef TIER_FULL
    if (frame.light_counts.w & 2u) == 0u {
        return false;
    }
    let near = frame.cluster_params.x;
    let far = near * exp(f32(CLUSTER_SLICES) / frame.cluster_params.y);
    let depth = dot(position - frame.camera_position.xyz, frame.camera_forward.xyz);
    return depth < far * 0.999;
#else
    return false;
#endif
}

// The fog volume a point walks `k`-th: its cluster's `k`-th, or simply the `k`-th.
fn fog_volume_index(clustered: bool, list: u32, k: u32) -> u32 {
#ifdef TIER_FULL
    if clustered {
        return cluster_indices[list + k];
    }
#endif
    return k;
}

fn air_at(position: vec3<f32>, cluster: u32) -> Air {
    var air: Air;
    // The global height fog: thickest at `fog.y` and thinning upwards, which is what a valley
    // full of mist looks like from a hill.
    let height = (position.y - fog.fog.y) * fog.fog.z;
    air.density = fog.fog.x * exp(-max(height, 0.0));
    air.albedo = fog.albedo.rgb;
    air.anisotropy = fog.fog.w;
    // Then each volume, which adds its own air and takes over the colour where it is thicker.
    // The ones this point's cluster lists, in the frame's order, which is every volume whose
    // air reaches the point and in the order walking all of them would have met them.
    let clustered = fog_volumes_clustered(position);
    var count = fog.counts.x;
    var list = 0u;
#ifdef TIER_FULL
    if clustered {
        count = cluster_ranges[cluster].w;
        list = FOG_VOLUME_LISTS + cluster * FOG_VOLUMES_PER_CLUSTER;
    }
#endif
    for (var k = 0u; k < count; k++) {
        let volume = fog_volumes[fog_volume_index(clustered, list, k)];
        let local = (volume.world_to_local * vec4<f32>(position, 1.0)).xyz;
        var inside = 0.0;
        if volume.shape.w > 0.5 {
            let radius = max(volume.shape.x, 1e-3);
            inside = 1.0 - smoothstep(radius - volume.fog.w, radius, length(local));
        } else {
            let half_size = max(volume.shape.xyz, vec3<f32>(1e-3));
            let outside = abs(local) - half_size;
            let distance = max(max(outside.x, outside.y), outside.z);
            inside = 1.0 - smoothstep(-volume.fog.w, 0.0, distance);
        }
        if inside <= 0.0 {
            continue;
        }
        let local_height = (position.y - volume.fog.y) * volume.fog.y;
        let added = volume.fog.x * inside * exp(-max(local_height, 0.0));
        let total = air.density + added;
        if total > 1e-9 {
            // The colour and the phase follow whichever air there is more of, so walking into
            // a volume of red smoke turns the fog red rather than averaging it into pink.
            air.albedo = mix(air.albedo, volume.albedo.rgb, added / total);
            air.anisotropy = mix(air.anisotropy, volume.fog.z, added / total);
        }
        air.density = total;
    }
    return air;
}

// How much of a beam a fog of this density scatters into an angle. Henyey-Greenstein, the same
// lobe the atmosphere's aerosols use.
fn fog_phase(cos_theta: f32, g_in: f32) -> f32 {
    let g = clamp(g_in, -0.9, 0.9);
    let denominator = 1.0 + g * g - 2.0 * g * cos_theta;
    return (1.0 - g * g) / (12.566371 * pow(max(denominator, 1e-4), 1.5));
}

@compute @workgroup_size(8, 8, 1)
fn cs_scatter(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= FROXELS_X || id.y >= FROXELS_Y {
        return;
    }
    for (var z = 0u; z < FROXELS_Z; z++) {
        let coord = vec3<i32>(i32(id.x), i32(id.y), i32(z));
        // The jitter moves the sample inside its froxel, so the grid does not show as bands.
        // The temporal blend below is what turns that jitter back into a smooth fog.
        let centre = vec3<f32>(f32(id.x), f32(id.y), f32(z)) + fog.jitter.xyz;
        let position = froxel_world(centre);
        // The cluster this froxel reads its lists from: the fog volumes' here, the lights'
        // below.
        let uv = vec2<f32>(f32(id.x) / f32(FROXELS_X), f32(id.y) / f32(FROXELS_Y));
        let pixel = uv / frame.screen.xy;
        let cluster = cluster_of(vec4<f32>(pixel, 0.0, 1.0), position);
        let air = air_at(position, cluster);
        if air.density <= 1e-6 {
            textureStore(scatter_volume, coord, vec4<f32>(0.0, 0.0, 0.0, 0.0));
            continue;
        }
        let view = normalize(fog.camera.xyz - position);
        var scattered = vec3<f32>(0.0);

        // The sun, through the same cascades a surface reads. A froxel in shadow scatters
        // nothing, which is what makes a shaft of light a shaft.
        let to_sun = normalize(-frame.light_direction.xyz);
        let depth = dot(position - fog.camera.xyz, frame.camera_forward.xyz);
        // No normal to offset along or to slope-bias by: fog is not a surface. The normal
        // passed is the direction to the light, which offsets the sample towards it and so
        // never into the caster.
        let sunlight = shadow_factor(position, to_sun, 1.0, depth);
        scattered += frame.light_color.rgb * sunlight * fog_phase(dot(view, to_sun), air.anisotropy);
        for (var i = 0u; i < frame.light_counts.x; i++) {
            let l = normalize(-frame.extra_directions[i].xyz);
            scattered += frame.extra_colors[i].rgb * fog_phase(dot(view, l), air.anisotropy);
        }

        // Every point and spot light whose cluster this froxel falls in, through its own
        // shadow map: a lamp in fog has a visible cone, and that is this.
        if frame.light_counts.y > 0u {
            let range = cluster_range(cluster);
            for (var i = 0u; i < range.y; i++) {
                let light = local_light(cluster_light(range.x + i));
                let offset = light.position_range.xyz - position;
                let distance_squared = max(dot(offset, offset), 1e-6);
                let l = offset * inverseSqrt(distance_squared);
                // The same windowed inverse-square a surface gets, and the same cone, but no
                // cosine: air has no facing.
                let window = clamp(
                    1.0 - distance_squared / max(light.position_range.w * light.position_range.w, 1e-6),
                    0.0,
                    1.0,
                );
                var attenuation = window * window / distance_squared;
                if u32(light.color.w + 0.5) == LIGHT_SPOT {
                    let cone = clamp(dot(-l, light.direction.xyz) * light.spot.x + light.spot.y, 0.0, 1.0);
                    attenuation *= cone * cone;
                }
                attenuation *= local_shadow(light, position, l);
                scattered += light.color.rgb * attenuation * fog_phase(dot(view, l), air.anisotropy);
            }
        }

        var value = vec4<f32>(scattered * air.albedo * air.density, air.density);
        // Last frame's fog, where the froxel was then. A froxel that has just come into view,
        // or one the camera has turned away from, has no history worth keeping. A camera that
        // has stayed where it was left every froxel where it was.
        if fog.counts.y > 0u && fog.counts.z > 0u {
            value = mix(value, textureLoad(scatter_history, coord, 0), fog.albedo.w);
        } else if fog.counts.y > 0u {
            let clip = fog.previous_view_proj * vec4<f32>(position, 1.0);
            if clip.w > 0.0 {
                let ndc = clip.xyz / clip.w;
                let previous_uv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
                let previous_depth = dot(position - fog.camera.xyz, frame.camera_forward.xyz);
                let slice = sqrt(clamp(previous_depth / max(fog.camera.w, 1e-3), 0.0, 1.0));
                if previous_uv.x >= 0.0 && previous_uv.x <= 1.0
                    && previous_uv.y >= 0.0 && previous_uv.y <= 1.0 {
                    let history = textureSampleLevel(
                        scatter_history,
                        fog_sampler,
                        vec3<f32>(previous_uv, slice),
                        0.0,
                    );
                    value = mix(value, history, fog.albedo.w);
                }
            }
        }
        textureStore(scatter_volume, coord, value);
    }
}

@group(1) @binding(5) var integrated_volume: texture_storage_3d<rgba16float, write>;
@group(1) @binding(6) var scatter_source: texture_3d<f32>;

@compute @workgroup_size(8, 8, 1)
fn cs_integrate(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= FROXELS_X || id.y >= FROXELS_Y {
        return;
    }
    var accumulated = vec3<f32>(0.0);
    var transmittance = 1.0;
    var previous_depth = 0.0;
    for (var z = 0u; z < FROXELS_Z; z++) {
        let coord = vec3<i32>(i32(id.x), i32(id.y), i32(z));
        let slab = textureLoad(scatter_source, coord, 0);
        let depth = slice_depth(f32(z) + 1.0);
        let step = max(depth - previous_depth, 0.0);
        previous_depth = depth;
        let extinction = max(slab.a, 0.0);
        let segment = exp(-extinction * step);
        // The same analytic integral the atmosphere uses: the light scattered into this slab
        // is itself attenuated across it, and a slab can be metres thick.
        if extinction > 1e-9 {
            accumulated += transmittance * slab.rgb * (1.0 - segment) / extinction;
        }
        transmittance *= segment;
        textureStore(integrated_volume, coord, vec4<f32>(accumulated, transmittance));
    }
}

// Volumetric fog: the light that never reaches a surface because the air took it first
// (fog.rs).
//
// The frustum is cut into a grid of froxels -- frustum voxels, 160 x 90 x 64 of them -- laid
// out square in depth so the near ones, which fill most of the screen, are thin. Three compute
// passes fill it:
//
//   - `cs_scatter` works out what is in each froxel this frame: how dense the air is there,
//     what colour it scatters, and how much light arrives at it from the sun (through the same
//     shadow cascades the surfaces use) and from every point and spot light whose range
//     reaches it (through the same shadow maps). This is where god rays come from: a froxel in
//     shadow scatters nothing, and the beam between two shadows is the light that does.
//   - `cs_resolve` blends that with last frame's, clamped to what this frame's neighbourhood
//     says is possible (below).
//   - `cs_integrate` walks each column from the camera outwards, accumulating what has
//     scattered in and what is left of the light behind it.
//
// The shading then reads one texel of the integrated volume and blends: what a surface sends
// out, dimmed by everything in front of it, plus everything that scattered in on the way.
//
// Spot lights are the exception, and `fs_beams` at the bottom is why. A froxel is ten pixels
// across at 1600 x 900, and a narrow cone -- a lighthouse's, a torch's -- is a hard-edged shaft
// thousands of times brighter than the air beside it. Filtered up from the grid, its edge is a
// bilinear ramp between froxel centres, and once the tone curve has flattened the top of that
// ramp what is left of it is a staircase: the shaft reads as a row of squares, and the squares
// crawl as the cone turns. So the froxels leave every spot light to `fs_beams` (the renderer
// flags them in `axis_y.w`), and that pass works each one's shaft out per pixel instead: where
// the view ray enters and leaves the cone, and the light scattered along that stretch, through
// the same air, the same shadow map and the same transmittance the froxels have. Its edge is as
// sharp or as soft as the cone's own falloff makes it, at every distance out to the light's
// range.
//
// There is no count to it (ADR 0061). fog.rs hands over every spot light the camera can see
// with fog along its cone, brightest first, and `cs_bin_beams` lists for each 32-pixel tile of
// the screen the ones whose cones can reach the scene in it: a pixel walks its tile's list and
// nothing else, so a street of a hundred lamps costs a pixel the two or three it looks through.
//
// The scattering volume is blended with last frame's. That trades a froxel's worth of lag for
// a great deal of noise, because the jitter that hides the grid would otherwise flicker. The
// jitter is a Halton sequence on the frame counter, so a replay of the same frames gives the
// same fog.
//
// Blended with nothing else, the history is also a memory: a lamp that moves, or turns, or
// goes out leaves nine tenths of its old light where it was, and a tenth less of it every
// frame -- a comet's tail behind anything that moves through fog. So the history is clamped
// first to the least and the most of this frame's own values in the froxel and the six around
// it, which is the box a temporal filter clamps a pixel's history to and for the same reason:
// fog that is still there is inside that box whatever the jitter did, and light that has gone
// is not. What moved is gone the next frame, apart from the froxel either side of where it is
// now.
//
// Where the camera has not moved, the history is not reprojected at all: a froxel's last value
// is the texel it is written to, and it is read there. Reprojecting would be the identity
// worked out the long way -- a world point unprojected through the jittered matrix and
// projected again through last frame's -- and the long way is not repeatable on every GPU:
// the same inputs have come back a few ulps apart from one run to the next (RTX 4070, Vulkan),
// and a blend of nine parts history rounded to half floats every frame keeps a one-ulp change
// for good and spreads it. That was the seasons row's "does not repeat" at frames 405 and
// 660, a pixel in a thousand a level or two out, while every input to the pass was identical.
// The clamp keeps that: a minimum, a maximum and a clamp are exact, so the resolve gives the
// same bits from the same inputs. So do the beams, whose samples sit where the pixel and the
// frame counter put them and nowhere else.

import package::common::lighting::{fog_volume, local_shadow};
@if(!FOG_COARSE) import package::common::lighting::shadow_factor;
@if(FOG_COARSE) import package::common::lighting::hard_shadow_factor;
import package::common::frame::{
    LIGHT_SPOT, LocalLight, cluster_light, cluster_of, cluster_range, frame, light_kind,
    local_light, local_shadow_maps, local_shadow_views, shadow_sampler
};
@if(TIER_FULL) import package::common::frame::{
    CLUSTER_SLICES, FOG_VOLUMES_PER_CLUSTER, FOG_VOLUME_LISTS, cluster_indices, cluster_ranges,
    sky_sampler
};

// BEAM_TILE in fog.rs: the side of a tile of the beams' lists, in pixels.
const BEAM_TILE: u32 = 32u;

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
    // xyz: the jitter inside a froxel this frame, w: where this frame's samples along a beam
    // sit, as a fraction of the step between two of them
    jitter: vec4<f32>,
    // x: how many fog volumes there are, y: 1 when the history is worth reading, z: 1 when the
    // camera has not moved since last frame, so the history is read in place, w: how many
    // beams there are
    counts: vec4<u32>,
    // The beams' tiles: x across, y down, z how many beams a tile lists at most
    beam_tiles: vec4<u32>,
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

// FROXELS and COARSE_FROXELS in fog.rs.
@if(!FOG_COARSE) const FROXELS_X: u32 = 160u;
@if(!FOG_COARSE) const FROXELS_Y: u32 = 90u;
@if(!FOG_COARSE) const FROXELS_Z: u32 = 64u;
@if(FOG_COARSE) const FROXELS_X: u32 = 80u;
@if(FOG_COARSE) const FROXELS_Y: u32 = 45u;
@if(FOG_COARSE) const FROXELS_Z: u32 = 32u;

// How far into the frustum a slice sits, from 0 at the camera to 1 at the fog's reach. Squared,
// so the near slices -- which cover most of the screen and most of what the eye notices -- are
// thin and the far ones are thick.
fn slice_depth(slice: f32) -> f32 {
    let t = slice / f32(FROXELS_Z);
    return t * t * fog.camera.w;
}

// The world point a place in the grid stands for. Froxel (x, y, z) spans x to x + 1 across, y
// to y + 1 down and slice z to z + 1 in depth -- which is the texel the shading reads it
// through -- so its centre is at (x, y, z) + 0.5.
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
    @if(TIER_FULL)
    if (frame.light_counts.w & 2u) == 0u {
        return false;
    }
    @if(TIER_FULL)
    let near = frame.cluster_params.x;
    @if(TIER_FULL)
    let far = near * exp(f32(CLUSTER_SLICES) / frame.cluster_params.y);
    @if(TIER_FULL)
    let depth = dot(position - frame.camera_position.xyz, frame.camera_forward.xyz);
    @if(TIER_FULL)
    return depth < far * 0.999;
    @if(!TIER_FULL)
    return false;
}

// The fog volume a point walks `k`-th: its cluster's `k`-th, or simply the `k`-th.
fn fog_volume_index(clustered: bool, list: u32, k: u32) -> u32 {
    @if(TIER_FULL)
    if clustered {
        return cluster_indices[list + k];
    }
    return k;
}

// The global height fog alone: thickest at `fog.y` and thinning upwards, which is what a valley
// full of mist looks like from a hill.
fn height_air(position: vec3<f32>) -> Air {
    var air: Air;
    let height = (position.y - fog.fog.y) * fog.fog.z;
    air.density = fog.fog.x * exp(-max(height, 0.0));
    air.albedo = fog.albedo.rgb;
    air.anisotropy = fog.fog.w;
    return air;
}

fn air_at(position: vec3<f32>, cluster: u32) -> Air {
    var air = height_air(position);
    // Then each volume, which adds its own air and takes over the colour where it is thicker.
    // The ones this point's cluster lists, in the frame's order, which is every volume whose
    // air reaches the point and in the order walking all of them would have met them.
    let clustered = fog_volumes_clustered(position);
    var count = fog.counts.x;
    var list = 0u;
    @if(TIER_FULL)
    if clustered {
        count = cluster_ranges[cluster].w;
        list = FOG_VOLUME_LISTS + cluster * FOG_VOLUMES_PER_CLUSTER;
    }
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

// How much of a point or spot light arrives at a point in the air: the same windowed
// inverse-square a surface gets and the same cone, but no cosine -- air has no facing. Without
// the inverse square when `inverse_square` is false, for a caller that has taken it out of its
// integral already. The shadow is the caller's.
fn light_in_air(light: LocalLight, position: vec3<f32>, inverse_square: bool) -> f32 {
    let offset = light.position_range.xyz - position;
    let distance_squared = max(dot(offset, offset), 1e-6);
    let window = clamp(
        1.0 - distance_squared / max(light.position_range.w * light.position_range.w, 1e-6),
        0.0,
        1.0,
    );
    var attenuation = window * window;
    if inverse_square {
        attenuation /= distance_squared;
    }
    if light_kind(light) == LIGHT_SPOT {
        let l = offset * inverseSqrt(distance_squared);
        let cone = clamp(dot(-l, light.direction.xyz) * light.spot.x + light.spot.y, 0.0, 1.0);
        attenuation *= cone * cone;
    }
    return attenuation;
}

// Whether a light is one of the beams `fs_beams` draws, which the froxels leave to it.
fn drawn_as_beam(light: LocalLight) -> bool {
    return light_kind(light) == LIGHT_SPOT && light.axis_y.w > 0.5;
}

// ---- The froxels ------------------------------------------------------------------------

// This frame's scattering, before any history: what `cs_scatter` writes and `cs_resolve`
// reads.
@group(1) @binding(7) var current_out: texture_storage_3d<rgba16float, write>;

@compute @workgroup_size(8, 8, 1)
fn cs_scatter(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= FROXELS_X || id.y >= FROXELS_Y {
        return;
    }
    // The tile this column reads its lists from: its centre's. The jittered sample below is
    // never more than half a froxel from it, which is what the fog volumes' cull margin allows
    // for (clustered/mod.rs).
    let uv = (vec2<f32>(f32(id.x), f32(id.y)) + 0.5) / vec2<f32>(f32(FROXELS_X), f32(FROXELS_Y));
    let pixel = uv / frame.screen.xy;
    for (var z = 0u; z < FROXELS_Z; z++) {
        let coord = vec3<i32>(i32(id.x), i32(id.y), i32(z));
        // The jitter moves the sample about the froxel's centre, so the grid does not show as
        // bands. The temporal blend in `cs_resolve` is what turns that jitter back into a
        // smooth fog.
        let centre = vec3<f32>(f32(id.x), f32(id.y), f32(z)) + 0.5 + fog.jitter.xyz;
        let position = froxel_world(centre);
        // The cluster this froxel reads its lists from: the fog volumes' here, the lights'
        // below.
        let cluster = cluster_of(vec4<f32>(pixel, 0.0, 1.0), position);
        let air = air_at(position, cluster);
        if air.density <= 1e-6 {
            textureStore(current_out, coord, vec4<f32>(0.0, 0.0, 0.0, 0.0));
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
        @if(!FOG_COARSE)
        let sunlight = shadow_factor(position, to_sun, 1.0, depth);
        // A froxel is wider than any penumbra: one tap, where a surface's soft shadow is dozens.
        @if(FOG_COARSE)
        let sunlight = hard_shadow_factor(position, to_sun, depth);
        scattered += frame.light_color.rgb * sunlight * fog_phase(dot(view, to_sun), air.anisotropy);
        for (var i = 0u; i < frame.light_counts.x; i++) {
            let l = normalize(-frame.extra_directions[i].xyz);
            scattered += frame.extra_colors[i].rgb * fog_phase(dot(view, l), air.anisotropy);
        }

        // Every point and spot light whose cluster this froxel falls in, through its own
        // shadow map: a lamp in fog has a visible glow, and that is this. The spot lights
        // `fs_beams` draws are left to it.
        if frame.light_counts.y > 0u {
            let range = cluster_range(cluster);
            for (var i = 0u; i < range.y; i++) {
                let light = local_light(cluster_light(range.x + i));
                if drawn_as_beam(light) {
                    continue;
                }
                let l = normalize(light.position_range.xyz - position);
                var attenuation = light_in_air(light, position, true);
                if attenuation > 0.0 {
                    attenuation *= local_shadow(light, position, l);
                }
                scattered += light.color.rgb * attenuation * fog_phase(dot(view, l), air.anisotropy);
            }
        }

        textureStore(current_out, coord, vec4<f32>(scattered * air.albedo * air.density, air.density));
    }
}

@group(1) @binding(8) var current_in: texture_3d<f32>;
@group(1) @binding(2) var scatter_volume: texture_storage_3d<rgba16float, write>;
@group(1) @binding(3) var scatter_history: texture_3d<f32>;
@group(1) @binding(4) var fog_sampler: sampler;

// The block of this frame's scattering a resolve workgroup reads: its own 8 x 8 x 4 froxels
// and the one-froxel border around them, each read from the volume once and by one thread,
// where reading its neighbours itself would have every froxel read seven times.
const RESOLVE_TILE: vec3<u32> = vec3<u32>(10u, 10u, 6u);
var<workgroup> resolve_tile: array<vec4<f32>, 600>;

fn tile_at(local: vec3<i32>) -> vec4<f32> {
    return resolve_tile[u32(local.x) + RESOLVE_TILE.x * (u32(local.y) + RESOLVE_TILE.y * u32(local.z))];
}

// This frame's scattering blended with last frame's, the history clamped to this frame's
// neighbourhood first (the head of this file says why).
@compute @workgroup_size(8, 8, 4)
fn cs_resolve(
    @builtin(global_invocation_id) id: vec3<u32>,
    @builtin(local_invocation_id) local_id: vec3<u32>,
    @builtin(local_invocation_index) index: u32,
    @builtin(workgroup_id) group: vec3<u32>,
) {
    let last = vec3<i32>(i32(FROXELS_X) - 1, i32(FROXELS_Y) - 1, i32(FROXELS_Z) - 1);
    let corner = vec3<i32>(group * vec3<u32>(8u, 8u, 4u)) - 1;
    for (var i = index; i < 600u; i += 256u) {
        let at = vec3<i32>(
            i32(i % RESOLVE_TILE.x),
            i32((i / RESOLVE_TILE.x) % RESOLVE_TILE.y),
            i32(i / (RESOLVE_TILE.x * RESOLVE_TILE.y)),
        );
        resolve_tile[i] = textureLoad(current_in, clamp(corner + at, vec3<i32>(0), last), 0);
    }
    workgroupBarrier();
    if id.x >= FROXELS_X || id.y >= FROXELS_Y || id.z >= FROXELS_Z {
        return;
    }
    let coord = vec3<i32>(id);
    let centre = vec3<i32>(local_id) + 1;
    let now = tile_at(centre);
    // A froxel that has just come into view, or one the camera has turned away from, has no
    // history worth keeping.
    if fog.counts.y == 0u {
        textureStore(scatter_volume, coord, now);
        return;
    }
    // What this frame says the froxel could be: anything from the least to the most of it and
    // the six froxels it shares a face with, which were sampled with the same jitter a froxel
    // away. The full 3 x 3 x 3 box is a little looser along a diagonal, and cost 0.075 ms at
    // 1600 x 900 on an RTX 4070 where this costs next to nothing.
    let neighbours = array<vec4<f32>, 6>(
        tile_at(centre + vec3<i32>(1, 0, 0)),
        tile_at(centre - vec3<i32>(1, 0, 0)),
        tile_at(centre + vec3<i32>(0, 1, 0)),
        tile_at(centre - vec3<i32>(0, 1, 0)),
        tile_at(centre + vec3<i32>(0, 0, 1)),
        tile_at(centre - vec3<i32>(0, 0, 1)),
    );
    let low = min(
        min(min(now, neighbours[0]), min(neighbours[1], neighbours[2])),
        min(min(neighbours[3], neighbours[4]), neighbours[5]),
    );
    let high = max(
        max(max(now, neighbours[0]), max(neighbours[1], neighbours[2])),
        max(max(neighbours[3], neighbours[4]), neighbours[5]),
    );
    // Last frame's fog, where the froxel was then. A camera that has stayed where it was left
    // every froxel where it was.
    var value = now;
    if fog.counts.z > 0u {
        let history = clamp(textureLoad(scatter_history, coord, 0), low, high);
        value = mix(now, history, fog.albedo.w);
    } else {
        let position = froxel_world(vec3<f32>(id) + 0.5 + fog.jitter.xyz);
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
                value = mix(now, clamp(history, low, high), fog.albedo.w);
            }
        }
    }
    textureStore(scatter_volume, coord, value);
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

// ---- The beams --------------------------------------------------------------------------
//
// A spot light's shaft, per pixel: drawn over the lit frame with additive blending, after the
// surfaces and before the temporal filter, which resolves it with everything else.
//
// The light scattered towards the camera along a view ray is the integral, over the stretch
// of the ray inside the cone and inside the light's range, of what arrives at each point
// (intensity, cone and range window, shadow, over the square of the distance) times what the
// air there scatters (density, albedo, phase) times what the air between the point and the
// camera lets through. The inverse square is what makes that hard to sample: it peaks where the
// ray passes closest to the lamp, and a ray down the length of a beam spends most of its
// length where there is almost nothing. So the samples are spaced evenly in the angle the ray
// subtends at the light rather than in distance -- equiangular sampling (Kulla and Fajardo,
// *Importance Sampling Techniques for Path Tracing in Participating Media*, 2012) -- which
// cancels the inverse square exactly and leaves a smooth integrand that sixteen samples take
// well. Their offset within each step comes from the pixel and the frame counter alone, so a
// frame repeats, and the temporal filter averages the offsets of successive frames.
//
// Sixteen a beam while the ray crosses eight beams or fewer -- the most any pixel paid while
// eight was the cap -- and past that the same hundred and twenty-eight shared among the ones it
// crosses, down to four each: a pixel looking through forty lamps' shafts in a row pays for the
// forty, but not sixteen times over. Each shaft is noisier and the temporal filter's average of
// successive frames' offsets is the same; the ray alone sets the count, so a frame repeats.

// The scene's depth, which is where a view ray stops.
@group(1) @binding(9) var scene_depth: texture_depth_2d;

// A spot light whose shaft is drawn here, brightest at the camera first (fog.rs's BeamRecord).
struct FogBeam {
    // The sphere round its cone, out to its range: centre and radius.
    sphere: vec4<f32>,
    // xyz: the cone's apex, w: the tangent of its outer half-angle, or -1 for a cone too wide
    // to test as one (NARROW_CONE in fog.rs)
    apex: vec4<f32>,
    // xyz: where it points, w: its range
    axis: vec4<f32>,
    // Its index in the frame's lights.
    light: u32,
    // The cosine of its cone's outer half-angle, which is where the shaft ends sideways.
    cos_outer: f32,
    // The multiplier on its shaft (the light's `volumetric`), and how far from the lamp the
    // shaft fades in over (fog.rs's `near_fade`: a few of the lamp's radii, two metres for a
    // light the viewer carries).
    volumetric: f32,
    fade: f32,
};

@group(1) @binding(10) var<storage, read> fog_beams: array<FogBeam>;
// Each tile's count, then each tile's run of beam indices `beam_tiles.z` long (`cs_bin_beams`).
@group(1) @binding(11) var<storage, read> beam_lists: array<u32>;

// The samples a beam takes along a view ray: at most, as many as a pixel spends on all of its
// beams while they are that many or more, and at least.
const BEAM_SAMPLES: u32 = 16u;
const BEAM_SAMPLE_BUDGET: u32 = 128u;
const BEAM_MIN_SAMPLES: u32 = 4u;

// ---- Which beams reach which tile ---------------------------------------------------------
//
// A workgroup a tile. The tile is a pyramid from the camera through the tile's corners, ended
// at the farthest thing drawn in it: the scene's depth, the largest of its pixels, which a
// shaft cannot be seen past. Where a pixel of the tile is sky there is no end. A beam is listed
// where the sphere round its cone meets that pyramid, and -- up to sixty degrees across, past
// which the sphere is as tight -- where the cone does too: no side of the tile has all of the
// cone, flat-ended at its range, outside it. That is exact for each side, and loose only where a
// cone passes a tile's corner; a pixel it lets through that the cone misses finds that out in
// `cone_interval` for the price of a quadratic.
//
// The beams are tested sixty-four at a time, one a thread, and the ones that pass are packed
// into the list by a prefix sum across the workgroup, so the list is in the frame's order --
// brightest first -- whatever order the threads finish in, and a full list keeps the brightest.
// Nothing here is a race: the far depth is an atomic maximum, which is the same whichever
// thread gets there first. The lists repeat bit for bit.

@group(1) @binding(12) var<storage, read_write> beam_lists_out: array<u32>;

var<workgroup> bin_far: atomic<u32>;
var<workgroup> bin_hits: array<u32, 64>;
var<workgroup> bin_listed: u32;
// The tile's four sides as planes facing in (xyz the normal, w the offset), and in the fifth
// the camera and how far the farthest of the tile's scene is from it (w: -1 for no end).
var<workgroup> bin_planes: array<vec4<f32>, 5>;

// The world point at a place on the screen, in pixels, and a depth.
fn bin_unproject(pixel: vec2<f32>, size: vec2<f32>, depth: f32) -> vec3<f32> {
    let ndc = vec2<f32>(pixel.x / size.x * 2.0 - 1.0, 1.0 - pixel.y / size.y * 2.0);
    let point = fog.inverse_view_proj * vec4<f32>(ndc, depth, 1.0);
    return point.xyz / point.w;
}

@compute @workgroup_size(64)
fn cs_bin_beams(
    @builtin(workgroup_id) group: vec3<u32>,
    @builtin(local_invocation_index) thread: u32,
) {
    let tiles = fog.beam_tiles.xy;
    let tile = group.xy;
    let index = tile.y * tiles.x + tile.x;
    let size = textureDimensions(scene_depth);
    if thread == 0u {
        atomicStore(&bin_far, 0u);
        bin_listed = 0u;
    }
    workgroupBarrier();
    // The farthest depth in the tile. Depths are positive, so their bits order as they do.
    let first = tile * BEAM_TILE;
    var far = 0.0;
    for (var i = thread; i < BEAM_TILE * BEAM_TILE; i += 64u) {
        let pixel = first + vec2<u32>(i % BEAM_TILE, i / BEAM_TILE);
        if all(pixel < size) {
            far = max(far, textureLoad(scene_depth, vec2<i32>(pixel), 0));
        }
    }
    atomicMax(&bin_far, bitcast<u32>(far));
    workgroupBarrier();
    if thread == 0u {
        let screen = vec2<f32>(size);
        let low = vec2<f32>(first);
        let high = min(vec2<f32>(first + BEAM_TILE), screen);
        let camera = fog.camera.xyz;
        // Clockwise on the screen: top left, top right, bottom right, bottom left.
        let corners = array<vec2<f32>, 4>(low, vec2<f32>(high.x, low.y), high, vec2<f32>(low.x, high.y));
        var rays: array<vec3<f32>, 4>;
        for (var c = 0u; c < 4u; c++) {
            rays[c] = bin_unproject(corners[c], screen, 1.0) - camera;
        }
        let inside = rays[0] + rays[1] + rays[2] + rays[3];
        for (var c = 0u; c < 4u; c++) {
            var normal = normalize(cross(rays[c], rays[(c + 1u) % 4u]));
            if dot(normal, inside) < 0.0 {
                normal = -normal;
            }
            bin_planes[c] = vec4<f32>(normal, -dot(normal, camera));
        }
        // How far the tile's farthest surface can be: the farthest corner at its depth, which
        // no pixel of the tile at that depth or nearer is beyond.
        let deepest = bitcast<f32>(atomicLoad(&bin_far));
        var reach = -1.0;
        if deepest < 1.0 {
            reach = 0.0;
            for (var c = 0u; c < 4u; c++) {
                reach = max(reach, length(bin_unproject(corners[c], screen, deepest) - camera));
            }
        }
        bin_planes[4] = vec4<f32>(camera, reach);
    }
    workgroupBarrier();
    let capacity = fog.beam_tiles.z;
    let lists = tiles.x * tiles.y + index * capacity;
    for (var base = 0u; base < fog.counts.w; base += 64u) {
        let b = base + thread;
        var hit = 0u;
        if b < fog.counts.w {
            let beam = fog_beams[b];
            let sphere = beam.sphere;
            var meets = true;
            for (var c = 0u; c < 4u; c++) {
                meets = meets && dot(bin_planes[c].xyz, sphere.xyz) + bin_planes[c].w >= -sphere.w;
            }
            if beam.apex.w >= 0.0 {
                // The furthest into the tile the cone reaches past each side: its apex, or the
                // rim of its end, a disc `range * tan` across round `apex + axis * range`.
                let end = beam.apex.xyz + beam.axis.xyz * beam.axis.w;
                let rim = beam.axis.w * beam.apex.w;
                for (var c = 0u; c < 4u; c++) {
                    let n = bin_planes[c].xyz;
                    let across = sqrt(max(1.0 - dot(n, beam.axis.xyz) * dot(n, beam.axis.xyz), 0.0));
                    let furthest = max(dot(n, beam.apex.xyz), dot(n, end) + rim * across);
                    meets = meets && furthest + bin_planes[c].w >= 0.0;
                }
            }
            let end = bin_planes[4];
            if end.w >= 0.0 {
                meets = meets && length(sphere.xyz - end.xyz) - sphere.w <= end.w;
            }
            hit = select(0u, 1u, meets);
        }
        // Where this thread's beam goes in the list: how many of the ones before it passed.
        bin_hits[thread] = hit;
        workgroupBarrier();
        for (var stride = 1u; stride < 64u; stride <<= 1u) {
            var add = 0u;
            if thread >= stride {
                add = bin_hits[thread - stride];
            }
            workgroupBarrier();
            bin_hits[thread] += add;
            workgroupBarrier();
        }
        let slot = bin_listed + bin_hits[thread] - hit;
        if hit == 1u && slot < capacity {
            beam_lists_out[lists + slot] = b;
        }
        workgroupBarrier();
        if thread == 63u {
            bin_listed += bin_hits[63];
        }
        if workgroupUniformLoad(&bin_listed) >= capacity {
            break;
        }
    }
    if thread == 0u {
        beam_lists_out[index] = min(bin_listed, capacity);
    }
}

@vertex
fn vs_beams(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    // One triangle over the whole target.
    let corner = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    return vec4<f32>(corner * 2.0 - 1.0, 0.0, 1.0);
}

// Where a line from `origin` along `ray` (unit length) is inside the cone with its apex at
// `apex`, opening along `axis` (unit length) by the half-angle whose cosine is `cos_angle`: the
// interval of distances along the line, empty (x > y) where it misses. Only the cone in front
// of the apex, not its mirror image behind it.
fn cone_interval(origin: vec3<f32>, ray: vec3<f32>, apex: vec3<f32>, axis: vec3<f32>, cos_angle: f32) -> vec2<f32> {
    let empty = vec2<f32>(1.0, -1.0);
    let co = origin - apex;
    let along_ray = dot(ray, axis);
    let along_origin = dot(co, axis);
    let c2 = cos_angle * cos_angle;
    var low = -3.0e38;
    var high = 3.0e38;
    // In front of the apex: along_origin + t * along_ray >= 0. That plane is what separates
    // the cone from its mirror image, so everything below only has to find the double cone.
    if abs(along_ray) > 1e-7 {
        let t = -along_origin / along_ray;
        if along_ray > 0.0 {
            low = t;
        } else {
            high = t;
        }
    } else if along_origin < 0.0 {
        return empty;
    }
    // Inside the double cone: (along_origin + t * along_ray)^2 >= c2 * |co + t * ray|^2.
    let a = along_ray * along_ray - c2;
    let b = 2.0 * (along_origin * along_ray - c2 * dot(co, ray));
    let c = along_origin * along_origin - c2 * dot(co, co);
    if abs(a) < 1e-7 {
        // A ray parallel to the cone's side crosses it once.
        if abs(b) < 1e-12 {
            if c < 0.0 {
                return empty;
            }
        } else if b > 0.0 {
            low = max(low, -c / b);
        } else {
            high = min(high, -c / b);
        }
    } else {
        let discriminant = b * b - 4.0 * a * c;
        if discriminant < 0.0 {
            // Never inside a cone it runs across (a < 0); a ray steeper than the cone's side
            // (a > 0) always crosses it, and only rounding says otherwise.
            if a < 0.0 {
                return empty;
            }
        } else {
            // The pair of roots that does not lose one of them to cancellation.
            let root = sqrt(discriminant);
            let q = -0.5 * (b + select(-root, root, b >= 0.0));
            let first = q / a;
            var second = first;
            if abs(q) > 1e-30 {
                second = c / q;
            }
            let near = min(first, second);
            let far = max(first, second);
            if a < 0.0 {
                // Across the cone: inside between the two crossings.
                low = max(low, near);
                high = min(high, far);
            } else if along_ray > 0.0 {
                // Along it, going the way it opens: inside from the second crossing on (the
                // first is the mirror image, which the plane above has cut away).
                low = max(low, far);
            } else {
                // Along it, coming back towards the apex: inside until the first crossing.
                high = min(high, near);
            }
        }
    }
    return vec2<f32>(low, high);
}

// A spot light's shadow at a point in the air: one comparison tap, where a surface takes a
// filter's worth. A beam takes sixteen of them along each ray, and it is that average which
// softens the shadow's edge.
fn beam_shadow(light: LocalLight, position: vec3<f32>, l: vec3<f32>) -> f32 {
    if light.spot.z < 0.5 {
        return 1.0;
    }
    let layer = u32(light.spot.z) - 1u;
    // The same offset towards the light the surfaces and the froxels use.
    let offset = l * length(position - light.position_range.xyz) * light.spot.w * 1.5;
    let clip = local_shadow_views.matrices[layer] * vec4<f32>(position + offset, 1.0);
    let ndc = clip.xyz / clip.w;
    let uv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
    if uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0 || ndc.z > 1.0 || ndc.z < 0.0 {
        return 1.0;
    }
    return textureSampleCompareLevel(local_shadow_maps, shadow_sampler, uv, i32(layer), ndc.z - 0.0001);
}

// What is left of the light from a point `t` along the view ray, out to the froxels' reach:
// the integrated volume's transmittance there, which is what a surface at that depth is dimmed
// by.
fn beam_transmittance(uv: vec2<f32>, view_depth: f32) -> f32 {
    @if(TIER_FULL)
    let slice = sqrt(clamp(view_depth / fog.camera.w, 0.0, 1.0));
    @if(TIER_FULL)
    return textureSampleLevel(fog_volume, sky_sampler, vec3<f32>(uv, slice), 0.0).a;
    // Never built: the froxels, and so the beams, are the Full tier's (fog.rs).
    @if(!TIER_FULL)
    return 1.0;
}

// The light one beam scatters towards the camera along the view ray through this pixel, from
// the camera out to `t_end`.
// The stretch of the view ray through this pixel that is inside a beam's cone and range, out
// to `t_end`: where it starts and ends (empty where x >= y), and in z the square of how far the
// ray passes from the lamp.
fn beam_stretch(light: LocalLight, cos_outer: f32, ray: vec3<f32>, t_end: f32) -> vec3<f32> {
    let apex = light.position_range.xyz;
    let range = light.position_range.w;
    let origin = fog.camera.xyz;
    // The light's range first -- a sphere is cheaper than a cone, and most pixels miss both.
    let co = origin - apex;
    let closest = -dot(co, ray);
    let miss_squared = max(dot(co, co) - closest * closest, 0.0);
    if miss_squared >= range * range {
        return vec3<f32>(1.0, -1.0, miss_squared);
    }
    let half_chord = sqrt(range * range - miss_squared);
    let cone = cone_interval(origin, ray, apex, light.direction.xyz, cos_outer);
    let start = max(max(closest - half_chord, 0.0), cone.x);
    let end = min(min(closest + half_chord, t_end), cone.y);
    return vec3<f32>(start, end, miss_squared);
}

fn beam_scattering(beam: FogBeam, ray: vec3<f32>, t_end: f32, frag: vec4<f32>, uv: vec2<f32>, offset: f32, samples: u32) -> vec3<f32> {
    let light = local_light(beam.light);
    let apex = light.position_range.xyz;
    let origin = fog.camera.xyz;
    let stretch = beam_stretch(light, beam.cos_outer, ray, t_end);
    let start = stretch.x;
    let end = stretch.y;
    if start >= end {
        return vec3<f32>(0.0);
    }
    let miss_squared = stretch.z;
    let closest = -dot(origin - apex, ray);
    // Equiangular: the angle the ray subtends at the light, from where the stretch starts to
    // where it ends, cut into equal steps. `closest` is how far along the ray it passes the
    // light, and `miss` by how much.
    let miss = max(sqrt(miss_squared), 1e-3);
    let first = atan2(start - closest, miss);
    let last = atan2(end - closest, miss);
    // Past the froxels' reach there is no transmittance to read, so it goes on from the last
    // slice's with the air the samples find.
    let forward = max(dot(ray, frame.camera_forward.xyz), 1e-4);
    let reach = fog.camera.w / forward;
    let transmittance_at_reach = beam_transmittance(uv, fog.camera.w);
    var optical_depth = 0.0;
    var previous = reach;
    var scattered = vec3<f32>(0.0);
    for (var i = 0u; i < samples; i++) {
        let angle = mix(first, last, (f32(i) + offset) / f32(samples));
        let t = closest + miss * tan(angle);
        let position = origin + ray * t;
        // Without fog volumes the air is the height fog's, and a sample need not find its
        // cluster to learn that there are none in it.
        var air: Air;
        if fog.counts.x == 0u {
            air = height_air(position);
        } else {
            air = air_at(position, cluster_of(frag, position));
        }
        var transmittance = 0.0;
        if t < reach {
            transmittance = beam_transmittance(uv, t * forward);
        } else {
            optical_depth += air.density * max(t - previous, 0.0);
            previous = t;
            transmittance = transmittance_at_reach * exp(-optical_depth);
        }
        if air.density <= 1e-6 {
            continue;
        }
        var arriving = light_in_air(light, position, false);
        if arriving <= 0.0 {
            continue;
        }
        let l = normalize(apex - position);
        arriving *= beam_shadow(light, position, l);
        if beam.fade > 0.0 {
            arriving *= smoothstep(0.0, beam.fade, length(position - apex));
        }
        scattered += air.albedo
            * (air.density * arriving * transmittance * fog_phase(dot(-ray, l), air.anisotropy));
    }
    // Each step is (last - first) / samples of angle, which is that over `miss` of
    // distance divided by the square of the distance to the light.
    return light.color.rgb * scattered * (beam.volumetric * (last - first) / (f32(samples) * miss));
}

@fragment
fn fs_beams(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    let uv = frag.xy * frame.screen.xy;
    let ndc = vec2<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
    let origin = fog.camera.xyz;
    let far = fog.inverse_view_proj * vec4<f32>(ndc, 1.0, 1.0);
    let ray = normalize(far.xyz / far.w - origin);
    // The ray stops at the scene's surface, and goes on past the far plane where there is
    // none: the sky is behind all of it.
    let depth = textureLoad(scene_depth, vec2<i32>(frag.xy), 0);
    var t_end = 3.0e38;
    if depth < 1.0 {
        let surface = fog.inverse_view_proj * vec4<f32>(ndc, depth, 1.0);
        t_end = length(surface.xyz / surface.w - origin);
    }
    // Interleaved gradient noise (Jimenez, 2014) and this frame's step: where in its step
    // this pixel's samples sit.
    let noise = fract(52.9829189 * fract(dot(floor(frag.xy), vec2<f32>(0.06711056, 0.00583715))));
    let offset = fract(noise + fog.jitter.w);
    // The beams this pixel's tile lists (`cs_bin_beams`), and no others.
    let tile = vec2<u32>(frag.xy) / BEAM_TILE;
    let index = tile.y * fog.beam_tiles.x + tile.x;
    let listed = beam_lists[index];
    let run = fog.beam_tiles.x * fog.beam_tiles.y + index * fog.beam_tiles.z;
    // How many of them the ray crosses, which is what shares the budget.
    var crossed = 0u;
    for (var k = 0u; k < listed; k++) {
        let beam = fog_beams[beam_lists[run + k]];
        let stretch = beam_stretch(local_light(beam.light), beam.cos_outer, ray, t_end);
        crossed += select(0u, 1u, stretch.x < stretch.y);
    }
    let samples = clamp(BEAM_SAMPLE_BUDGET / max(crossed, 1u), BEAM_MIN_SAMPLES, BEAM_SAMPLES);
    var light = vec3<f32>(0.0);
    for (var k = 0u; k < listed; k++) {
        light += beam_scattering(fog_beams[beam_lists[run + k]], ray, t_end, frag, uv, offset, samples);
    }
    return vec4<f32>(light, 0.0);
}

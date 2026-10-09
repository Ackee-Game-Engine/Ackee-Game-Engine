// Water surfaces (water.rs, Phase 52c): a body's mesh lifted by its Gerstner waves -- the same
// waves, from the same constants, that `ackee_water` evaluates on the CPU for gameplay -- and
// shaded with what the water does to light:
//
//   - reflection: the surroundings the frame's ambient path reflects (the screen, the traced
//     reflections, the probes, the sky) and the sun's glint, weighted by Fresnel;
//   - refraction (Full, WATER_REFRACTION): the scene behind the surface from a copy taken after
//     the opaque pass, bent by the surface's slope, dimmed by Beer-Lambert absorption over the
//     water it crossed and filled in by what the water scatters;
//   - without the copy (Downlevel) the water is blended over the scene instead, as opaque as the
//     body's depth seen at that angle makes it;
//   - foam where the crests fold (the surface's Jacobian) and, with the depth, along the shore.
//
// A wave's phase at the frame's time is reduced on the CPU in f64 (`b.z`), so the GPU's f32 has
// only the position's share of it to carry.

#include "common/lighting.wgsl"

const MAX_WAVES: u32 = 32u;
// Water's reflectance head on is `WATER_F0` (common/surface_state.wgsl, 0.02).
const WATER_ROUGHNESS: f32 = 0.05;

struct WaterWave {
    // x, y: unit direction of travel; z: wavenumber; w: angular frequency
    a: vec4<f32>,
    // x: amplitude; y: steepness; z: phase at this frame's time; w: unused
    b: vec4<f32>,
}

struct WaterUniform {
    // xyz: the body's origin in the world; w: 1 when its mesh follows the camera (an ocean)
    origin: vec4<f32>,
    // xy: where the camera-following mesh is centred, relative to the origin (snapped);
    // w: the rest level the underwater pass compares against, relative to the origin
    snap: vec4<f32>,
    // rgb: absorption per metre; w: the body's depth, for the Downlevel tier's thickness
    absorption: vec4<f32>,
    // rgb: what the water scatters; w: how much foam it makes, 0 to 1
    scattering: vec4<f32>,
    // x: how many waves
    counts: vec4<u32>,
    inv_view_proj: mat4x4<f32>,
    waves: array<WaterWave, 32>,
}

@group(1) @binding(0) var<uniform> water: WaterUniform;
#ifdef WATER_REFRACTION
@group(1) @binding(1) var water_scene: texture_2d<f32>;
@group(1) @binding(2) var water_depth: texture_depth_2d;
@group(1) @binding(3) var water_sampler: sampler;
#endif

struct WaterSurface {
    // Where the surface point starting at the sampled rest position is, relative to the origin
    displaced: vec3<f32>,
    normal: vec3<f32>,
    // The horizontal Jacobian: 1 for a flat sea, falling where crests fold
    jacobian: f32,
}

// The surface point that starts at rest position `p` (relative to the origin): its place, its
// normal and how folded it is, from the waves and their derivatives in closed form.
fn water_surface(p: vec2<f32>) -> WaterSurface {
    var d = vec3<f32>(0.0);
    // The displaced point's derivatives along rest x and rest z.
    var dx = vec3<f32>(1.0, 0.0, 0.0);
    var dz = vec3<f32>(0.0, 0.0, 1.0);
    let count = min(water.counts.x, MAX_WAVES);
    for (var i = 0u; i < count; i++) {
        let w = water.waves[i];
        let dir = w.a.xy;
        let k = w.a.z;
        let amplitude = w.b.x;
        let q = w.b.y;
        let theta = k * dot(dir, p) + w.b.z;
        let s = sin(theta);
        let c = cos(theta);
        d += vec3<f32>(q * amplitude * dir.x * c, amplitude * s, q * amplitude * dir.y * c);
        let qaks = q * amplitude * k * s;
        let akc = amplitude * k * c;
        dx += vec3<f32>(-qaks * dir.x * dir.x, akc * dir.x, -qaks * dir.x * dir.y);
        dz += vec3<f32>(-qaks * dir.x * dir.y, akc * dir.y, -qaks * dir.y * dir.y);
    }
    var surface: WaterSurface;
    surface.displaced = vec3<f32>(p.x, 0.0, p.y) + d;
    surface.normal = normalize(cross(dz, dx));
    surface.jacobian = dx.x * dz.z - dz.x * dx.z;
    return surface;
}

// The surface's height above rest over the point `p` (relative to the origin): the horizontal
// displacement inverted by the same four fixed-point steps the CPU takes.
fn water_height_at(p: vec2<f32>) -> f32 {
    var rest = p;
    for (var i = 0; i < 4; i++) {
        let s = water_surface(rest);
        rest = p - (s.displaced.xz - rest);
    }
    return water_surface(rest).displaced.y;
}

struct VertexOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
    // The rest position relative to the origin, for the per-pixel normal
    @location(1) rest: vec2<f32>,
    @location(2) level: f32,
}

@vertex
fn vs_water(@location(0) position: vec3<f32>) -> VertexOut {
    var rest = position.xz;
    if water.origin.w > 0.5 {
        rest += water.snap.xy;
    }
    let surface = water_surface(rest);
    let world = water.origin.xyz + vec3<f32>(surface.displaced.x, position.y + surface.displaced.y, surface.displaced.z);
    var out: VertexOut;
    out.clip = frame.view_proj * vec4<f32>(world, 1.0);
    out.world = world;
    out.rest = rest;
    out.level = position.y;
    return out;
}

// What deep water scatters back toward the eye: the light that gets in (the sky above and
// the sun through the surface) times the water's single-scattering albedo, what it scatters
// over what it absorbs and scatters together.
fn inscatter(n: vec3<f32>) -> vec3<f32> {
    let sky = sh_irradiance(vec3<f32>(0.0, 1.0, 0.0)) * max(frame.environment.x, 0.0) + frame.ambient_color.rgb;
    let sun = frame.light_color.rgb * max(-frame.light_direction.y, 0.0);
    let albedo = water.scattering.rgb / max(water.absorption.rgb + water.scattering.rgb, vec3<f32>(1e-4));
    return albedo * (sky + sun) * 0.25;
}

// The world position at a pixel and depth (0 is the near plane).
fn scene_position(uv: vec2<f32>, depth: f32) -> vec3<f32> {
    let ndc = vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, depth, 1.0);
    let world = water.inv_view_proj * ndc;
    return world.xyz / world.w;
}

@fragment
fn fs_water(in: VertexOut) -> @location(0) vec4<f32> {
    let surface = water_surface(in.rest);
    var n = surface.normal;
    let v = normalize(frame.camera_position.xyz - in.world);
    // Seen from under the surface, it is lit from the other side.
    if dot(n, v) < 0.0 {
        n = -n;
    }
    let n_dot_v = max(dot(n, v), 1e-3);
    let fresnel = WATER_F0 + (1.0 - WATER_F0) * pow(1.0 - n_dot_v, 5.0);
    let frag = in.clip;
    let reflected = ambient_specular(frag, in.world, n, v, WATER_ROUGHNESS, vec3<f32>(1.0));
    let l = -frame.light_direction.xyz;
    let glint = light_contribution(n, v, l, frame.light_color.rgb, vec3<f32>(0.0), 0.0, WATER_ROUGHNESS, vec3<f32>(WATER_F0));
    // Crest foam where the surface folds over.
    let fold = clamp((0.75 - surface.jacobian) * 2.5, 0.0, 1.0) * water.scattering.w;

#ifdef WATER_REFRACTION
    let uv = frag.xy * frame.screen.xy;
    // Bent by the surface's slope, unless what is there is in front of the water.
    var bent = uv + n.xz * 0.03;
    var depth = textureSampleLevel(water_depth, water_sampler, bent, 0);
    var behind = scene_position(bent, depth);
    if dot(behind - frame.camera_position.xyz, v) > dot(in.world - frame.camera_position.xyz, v) {
        bent = uv;
        depth = textureSampleLevel(water_depth, water_sampler, bent, 0);
        behind = scene_position(bent, depth);
    }
    let thickness = clamp(distance(behind, in.world), 0.0, 1000.0);
    let transmittance = exp(-water.absorption.rgb * thickness);
    let through = textureSampleLevel(water_scene, water_sampler, bent, 0.0).rgb;
    let refracted = through * transmittance + inscatter(n) * (vec3<f32>(1.0) - transmittance);
    // Foam along the shore, where the water is shallow.
    let shore = clamp(1.0 - thickness / 0.6, 0.0, 1.0) * water.scattering.w;
    let foam = max(fold, shore);
    let colour = mix(refracted, reflected, fresnel) + glint;
    let lit_foam = (sh_irradiance(vec3<f32>(0.0, 1.0, 0.0)) * max(frame.environment.x, 0.0) + frame.ambient_color.rgb + frame.light_color.rgb * max(l.y, 0.0)) * 0.8;
    return vec4<f32>(mix(colour, lit_foam, foam), 1.0);
#else
    // Without a copy of the scene, as opaque as the body's depth seen at this angle makes it.
    let thickness = water.absorption.w / max(n_dot_v, 0.15);
    let transmittance = exp(-water.absorption.rgb * thickness);
    // One alpha cannot dim each channel by its own amount; the channel the water takes most
    // of decides it, and the in-scattered colour carries the tint.
    let opacity = 1.0 - min(transmittance.r, min(transmittance.g, transmittance.b));
    let body = inscatter(n);
    let colour = mix(body, reflected, fresnel) + glint;
    let lit_foam = (frame.ambient_color.rgb + frame.light_color.rgb * max(l.y, 0.0)) * 0.8;
    let alpha = clamp(max(opacity, fresnel) + fold, 0.0, 1.0);
    return vec4<f32>(mix(colour, lit_foam, fold), alpha);
#endif
}

// Under the surface (water.rs, Phase 52d): a full-screen pass for the body the camera is in.
// A pixel whose near-plane point is under the surface sees through water all the way to what
// it shows, and is fogged by it; one above the waterline is left alone, so the line where the
// surface crosses the lens splits the frame exactly.
@vertex
fn vs_underwater(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    return vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
}

@fragment
fn fs_underwater(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    let uv = frag.xy * frame.screen.xy;
    let near = scene_position(uv, 0.0);
    let rest = near.xz - water.origin.xz;
    let surface = water.origin.y + water.snap.w + water_height_at(rest);
    if near.y > surface {
        discard;
    }
#ifdef WATER_REFRACTION
    let depth = textureSampleLevel(water_depth, water_sampler, uv, 0);
    let distance = min(length(scene_position(uv, depth) - frame.camera_position.xyz), 500.0);
#else
    // Without the depth, as far as the water lets anything be seen.
    let distance = 60.0;
#endif
    let extinction = water.absorption.rgb + water.scattering.rgb;
    let transmittance = exp(-extinction * distance);
    let haze = inscatter(vec3<f32>(0.0, 1.0, 0.0));
    let opacity = 1.0 - (transmittance.r + transmittance.g + transmittance.b) / 3.0;
    return vec4<f32>(haze, opacity);
}

// The CPU check (water.rs's tests): the surface's height over each point, as the GPU has it.
@group(2) @binding(0) var<storage, read> probe_points: array<vec2<f32>>;
@group(2) @binding(1) var<storage, read_write> probe_heights: array<f32>;

@compute @workgroup_size(64)
fn cs_heights(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= arrayLength(&probe_points) {
        return;
    }
    probe_heights[id.x] = water_height_at(probe_points[id.x]);
}

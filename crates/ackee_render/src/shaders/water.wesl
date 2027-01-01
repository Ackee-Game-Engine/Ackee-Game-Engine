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
//   - foam where the crests fold (the surface's Jacobian) and, with the depth, along the shore;
//   - on an ocean on the Full tier, the FFT ocean's short waves (water_fft.wgsl, Phase 52b)
//     over the Gerstner swell: their displacement near the camera, their slopes in the normal
//     and their derivatives in the Jacobian. Visual only, as everything here is: the CPU's water
//     is the Gerstner surface alone.
//
// A wave's phase at the frame's time is reduced on the CPU in f64 (`b.z`), so the GPU's f32 has
// only the position's share of it to carry.

import package::common::lighting::{ambient_specular, light_contribution, sh_irradiance};
import package::common::frame::frame;
import package::common::surface_state::WATER_F0;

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
    // x: how hard rain is falling on it, 0 to 1; y: the rings' clock, seconds
    rain: vec4<f32>,
    // x: how strong the ripples over the waves are; y: the way the waves mostly run, radians
    // from +X towards +Z; z: the waves' significant height, metres
    detail: vec4<f32>,
    // The ripple field (Full): xy, its corner's world XZ; z, how wide it is; w, 1 when it runs
    ripple: vec4<f32>,
    // The FFT ocean (Full): xyz, one over each cascade's tile, metres; w, 1 when this body
    // wears it
    fft: vec4<f32>,
    // Ground the ocean is kept off (ABI 1.61): xy, its mask's corner relative to the origin;
    // z, metres a cell; w, 1 when there is any
    dry: vec4<f32>,
    inv_view_proj: mat4x4<f32>,
    waves: array<WaterWave, 32>,
}

@group(1) @binding(0) var<uniform> water: WaterUniform;
@if(WATER_REFRACTION)
@group(1) @binding(1) var water_scene: texture_2d<f32>;
@if(WATER_REFRACTION)
@group(1) @binding(2) var water_depth: texture_depth_2d;
@if(WATER_REFRACTION)
@group(1) @binding(3) var water_sampler: sampler;
@if(WATER_REFRACTION)
@group(1) @binding(4) var water_ripples: texture_2d<f32>;
@if(WATER_REFRACTION)
@group(1) @binding(5) var water_fft_displacement: texture_2d_array<f32>;
@if(WATER_REFRACTION)
@group(1) @binding(6) var water_fft_slopes: texture_2d_array<f32>;
@if(WATER_REFRACTION)
@group(1) @binding(7) var water_fft_sampler: sampler;

// 1 in the cells of ground the ocean is kept off.
@group(1) @binding(8) var water_dry: texture_2d<f32>;

struct WaterSurface {
    // Where the surface point starting at the sampled rest position is, relative to the origin
    displaced: vec3<f32>,
    normal: vec3<f32>,
    // The horizontal Jacobian: 1 for a flat sea, falling where crests fold
    jacobian: f32,
    // What it is made of: the displaced x along rest x, z along rest z, and x along rest z
    derivatives: vec3<f32>,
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
    surface.derivatives = vec3<f32>(dx.x, dz.z, dx.z);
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

// Four numbers in 0..1 for a cell of the rain-ring grid.
fn ripple_hash(c: vec2<f32>) -> vec4<f32> {
    let q = vec4<f32>(dot(c, vec2<f32>(127.1, 311.7)), dot(c, vec2<f32>(269.5, 183.3)), dot(c, vec2<f32>(419.2, 371.9)), dot(c, vec2<f32>(113.5, 271.9)));
    return fract(sin(q) * 43758.5453);
}

// Rain rings (Phase 52g): the slope the rings that drops make add at rest position `p`. A
// drop lands in a cell of the grid every so often, at a place the cell's hash gives; its ring
// spreads and fades before the next. Lighter rain rings fewer of the cells.
fn rain_ripples(p: vec2<f32>, t: f32, intensity: f32) -> vec2<f32> {
    let cell = 0.6;
    let base = floor(p / cell);
    var slope = vec2<f32>(0.0);
    for (var j = -1; j <= 1; j++) {
        for (var i = -1; i <= 1; i++) {
            let c = base + vec2<f32>(f32(i), f32(j));
            let h = ripple_hash(c);
            if h.w > intensity {
                continue;
            }
            let centre = (c + 0.2 + 0.6 * h.xy) * cell;
            let age = fract(t * (0.8 + 0.4 * h.z) + h.z);
            let to = p - centre;
            let r = length(to);
            let x = (r - age * cell * 0.9) / 0.03;
            let ring = sin(x * 3.14159) * exp(-x * x) * (1.0 - age);
            slope += to / max(r, 1e-4) * ring;
        }
    }
    return slope * 0.35;
}

// Ripples over the waves (Phase 52b): three bands of short waves, about six, two and half a
// metre long, running roughly the way the sea does. Their slope only, for the normal: they are
// drawn and never queried, so gameplay's water is the Gerstner surface alone.
fn detail_slope(p: vec2<f32>, t: f32) -> vec2<f32> {
    let lengths = array<f32, 3>(6.0, 1.7, 0.45);
    let turns = array<f32, 3>(-0.45, 0.1, 0.5);
    var slope = vec2<f32>(0.0);
    for (var band = 0; band < 3; band++) {
        let k = 6.2831853 / lengths[band];
        let omega = sqrt(9.81 * k);
        for (var j = 0; j < 3; j++) {
            let angle = water.detail.y + turns[j] + f32(band) * 0.7;
            let d = vec2<f32>(cos(angle), sin(angle));
            let theta = k * dot(d, p) - omega * t + f32(band * 3 + j) * 1.618;
            // Each band as steep as the others: amplitude times wavenumber is fixed.
            slope += d * (0.05 * cos(theta));
        }
    }
    return slope * water.detail.x;
}

// The ripples carried along by flowing water: two copies a half-cycle apart, each dragged
// downstream and reset in turn, crossfaded so neither reset shows (two-phase advection).
fn flowing_slope(p: vec2<f32>, flow: vec2<f32>, t: f32) -> vec2<f32> {
    if dot(flow, flow) < 1e-4 {
        return detail_slope(p, t);
    }
    let period = 2.0;
    let a = fract(t / period);
    let b = fract(t / period + 0.5);
    let sa = detail_slope(p - flow * a * period, t);
    let sb = detail_slope(p - flow * b * period + vec2<f32>(3.7, 1.3), t);
    return mix(sa, sb, abs(1.0 - 2.0 * a));
}

// Caustics (Phase 52d, Full): the bright web light focused by the waves throws on what lies
// under them, from a warped pattern that drifts with time.
fn caustics(p: vec2<f32>, t: f32) -> f32 {
    var q = p * 0.9;
    var light = 0.0;
    for (var i = 0; i < 3; i++) {
        let fi = f32(i);
        q += vec2<f32>(sin(q.y * 1.3 + t * 0.7 + fi), cos(q.x * 1.1 - t * 0.6 + fi * 2.1)) * 0.5;
        light += pow(1.0 - abs(sin(q.x) * cos(q.y)), 6.0);
    }
    return light / 3.0;
}

// Where a world point falls in the ripple field, or outside 0..1 where the field is not.
@if(WATER_REFRACTION)
fn ripple_uv(world_xz: vec2<f32>) -> vec2<f32> {
    if water.ripple.w < 0.5 {
        return vec2<f32>(-1.0);
    }
    return (world_xz - water.ripple.xy) / water.ripple.z;
}

@if(WATER_REFRACTION)
fn ripple_inside(uv: vec2<f32>) -> bool {
    return all(uv > vec2<f32>(0.0)) && all(uv < vec2<f32>(1.0));
}

// The FFT ocean's short waves at rest position `p` (Phase 52b), each cascade weighted.
@if(WATER_REFRACTION)
struct FftDetail {
    displacement: vec3<f32>,
    // dh/dx, dh/dz
    slope: vec2<f32>,
    // dDx/dx, dDz/dz, dDx/dz
    derivatives: vec3<f32>,
}

// Texels of a cascade's tile along each side (FFT_SIZE in ackee_water::spectrum).
@if(WATER_REFRACTION)
const WATER_FFT_SIZE: f32 = 128.0;

@if(WATER_REFRACTION)
fn fft_detail(p: vec2<f32>, weights: vec3<f32>) -> FftDetail {
    var out: FftDetail;
    out.displacement = vec3<f32>(0.0);
    out.slope = vec2<f32>(0.0);
    out.derivatives = vec3<f32>(0.0);
    for (var c = 0; c < 3; c++) {
        let w = weights[c];
        if w <= 0.0 {
            continue;
        }
        // Tile point i sits at i / N of the way across, at its texel's centre; the sampler
        // repeats, so the tiles join without a seam.
        let uv = p * water.fft[c] + vec2<f32>(0.5 / WATER_FFT_SIZE);
        let d = textureSampleLevel(water_fft_displacement, water_fft_sampler, uv, c, 0.0);
        let s = textureSampleLevel(water_fft_slopes, water_fft_sampler, uv, c, 0.0);
        out.displacement += d.xyz * w;
        out.slope += s.xy * w;
        out.derivatives += vec3<f32>(s.z, s.w, d.w) * w;
    }
    return out;
}

// How much of each cascade a point `range` metres away shows: all of it out to twenty of its
// tiles, none past forty, before its waves are finer than the pixels and only shimmer.
@if(WATER_REFRACTION)
fn fft_weights(range: f32) -> vec3<f32> {
    return clamp(vec3<f32>(2.0) - range * water.fft.xyz / 20.0, vec3<f32>(0.0), vec3<f32>(1.0));
}

struct VertexOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
    // The rest position relative to the origin, for the per-pixel normal
    @location(1) rest: vec2<f32>,
    @location(2) level: f32,
    // The water's flow there, m/s
    @location(3) flow: vec2<f32>,
    // How white what pours in makes the water, 0 to 1, or 2 for water in the air (ABI 1.61)
    @location(4) foam: f32,
}

@vertex
fn vs_water(@location(0) position: vec3<f32>, @location(1) flow: vec2<f32>, @location(2) foam: f32) -> VertexOut {
    var rest = position.xz;
    if water.origin.w > 0.5 {
        rest += water.snap.xy;
    }
    let surface = water_surface(rest);
    var world = water.origin.xyz + vec3<f32>(surface.displaced.x, position.y + surface.displaced.y, surface.displaced.z);
    // The FFT ocean's longest short waves lift the surface near the camera, where the mesh is
    // fine enough to carry them; farther out they are in the normal alone.
    @if(WATER_REFRACTION)
    if water.fft.w > 0.5 {
        let near = clamp(1.0 - distance(frame.camera_position.xyz, world) / 60.0, 0.0, 1.0);
        if near > 0.0 {
            world += fft_detail(rest, vec3<f32>(near, 0.0, 0.0)).displacement;
        }
    }
    // The ripples and wakes lift the surface too (visual only: the CPU never sees them).
    @if(WATER_REFRACTION)
    let ripple = ripple_uv(world.xz);
    @if(WATER_REFRACTION)
    if ripple_inside(ripple) {
        world.y += textureSampleLevel(water_ripples, water_sampler, ripple, 0.0).x;
    }
    var out: VertexOut;
    out.clip = frame.view_proj * vec4<f32>(world, 1.0);
    out.world = world;
    out.rest = rest;
    out.level = position.y;
    out.flow = flow;
    out.foam = foam;
    return out;
}

// Whether the ocean is kept off the ground there.
fn is_dry(world_xz: vec2<f32>) -> bool {
    if water.dry.w < 0.5 {
        return false;
    }
    let cell = vec2<i32>(floor((world_xz - water.origin.xz - water.dry.xy) / water.dry.z));
    let size = vec2<i32>(textureDimensions(water_dry));
    if any(cell < vec2<i32>(0)) || any(cell >= size) {
        return false;
    }
    return textureLoad(water_dry, cell, 0).x > 0.5;
}

// Smooth noise, 0 to 1.
fn water_noise(p: vec2<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);
    let a = ripple_hash(i).x;
    let b = ripple_hash(i + vec2<f32>(1.0, 0.0)).x;
    let c = ripple_hash(i + vec2<f32>(0.0, 1.0)).x;
    let d = ripple_hash(i + vec2<f32>(1.0, 1.0)).x;
    return mix(mix(a, b, u.x), mix(c, d, u.x), u.y);
}

// How white the churned water is at a point: broken up, and carried along with the flow.
fn churned(p: vec2<f32>, flow: vec2<f32>, t: f32, foam: f32) -> f32 {
    if foam <= 0.0 {
        return 0.0;
    }
    let period = 2.0;
    let a = fract(t / period);
    let b = fract(t / period + 0.5);
    let na = water_noise((p - flow * a * period) * 2.3) * 0.6 + water_noise((p - flow * a * period) * 6.1) * 0.4;
    let nb = water_noise((p - flow * b * period) * 2.3 + 17.0) * 0.6 + water_noise((p - flow * b * period) * 6.1 + 31.0) * 0.4;
    let n = mix(na, nb, abs(1.0 - 2.0 * a));
    return smoothstep(1.0 - foam, 1.35 - foam * 0.6, n + 0.15 * foam);
}

// How much of a pixel of falling water is white: streaks that run down with it.
fn falling(world: vec3<f32>, t: f32) -> f32 {
    let across = (world.x + world.z) * 5.0;
    let down = world.y * 0.6 + t * 4.0;
    let n = water_noise(vec2<f32>(across, down)) * 0.6 + water_noise(vec2<f32>(across * 2.7, down * 1.9)) * 0.4;
    return 0.35 + 0.6 * smoothstep(0.25, 0.75, n);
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

// Light through the thin tops of the crests (Phase 52c): the sun behind a wave shows through
// it in the water's colour, the more the higher the crest stands.
fn crest_glow(in: VertexOut, v: vec3<f32>, l: vec3<f32>) -> vec3<f32> {
    let height = in.world.y - water.origin.y - in.level;
    let crest = clamp(height / max(water.detail.z, 0.05), 0.0, 1.0);
    let behind = pow(max(dot(-v, l), 0.0), 4.0);
    let albedo = water.scattering.rgb / max(water.absorption.rgb + water.scattering.rgb, vec3<f32>(1e-4));
    return albedo * frame.light_color.rgb * behind * crest * 0.5;
}

@fragment
fn fs_water(in: VertexOut) -> @location(0) vec4<f32> {
    if is_dry(in.world.xz) {
        discard;
    }
    let surface = water_surface(in.rest);
    var n = surface.normal;
    let t = water.rain.y;
    let range = distance(frame.camera_position.xyz, in.world);
    @if(WATER_REFRACTION)
    var jacobian = surface.jacobian;
    @if(WATER_REFRACTION)
    if water.fft.w > 0.5 {
        // The FFT ocean's short waves (Phase 52b): their slope bends the normal, and their
        // displacement's derivatives fold the surface along with the swell's.
        let detail = fft_detail(in.rest, fft_weights(range));
        n = normalize(n - vec3<f32>(detail.slope.x, 0.0, detail.slope.y));
        let g = surface.derivatives;
        let xz = g.z + detail.derivatives.z;
        jacobian = (g.x + detail.derivatives.x) * (g.y + detail.derivatives.y) - xz * xz;
    } else {
        // The ripples, fading over the distance they would only shimmer at.
        let fine = clamp(1.0 - range / 300.0, 0.0, 1.0);
        if fine > 0.0 {
            let ripple = flowing_slope(in.rest, in.flow, t) * fine;
            n = normalize(n - vec3<f32>(ripple.x, 0.0, ripple.y));
        }
    }
    @if(!WATER_REFRACTION)
    let jacobian = surface.jacobian;
    // Ripples and wakes: their slope bends the normal, and where they stand tall they foam.
    @if(WATER_REFRACTION)
    var ripple_foam = 0.0;
    @if(WATER_REFRACTION)
    let ripple = ripple_uv(in.world.xz);
    @if(WATER_REFRACTION)
    if ripple_inside(ripple) {
        let texel = 1.0 / vec2<f32>(textureDimensions(water_ripples));
        let h = textureSampleLevel(water_ripples, water_sampler, ripple, 0.0).x;
        let hx = textureSampleLevel(water_ripples, water_sampler, ripple + vec2<f32>(texel.x, 0.0), 0.0).x
            - textureSampleLevel(water_ripples, water_sampler, ripple - vec2<f32>(texel.x, 0.0), 0.0).x;
        let hz = textureSampleLevel(water_ripples, water_sampler, ripple + vec2<f32>(0.0, texel.y), 0.0).x
            - textureSampleLevel(water_ripples, water_sampler, ripple - vec2<f32>(0.0, texel.y), 0.0).x;
        let cell = water.ripple.z * texel.x;
        n = normalize(n - vec3<f32>(hx, 0.0, hz) / (2.0 * cell));
        ripple_foam = clamp(abs(h) * 8.0 - 0.15, 0.0, 1.0);
    }
    // Rain rings, likewise.
    let near = clamp(1.0 - range / 40.0, 0.0, 1.0);
    if water.rain.x > 0.0 && near > 0.0 {
        let ripple = rain_ripples(in.rest, t, water.rain.x) * near;
        n = normalize(n - vec3<f32>(ripple.x, 0.0, ripple.y));
    }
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
    let fold = clamp((0.75 - jacobian) * 2.5, 0.0, 1.0) * water.scattering.w;
    // What pours in (ABI 1.61): white where it lands, and streaked on its way down.
    let airborne = in.foam > 1.5;
    var white = 0.0;
    if airborne {
        white = falling(in.world, t);
    } else {
        white = churned(in.rest, in.flow, t, in.foam);
    }

    @if(WATER_REFRACTION)
    let uv = frag.xy * frame.screen.xy;
    // Bent by the surface's slope, unless what is there is in front of the water.
    @if(WATER_REFRACTION)
    var bent = uv + n.xz * 0.03;
    @if(WATER_REFRACTION)
    var depth = textureSampleLevel(water_depth, water_sampler, bent, 0);
    @if(WATER_REFRACTION)
    var behind = scene_position(bent, depth);
    @if(WATER_REFRACTION)
    if dot(behind - frame.camera_position.xyz, v) > dot(in.world - frame.camera_position.xyz, v) {
        bent = uv;
        depth = textureSampleLevel(water_depth, water_sampler, bent, 0);
        behind = scene_position(bent, depth);
    }
    @if(WATER_REFRACTION)
    let thickness = clamp(distance(behind, in.world), 0.0, 1000.0);
    @if(WATER_REFRACTION)
    let transmittance = exp(-water.absorption.rgb * thickness);
    @if(WATER_REFRACTION)
    var through = textureSampleLevel(water_scene, water_sampler, bent, 0.0).rgb;
    // Caustics on what lies under the surface, fading with the water above it.
    @if(WATER_REFRACTION)
    let under = in.world.y - behind.y;
    @if(WATER_REFRACTION)
    if under > 0.0 {
        let sun = max(-frame.light_direction.y, 0.0);
        let fade = exp(-water.absorption.g * under) * sun;
        through *= 1.0 + 1.5 * caustics(behind.xz, t) * fade;
    }
    @if(WATER_REFRACTION)
    let refracted = through * transmittance + inscatter(n) * (vec3<f32>(1.0) - transmittance)
        + crest_glow(in, v, l);
    // Foam along the shore, where the water is shallow.
    @if(WATER_REFRACTION)
    let shore = clamp(1.0 - thickness / 0.6, 0.0, 1.0) * water.scattering.w;
    @if(WATER_REFRACTION)
    let foam = max(max(max(fold, shore), ripple_foam * water.scattering.w), white);
    @if(WATER_REFRACTION)
    let colour = mix(refracted, reflected, fresnel) + glint;
    @if(WATER_REFRACTION)
    let lit_foam = (sh_irradiance(vec3<f32>(0.0, 1.0, 0.0)) * max(frame.environment.x, 0.0) + frame.ambient_color.rgb + frame.light_color.rgb * max(l.y, 0.0)) * 0.8;
    // Water in the air is thin: what is behind it shows between the streaks.
    @if(WATER_REFRACTION)
    if airborne {
        return vec4<f32>(mix(textureSampleLevel(water_scene, water_sampler, uv, 0.0).rgb, lit_foam, white), 1.0);
    }
    @if(WATER_REFRACTION)
    return vec4<f32>(mix(colour, lit_foam, foam), 1.0);
    // Without a copy of the scene, as opaque as the body's depth seen at this angle makes it.
    @if(!WATER_REFRACTION)
    let thickness = water.absorption.w / max(n_dot_v, 0.15);
    @if(!WATER_REFRACTION)
    let transmittance = exp(-water.absorption.rgb * thickness);
    // One alpha cannot dim each channel by its own amount; the channel the water takes most
    // of decides it, and the in-scattered colour carries the tint.
    @if(!WATER_REFRACTION)
    let opacity = 1.0 - min(transmittance.r, min(transmittance.g, transmittance.b));
    @if(!WATER_REFRACTION)
    let body = inscatter(n) + crest_glow(in, v, l);
    @if(!WATER_REFRACTION)
    let colour = mix(body, reflected, fresnel) + glint;
    @if(!WATER_REFRACTION)
    let lit_foam = (frame.ambient_color.rgb + frame.light_color.rgb * max(l.y, 0.0)) * 0.8;
    @if(!WATER_REFRACTION)
    if airborne {
        return vec4<f32>(lit_foam, white);
    }
    @if(!WATER_REFRACTION)
    let foam = max(fold, white);
    @if(!WATER_REFRACTION)
    let alpha = clamp(max(opacity, fresnel) + foam, 0.0, 1.0);
    @if(!WATER_REFRACTION)
    return vec4<f32>(mix(colour, lit_foam, foam), alpha);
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
    @if(WATER_REFRACTION)
    let depth = textureSampleLevel(water_depth, water_sampler, uv, 0);
    @if(WATER_REFRACTION)
    let distance = min(length(scene_position(uv, depth) - frame.camera_position.xyz), 500.0);
    // Without the depth, as far as the water lets anything be seen.
    @if(!WATER_REFRACTION)
    let distance = 60.0;
    let extinction = water.absorption.rgb + water.scattering.rgb;
    let transmittance = exp(-extinction * distance);
    // Light shafts: the haze brightens looking toward the sun, as the light the water scatters
    // forward does.
    let towards = normalize(scene_position(uv, 1e-4) - frame.camera_position.xyz);
    let shaft = pow(max(dot(towards, -frame.light_direction.xyz), 0.0), 8.0);
    let haze = inscatter(vec3<f32>(0.0, 1.0, 0.0)) * (1.0 + 2.0 * shaft);
    let opacity = 1.0 - (transmittance.r + transmittance.g + transmittance.b) / 3.0;
    return vec4<f32>(haze, opacity);
}

// The ripple field's step (Phase 52e, Full): a height and a velocity per cell around the
// camera, moved on by the wave equation, kicked down where the movers are and faded at the
// field's edge so nothing reflects off it. Each cell reads its old self `shift` cells over,
// which is how the field follows the camera.
@if(WATER_REFRACTION)
struct RippleStep {
    shift: vec4<i32>,
    // x: seconds; y: speed; z: damping; w: how many movers
    params: vec4<f32>,
    // xy: world XZ of the corner; z: metres a cell
    origin: vec4<f32>,
    // xy: world XZ; z: radius; w: how hard it pushes
    movers: array<vec4<f32>, 32>,
}

@if(WATER_REFRACTION)
@group(3) @binding(0) var<uniform> ripple_step: RippleStep;
@if(WATER_REFRACTION)
@group(3) @binding(1) var ripple_prev: texture_2d<f32>;
@if(WATER_REFRACTION)
@group(3) @binding(2) var ripple_next: texture_storage_2d<rgba16float, write>;

@if(WATER_REFRACTION)
fn ripple_load(q: vec2<i32>, size: vec2<i32>) -> vec2<f32> {
    if any(q < vec2<i32>(0)) || any(q >= size) {
        return vec2<f32>(0.0);
    }
    return textureLoad(ripple_prev, q, 0).xy;
}

@if(WATER_REFRACTION)
@compute @workgroup_size(8, 8)
fn cs_ripples(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = vec2<i32>(textureDimensions(ripple_prev));
    let p = vec2<i32>(id.xy);
    if any(p >= size) {
        return;
    }
    let src = p + ripple_step.shift.xy;
    let c = ripple_load(src, size);
    let laplacian = ripple_load(src + vec2<i32>(1, 0), size).x + ripple_load(src - vec2<i32>(1, 0), size).x
        + ripple_load(src + vec2<i32>(0, 1), size).x + ripple_load(src - vec2<i32>(0, 1), size).x
        - 4.0 * c.x;
    let dt = ripple_step.params.x;
    let speed = ripple_step.params.y;
    let cell = ripple_step.origin.z;
    var v = (c.y + speed * speed * laplacian / (cell * cell) * dt) * ripple_step.params.z;
    let world = ripple_step.origin.xy + (vec2<f32>(p) + 0.5) * cell;
    let count = u32(ripple_step.params.w);
    for (var i = 0u; i < min(count, 32u); i++) {
        let m = ripple_step.movers[i];
        let d = distance(world, m.xy);
        if d < m.z {
            let f = 1.0 - d / m.z;
            v -= m.w * f * f * dt * 4.0;
        }
    }
    let edge = f32(min(min(p.x, p.y), min(size.x - 1 - p.x, size.y - 1 - p.y)));
    let fade = clamp(edge / 16.0, 0.0, 1.0);
    let h = (c.x + v * dt) * fade;
    textureStore(ripple_next, p, vec4<f32>(h, v * fade, 0.0, 0.0));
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

// The FFT check (water.rs's tests): the FFT ocean's height over each point through the same
// sampling the surface is drawn with, each cascade's in x, y and z and their sum in w.
@if(WATER_REFRACTION)
@group(2) @binding(2) var<storage, read_write> probe_fft: array<vec4<f32>>;

@if(WATER_REFRACTION)
@compute @workgroup_size(64)
fn cs_fft_probe(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= arrayLength(&probe_points) {
        return;
    }
    let p = probe_points[id.x];
    let a = fft_detail(p, vec3<f32>(1.0, 0.0, 0.0)).displacement.y;
    let b = fft_detail(p, vec3<f32>(0.0, 1.0, 0.0)).displacement.y;
    let c = fft_detail(p, vec3<f32>(0.0, 0.0, 1.0)).displacement.y;
    probe_fft[id.x] = vec4<f32>(a, b, c, fft_detail(p, vec3<f32>(1.0)).displacement.y);
}

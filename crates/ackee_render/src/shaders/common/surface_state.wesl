// The surface state (surface_state.rs): how wet the ground is, how deep the snow lies, what
// has walked through it and where the water pools, as one array texture around the camera,
// and what wet and snowy do to a surface once it is read.
//
// The state is the CPU's. `ackee_engine::surface::SurfaceGrid` advances a 2 m cell a tick from
// the cooked sky-exposure maps, the weather and the drying; this reads a picture of it and
// nothing else. Layer 0 is R wetness, G snow depth over MAX_SNOW_DEPTH, B the track
// depression and A the baked puddle mask; layer 1's R is the baked sky exposure, which only a
// debug view reads.
//
// `frame.surface.w` is texels across and is zero when a scene has no surface state. Every
// function below returns nothing in that case, and the shaders test it before they call: a
// scene with no weather takes exactly the path it took before there was any.
//
// Tiers (ADR 0015): both read the same 256-texel window, both draw the same wet surfaces,
// puddles, snow and tracks. The Full tier reads it texel for texel (2 m) with two octaves of
// noise over it and rings from the rain in its puddles; the Downlevel tier snaps the lookup to
// DOWNLEVEL_SURFACE_STEP texels (4 m), takes one octave, and ripples its puddles from the wind
// alone.

import package::common::frame::{environment_sampler, frame};

// Layer 0: wetness, snow, track, puddle mask. Layer 1: the baked sky exposure in R.
@group(0) @binding(31) var surface_state: texture_2d_array<f32>;

const SURFACE_LAYER_STATE: i32 = 0;
const SURFACE_LAYER_EXPOSURE: i32 = 1;
// Phase 53f: R the open-sky snow over MAX_SNOW_DEPTH, G the mud's rut, B and A the top of the
// static world over the cell (surface_top below). Zero where the scene's surfaces do none of
// it, which is every scene without a `surfaces` section.
const SURFACE_LAYER_DETAIL: i32 = 2;
// Phase 53f: R the deep snow's surface over the ground, over DEEP_SNOW_PACK_MAX, a quarter of a
// metre a texel round the window's centre.
const SURFACE_LAYER_DEEP: i32 = 3;
// MUD_DEPTH and DEEP_PACK_MAX in ackee_engine::surface_details.
const MUD_DEPTH: f32 = 0.08;
const DEEP_SNOW_PACK_MAX: f32 = 2.0;
// How far below the top of the world a face may be and still be the top: half a metre takes
// the slope of a roof across a two-metre cell.
const SURFACE_TOP_TOLERANCE: f32 = 0.5;

// The deepest snow the grid records, in metres (MAX_SNOW_DEPTH in ackee_engine::surface). The
// G channel is a fraction of it.
const MAX_SNOW_DEPTH: f32 = 0.5;

// What the shaders get back from one lookup.
struct SurfaceState {
    // 0 to 1.
    wetness: f32,
    // Snow depth as a fraction of MAX_SNOW_DEPTH.
    snow: f32,
    // How far the ground has been trodden down, 0 to 1 of the snow that is there.
    track: f32,
    // The cooked puddle mask: how much of a hollow this is.
    puddle: f32,
    // 1 where there is any surface state at all, 0 where a scene has none. Ground beyond the
    // window answers from its nearest edge cell, exactly as `SurfaceGrid::wetness_at` does on
    // the CPU: a hard cut at 256 m would be a ring of dry ground round the camera.
    inside: f32,
};

fn surface_state_none() -> SurfaceState {
    var s: SurfaceState;
    s.wetness = 0.0;
    s.snow = 0.0;
    s.track = 0.0;
    s.puddle = 0.0;
    s.inside = 0.0;
    return s;
}

// Whether the scene has any surface state at all.
fn surface_state_present() -> bool {
    @if(LEAN)
    return false;
    @if(!LEAN)
    return frame.surface.w > 0.0;
}

// Where a world position lands in the window, in texels.
fn surface_texel(world_xz: vec2<f32>) -> vec2<f32> {
    return (world_xz - frame.surface.xy) / frame.surface.z;
}

// Whether a world position is inside the window the grid covers. The shading does not care --
// outside it reads the nearest edge cell -- but the debug views do, because "the grid does not
// reach here" and "the grid says nothing is here" are different answers.
fn surface_inside(world_xz: vec2<f32>) -> bool {
    let across = frame.surface.w;
    let texel = surface_texel(world_xz);
    return surface_state_present()
        && texel.x >= 0.0
        && texel.y >= 0.0
        && texel.x < across
        && texel.y < across;
}

// The state under a world position.
fn surface_at(world_xz: vec2<f32>) -> SurfaceState {
    if !surface_state_present() {
        return surface_state_none();
    }
    let across = frame.surface.w;
    var texel = surface_texel(world_xz);
    // The tier's resolution: blocks of DOWNLEVEL_SURFACE_STEP texels, sampled at their centre,
    // which is the 4 m the rain occlusion map works at here.
    @if(!TIER_FULL)
    texel = (floor(texel / 2.0) + 0.5) * 2.0;
    // Clamped to the edge texels rather than cut off, which is what the CPU's own sampler does
    // and what keeps the far ground from ending in a ring.
    texel = clamp(texel, vec2<f32>(0.5), vec2<f32>(across - 0.5));
    let sample = textureSampleLevel(
        surface_state,
        environment_sampler,
        texel / across,
        SURFACE_LAYER_STATE,
        0.0,
    );
    var s: SurfaceState;
    s.wetness = sample.r;
    s.snow = sample.g;
    s.track = sample.b;
    s.puddle = sample.a;
    s.inside = 1.0;
    return s;
}

// Phase 53f's detail under a world position: the open-sky snow and the rut, filtered, and the
// top of the static world over its cell, unfiltered (a height is not blended) -- `w` is a
// height in metres, or -1e30 where nothing is known, which is every texel of a scene without
// `surfaces`.
fn surface_detail_at(world_xz: vec2<f32>) -> vec4<f32> {
    if !surface_state_present() {
        return vec4<f32>(0.0, 0.0, 0.0, -1.0e30);
    }
    let across = frame.surface.w;
    let texel = clamp(surface_texel(world_xz), vec2<f32>(0.5), vec2<f32>(across - 0.5));
    let filtered = textureSampleLevel(
        surface_state,
        environment_sampler,
        texel / across,
        SURFACE_LAYER_DETAIL,
        0.0,
    );
    let cell = vec2<i32>(floor(texel));
    let raw = textureLoad(surface_state, cell, SURFACE_LAYER_DETAIL, 0);
    let steps = round(raw.b * 255.0) * 256.0 + round(raw.a * 255.0);
    var top = -1.0e30;
    if steps > 0.5 {
        top = steps / 32.0 - 1024.0;
    }
    return vec4<f32>(filtered.r, filtered.g, 0.0, top);
}

// The baked sky exposure under a world position, 1 outside the window (open sky is what a
// grid that does not reach assumes). DebugView::SkyExposure and nothing else.
fn surface_exposure_at(world_xz: vec2<f32>) -> f32 {
    if !surface_state_present() {
        return 1.0;
    }
    if !surface_inside(world_xz) {
        return 1.0;
    }
    let across = frame.surface.w;
    let texel = clamp(surface_texel(world_xz), vec2<f32>(0.5), vec2<f32>(across - 0.5));
    return textureSampleLevel(
        surface_state,
        environment_sampler,
        texel / across,
        SURFACE_LAYER_EXPOSURE,
        0.0,
    ).r;
}

// How far the ground has been trodden down here, in metres: the track depression over the snow
// that is there to be pressed into. This is what the terrain's vertex stage lowers by, and the
// fragment stages tilt their normals by the slope of.
fn surface_depression(s: SurfaceState) -> f32 {
    return s.track * s.snow * MAX_SNOW_DEPTH;
}

// A hash of a lattice point in [0, 1], in integer arithmetic so every GPU agrees (the same
// construction terrain.wgsl's macro variation uses).
fn surface_hash(p: vec2<i32>) -> f32 {
    var h = (bitcast<u32>(p.x) * 0x8da6b343u) ^ (bitcast<u32>(p.y) * 0xd8163841u);
    h = (h ^ (h >> 15u)) * 0x2c1b3c6du;
    h = h ^ (h >> 12u);
    return f32(h & 0xffffu) / 65535.0;
}

fn surface_value_noise(p: vec2<f32>) -> f32 {
    let base = floor(p);
    let f = p - base;
    let c = vec2<i32>(base);
    let u = f * f * (3.0 - 2.0 * f);
    let a = surface_hash(c);
    let b = surface_hash(c + vec2<i32>(1, 0));
    let d = surface_hash(c + vec2<i32>(0, 1));
    let e = surface_hash(c + vec2<i32>(1, 1));
    return mix(mix(a, b, u.x), mix(d, e, u.x), u.y);
}

// The fine noise that keeps a 2 m grid from reading as 2 m blocks: one octave at about three
// metres on every tier, a second at about two thirds of a metre on the Full tier.
fn surface_noise(world: vec3<f32>) -> f32 {
    let coarse = surface_value_noise(world.xz / 2.9);
    @if(TIER_FULL)
    return coarse * 0.65 + surface_value_noise(world.xz / 0.7 + 17.3) * 0.35;
    @if(!TIER_FULL)
    return coarse;
}

// Moves the edge of a wet patch or a snow line about with the noise, leaving nothing and
// everything alone: zero stays dry and one stays covered, and only the middle is ragged.
fn surface_shape(value: f32, noise: f32) -> f32 {
    let low = value * value;
    let high = 1.0 - (1.0 - value) * (1.0 - value);
    return clamp(mix(low, high, noise), 0.0, 1.0);
}

// A surface after the weather has had it: what wet, standing water and snow did to the four
// numbers the shading is built from, plus what they add on top of the light.
struct Weathered {
    albedo: vec3<f32>,
    roughness: f32,
    metallic: f32,
    normal: vec3<f32>,
    // How much of a film of water this fragment has on it, 0 to 1. The caller mixes its F0
    // toward WATER_F0 by it: the reflectance of a wet surface is the water's and not the
    // material's, and only the caller knows what the material's was.
    wet: f32,
    // How much of it is standing water, which does the same and more of it.
    water: f32,
    // How much of it is snow.
    snow: f32,
    // Facets in the snow catching the sun, added to the lit colour.
    sparkle: f32,
};

const WATER_F0: f32 = 0.02;
// What snow is: a touch under white, and matte rather than polished.
const SNOW_ALBEDO: vec3<f32> = vec3<f32>(0.85, 0.86, 0.88);
const SNOW_ROUGHNESS: f32 = 0.6;

// A facet per couple of centimetres, hashed to a tilt, lit as a mirror: the glitter a field of
// snow has in the sun and a white surface does not. Seeded by the lattice, so it does not
// crawl as the camera moves and two runs of the same frame agree.
fn snow_sparkle(world: vec3<f32>, v: vec3<f32>, l: vec3<f32>) -> f32 {
    // A per-centimetre lattice under every pixel is the kind of thing the Downlevel tier is
    // counting instructions to avoid. Snow there is white and matte and does not glitter.
    @if(!TIER_FULL)
    return 0.0;
    @if(TIER_FULL)
    let cell = floor(world * 45.0);
    @if(TIER_FULL)
    let c = vec2<i32>(i32(cell.x), i32(cell.z));
    @if(TIER_FULL)
    let which = surface_hash(c + vec2<i32>(i32(cell.y), 0));
    // Five facets in a hundred, or the whole surface twinkles at once.
    @if(TIER_FULL)
    if which < 0.95 {
        return 0.0;
    }
    @if(TIER_FULL)
    let tilt = vec2<f32>(
        surface_hash(c + vec2<i32>(7, 13)) - 0.5,
        surface_hash(c + vec2<i32>(29, 3)) - 0.5,
    );
    @if(TIER_FULL)
    let facet = normalize(vec3<f32>(tilt.x, 0.55, tilt.y));
    @if(TIER_FULL)
    let half_vector = normalize(v + l);
    @if(TIER_FULL)
    return pow(max(dot(facet, half_vector), 0.0), 160.0) * 8.0;
}

// Two scrolling waves along the wind, plus -- on the Full tier -- the rings the rain is
// leaving. Returns the water's surface slope, as a gradient in x and z.
fn puddle_slope(world: vec3<f32>) -> vec2<f32> {
    let p = world.xz;
    let time = frame.surface_weather.x;
    let wind = frame.wind.xy;
    // Still air still ripples a little, or a puddle under a roof is a mirror.
    let strength = clamp(frame.wind.z / 6.0, 0.15, 1.0);
    let d1 = normalize(wind + vec2<f32>(0.31, -0.22));
    let d2 = normalize(wind + vec2<f32>(-0.27, 0.36));
    let k1 = 5.5;
    let k2 = 9.7;
    let a1 = 0.010 * strength;
    let a2 = 0.006 * strength;
    var slope = d1 * (a1 * k1 * cos(dot(p, d1) * k1 - time * 2.3))
        + d2 * (a2 * k2 * cos(dot(p, d2) * k2 + time * 3.1));
    // The rain's rings. One drop a metre cell, its phase hashed from the cell, expanding and
    // fading: the neighbourhood of nine covers every ring that can still reach this pixel.
    @if(TIER_FULL)
    let rain = frame.surface_weather.y;
    @if(TIER_FULL)
    if rain > 0.0 {
        let base = floor(p);
        for (var dz = -1; dz <= 1; dz++) {
            for (var dx = -1; dx <= 1; dx++) {
                let cell = base + vec2<f32>(f32(dx), f32(dz));
                let c = vec2<i32>(i32(cell.x), i32(cell.y));
                let phase = surface_hash(c);
                let jitter = vec2<f32>(surface_hash(c + vec2<i32>(5, 11)), surface_hash(c + vec2<i32>(23, 7)));
                let centre = cell + 0.15 + jitter * 0.7;
                // Rings come faster the harder it rains, and a slot with no ring in it yet is
                // simply one whose age has not come round.
                let age = fract(time * (0.8 + 1.6 * rain) + phase);
                let radius = age * 0.5;
                let to_here = p - centre;
                let distance_here = length(to_here);
                let ring = exp(-abs(distance_here - radius) * 26.0) * (1.0 - age) * rain;
                slope += normalize(to_here + vec2<f32>(1e-5, 0.0)) * ring * 0.09;
            }
        }
    }
    return slope;
}

// The slope of the trodden-down snow under a position, in metres a metre: four taps of the
// window a texel apart, differenced. What gives a footprint an edge on a mesh, where there is
// no vertex to lower.
fn surface_track_slope(world_xz: vec2<f32>) -> vec2<f32> {
    if !surface_state_present() {
        return vec2<f32>(0.0);
    }
    let step_m = frame.surface.z;
    let x0 = surface_depression(surface_at(world_xz - vec2<f32>(step_m, 0.0)));
    let x1 = surface_depression(surface_at(world_xz + vec2<f32>(step_m, 0.0)));
    let z0 = surface_depression(surface_at(world_xz - vec2<f32>(0.0, step_m)));
    let z1 = surface_depression(surface_at(world_xz + vec2<f32>(0.0, step_m)));
    return vec2<f32>(x1 - x0, z1 - z0) / (2.0 * step_m);
}

// What the weather has made of a surface.
//
// `porosity` is how much darker the material goes when it is wet (`MaterialDesc::porosity`;
// stone and cloth soak, glass and painted metal do not), and a negative one is a material that
// has opted out of the weather entirely (`weather: false`, which is what an interior sets).
//
// `geometry_normal` is the surface's own, before any map: the snow lies on what faces up, and a
// normal map must not be able to say a wall faces the sky.
//
// `soaked` is how much of the wetness of the ground below reaches this surface: 1 for whatever
// lies on that ground. The state is a map with no height in it, so a leaf held up over a lake's
// shore reads the shore's; only the rain wets a leaf, so it passes how hard it rains.
fn weather_surface(
    world: vec3<f32>,
    geometry_normal: vec3<f32>,
    normal: vec3<f32>,
    albedo: vec3<f32>,
    roughness: f32,
    metallic: f32,
    v: vec3<f32>,
    l: vec3<f32>,
    porosity: f32,
    soaked: f32,
) -> Weathered {
    var out: Weathered;
    out.albedo = albedo;
    out.roughness = roughness;
    out.metallic = metallic;
    out.normal = normal;
    out.wet = 0.0;
    out.water = 0.0;
    out.snow = 0.0;
    out.sparkle = 0.0;
    if porosity < 0.0 || !surface_state_present() {
        return out;
    }
    var s = surface_at(world.xz);
    if s.inside <= 0.0 {
        return out;
    }
    s.wetness *= soaked;
    let noise = surface_noise(world);
    // Phase 53f. A face at the top of the static world over its cell is under the open sky
    // whatever the ground beneath it can see, so it takes the snow open sky gathered there:
    // a roof over a dry barn floor is white. And a rut in the mud holds water and is darker.
    let detail = surface_detail_at(world.xz);
    if detail.w > -1.0e29 && world.y >= detail.w - SURFACE_TOP_TOLERANCE {
        s.snow = max(s.snow, detail.r);
    }
    let mud = detail.g * soaked * clamp(geometry_normal.y * 2.0 - 1.0, 0.0, 1.0);
    if mud > 0.0 {
        let rut = surface_shape(mud, noise);
        s.wetness = max(s.wetness, rut * 0.9);
        out.albedo *= 1.0 - 0.35 * rut;
        // The rut's edge, as the track's is: the gradient of its depth, as a tilt.
        let step_m = frame.surface.z;
        let mx0 = surface_detail_at(world.xz - vec2<f32>(step_m, 0.0)).g;
        let mx1 = surface_detail_at(world.xz + vec2<f32>(step_m, 0.0)).g;
        let mz0 = surface_detail_at(world.xz - vec2<f32>(0.0, step_m)).g;
        let mz1 = surface_detail_at(world.xz + vec2<f32>(0.0, step_m)).g;
        let slope = vec2<f32>(mx0 - mx1, mz0 - mz1) * MUD_DEPTH / (2.0 * step_m);
        out.normal = normalize(out.normal + vec3<f32>(slope.x, 0.0, slope.y) * 8.0 * rut);
    }

    // Wet. A film of water fills the pores, so less light comes back out of them (the
    // darkening every wet pavement has), polishes the surface toward the water's own
    // roughness, and puts water's Fresnel over the material's.
    let wet = surface_shape(s.wetness, noise) * clamp(geometry_normal.y * 0.5 + 0.5, 0.0, 1.0);
    out.albedo *= mix(1.0, 1.0 - 0.5 * clamp(porosity, 0.0, 1.0), wet);
    out.roughness = mix(out.roughness, min(out.roughness, 0.1), wet);
    out.wet = wet;
    // A film flattens the grain it fills, a little.
    out.normal = normalize(mix(out.normal, geometry_normal, wet * 0.35));

    // Standing water. The mask is the hollows the cook found; how far up them the water has
    // come rises with the wetness, so a shower wets the ground and a downpour fills it.
    let level = smoothstep(1.0 - s.wetness, 1.0 + 1e-3, s.puddle);
    let water = level * step(0.5, geometry_normal.y);
    if water > 0.0 {
        let slope = puddle_slope(world);
        let surface_normal = normalize(vec3<f32>(-slope.x, 1.0, -slope.y));
        out.normal = normalize(mix(out.normal, surface_normal, water));
        // Flat water: almost no diffuse of its own, almost no roughness, water's F0. What is
        // seen in it is the reflection, which the shading path finds through whichever of the
        // traced reflections, the screen-space trace, the probes or the sky the scene has.
        out.albedo = mix(out.albedo, out.albedo * 0.25, water);
        out.roughness = mix(out.roughness, 0.02, water);
        out.metallic = mix(out.metallic, 0.0, water);
        out.water = water;
    }

    // Snow, over the water and the wet alike: it is what is on top.
    let up = smoothstep(0.5, 0.9, geometry_normal.y);
    let cover = surface_shape(s.snow, noise) * up * (1.0 - s.track * 0.35);
    if cover > 0.0 {
        out.albedo = mix(out.albedo, SNOW_ALBEDO, cover);
        out.roughness = mix(out.roughness, SNOW_ROUGHNESS, cover);
        out.metallic = mix(out.metallic, 0.0, cover);
        // Snow rounds a surface off: it fills what is under it and takes the shape of a drift
        // rather than of the thing it is on.
        var snow_normal = normalize(mix(out.normal, vec3<f32>(0.0, 1.0, 0.0), cover * 0.7));
        // What a boot left: the gradient of the depression, as a tilt.
        let depression = surface_track_slope(world.xz);
        snow_normal = normalize(snow_normal - vec3<f32>(depression.x, 0.0, depression.y) * cover);
        out.normal = snow_normal;
        out.water = out.water * (1.0 - cover);
        out.wet = out.wet * (1.0 - cover);
        out.snow = cover;
        out.sparkle = snow_sparkle(world, v, l) * cover;
    }
    return out;
}

// Snow's own light: it is a slab of ice crystals rather than a painted surface, so light goes
// in and comes back out around the terminator. A wrap term is the cheapest honest version of
// that, and it is what stops a snowfield reading as white plastic.
fn snow_wrap(normal: vec3<f32>, l: vec3<f32>, light: vec3<f32>, cover: f32) -> vec3<f32> {
    if cover <= 0.0 {
        return vec3<f32>(0.0);
    }
    let wrapped = clamp((dot(normal, l) + 0.5) / 1.5, 0.0, 1.0);
    return light * SNOW_ALBEDO * wrapped * 0.12 * cover;
}

// The reflectance a weathered surface has at normal incidence: water's where there is water,
// snow's plain dielectric where there is snow, the material's own everywhere else. A metal
// under a film of water still reflects as a metal where the film is not, which is what the
// (1 - metallic) on the wet term says.
fn weathered_f0(f0: vec3<f32>, w: Weathered) -> vec3<f32> {
    var out = mix(f0, vec3<f32>(WATER_F0), clamp(w.wet * (1.0 - w.metallic), 0.0, 1.0));
    out = mix(out, vec3<f32>(WATER_F0), w.water);
    return mix(out, vec3<f32>(0.04), w.snow);
}

// DebugView::SkyExposure: how much sky the cook found over each square metre of ground, black
// under a solid roof and white under open sky, deep blue outside the grid's window where
// nothing is known and the open sky is assumed.
fn surface_exposure_debug(world: vec3<f32>) -> vec3<f32> {
    if !surface_inside(world.xz) {
        return vec3<f32>(0.05, 0.06, 0.25);
    }
    return vec3<f32>(surface_exposure_at(world.xz));
}

// DebugView::Wetness: the grid's wetness in red, the standing water it has filled the hollows
// to in blue, and the snow lying over both in white, with the noise the shading uses on them
// so that what is shown is what is shaded. Deep blue outside the window.
fn surface_wetness_debug(world: vec3<f32>) -> vec3<f32> {
    if !surface_inside(world.xz) {
        return vec3<f32>(0.05, 0.06, 0.25);
    }
    let s = surface_at(world.xz);
    let noise = surface_noise(world);
    let wet = surface_shape(s.wetness, noise);
    let level = smoothstep(1.0 - s.wetness, 1.0 + 1e-3, s.puddle);
    let snow = surface_shape(s.snow, noise);
    return vec3<f32>(wet * 0.9, snow * 0.9, level * 0.9 + snow * 0.9);
}

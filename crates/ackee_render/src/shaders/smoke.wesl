// Smoke clouds (smoke.rs): a smoke grenade's screen, ray-marched as a volume.
//
// Three passes over one module:
//
//   - `fs_march`, at half resolution: the ray through each pixel, cut against the bounds of the
//     clouds in view and walked through them up to the scene's depth. Each step adds up every
//     cloud's density there -- its envelope, a dome on a column, eroded into billows by the cloud
//     deck's Perlin-Worley shape volume and its Worley detail volume -- and lights it by the sun
//     (a short march towards it for the cloud's own shadow, the cascades, the cloud deck's
//     shadow, and the deck's multiple-scattering octaves) and by the sky's ambient light. Writes
//     the light scattered towards the camera and what is left of the light behind (colour), and
//     the scene's distance and the cloud's front (depth).
//   - `fs_resolve`, at half resolution: the march blended with last frame's at the point the
//     front was, clamped to the march's neighbourhood.
//   - `fs_composite`, at full resolution: a depth-aware upsample of the resolve, blended over
//     the lit scene as `scene * transmittance + scattered`.
//
// In a thermal frame the march returns the cloud's own signal rather than its light: a cool,
// flat mass that hides what is behind it as much as it hides it from the eye.

import package::common::frame::frame;
import package::common::lighting::{
    aerial_haze, ambient_sky, fog_at, hard_shadow_factor, has_atmosphere, sky_ambient, sky_radiance_at
};
import package::common::clouds::{
    CloudField, cloud_coverage, cloud_field, cloud_gradient_noise, cloud_phase, cloud_slab_hit
};
import package::common::thermal::{THERMAL_VIEW, thermal_signal};

struct SmokeParams {
    inverse_view_proj: mat4x4<f32>,
    previous_view_proj: mat4x4<f32>,
    // xyz: the camera, w: how many clouds there are
    camera: vec4<f32>,
    // xy: the half-resolution targets' size, zw: the frame's
    size: vec4<f32>,
    // x: this frame's offset along a step, y: 1 when the history is worth reading,
    // z: how much of it to keep, w: the frame counter
    params: vec4<f32>,
    // x: 1 to march the cloud deck rather than the smoke, y: how deep its billows are cut
    deck: vec4<f32>,
    // rgb: the sun on the deck
    deck_sun: vec4<f32>,
    deck_from: vec4<f32>,
};

struct SmokeCloud {
    // xyz: the middle of its base, w: its radius
    base: vec4<f32>,
    // x: height, y: density a metre, z: 1 / shape tile, w: 1 / detail tile
    shape: vec4<f32>,
    // rgb: albedo, w: how far it has thinned
    look: vec4<f32>,
    // xyz: where in the noise it is cut from, w: age in seconds
    noise: vec4<f32>,
    // x: erosion, y: kelvin, z: 1 when it hides heat, w: how grown it is
    extra: vec4<f32>,
};

@group(1) @binding(0) var<uniform> smoke: SmokeParams;
@group(1) @binding(1) var<storage, read> clouds: array<SmokeCloud>;
@group(1) @binding(2) var scene_depth: texture_depth_2d;
@group(1) @binding(3) var shape_volume: texture_3d<f32>;
@group(1) @binding(4) var detail_volume: texture_3d<f32>;
@group(1) @binding(5) var noise_sampler: sampler;
@group(1) @binding(6) var clamp_sampler: sampler;
@group(1) @binding(7) var colour_in: texture_2d<f32>;
@group(1) @binding(8) var depth_in: texture_2d<f32>;
@group(1) @binding(9) var other_in: texture_2d<f32>;

// SMOKE_MAX_PER_RAY in smoke.rs.
const SMOKE_MAX_PER_RAY: u32 = 16u;
// The most steps a ray takes, and the shortest and longest one, in metres.
const SMOKE_MAX_STEPS: u32 = 72u;
const SMOKE_MIN_STEP: f32 = 0.16;
const SMOKE_MAX_STEP: f32 = 1.2;
// Where the light march towards the sun samples, in metres from the point.
const SMOKE_LIGHT_STEPS: u32 = 4u;
// Below this much of the light behind, the ray stops: the rest cannot be seen.
const SMOKE_OPAQUE: f32 = 0.004;
// The multiple-scattering octaves (Wrenninge's approximation, as the cloud deck has it).
const SMOKE_OCTAVES: u32 = 4u;
// How forward a billow scatters the sun, and how much of a backward lobe it has.
const SMOKE_FORWARD: f32 = 0.55;
const SMOKE_BACK_LOBE: f32 = 0.3;
// How steep a billow's edge is: the density climbs from nothing to all of it over this
// fraction of the field.
const SMOKE_SHARPNESS: f32 = 6.0;
// How fast the billows climb through a cloud, in shape tiles a second.
const SMOKE_BOIL: f32 = 0.018;
const SMOKE_NO_DEPTH: f32 = 60000.0;
// What the light scattered many times inside a dense cloud adds to the single scattering the
// octaves count: a thick cloud in the sun is as bright as a white wall, not a twentieth of it.
const SMOKE_SUN_GAIN: f32 = 5.0;
// And the sky's: the light that reaches a crevice between billows has been scattered by the
// billows round it, so a shaded face is a light blue-grey rather than a hole.
const SMOKE_AMBIENT_GAIN: f32 = 0.95;

struct FullscreenOut {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_fullscreen(@builtin(vertex_index) index: u32) -> FullscreenOut {
    let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    var out: FullscreenOut;
    out.position = vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.0, 1.0);
    out.uv = uv;
    return out;
}

fn smoke_remap(x: f32, from_low: f32, from_high: f32, to_low: f32, to_high: f32) -> f32 {
    return to_low + (x - from_low) / max(from_high - from_low, 1.0e-5) * (to_high - to_low);
}

// The world point at a full-resolution pixel position and a depth.
fn smoke_unproject(pixel: vec2<f32>, depth: f32) -> vec3<f32> {
    let uv = pixel / smoke.size.zw;
    let ndc = vec2<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
    let h = smoke.inverse_view_proj * vec4<f32>(ndc, depth, 1.0);
    return h.xyz / h.w;
}

// The distance to the scene at a full-resolution pixel, or SMOKE_NO_DEPTH where there is only sky.
fn smoke_scene_distance(pixel: vec2<i32>) -> f32 {
    let size = vec2<i32>(smoke.size.zw);
    let p = clamp(pixel, vec2<i32>(0), size - vec2<i32>(1));
    let depth = textureLoad(scene_depth, p, 0);
    if depth >= 1.0 {
        return SMOKE_NO_DEPTH;
    }
    return min(length(smoke_unproject(vec2<f32>(p) + 0.5, depth) - smoke.camera.xyz), SMOKE_NO_DEPTH);
}

// Where a ray enters and leaves a cloud's bounding sphere, or an empty span.
fn smoke_span(c: SmokeCloud, origin: vec3<f32>, ray: vec3<f32>) -> vec2<f32> {
    let half = c.shape.x * 0.5;
    let centre = c.base.xyz + vec3<f32>(0.0, half, 0.0);
    let radius = sqrt(c.base.w * c.base.w + half * half);
    let oc = origin - centre;
    let b = dot(oc, ray);
    let cc = dot(oc, oc) - radius * radius;
    let h = b * b - cc;
    if h <= 0.0 {
        return vec2<f32>(1.0, 0.0);
    }
    let s = sqrt(h);
    return vec2<f32>(max(-b - s, 0.0), -b + s);
}

// How much of a cloud there is at `p`, 0 to 1 before its density: the envelope, eroded by the
// billows. `fine` adds the wisps of the detail volume.
fn smoke_field(c: SmokeCloud, p: vec3<f32>, fine: bool) -> f32 {
    let q = p - c.base.xyz;
    let height = c.shape.x;
    let h = q.y / height;
    if h < -0.02 || h > 1.0 {
        return 0.0;
    }
    let r = length(q.xz) / c.base.w;
    if r >= 1.0 {
        return 0.0;
    }
    // A column whose top is a dome: as wide as the cloud up to a third of its height, then
    // rounding in to its crown. The ground flattens its base.
    let thin = c.look.w;
    let erosion = c.extra.x;
    let age = c.noise.w;
    // A few big lobes, a third as fine as the billows, so no two clouds are the same dome.
    let lobe = textureSampleLevel(shape_volume, noise_sampler, q * (c.shape.z * 0.3) + c.noise.yzx, 0.0).r;
    // Scaled so that the biggest lobe still ends inside the cloud's bounds (`r` below one).
    let crown = max(h - 0.32, 0.0) / 0.68;
    let envelope = 1.0 - 1.3 * length(vec2<f32>(r, crown)) - (0.55 - lobe) * 0.6;
    if envelope <= 0.0 {
        return 0.0;
    }
    // The noise is the cloud's own, fixed to it and climbing slowly through it, so the billows
    // roll upwards and outwards as the cloud stands.
    let n = q * c.shape.z + c.noise.xyz + vec3<f32>(0.0, -age * SMOKE_BOIL * 2.5, 0.0)
        + vec3<f32>(q.x, 0.0, q.z) * (-0.004 * age * c.shape.z);
    let s = textureSampleLevel(shape_volume, noise_sampler, n, 0.0);
    // Schneider's recipe, as the cloud deck has it: the Perlin-Worley dilated by its Worley
    // octaves is the billows, and the envelope is the coverage they are cut by -- a point deep
    // in the cloud keeps nearly every billow, one at its edge only the biggest lobes, which is
    // what makes the edge a cauliflower rather than a fuzz.
    let worley = s.g * 0.625 + s.b * 0.25 + s.a * 0.125;
    let billows = clamp(smoke_remap(s.r, worley - 1.0, 1.0, 0.0, 1.0), 0.0, 1.0);
    // Low down the smoke rolls out along the ground in a thin skirt.
    let skirt = (1.0 - smoothstep(0.0, 0.08, h)) * 0.1;
    let cover = clamp(
        (envelope * (0.9 + 0.5 * (1.0 - erosion)) + 0.1 + skirt) - thin * 0.7,
        0.0,
        1.0,
    );
    var d = clamp(smoke_remap(billows, 1.0 - cover, 1.0, 0.0, 1.0), 0.0, 1.0) * cover;
    if fine && d > 0.0 && d < 0.5 {
        // The wisps eat the billows' edges, more as the cloud thins.
        let w = textureSampleLevel(
            detail_volume,
            noise_sampler,
            q * c.shape.w + c.noise.zxy + vec3<f32>(0.0, -age * SMOKE_BOIL * 6.0, 0.0),
            0.0,
        ).rgb;
        let fbm = w.r * 0.625 + w.g * 0.25 + w.b * 0.125;
        d = clamp(smoke_remap(d, (1.0 - fbm) * (0.25 + 0.35 * thin), 1.0, 0.0, 1.0), 0.0, 1.0);
    }
    return clamp(d * SMOKE_SHARPNESS, 0.0, 1.0);
}

// The extinction at `p` from every cloud on the ray's list.
fn smoke_density_at(p: vec3<f32>, list: ptr<function, array<u32, SMOKE_MAX_PER_RAY>>, count: u32, fine: bool) -> f32 {
    var total = 0.0;
    for (var k = 0u; k < count; k++) {
        let c = clouds[(*list)[k]];
        let f = smoke_field(c, p, fine);
        total += f * c.shape.y;
    }
    return total;
}

// A forward lobe with a backward one mixed in.
fn smoke_dual_phase(cos_theta: f32, g: f32) -> f32 {
    return mix(cloud_phase(cos_theta, g), cloud_phase(cos_theta, -g * 0.5), SMOKE_BACK_LOBE);
}

// What the sun leaves of itself at `p` through the smoke between them, with the light the
// smoke scatters on to it again: the optical depth is measured once and read at weaker and
// weaker attenuations.
fn smoke_sun_through(p: vec3<f32>, to_sun: vec3<f32>, cos_theta: f32, list: ptr<function, array<u32, SMOKE_MAX_PER_RAY>>, count: u32) -> f32 {
    var optical = 0.0;
    var travelled = 0.0;
    var stride = 0.35;
    for (var i = 0u; i < SMOKE_LIGHT_STEPS; i++) {
        let at = p + to_sun * (travelled + stride * 0.5);
        optical += smoke_density_at(at, list, count, false) * stride * 0.45;
        travelled += stride;
        stride *= 2.2;
    }
    var attenuation = 1.0;
    var contribution = 1.0;
    var g = SMOKE_FORWARD;
    var total = 0.0;
    for (var octave = 0u; octave < SMOKE_OCTAVES; octave++) {
        total += exp(-optical * attenuation) * smoke_dual_phase(cos_theta, g) * contribution;
        attenuation *= 0.2;
        contribution *= 0.5;
        g *= 0.5;
    }
    return total;
}

// ----- The cloud deck, for a camera that flies among the clouds -----------------------------
//
// The deck of `clouds.wesl`, over the same weather map, but marched against the scene: from the
// camera, wherever it is, to the first thing in the way. So a cloud hides a mountain or another
// aircraft behind it, is seen from above, and closes round a camera inside it. The steps are short
// near the camera, where the cloud's own shape is, and lengthen with the distance.
//
// What makes it a cumulus and not cotton wool: a flat floor; heaps of balls inside balls whose
// smallest are cut crisply; towers beside puffs, in groups; and light -- a lit side, a shaded side
// that is the sky's blue, folds between the billows that hold their own shadow, a grey base.

const DECK_STEPS: u32 = 150u;
const DECK_FIRST_STEP: f32 = 14.0;
const DECK_STRIDE: f32 = 0.030;
const DECK_FAR: f32 = 56000.0;
const DECK_OPAQUE: f32 = 0.01;
const DECK_LIGHT_STEPS: u32 = 5u;
// Metres past which the wisps, and the finest of them, are finer than the pixels.
const DECK_FINE: f32 = 16000.0;
const DECK_FINEST: f32 = 5000.0;
const DECK_SUN: f32 = 3.2;
const DECK_SKY: f32 = 0.85;
// The sky table's light on a cloud, for what a cloud scatters on to itself again.
const DECK_AIR: f32 = 1.2;
// The high ice cloud's height.
const CIRRUS: f32 = 9500.0;

struct DeckMarch {
    colour: vec4<f32>,
    front: f32,
};

// How much of a heap stands over a point of the ground: the weather map, gathered into groups of
// clouds with open sky between them.
fn deck_cover(f: CloudField, xz: vec2<f32>) -> f32 {
    let c = cloud_coverage(f, xz);
    if c <= 0.0 {
        return 0.0;
    }
    let group = cloud_gradient_noise((xz + f.scroll) / 11000.0 + vec2<f32>(3.7, 9.1));
    return clamp(c * 1.42 * smoothstep(0.20, 0.66, group + (f.coverage - 0.4) * 0.7), 0.0, 1.0);
}

fn deck_density(f: CloudField, p: vec3<f32>, cover: f32, fine: f32) -> f32 {
    if cover <= 0.02 || p.y <= f.bottom {
        return 0.0;
    }
    // The middle of a big cloud climbs to the top of the deck; a small one is a puff on its floor.
    let under = 1.0 - (1.0 - cover) * (1.0 - cover);
    let height = (p.y - f.bottom) / (f.top - f.bottom);
    let tall = height / mix(0.14, 1.0, smoothstep(0.05, 0.85, cover));
    if tall >= 1.0 {
        return 0.0;
    }
    let at = vec3<f32>(p.x + f.scroll.x, p.y, p.z + f.scroll.y);
    let turned = vec3<f32>(at.x * 0.8 - at.z * 0.6, at.y * 1.2, at.x * 0.6 + at.z * 0.8);
    let big = textureSampleLevel(shape_volume, noise_sampler, turned * frame.cloud_detail.x * 1.13, 0.0);
    let need = mix(0.90, 0.20, under) + 0.46 * tall * tall;
    let rough = big.g * 0.62 + big.b * 0.22;
    // Nowhere near: the smaller balls could not make a cloud of it.
    if rough + 0.17 < need {
        return 0.0;
    }
    let small = textureSampleLevel(shape_volume, noise_sampler, at * frame.cloud_detail.x * 4.3, 0.0);
    var density = (rough + small.g * 0.11 + small.b * 0.06 - need) * 6.0;
    if density <= 0.0 {
        return 0.0;
    }
    if fine > 0.0 && density < 1.6 {
        // The edge is cut into balls again, and again near by; under the base it is torn, not heaped.
        let fine_at = vec3<f32>(p.x + f.scroll.x * 1.2, p.y, p.z + f.scroll.y * 1.2) * frame.cloud_detail.y;
        let d = textureSampleLevel(detail_volume, noise_sampler, fine_at, 0.0).rgb;
        var fbm = d.r * 0.625 + d.g * 0.25 + d.b * 0.125;
        if fine > 1.0 {
            let e = textureSampleLevel(detail_volume, noise_sampler, fine_at.zxy * 3.3, 0.0).rgb;
            fbm = fbm * 0.62 + (e.r * 0.65 + e.g * 0.35) * 0.38;
            if fine > 1.5 {
                let g = textureSampleLevel(detail_volume, noise_sampler, fine_at.yzx * 10.7, 0.0).rgb;
                fbm = fbm * 0.80 + (g.r * 0.6 + g.g * 0.4) * 0.20;
            }
        }
        let cut = mix(fbm, 1.0 - fbm, clamp(height * 9.0, 0.0, 1.0));
        density = density - cut * (1.6 - density) * 1.15 * min(fine, 1.0);
        if density <= 0.0 {
            return 0.0;
        }
    }
    let floor_edge = smoothstep(0.0, 0.035, height);
    return min(density * 1.4, 1.0) * floor_edge * f.density;
}

// How much cloud lies between `p` and the sun.
fn deck_shade(f: CloudField, p: vec3<f32>, to_sun: vec3<f32>) -> f32 {
    var optical = 0.0;
    var travelled = 6.0;
    var stride = 34.0;
    for (var i = 0u; i < DECK_LIGHT_STEPS; i++) {
        let at = p + to_sun * (travelled + stride * 0.5);
        if at.y > f.top {
            break;
        }
        optical += deck_density(f, at, deck_cover(f, at.xz), 0.0) * stride;
        travelled += stride;
        stride *= 2.05;
    }
    return optical;
}

// The sun's light at a depth of cloud, with what is scattered on to it again: three octaves, each
// reaching deeper, weaker and less forward than the last.
fn deck_sun(optical: f32, cos_theta: f32) -> f32 {
    let one = exp(-optical) * mix(cloud_phase(cos_theta, 0.78), cloud_phase(cos_theta, -0.25), 0.45);
    let two = exp(-optical * 0.24) * mix(cloud_phase(cos_theta, 0.4), cloud_phase(cos_theta, -0.15), 0.5) * 0.62;
    let three = exp(-optical * 0.055) * 0.0796 * 0.42;
    return (one + two + three) * 12.566371;
}

// The high ice cloud, far over everything: combed out by the wind, thin enough to see blue through.
fn cirrus(f: CloudField, origin: vec3<f32>, ray: vec3<f32>) -> f32 {
    if ray.y < 0.03 || origin.y > CIRRUS {
        return 0.0;
    }
    let at = (origin + ray * ((CIRRUS - origin.y) / ray.y)).xz + f.scroll * 2.0;
    let combed = vec2<f32>(at.x * 0.86 + at.y * 0.5, at.y * 0.86 - at.x * 0.5);
    let bend = cloud_gradient_noise(combed / 9000.0) * 0.6;
    let a = textureSampleLevel(shape_volume, noise_sampler, vec3<f32>(combed.x / 52000.0, 0.31 + bend * 0.1, combed.y / 9000.0 + bend), 0.0);
    let b = textureSampleLevel(shape_volume, noise_sampler, vec3<f32>(combed.x / 15000.0, 0.72, combed.y / 2300.0 + bend * 2.0), 0.0);
    let where_ = smoothstep(0.42, 0.72, cloud_gradient_noise(combed / 23000.0 + vec2<f32>(1.3, 4.4)));
    return clamp((a.r * 0.75 + b.r * 0.45 - 0.62) * 1.9, 0.0, 0.62) * where_ * smoothstep(0.03, 0.16, ray.y);
}

// The sky's light on something that faces `n`: of this hour's sky, so the clouds go dark with it.
fn deck_ambient(n: vec3<f32>) -> vec3<f32> {
    if has_atmosphere() {
        return sky_ambient(n) * DECK_AIR;
    }
    return ambient_sky(n);
}

fn deck_march(origin: vec3<f32>, ray: vec3<f32>, pixel: vec2<f32>, half_pixel: vec2<i32>, t_scene: f32) -> DeckMarch {
    var out: DeckMarch;
    out.colour = vec4<f32>(0.0, 0.0, 0.0, 1.0);
    out.front = t_scene;
    let thermal = frame.debug.x == THERMAL_VIEW;
    let f = cloud_field(frame.cloud_slab, frame.cloud_weather, frame.cloud_detail);
    let to_sun = normalize(smoke.deck_from.xyz);
    let cos_theta = dot(ray, to_sun);
    let open_sky = t_scene > SMOKE_NO_DEPTH * 0.98;
    var transmittance = 1.0;
    var scattered = vec3<f32>(0.0);
    var front = 0.0;
    var front_weight = 0.0;
    // Something under the clouds that has no colour of its own in the frame: past the edge of the
    // country, under the horizon, the air goes on to the horizon's own colour.
    var behind = vec4<f32>(0.0, 0.0, 0.0, 1.0);
    if open_sky && !thermal && has_atmosphere() {
        if ray.y < 0.004 {
            let level = normalize(vec3<f32>(ray.x, 0.012, ray.z));
            let k = 1.0 - smoothstep(-0.004, 0.004, ray.y);
            behind = vec4<f32>(sky_radiance_at(level, 0.0) * k, 1.0 - k);
        } else {
            let ice = cirrus(f, origin, ray);
            let lit = deck_sun(0.35, cos_theta) * 0.5;
            behind = vec4<f32>((smoke.deck_sun.rgb * lit * 0.32 + deck_ambient(vec3<f32>(0.0, 1.0, 0.0)) * 0.5) * ice, 1.0 - ice);
        }
    }
    let hit = cloud_slab_hit(f, origin, ray);
    let end = min(min(hit.y, t_scene), DECK_FAR);
    if f.coverage <= 0.0 || hit.x >= end {
        out.colour = behind;
        return out;
    }
    let sky_up = deck_ambient(vec3<f32>(0.0, 1.0, 0.0));
    let ground = deck_ambient(vec3<f32>(0.0, -1.0, 0.0));
    let ign = fract(52.9829189 * fract(dot(vec2<f32>(half_pixel), vec2<f32>(0.06711056, 0.00583715))));
    let jitter = fract(ign + smoke.params.x);
    var t = hit.x;
    t += max(DECK_FIRST_STEP, t * DECK_STRIDE) * jitter;
    // Long strides through the open air; at the first of a cloud, back to where the stride began and on by
    // short ones, until a few of them have found nothing.
    var in_cloud = 0u;
    for (var i = 0u; i < DECK_STEPS; i++) {
        if t >= end || transmittance < DECK_OPAQUE {
            break;
        }
        let base = max(DECK_FIRST_STEP, t * DECK_STRIDE);
        let stride = select(base * 1.7, base * 0.5, in_cloud > 0u);
        let p = origin + ray * t;
        let cover = deck_cover(f, p.xz);
        if cover <= 0.02 {
            t += base * 2.0;
            in_cloud = 0u;
            continue;
        }
        let far = 1.0 - smoothstep(DECK_FAR * 0.55, DECK_FAR * 0.95, t);
        let fine = clamp((DECK_FINE - t) / 4000.0, 0.0, 1.0) + select(0.0, 0.4, t < DECK_FINEST) + select(0.0, 0.4, t < 1500.0);
        let sigma = deck_density(f, p, cover, fine) * far;
        if sigma > 1.0e-6 && in_cloud == 0u {
            in_cloud = 5u;
            t = max(t - base * (1.7 - 0.5 * jitter), hit.x);
            continue;
        }
        if sigma > 1.0e-6 {
            in_cloud = 5u;
            let through = exp(-sigma * min(stride, end - t));
            let taken = transmittance * (1.0 - through);
            front += t * taken;
            front_weight += taken;
            let height = clamp((p.y - f.bottom) / (f.top - f.bottom), 0.0, 1.0);
            var sun = 0.0;
            var optical = 4.0;
            if transmittance > 0.04 && to_sun.y > 0.0 {
                optical = deck_shade(f, p, to_sun);
                // The folds between billows hold less light than their faces: little has been scattered yet
                // where the cloud is thin towards the sun and thin here.
                let fold = 1.0 - 0.55 * exp(-(optical * 1.6 + sigma * 55.0));
                sun = deck_sun(optical, cos_theta) * fold;
            }
            // The sky's light, shut out by the cloud above; the ground's from below, on the base.
            let open = mix(0.30, 1.0, smoothstep(0.0, 0.8, height)) * mix(0.55, 1.0, exp(-optical * 0.35));
            let ambient = (sky_up * open + ground * 0.30 * (1.0 - height)) * DECK_SKY;
            scattered += (smoke.deck_sun.rgb * (sun * DECK_SUN * 0.0796) + ambient) * taken;
            transmittance *= through;
        } else if in_cloud > 0u {
            in_cloud -= 1u;
        }
        t += stride;
    }
    if front_weight <= 1.0e-5 {
        out.colour = behind;
        return out;
    }
    transmittance = clamp((transmittance - DECK_OPAQUE) / (1.0 - DECK_OPAQUE), 0.0, 1.0);
    out.front = front / front_weight;
    if thermal {
        // Water droplets stop an imager as they stop an eye: a cloud is a cold wall.
        out.colour = vec4<f32>(vec3<f32>(thermal_signal(-14.0) * (1.0 - transmittance)), transmittance);
        return out;
    }
    let at = origin + ray * out.front;
    let view_depth = dot(at - origin, frame.camera_forward.xyz);
    let frag = vec4<f32>(pixel, 0.5, 1.0);
    let haze = aerial_haze(frag, view_depth);
    let fog = fog_at(frag, at, view_depth);
    let covered = 1.0 - transmittance;
    scattered = (scattered * haze.a + haze.rgb * covered) * fog.a + fog.rgb * covered;
    out.colour = vec4<f32>(scattered + behind.rgb * transmittance, transmittance * behind.a);
    return out;
}

struct SmokeMarchOut {
    @location(0) colour: vec4<f32>,
    @location(1) depth: vec2<f32>,
};

@fragment
fn fs_march(in: FullscreenOut) -> SmokeMarchOut {
    var out: SmokeMarchOut;
    out.colour = vec4<f32>(0.0, 0.0, 0.0, 1.0);
    let half_pixel = vec2<i32>(in.position.xy);
    let full = half_pixel * 2;
    // The scene's depth under this pixel: the nearest of the four it covers, so the smoke behind
    // a hull's edge is never drawn over the hull. The ground inside a cloud is reached at nearly
    // the same depth by all four, and a pixel of the far side of an edge finds a neighbour of
    // its own depth in the upsample.
    let d00 = smoke_scene_distance(full);
    let d10 = smoke_scene_distance(full + vec2<i32>(1, 0));
    let d01 = smoke_scene_distance(full + vec2<i32>(0, 1));
    let d11 = smoke_scene_distance(full + vec2<i32>(1, 1));
    let t_scene = min(min(d00, d10), min(d01, d11));
    out.depth = vec2<f32>(t_scene, t_scene);

    let pixel = vec2<f32>(full) + 1.0;
    let origin = smoke.camera.xyz;
    let ray = normalize(smoke_unproject(pixel, 1.0) - origin);

    if smoke.deck.x > 0.5 {
        let deck = deck_march(origin, ray, pixel, half_pixel, t_scene);
        out.colour = deck.colour;
        out.depth = vec2<f32>(t_scene, deck.front);
        return out;
    }

    // The clouds this ray crosses before the scene, nearest first.
    var list: array<u32, SMOKE_MAX_PER_RAY>;
    var entries: array<f32, SMOKE_MAX_PER_RAY>;
    var count = 0u;
    var t0 = 3.0e38;
    var t1 = 0.0;
    let total = u32(smoke.camera.w);
    for (var i = 0u; i < total; i++) {
        let span = smoke_span(clouds[i], origin, ray);
        if span.x >= span.y || span.x >= t_scene {
            continue;
        }
        if count < SMOKE_MAX_PER_RAY {
            // Insertion by entry distance.
            var j = count;
            while j > 0u && entries[j - 1u] > span.x {
                list[j] = list[j - 1u];
                entries[j] = entries[j - 1u];
                j--;
            }
            list[j] = i;
            entries[j] = span.x;
            count++;
            t0 = min(t0, span.x);
            t1 = max(t1, min(span.y, t_scene));
        }
    }
    if count == 0u || t1 <= t0 {
        return out;
    }

    let thermal = frame.debug.x == THERMAL_VIEW;
    let to_sun = normalize(-frame.light_direction.xyz);
    let sun_colour = frame.light_color.rgb;
    let cos_theta = dot(ray, to_sun);
    let sky_up = ambient_sky(vec3<f32>(0.0, 1.0, 0.0));
    let sky_side = ambient_sky(normalize(vec3<f32>(ray.x, 0.0, ray.z) + vec3<f32>(0.0, 1e-3, 0.0)));
    let ground = ambient_sky(vec3<f32>(0.0, -1.0, 0.0));

    // Interleaved gradient noise and this frame's offset: where in its step this pixel starts.
    let ign = fract(52.9829189 * fract(dot(vec2<f32>(half_pixel), vec2<f32>(0.06711056, 0.00583715))));
    let jitter = fract(ign + smoke.params.x);
    let span = t1 - t0;
    let stride = clamp(span / f32(SMOKE_MAX_STEPS), SMOKE_MIN_STEP, SMOKE_MAX_STEP);

    var transmittance = 1.0;
    var scattered = vec3<f32>(0.0);
    var heat = 0.0;
    var front = 0.0;
    var front_weight = 0.0;
    var t = t0 + stride * jitter;
    for (var i = 0u; i < SMOKE_MAX_STEPS; i++) {
        if t >= t1 || transmittance < SMOKE_OPAQUE {
            break;
        }
        let p = origin + ray * t;
        // Every cloud's density here, and the colour and the heat of the ones that have it.
        var sigma = 0.0;
        var albedo = vec3<f32>(0.0);
        var kelvin = 0.0;
        var hides = 0.0;
        var height = 0.0;
        for (var k = 0u; k < count; k++) {
            let c = clouds[list[k]];
            let f = smoke_field(c, p, true);
            if f <= 0.0 {
                continue;
            }
            let s = f * c.shape.y;
            sigma += s;
            albedo += c.look.rgb * s;
            kelvin += c.extra.y * s;
            hides += c.extra.z * s;
            height += clamp((p.y - c.base.y) / c.shape.x, 0.0, 1.0) * s;
        }
        if sigma > 1.0e-4 {
            albedo /= sigma;
            kelvin /= sigma;
            hides /= sigma;
            height /= sigma;
            let through = exp(-sigma * stride);
            let taken = transmittance * (1.0 - through);
            front += t * taken;
            front_weight += taken;
            if thermal {
                // A thermal imager sees the cloud's own warmth where it hides heat, and through it
                // where it does not.
                heat += thermal_signal(kelvin) * hides * taken;
                transmittance *= mix(1.0, through, hides);
            } else {
                var sun = vec3<f32>(0.0);
                if to_sun.y > -0.05 {
                    let shadow = hard_shadow_factor(p, to_sun, dot(p - origin, frame.camera_forward.xyz));
                    sun = sun_colour * (smoke_sun_through(p, to_sun, cos_theta, &list, count) * shadow * SMOKE_SUN_GAIN);
                }
                // The sky from above, darker inside and lower down; the ground's light from below.
                let open = mix(0.55, 1.0, height);
                // What is just above shades the sky from it.
                let above = smoke_density_at(p + vec3<f32>(0.0, 1.2, 0.0), &list, count, false);
                let ambient = (sky_up * open + sky_side * 0.4 + ground * 0.12 * (1.0 - height))
                    * (mix(0.6, 1.0, exp(-above * 0.5)) * SMOKE_AMBIENT_GAIN);
                let light = albedo * (sun + ambient);
                scattered += light * taken;
                transmittance *= through;
            }
        }
        t += stride;
    }
    if front_weight <= 1.0e-5 {
        return out;
    }
    let front_distance = front / front_weight;
    out.depth = vec2<f32>(t_scene, front_distance);
    if thermal {
        out.colour = vec4<f32>(vec3<f32>(heat), transmittance);
        return out;
    }
    // The air in front of the cloud: dims what it scatters and adds its own where the cloud
    // hides the scene that already had it.
    let at = origin + ray * front_distance;
    let view_depth = dot(at - origin, frame.camera_forward.xyz);
    let frag = vec4<f32>(pixel, 0.5, 1.0);
    let haze = aerial_haze(frag, view_depth);
    let fog = fog_at(frag, at, view_depth);
    let covered = 1.0 - transmittance;
    scattered = (scattered * haze.a + haze.rgb * covered) * fog.a + fog.rgb * covered;
    out.colour = vec4<f32>(scattered, transmittance);
    return out;
}

// The direction of the ray through a full-resolution pixel position.
fn smoke_ray_at(pixel: vec2<f32>) -> vec3<f32> {
    return normalize(smoke_unproject(pixel, 1.0) - smoke.camera.xyz);
}

@fragment
fn fs_resolve(in: FullscreenOut) -> @location(0) vec4<f32> {
    let pixel = vec2<i32>(in.position.xy);
    let size = vec2<i32>(smoke.size.xy);
    let current = textureLoad(colour_in, pixel, 0);
    if smoke.params.y < 0.5 {
        return current;
    }
    // The neighbourhood's least and most: last frame's answer is clamped into it.
    var low = current;
    var high = current;
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            let s = textureLoad(colour_in, clamp(pixel + vec2<i32>(x, y), vec2<i32>(0), size - vec2<i32>(1)), 0);
            low = min(low, s);
            high = max(high, s);
        }
    }
    // Where the cloud's front was last frame.
    let front = textureLoad(depth_in, pixel, 0).y;
    let world = smoke.camera.xyz + smoke_ray_at(in.position.xy * 2.0) * min(front, SMOKE_NO_DEPTH);
    let clip = smoke.previous_view_proj * vec4<f32>(world, 1.0);
    if clip.w <= 1.0e-4 {
        return current;
    }
    let ndc = clip.xy / clip.w;
    let uv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
    if uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0 {
        return current;
    }
    let previous = clamp(textureSampleLevel(other_in, clamp_sampler, uv, 0.0), low, high);
    return mix(current, previous, smoke.params.z);
}

@fragment
fn fs_composite(in: FullscreenOut) -> @location(0) vec4<f32> {
    let pixel = vec2<i32>(in.position.xy);
    let distance = smoke_scene_distance(pixel);
    let size = vec2<i32>(smoke.size.xy);
    // The four half-resolution texels around this pixel, weighted by how near they are and by
    // how alike their depth is to this pixel's.
    let at = in.position.xy * 0.5 - 0.5;
    let corner = vec2<i32>(floor(at));
    let f = at - floor(at);
    var total = vec4<f32>(0.0);
    var weight = 0.0;
    var best = vec4<f32>(0.0, 0.0, 0.0, 1.0);
    var best_error = 3.0e38;
    for (var k = 0; k < 4; k++) {
        let offset = vec2<i32>(k & 1, k >> 1u);
        let texel = clamp(corner + offset, vec2<i32>(0), size - vec2<i32>(1));
        let s = textureLoad(colour_in, texel, 0);
        let d = textureLoad(depth_in, texel, 0).x;
        let bilinear = select(1.0 - f.x, f.x, offset.x == 1) * select(1.0 - f.y, f.y, offset.y == 1);
        let error = abs(d - distance) / max(distance, 1.0);
        let w = bilinear * (1.0 / (1.0e-2 + error * 10.0));
        total += s * w;
        weight += w;
        if error < best_error {
            best_error = error;
            best = s;
        }
    }
    var result = best;
    if weight > 1.0e-4 && best_error < 0.25 {
        result = total / weight;
    }
    return vec4<f32>(result.rgb, clamp(result.a, 0.0, 1.0));
}

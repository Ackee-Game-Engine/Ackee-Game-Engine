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
import package::common::lighting::{aerial_haze, ambient_sky, fog_at, hard_shadow_factor};
import package::common::clouds::cloud_phase;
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

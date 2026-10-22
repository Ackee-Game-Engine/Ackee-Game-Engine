// Ray-traced reflections (ray_reflections.rs): one GGX ray per pixel per frame against the
// scene's acceleration structures, shaded through `common/ray_scene.wgsl`.
//
// A pixel takes its surface from the depth and normal pre-pass, samples the visible normal
// distribution of its GGX lobe with a Halton point indexed by the frame, and traces. A hit is
// shaded; a miss reads the sky. What comes out is the radiance arriving along that one ray,
// which is far too noisy to look at -- `ray_denoise.wgsl` turns a frame of them into something
// the shading can use, and the shading multiplies by the split-sum BRDF the way it would the
// prefiltered environment.
//
// The Halton sequence is indexed by the frame counter and the pixel, never by a clock, so two
// runs of the same frame trace the same rays.

#include "common/lighting.wgsl"
#include "common/ray_scene.wgsl"
#include "common/depth.wgsl"
#include "common/octahedral.wgsl"

struct ReflectionParams {
    // The camera's inverse view-projection, for turning depth back into a world position.
    inverse_view_proj: mat4x4<f32>,
    // This frame's and last frame's view-projection *without* the temporal anti-aliasing
    // jitter, for where a hit point is and was on screen. `frame.view_proj` carries the jitter,
    // which would read as the hit point moving a fraction of a pixel every frame and set the
    // denoiser chasing it.
    view_proj: mat4x4<f32>,
    previous_view_proj: mat4x4<f32>,
    // x: traced pixels across, y: down, z: pixels per traced pixel, w: the frame counter
    size: vec4<f32>,
    // x: how far a ray travels, y: the roughness a surface stops tracing at, z: 1 when the
    // history is worth reading, w: the near plane
    settings: vec4<f32>,
};

@group(2) @binding(0) var<uniform> reflection: ReflectionParams;
@group(2) @binding(1) var scene_depth: texture_2d<f32>;
@group(2) @binding(2) var scene_normals: texture_2d<f32>;
// rgb: the radiance the ray found, a: how far it travelled (0 where nothing was traced).
@group(2) @binding(3) var traced: texture_storage_2d<rgba16float, write>;
// The hit point's motion in normalized device coordinates, for the denoiser's reprojection.
@group(2) @binding(4) var traced_motion: texture_storage_2d<rgba16float, write>;

// The Halton sequence's `index`-th value in `base` (the same construction TAA jitters with).
fn halton(index: u32, base: u32) -> f32 {
    var i = index;
    var result = 0.0;
    var fraction = 1.0 / f32(base);
    loop {
        if i == 0u {
            break;
        }
        result += fraction * f32(i % base);
        i /= base;
        fraction /= f32(base);
    }
    return result;
}

// A hash of the pixel, so neighbours do not all trace the same direction on the same frame.
fn pixel_hash(pixel: vec2<u32>) -> u32 {
    var h = pixel.x * 73856093u ^ pixel.y * 19349663u;
    h ^= h >> 13u;
    h *= 0x5bd1e995u;
    h ^= h >> 15u;
    return h;
}

// A half vector from the visible normal distribution of GGX (Heitz 2018), in world space.
// Sampling the *visible* normals rather than the whole distribution is what keeps a grazing
// view from spending most of its rays on microfacets it cannot see.
fn sample_ggx_vndf(n: vec3<f32>, v: vec3<f32>, roughness: f32, u: vec2<f32>) -> vec3<f32> {
    // Into the tangent frame of the surface.
    let up = select(vec3<f32>(0.0, 0.0, 1.0), vec3<f32>(1.0, 0.0, 0.0), abs(n.z) < 0.999);
    let t = normalize(cross(up, n));
    let b = cross(n, t);
    let ve = vec3<f32>(dot(v, t), dot(v, b), dot(v, n));

    let a = roughness * roughness;
    let vh = normalize(vec3<f32>(a * ve.x, a * ve.y, ve.z));
    let len2 = vh.x * vh.x + vh.y * vh.y;
    let t1 = select(vec3<f32>(1.0, 0.0, 0.0), vec3<f32>(-vh.y, vh.x, 0.0) * inverseSqrt(max(len2, 1e-8)), len2 > 0.0);
    let t2 = cross(vh, t1);
    let r = sqrt(u.x);
    let phi = 6.2831853 * u.y;
    var p1 = r * cos(phi);
    var p2 = r * sin(phi);
    let s = 0.5 * (1.0 + vh.z);
    p2 = (1.0 - s) * sqrt(max(1.0 - p1 * p1, 0.0)) + s * p2;
    let nh = p1 * t1 + p2 * t2 + sqrt(max(1.0 - p1 * p1 - p2 * p2, 0.0)) * vh;
    let h = normalize(vec3<f32>(a * nh.x, a * nh.y, max(nh.z, 0.0)));
    return normalize(t * h.x + b * h.y + n * h.z);
}

// The world position behind a traced pixel, from the pre-pass depth.
fn world_from_depth(uv: vec2<f32>, depth: f32) -> vec3<f32> {
    let ndc = vec3<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, depth);
    let world = reflection.inverse_view_proj * vec4<f32>(ndc, 1.0);
    return world.xyz / world.w;
}

// What the sky sends back along a ray that met nothing: the prefiltered environment at
// roughness 0, which is the sky itself, or the hemisphere's ambient without one.
fn sky_radiance(direction: vec3<f32>) -> vec3<f32> {
    if frame.environment.x <= 0.0 {
        return frame.ambient_color.rgb;
    }
    return textureSampleLevel(environment_specular, environment_sampler, env_dir(direction), 0.0).rgb
        * frame.environment_tint.rgb * frame.environment.x;
}

@compute @workgroup_size(8, 8)
fn cs_trace(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = vec2<u32>(u32(reflection.size.x), u32(reflection.size.y));
    if id.x >= size.x || id.y >= size.y {
        return;
    }
    let texel = vec2<i32>(id.xy);
    textureStore(traced_motion, texel, vec4<f32>(0.0));

    // The full-resolution pixel this traced one stands for: at half resolution, a different
    // one of its four each frame, in an order that crosses the block before it goes round it.
    // Always tracing the same one leaves every edge in a reflection stepped two pixels at a
    // time for good, however long the denoiser accumulates, because three pixels in four are
    // never asked what they see. Taking them in turn, the accumulation is an average over the
    // block, which is what a half-resolution texel ought to hold.
    let scale = i32(reflection.size.z);
    let turn = u32(reflection.size.w) & 3u;
    let corner = vec2<i32>(i32(((turn + 1u) >> 1u) & 1u), i32(turn & 1u));
    let full = min(
        texel * scale + corner * (scale - 1),
        vec2<i32>(textureDimensions(scene_depth, 0)) - vec2<i32>(1),
    );
    let depth = unpack_depth(textureLoad(scene_depth, full, 0));
    if depth >= 1.0 {
        // The sky: nothing to reflect off.
        textureStore(traced, texel, vec4<f32>(0.0));
        return;
    }
    let packed = textureLoad(scene_normals, full, 0);
    let roughness = packed.b;
    if roughness >= reflection.settings.y {
        // Too rough to be worth a ray: the probes and the prefiltered sky say the same thing.
        textureStore(traced, texel, vec4<f32>(0.0));
        return;
    }
    let n = octahedral_decode(packed.rg);
    let depth_size = vec2<f32>(textureDimensions(scene_depth, 0));
    let uv = (vec2<f32>(full) + vec2<f32>(0.5)) / depth_size;
    let position = world_from_depth(uv, depth);
    let v = normalize(frame.camera_position.xyz - position);
    if dot(n, v) <= 0.0 {
        textureStore(traced, texel, vec4<f32>(0.0));
        return;
    }

    // One ray, along a Halton point turned by a hash of the pixel: neighbouring pixels take
    // different directions on the same frame, and the denoiser is what puts them together.
    let frame_index = u32(reflection.size.w);
    let offset = pixel_hash(id.xy);
    let u = fract(vec2<f32>(
        halton(frame_index + 1u, 2u) + f32(offset & 0xffffu) / 65536.0,
        halton(frame_index + 1u, 3u) + f32((offset >> 16u) & 0xffffu) / 65536.0,
    ));
    let h = sample_ggx_vndf(n, v, roughness, u);
    var direction = reflect(-v, h);
    if dot(direction, n) <= 0.0 {
        // The lobe pointed into the surface; the mirror direction is the best fallback.
        direction = reflect(-v, n);
    }

    // The cone's half-angle: a rough lobe spreads, which is what picks the mip at a hit.
    let spread = clamp(roughness * roughness, 0.002, 0.5);
    // Off the surface along its normal, or a ray meets the triangle it started on.
    let origin = position + n * max(0.002, depth * 0.05);
    let hit = ray_trace(origin, direction, 0.0, reflection.settings.x);
    var radiance: vec3<f32>;
    var distance = reflection.settings.x;
    var previous_world = origin + direction * distance;
    if hit.hit {
        let surface = ray_hit_surface(hit, direction, spread);
        radiance = shade_hit(surface, direction);
        distance = hit.t;
        previous_world = surface.previous_position;
    } else {
        radiance = sky_radiance(direction);
    }
    // Clamped: one sample of a GGX lobe that lands on a bright emitter is a firefly the
    // denoiser would smear over a quarter of the screen.
    radiance = min(radiance, vec3<f32>(16.0));
    textureStore(traced, texel, vec4<f32>(radiance, distance));

    // Where the reflected *image* was on screen last frame, minus where it is now: the denoiser
    // follows the reflection rather than the surface, so a mirror's image tracks what moves in
    // it and how the eye moves past it. The image of a thing in a mirror is not where the
    // thing is: it lies behind the glass, on the line of sight, as far past the surface as the
    // ray travelled to reach the thing. That virtual point is what is reprojected. Projecting
    // the hit point itself is right only while the eye turns on the spot; once it walks, the
    // hit point and its image slide across the screen at different rates, the history is read
    // from the wrong place, and the clamp throws it away: a reflection that crawls with grain
    // whenever the player moves. A wide lobe's rays end at all sorts of distances, so its
    // image is taken to lie nearer the surface, where its history is steadier.
    let sharp = 1.0 - 0.5 * clamp(roughness / max(reflection.settings.y, 1e-3), 0.0, 1.0);
    let image = position - v * (distance * sharp);
    // And if what was hit has moved since, so has its image, by as much.
    let moved = previous_world - (origin + direction * distance);
    let now = reflection.view_proj * vec4<f32>(image, 1.0);
    let before = reflection.previous_view_proj * vec4<f32>(image + moved, 1.0);
    if now.w > 0.0 && before.w > 0.0 {
        // Blue says a ray was traced here, which is what the temporal anti-aliasing asks.
        textureStore(traced_motion, texel, vec4<f32>(now.xy / now.w - before.xy / before.w, 1.0, 0.0));
    }
}

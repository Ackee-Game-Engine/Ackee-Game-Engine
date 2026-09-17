// The reflection denoiser (ray_reflections.rs): one noisy ray per pixel per frame into a
// picture.
//
// Two passes:
//
// 1. **Temporal** (`cs_temporal`): each pixel reads last frame's result where its *hit point*
//    was on screen, not where its surface was -- a mirror's image moves with what is in it.
//    The history is clamped to the mean and variance of this frame's 3x3 neighbourhood, which
//    is what throws it out at a disocclusion without needing to know that one happened, and
//    blended in with a weight that falls as the pixel accumulates frames.
// 2. **Spatial** (`cs_atrous`): an a-trous pass over the temporal result, with a radius that
//    grows with roughness (a mirror needs no blur; a satin surface needs a wide one) and edge
//    stops on depth and normal so the blur does not cross a silhouette.
//
// Both keep the accumulated frame count in the alpha channel, so a pixel that has just been
// disoccluded is blurred harder than one that has been still for a second.

#include "common/depth.wgsl"
#include "common/octahedral.wgsl"

struct DenoiseParams {
    // x: traced pixels across, y: down, z: pixels per traced pixel, w: 1 when the history is
    // worth reading
    size: vec4<f32>,
    // x: the a-trous step in texels, y: how many frames a pixel may accumulate, z: the
    // roughness a surface stops tracing at
    settings: vec4<f32>,
};

@group(0) @binding(0) var<uniform> denoise: DenoiseParams;
@group(0) @binding(1) var scene_depth: texture_2d<f32>;
@group(0) @binding(2) var scene_normals: texture_2d<f32>;
// What this pass filters: the frame's own rays for `cs_temporal`, the temporal result for
// `cs_atrous`. rgb is radiance; a is the hit distance in the first and the accumulated frame
// count in the second.
@group(0) @binding(3) var traced: texture_2d<f32>;
// The second texture each pass needs, which is not the same one: `cs_temporal` reads the hit
// point's motion in normalized device coordinates, `cs_atrous` reads the frame's own rays for
// the hit distance it carries through to the shading's debug view.
@group(0) @binding(4) var extra: texture_2d<f32>;
// rgb: the accumulated radiance, a: how many frames it has accumulated.
@group(0) @binding(5) var history: texture_2d<f32>;
@group(0) @binding(6) var output: texture_storage_2d<rgba16float, write>;

// The surface behind a traced pixel: its depth (linearised only in the sense of the depth
// buffer's own value, which the edge stop compares like for like) and its normal.
struct Surface {
    depth: f32,
    normal: vec3<f32>,
    roughness: f32,
};

fn surface_at(texel: vec2<i32>) -> Surface {
    let scale = i32(denoise.size.z);
    let full = texel * scale + vec2<i32>(scale / 2);
    let packed = textureLoad(scene_normals, full, 0);
    var out: Surface;
    out.depth = unpack_depth(textureLoad(scene_depth, full, 0));
    out.normal = octahedral_decode(packed.rg);
    out.roughness = packed.b;
    return out;
}

@compute @workgroup_size(8, 8)
fn cs_temporal(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = vec2<i32>(i32(denoise.size.x), i32(denoise.size.y));
    if i32(id.x) >= size.x || i32(id.y) >= size.y {
        return;
    }
    let texel = vec2<i32>(id.xy);
    let current = textureLoad(traced, texel, 0);
    if current.a <= 0.0 {
        // Nothing was traced here (sky, or too rough): the shading falls back on its own.
        textureStore(output, texel, vec4<f32>(0.0));
        return;
    }

    // This frame's neighbourhood, for the clamp. Nine samples is enough to bound one lobe's
    // spread and cheap enough to do before the blur rather than after it.
    var mean = vec3<f32>(0.0);
    var mean_square = vec3<f32>(0.0);
    var count = 0.0;
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            let at = clamp(texel + vec2<i32>(x, y), vec2<i32>(0), size - vec2<i32>(1));
            let sample = textureLoad(traced, at, 0);
            if sample.a > 0.0 {
                mean += sample.rgb;
                mean_square += sample.rgb * sample.rgb;
                count += 1.0;
            }
        }
    }
    mean /= max(count, 1.0);
    let variance = max(mean_square / max(count, 1.0) - mean * mean, vec3<f32>(0.0));
    let deviation = sqrt(variance);

    var blended = current.rgb;
    var frames = 1.0;
    if denoise.size.w > 0.5 {
        // Where the hit point was on screen last frame. The motion is in normalized device
        // coordinates, whose y runs the other way from a texture's.
        let motion = textureLoad(extra, texel, 0).rg;
        let uv = (vec2<f32>(texel) + vec2<f32>(0.5)) / vec2<f32>(size);
        let previous = uv - vec2<f32>(motion.x, -motion.y) * 0.5;
        if all(previous >= vec2<f32>(0.0)) && all(previous < vec2<f32>(1.0)) {
            let at = vec2<i32>(previous * vec2<f32>(size));
            let old = textureLoad(history, clamp(at, vec2<i32>(0), size - vec2<i32>(1)), 0);
            if old.a > 0.0 {
                // The clamp is what rejects a disocclusion: a history that does not belong
                // here is outside the spread of what this frame's rays found.
                let clamped = clamp(old.rgb, mean - deviation * 2.0, mean + deviation * 2.0);
                frames = min(old.a + 1.0, denoise.settings.y);
                blended = mix(clamped, current.rgb, 1.0 / frames);
            }
        }
    }
    textureStore(output, texel, vec4<f32>(blended, frames));
}

@compute @workgroup_size(8, 8)
fn cs_atrous(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = vec2<i32>(i32(denoise.size.x), i32(denoise.size.y));
    if i32(id.x) >= size.x || i32(id.y) >= size.y {
        return;
    }
    let texel = vec2<i32>(id.xy);
    let centre = textureLoad(traced, texel, 0);
    if centre.a <= 0.0 {
        textureStore(output, texel, vec4<f32>(0.0));
        return;
    }
    let here = surface_at(texel);
    // A mirror is left alone; the blur widens toward the roughness the trace stops at, and
    // narrows again as a pixel accumulates frames and needs it less.
    let spread = clamp(here.roughness / max(denoise.settings.z, 1e-3), 0.0, 1.0);
    let confidence = clamp(centre.a / max(denoise.settings.y, 1.0), 0.0, 1.0);
    let radius = denoise.settings.x * spread * (1.0 - 0.75 * confidence);
    if radius < 0.5 {
        textureStore(output, texel, centre);
        return;
    }
    let step = max(i32(radius), 1);

    // The 5x5 a-trous kernel (B3 spline), taken at `step` apart.
    let kernel = array<f32, 3>(0.375, 0.25, 0.0625);
    var sum = vec3<f32>(0.0);
    var weight_sum = 0.0;
    for (var y = -2; y <= 2; y++) {
        for (var x = -2; x <= 2; x++) {
            let at = texel + vec2<i32>(x, y) * step;
            if any(at < vec2<i32>(0)) || any(at >= size) {
                continue;
            }
            let sample = textureLoad(traced, at, 0);
            if sample.a <= 0.0 {
                continue;
            }
            let there = surface_at(at);
            // Edge stops: a neighbour facing elsewhere, or standing at a different depth, is
            // reflecting something else.
            let normal_weight = pow(max(dot(here.normal, there.normal), 0.0), 32.0);
            let depth_weight = exp(-abs(here.depth - there.depth) * 4096.0);
            let weight = kernel[abs(x)] * kernel[abs(y)] * normal_weight * depth_weight;
            sum += sample.rgb * weight;
            weight_sum += weight;
        }
    }
    // The hit distance rides through from the frame's own rays: the shading reads it for the
    // ray-distance debug view, and the accumulated frame count has done its work by here.
    let distance = textureLoad(extra, texel, 0).a;
    if weight_sum <= 0.0 {
        textureStore(output, texel, vec4<f32>(centre.rgb, distance));
        return;
    }
    textureStore(output, texel, vec4<f32>(sum / weight_sum, distance));
}

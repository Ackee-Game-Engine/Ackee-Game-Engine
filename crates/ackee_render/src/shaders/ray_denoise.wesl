// The reflection denoiser (ray_reflections.rs): one noisy ray per pixel per frame into a
// picture. It does not care where the rays came from: the ray-traced reflections and the
// screen-space ones both hand it a frame of radiance and hit distances, and it hands the
// shading the same thing back, still.
//
// Two stages:
//
// 1. **Temporal** (`cs_temporal`): each pixel reads last frame's result where the *image* in
//    its reflection was on screen, not where its surface was -- a mirror's image moves with
//    what is in it, and with the eye. Before anything is blended, a ray far brighter than its
//    neighbours found is pulled back to them: one sample of a lobe that happened to land on a
//    lamp is a firefly, and a firefly let into the history is a flicker for the next half
//    second. The history is read with a bilinear filter over the taps that hold something
//    (reading the nearest texel makes a reflection crawl as the eye turns), clamped to the
//    mean and variance of this frame's 3x3 neighbourhood, which is what throws it out at a
//    disocclusion without needing to know that one happened, and blended in with a weight that
//    falls as the pixel accumulates frames and as either side gets brighter, since it is the
//    bright end of a reflection that is seen to flicker.
// 2. **Spatial** (`cs_atrous`, three times over): an a-trous filter at steps of one, two and
//    four texels, with a radius that grows with roughness (a mirror needs no blur; a satin
//    surface needs a wide one) and with how little a pixel has accumulated. Edge stops on
//    depth and normal keep it from crossing a silhouette, and one on luminance, scaled by how
//    noisy the neighbourhood is, keeps it from rubbing out the edges *in* the reflection: a
//    lamp's reflection stays a lamp's shape while the grain round it goes.
//
// Every pass but the last keeps the accumulated frame count in the alpha channel, so a pixel
// that has just been disoccluded is blurred harder than one that has been still for a second.

import package::common::depth::unpack_depth;
import package::common::octahedral::octahedral_decode;

struct DenoiseParams {
    // x: traced pixels across, y: down, z: pixels per traced pixel, w: 1 when the history is
    // worth reading
    size: vec4<f32>,
    // x: the widest a-trous radius in texels, y: how many frames a pixel may accumulate, z: the
    // roughness a surface stops tracing at, w: this a-trous pass's step in texels, negative on
    // the last pass, which hands the hit distance on in place of the frame count
    settings: vec4<f32>,
};

@group(0) @binding(0) var<uniform> denoise: DenoiseParams;
@group(0) @binding(1) var scene_depth: texture_2d<f32>;
@group(0) @binding(2) var scene_normals: texture_2d<f32>;
// What this pass filters: the frame's own rays for `cs_temporal`, the pass before for
// `cs_atrous`. rgb is radiance; a is the hit distance in the first and the accumulated frame
// count in the second.
@group(0) @binding(3) var traced: texture_2d<f32>;
// The second texture each pass needs, which is not the same one: `cs_temporal` reads the
// reflected image's motion in normalized device coordinates, `cs_atrous` reads the frame's own
// rays for the hit distance its last pass carries through to the shading's debug view.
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

fn luminance_of(colour: vec3<f32>) -> f32 {
    return dot(colour, vec3<f32>(0.2126, 0.7152, 0.0722));
}

@compute @workgroup_size(8, 8)
fn cs_temporal(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = vec2<i32>(i32(denoise.size.x), i32(denoise.size.y));
    if i32(id.x) >= size.x || i32(id.y) >= size.y {
        return;
    }
    let texel = vec2<i32>(id.xy);
    var current = textureLoad(traced, texel, 0);
    if current.a <= 0.0 {
        // Nothing was traced here (sky, or too rough): the shading falls back on its own.
        textureStore(output, texel, vec4<f32>(0.0));
        return;
    }

    // This frame's neighbourhood. Nine samples is enough to bound one lobe's spread and cheap
    // enough to do before the blur rather than after it. The centre is kept out of the first
    // sums: they are what it is judged against.
    var others = vec3<f32>(0.0);
    var others_square = vec3<f32>(0.0);
    var others_count = 0.0;
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            if x == 0 && y == 0 {
                continue;
            }
            let at = clamp(texel + vec2<i32>(x, y), vec2<i32>(0), size - vec2<i32>(1));
            let sample = textureLoad(traced, at, 0);
            if sample.a > 0.0 {
                others += sample.rgb;
                others_square += sample.rgb * sample.rgb;
                others_count += 1.0;
            }
        }
    }
    // The firefly: a ray much brighter than anything round it found. Pulled back to the top
    // of what they did find, keeping its colour. Three neighbours is the least that can say
    // what "round it" is.
    if others_count >= 3.0 {
        let around = others / others_count;
        let spread = sqrt(max(others_square / others_count - around * around, vec3<f32>(0.0)));
        let ceiling = luminance_of(around) + 3.0 * luminance_of(spread) + 0.02;
        let brightness = luminance_of(current.rgb);
        if brightness > ceiling {
            current = vec4<f32>(current.rgb * (ceiling / brightness), current.a);
        }
    }
    let count = others_count + 1.0;
    let mean = (others + current.rgb) / count;
    let mean_square = (others_square + current.rgb * current.rgb) / count;
    let deviation = sqrt(max(mean_square - mean * mean, vec3<f32>(0.0)));

    var blended = current.rgb;
    var frames = 1.0;
    if denoise.size.w > 0.5 {
        // Where the reflected image was on screen last frame. The motion is in normalized
        // device coordinates, whose y runs the other way from a texture's.
        let motion = textureLoad(extra, texel, 0).rg;
        let uv = (vec2<f32>(texel) + vec2<f32>(0.5)) / vec2<f32>(size);
        let previous = uv - vec2<f32>(motion.x, -motion.y) * 0.5;
        if all(previous >= vec2<f32>(0.0)) && all(previous < vec2<f32>(1.0)) {
            // Four taps, weighted as a bilinear filter would and then by whether each holds
            // anything: a tap that traced nothing last frame is black, and would darken the
            // edge of every reflection it was filtered into.
            let position = previous * vec2<f32>(size) - vec2<f32>(0.5);
            let base = vec2<i32>(floor(position));
            let f = position - floor(position);
            var old = vec3<f32>(0.0);
            var old_frames = 0.0;
            var old_weight = 0.0;
            for (var ty = 0; ty <= 1; ty++) {
                for (var tx = 0; tx <= 1; tx++) {
                    let at = clamp(base + vec2<i32>(tx, ty), vec2<i32>(0), size - vec2<i32>(1));
                    let tap = textureLoad(history, at, 0);
                    if tap.a <= 0.0 {
                        continue;
                    }
                    let w = select(1.0 - f.x, f.x, tx == 1) * select(1.0 - f.y, f.y, ty == 1);
                    old += tap.rgb * w;
                    old_frames += tap.a * w;
                    old_weight += w;
                }
            }
            if old_weight > 0.05 {
                old /= old_weight;
                old_frames /= old_weight;
                // The clamp is what rejects a disocclusion: a history that does not belong
                // here is outside the spread of what this frame's rays found.
                let clamped = clamp(old, mean - deviation * 2.0, mean + deviation * 2.0);
                // How far the clamp had to move it says how much of it to believe: a history
                // that fitted keeps its frames, one that was dragged in starts nearly afresh.
                let moved = luminance_of(abs(clamped - old)) / (luminance_of(old) + 0.05);
                let trusted = mix(old_frames, 1.0, clamp(moved * 2.0, 0.0, 1.0));
                frames = min(trusted + 1.0, denoise.settings.y);
                // Weighted down by brightness on both sides, so that a bright sample moves the
                // result less than a dim one: the eye sees flicker in the highlights.
                let weight_now = (1.0 / frames) / (1.0 + luminance_of(current.rgb));
                let weight_old = (1.0 - 1.0 / frames) / (1.0 + luminance_of(clamped));
                blended = (current.rgb * weight_now + clamped * weight_old)
                    / max(weight_now + weight_old, 1e-5);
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
    let last = denoise.settings.w < 0.0;
    let step = max(i32(abs(denoise.settings.w)), 1);
    // The hit distance rides through from the frame's own rays on the last pass: the shading
    // reads it for the ray-distance debug view, and the frame count has done its work by then.
    let carried = select(centre.a, textureLoad(extra, texel, 0).a, last);

    let here = surface_at(texel);
    // A mirror is left alone; the blur widens toward the roughness the trace stops at, and
    // narrows again as a pixel accumulates frames and needs it less. A pixel with almost no
    // history is blurred a little whatever its surface: that is a disocclusion, and its one
    // or two samples are all it has.
    let spread = clamp(here.roughness / max(denoise.settings.z, 1e-3), 0.0, 1.0);
    let confidence = clamp(centre.a / max(denoise.settings.y, 1.0), 0.0, 1.0);
    let fresh = 1.0 - clamp((centre.a - 1.0) / 6.0, 0.0, 1.0);
    let radius = denoise.settings.x * max(spread * (1.0 - 0.75 * confidence), 0.35 * fresh);
    // This pass reaches two steps out: it has work to do only if the radius gets that far.
    if radius < f32(step) * 0.5 {
        textureStore(output, texel, vec4<f32>(centre.rgb, carried));
        return;
    }

    // How noisy the neighbourhood is, for the luminance stop: grain is forgiven in proportion
    // to how much of it there is, and an edge in the reflection is more than grain.
    var lum_mean = 0.0;
    var lum_square = 0.0;
    var lum_count = 0.0;
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            let at = clamp(texel + vec2<i32>(x, y), vec2<i32>(0), size - vec2<i32>(1));
            let sample = textureLoad(traced, at, 0);
            if sample.a > 0.0 {
                let l = luminance_of(sample.rgb);
                lum_mean += l;
                lum_square += l * l;
                lum_count += 1.0;
            }
        }
    }
    lum_mean /= max(lum_count, 1.0);
    let lum_deviation = sqrt(max(lum_square / max(lum_count, 1.0) - lum_mean * lum_mean, 0.0));
    let lum_centre = luminance_of(centre.rgb);
    let lum_scale = 1.0 / (3.0 * lum_deviation + 0.04 * (lum_centre + lum_mean) + 1e-3);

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
            // reflecting something else; one much brighter or darker than the grain allows is
            // the other side of an edge in what is reflected.
            let normal_weight = pow(max(dot(here.normal, there.normal), 0.0), 32.0);
            let depth_weight = exp(-abs(here.depth - there.depth) * 4096.0);
            let lum_weight = exp(-abs(luminance_of(sample.rgb) - lum_centre) * lum_scale);
            let weight = kernel[abs(x)] * kernel[abs(y)] * normal_weight * depth_weight * lum_weight;
            sum += sample.rgb * weight;
            weight_sum += weight;
        }
    }
    if weight_sum <= 0.0 {
        textureStore(output, texel, vec4<f32>(centre.rgb, carried));
        return;
    }
    textureStore(output, texel, vec4<f32>(sum / weight_sum, carried));
}

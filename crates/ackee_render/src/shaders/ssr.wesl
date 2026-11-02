// Screen-space reflections at half resolution (screen_space.rs), from the depth pre-pass.
//
// The renderer is forward, so there is no G-buffer to reflect from and nowhere to composite
// reflections afterwards: by the time the scene is drawn, its specular is already in the
// pixels. This runs *before* the forward pass instead, against this frame's depth and the
// previous frame's colour, and the forward shader blends the result into its own specular —
// no double counting, no composite pass, and one frame of latency, which is what screen-space
// reflections always have.
//
// A pixel takes its position from the depth pre-pass and its normal and roughness from the
// normal one, reflects the view direction, and marches the depth buffer. The march is across
// the *screen*, a fixed number of pixels at a time, with the ray's depth carried along it
// perspective-correctly (McGuire and Mara, "Efficient GPU Screen-Space Ray Tracing", 2014).
// Marching in view space a fixed distance at a time, which this used to do, spends its steps
// by the metre rather than by the pixel: a ray across a floor toward the horizon covers a few
// pixels in dozens of steps, and one up to a lamp overhead covers hundreds of pixels in the
// same dozens, passes clean under the lamp between two of them, and leaves a black slash
// through its reflection.
//
// A step is a hit when the ray's depth *over the step* reaches the surface in that pixel and
// was not already more than a thickness behind it: testing the span rather than its end is
// what catches a ray that went from in front of a thin thing to behind it in one stride. The
// hit is then halved between the step before and the step after until it sits on the surface.
// The first stride is shortened by a fraction that changes with the pixel and the frame, so
// what banding the stride leaves is grain the temporal anti-aliasing takes out, not contours.
//
// Roughness never bends the ray: this traces the mirror direction and reports what it found,
// and the forward shader decides how much of it a surface takes. What it found is written
// premultiplied by how much it is to be believed, because the forward shader reads this at
// twice the resolution through a filter, and a filter across the edge of a reflection
// otherwise mixes in the black of the texel beside it that found nothing.

import package::common::depth::unpack_depth;
import package::common::octahedral::octahedral_decode;

struct SsrParams {
    inverse_projection: mat4x4<f32>,
    projection: mat4x4<f32>,
    // The rotation from world space to view space, for the pre-pass normals.
    view: mat4x4<f32>,
    // x: steps, y: thickness in meters, z: how far a ray may travel, w: 1 when the previous
    // frame's colour is worth reading
    settings: vec4<f32>,
    // xy: size of a reflection texel in UV, zw: depth texture size in pixels
    texel: vec4<f32>,
    // x: the frame counter, for the jitter
    frame: vec4<f32>,
};

@group(0) @binding(0) var<uniform> params: SsrParams;
// The pre-pass depth (common/depth.wgsl): the depth buffer's value, 1 where nothing was drawn.
@group(0) @binding(1) var depth_texture: texture_2d<f32>;
// The finished colour of the previous frame, and this frame's motion vectors.
@group(0) @binding(2) var previous_colour: texture_2d<f32>;
@group(0) @binding(3) var velocity_texture: texture_2d<f32>;
@group(0) @binding(4) var colour_sampler: sampler;
// The pre-pass normals: octahedral in rg, roughness in b.
@group(0) @binding(5) var normal_texture: texture_2d<f32>;


fn depth_texel(pixel: vec2<i32>) -> f32 {
    return unpack_depth(textureLoad(depth_texture, pixel, 0));
}

struct VertexOut {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_fullscreen(@builtin(vertex_index) index: u32) -> VertexOut {
    let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    var out: VertexOut;
    out.position = vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.0, 1.0);
    out.uv = uv;
    return out;
}

fn clamp_pixel(pixel: vec2<i32>) -> vec2<i32> {
    return clamp(pixel, vec2<i32>(0), vec2<i32>(params.texel.zw) - vec2<i32>(1));
}

// View-space position of the surface in a depth texel (the camera looks down -Z), taken at the
// texel's centre, where its depth was rasterized.
fn position_at(pixel: vec2<i32>) -> vec3<f32> {
    let texel = clamp_pixel(pixel);
    let uv = (vec2<f32>(texel) + 0.5) / params.texel.zw;
    let ndc = vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, depth_texel(texel), 1.0);
    let position = params.inverse_projection * ndc;
    return position.xyz / position.w;
}

// How far in front of the camera the surface in a pixel is, in meters.
fn scene_distance(pixel: vec2<f32>) -> f32 {
    return -position_at(vec2<i32>(pixel)).z;
}

// Interleaved gradient noise (Jimenez 2014), turned by the frame: a different fraction of a
// stride in every pixel and every frame, with no two neighbours alike.
fn stride_jitter(pixel: vec2<f32>) -> f32 {
    let turned = pixel + 5.588238 * (params.frame.x % 64.0);
    return fract(52.9829189 * fract(dot(turned, vec2<f32>(0.06711056, 0.00583715))));
}

@fragment
fn fs_reflect(in: VertexOut) -> @location(0) vec4<f32> {
    let pixel = clamp_pixel(vec2<i32>(in.position.xy) * 2);
    let depth = depth_texel(pixel);
    // Nothing was drawn here, or the previous frame is not worth reading yet.
    if depth >= 1.0 || params.settings.w < 0.5 {
        return vec4<f32>(0.0);
    }
    let origin = position_at(pixel);
    let packed = textureLoad(normal_texture, pixel, 0);
    let normal = normalize((params.view * vec4<f32>(octahedral_decode(packed.rg), 0.0)).xyz);
    let incident = normalize(origin);
    if dot(normal, incident) >= 0.0 {
        return vec4<f32>(0.0);
    }
    let direction = reflect(incident, normal);
    // A ray coming back toward the camera has nothing on screen to show, and is where
    // screen-space reflections look worst.
    let toward_camera = clamp(direction.z, 0.0, 1.0);
    if toward_camera > 0.75 {
        return vec4<f32>(0.0);
    }

    // The ray, from just off the surface to as far as it may go, stopped short of the camera's
    // own plane if it is headed there: behind the eye there is no screen to march across.
    let start = origin + normal * (0.01 + 0.002 * -origin.z);
    var reach = params.settings.z;
    if direction.z > 0.0 {
        reach = min(reach, (-start.z - 0.05) / direction.z);
    }
    if reach <= 0.0 {
        return vec4<f32>(0.0);
    }
    let end = start + direction * reach;

    // Both ends on the screen, in pixels, with what is needed to carry depth between them:
    // 1/w is linear across the screen, and so is z/w, so z is their quotient at any point.
    let size = params.texel.zw;
    let clip0 = params.projection * vec4<f32>(start, 1.0);
    let clip1 = params.projection * vec4<f32>(end, 1.0);
    let k0 = 1.0 / clip0.w;
    let k1 = 1.0 / clip1.w;
    let p0 = (clip0.xy * k0 * vec2<f32>(0.5, -0.5) + vec2<f32>(0.5)) * size;
    let p1 = (clip1.xy * k1 * vec2<f32>(0.5, -0.5) + vec2<f32>(0.5)) * size;
    let q0 = start.z * k0;
    let q1 = end.z * k1;
    let span = p1 - p0;
    let pixels = max(abs(span.x), abs(span.y));
    if pixels < 1.0 {
        return vec4<f32>(0.0);
    }
    // How much of the ray is on the screen: the rest is not worth a step.
    var visible = 1.0;
    if span.x > 0.0 { visible = min(visible, (size.x - 1.0 - p0.x) / span.x); }
    if span.x < 0.0 { visible = min(visible, (0.0 - p0.x) / span.x); }
    if span.y > 0.0 { visible = min(visible, (size.y - 1.0 - p0.y) / span.y); }
    if span.y < 0.0 { visible = min(visible, (0.0 - p0.y) / span.y); }
    visible = clamp(visible, 0.0, 1.0);

    let steps = max(params.settings.x, 1.0);
    let thickness = params.settings.y;
    // As many pixels a step as it takes to cover what is visible, and never less than one.
    let stride = max(pixels * visible / steps, 1.0);
    let count = i32(min(steps, pixels * visible / stride));
    let dt = stride / pixels;

    var t = dt * (0.25 + 0.75 * stride_jitter(in.position.xy));
    var before = -start.z;
    var found = false;
    var low = 0.0;
    var high = 0.0;
    for (var i = 0; i < count; i++) {
        let p = p0 + span * t;
        let ray = -(mix(q0, q1, t) / mix(k0, k1, t));
        let surface = scene_distance(p);
        // The ray's depth over this step, against the surface: reached it, and was not
        // already more than a thickness past it. The thickness grows with the stride's own
        // depth, since a long step may honestly pass that far behind a thin edge.
        let nearer = min(before, ray);
        let further = max(before, ray);
        if further >= surface && nearer <= surface + thickness + (further - nearer) {
            low = t - dt;
            high = t;
            found = true;
            break;
        }
        before = ray;
        t += dt;
    }
    if !found {
        return vec4<f32>(0.0);
    }
    // Halve the step until the hit sits on the surface rather than wherever the march stopped.
    low = max(low, 0.0);
    for (var refine = 0; refine < 6; refine++) {
        let middle = (low + high) * 0.5;
        let p = p0 + span * middle;
        let ray = -(mix(q0, q1, middle) / mix(k0, k1, middle));
        if ray >= scene_distance(p) {
            high = middle;
        } else {
            low = middle;
        }
    }
    let hit_pixel = p0 + span * high;
    let hit_ray = -(mix(q0, q1, high) / mix(k0, k1, high));
    // A hit that is still well behind what is there went behind it, not into it.
    if hit_ray - scene_distance(hit_pixel) > thickness {
        return vec4<f32>(0.0);
    }
    let hit = hit_pixel / size;

    // What was at that pixel in the previous frame, which is the colour the hit surface had.
    // The motion is in normalized device coordinates: twice a UV's span, and y the other way.
    let motion = textureLoad(velocity_texture, clamp_pixel(vec2<i32>(hit_pixel)), 0).rg;
    let previous = hit - motion * vec2<f32>(0.5, -0.5);
    if any(previous < vec2<f32>(0.0)) || any(previous > vec2<f32>(1.0)) {
        return vec4<f32>(0.0);
    }
    // Confidence: out over the screen's edges, down as the ray turns back toward the camera,
    // and out over the last of its reach, so reflections fade instead of cutting off.
    let edge = min(min(hit.x, 1.0 - hit.x), min(hit.y, 1.0 - hit.y));
    let confidence = clamp(edge * 10.0, 0.0, 1.0)
        * (1.0 - toward_camera / 0.75)
        * clamp((1.0 - high) * 8.0, 0.0, 1.0);
    let colour = textureSampleLevel(previous_colour, colour_sampler, previous, 0.0).rgb;
    return vec4<f32>(colour * confidence, confidence);
}

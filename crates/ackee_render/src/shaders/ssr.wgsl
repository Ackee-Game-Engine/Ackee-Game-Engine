// Screen-space reflections at half resolution (screen_space.rs), from the depth pre-pass.
//
// The renderer is forward, so there is no G-buffer to reflect from and nowhere to composite
// reflections afterwards: by the time the scene is drawn, its specular is already in the
// pixels. This runs *before* the forward pass instead, against this frame's depth and the
// previous frame's colour, and the forward shader blends the result into its own specular —
// no double counting, no composite pass, and one frame of latency, which is what screen-space
// reflections always have.
//
// A pixel reconstructs its view-space position and normal from depth (the same way ao.wgsl
// does; there is no normal buffer), reflects the view direction, marches the depth buffer in
// view space, and on a hit reprojects that pixel into the previous frame with its motion
// vector. Roughness never comes into it: this traces the mirror direction and reports what it
// found, and the forward shader decides how much of it a surface takes.

struct SsrParams {
    inverse_projection: mat4x4<f32>,
    projection: mat4x4<f32>,
    // x: steps, y: thickness in meters, z: how far a ray may travel, w: 1 when the previous
    // frame's colour is worth reading
    settings: vec4<f32>,
    // xy: size of a reflection texel in UV, zw: depth texture size in pixels
    texel: vec4<f32>,
};

@group(0) @binding(0) var<uniform> params: SsrParams;
// The pre-pass depth (common/depth.wgsl): the depth buffer's value, 1 where nothing was drawn.
@group(0) @binding(1) var depth_texture: texture_2d<f32>;
// The finished colour of the previous frame, and this frame's motion vectors.
@group(0) @binding(2) var previous_colour: texture_2d<f32>;
@group(0) @binding(3) var velocity_texture: texture_2d<f32>;
@group(0) @binding(4) var colour_sampler: sampler;

#include "common/depth.wgsl"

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

// The view-space normal from neighbouring depths, using the neighbour on the flatter side so
// edges don't bend it. The same reconstruction ao.wgsl does: there is no normal buffer, and a
// pre-pass that wrote one would cost every frame that uses the depth for anything else.
fn view_normal(pixel: vec2<i32>, center: vec3<f32>) -> vec3<f32> {
    let right = position_at(pixel + vec2<i32>(1, 0)) - center;
    let left = center - position_at(pixel - vec2<i32>(1, 0));
    let down = position_at(pixel + vec2<i32>(0, 1)) - center;
    let up = center - position_at(pixel - vec2<i32>(0, 1));
    // At the screen's edges only the inner neighbour exists.
    let last = vec2<i32>(params.texel.zw) - vec2<i32>(1);
    let use_right = pixel.x <= 0 || (pixel.x < last.x && abs(right.z) < abs(left.z));
    let use_down = pixel.y <= 0 || (pixel.y < last.y && abs(down.z) < abs(up.z));
    let horizontal = select(left, right, use_right);
    let vertical = select(up, down, use_down);
    let n = normalize(cross(vertical, horizontal));
    return select(-n, n, dot(n, -center) > 0.0);
}

// Where a view-space point lands on the screen, in UV.
fn project(position: vec3<f32>) -> vec3<f32> {
    let clip = params.projection * vec4<f32>(position, 1.0);
    let ndc = clip.xyz / max(clip.w, 1e-6);
    return vec3<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5, ndc.z);
}

fn on_screen(uv: vec2<f32>) -> bool {
    return all(uv >= vec2<f32>(0.0)) && all(uv <= vec2<f32>(1.0));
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
    let normal = view_normal(pixel, origin);
    let direction = reflect(normalize(origin), normal);
    // A ray coming back toward the camera has nothing on screen to show, and is where
    // screen-space reflections look worst.
    let toward_camera = clamp(direction.z, 0.0, 1.0);
    if toward_camera > 0.75 {
        return vec4<f32>(0.0);
    }
    let steps = i32(params.settings.x);
    let thickness = params.settings.y;
    let reach = params.settings.z;
    let step = reach / f32(steps);
    var travelled = step;
    var hit = vec2<f32>(0.0);
    var found = false;
    for (var i = 0; i < steps; i++) {
        let point = origin + direction * travelled;
        let screen = project(point);
        if !on_screen(screen.xy) || screen.z <= 0.0 {
            break;
        }
        let surface = position_at(vec2<i32>(screen.xy * params.texel.zw));
        // The camera looks down -Z, so a surface in front of the ray has the greater z.
        let behind = surface.z - point.z;
        if behind > 0.0 && behind < thickness {
            // Halve the last step a few times, so the hit lands on the surface rather than
            // wherever the march happened to stop.
            var near = travelled - step;
            var far = travelled;
            for (var refine = 0; refine < 5; refine++) {
                let middle = (near + far) * 0.5;
                let at = project(origin + direction * middle);
                let between = position_at(vec2<i32>(at.xy * params.texel.zw)).z
                    - (origin + direction * middle).z;
                if between > 0.0 && between < thickness {
                    far = middle;
                } else {
                    near = middle;
                }
            }
            hit = project(origin + direction * far).xy;
            found = true;
            break;
        }
        travelled += step;
    }
    if !found {
        return vec4<f32>(0.0);
    }
    // What was at that pixel in the previous frame, which is the colour the hit surface had.
    let motion = textureLoad(velocity_texture, clamp_pixel(vec2<i32>(hit * params.texel.zw)), 0).rg;
    let previous = hit - motion;
    if !on_screen(previous) {
        return vec4<f32>(0.0);
    }
    // Confidence: out over the screen's edges, and down as the ray turns back toward the
    // camera, so reflections fade instead of cutting off.
    let edge = min(min(hit.x, 1.0 - hit.x), min(hit.y, 1.0 - hit.y));
    let confidence = clamp(edge * 10.0, 0.0, 1.0) * (1.0 - toward_camera / 0.75);
    let colour = textureSampleLevel(previous_colour, colour_sampler, previous, 0.0).rgb;
    return vec4<f32>(colour, confidence);
}

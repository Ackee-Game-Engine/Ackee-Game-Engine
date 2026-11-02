// Screen-space contact shadows for the main directional light (screen_space.rs).
//
// A shadow cascade covering eighty metres in 2048 texels puts a texel at four centimetres, and
// the depth bias that keeps a floor from shadowing itself is wider still. So the contact -- the
// dark line where a chair leg meets the floor, the crease where two walls meet -- is the one
// thing a shadow map reliably loses.
//
// This finds it the other way round: from each pixel, march a short ray through the depth
// buffer towards the sun and see whether anything already drawn stands in the way. It only
// reaches as far as it marches (half a metre by default), which is exactly the range the
// cascades are worst at, and it can only find what the camera can see -- an object off screen
// casts nothing here, and the cascade behind it is what covers that.
//
// 1 is lit, 0 is in contact shadow.

import package::common::depth::unpack_depth;

struct ContactParams {
    // Clip space back to view space, for the position a depth texel stands for.
    inverse_projection: mat4x4<f32>,
    // View space to clip space, to put a step of the march back on screen.
    projection: mat4x4<f32>,
    // xyz: the direction the light travels, in view space. The march goes the other way.
    light_direction: vec4<f32>,
    // x: how far the march reaches, in metres, y: how thick a surface is taken to be, in
    // metres, z: steps, w: 1 when contact shadows are on
    settings: vec4<f32>,
    // xy: one over the target's size in pixels, zw: the depth texture's size in pixels
    texel: vec4<f32>,
};

@group(0) @binding(0) var<uniform> params: ContactParams;
// The pre-pass depth (common/depth.wgsl): the depth buffer's value, 1 where nothing was drawn.
@group(0) @binding(1) var depth_texture: texture_2d<f32>;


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

fn depth_at(pixel: vec2<i32>) -> f32 {
    return unpack_depth(textureLoad(depth_texture, pixel, 0));
}

// The view-space position a pixel's depth stands for.
fn view_position(uv: vec2<f32>, depth: f32) -> vec3<f32> {
    let clip = vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, depth, 1.0);
    let view = params.inverse_projection * clip;
    return view.xyz / view.w;
}

// The view-space position the depth buffer holds at a pixel.
fn position_at(pixel: vec2<i32>) -> vec3<f32> {
    return view_position((vec2<f32>(pixel) + 0.5) / params.texel.zw, depth_at(pixel));
}

// The surface's normal at a pixel, facing the camera, from the positions of its neighbours:
// on each axis the neighbour nearer in depth, so that a pixel on an object's edge takes its
// normal from the object and not from the jump to whatever is behind it. On the frame's edge
// the one neighbour there is.
fn surface_normal(pixel: vec2<i32>, size: vec2<i32>, centre: vec3<f32>) -> vec3<f32> {
    let right = position_at(min(pixel + vec2<i32>(1, 0), size - 1)) - centre;
    let left = centre - position_at(max(pixel - vec2<i32>(1, 0), vec2<i32>(0)));
    let down = position_at(min(pixel + vec2<i32>(0, 1), size - 1)) - centre;
    let up = centre - position_at(max(pixel - vec2<i32>(0, 1), vec2<i32>(0)));
    let use_right = pixel.x == 0 || (pixel.x < size.x - 1 && abs(right.z) < abs(left.z));
    let use_down = pixel.y == 0 || (pixel.y < size.y - 1 && abs(down.z) < abs(up.z));
    let across = select(left, right, use_right);
    let along = select(up, down, use_down);
    let normal = cross(across, along);
    let length_squared = dot(normal, normal);
    if length_squared <= 1e-20 {
        return vec3<f32>(0.0);
    }
    let unit = normal * inverseSqrt(length_squared);
    // The camera is at the view-space origin, so a normal facing it points back along -centre.
    return select(-unit, unit, dot(unit, centre) < 0.0);
}

@fragment
fn fs_contact(in: VertexOut) -> @location(0) f32 {
    let size = vec2<i32>(i32(params.texel.z), i32(params.texel.w));
    let pixel = clamp(vec2<i32>(in.position.xy), vec2<i32>(0, 0), size - 1);
    let depth = depth_at(pixel);
    // The far plane: nothing was drawn here, so there is nothing to shadow.
    if depth >= 1.0 {
        return 1.0;
    }
    // The march starts lifted off the surface along its own normal, by as much as the surface
    // is seen edge on. The depth buffer holds a pixel's depth only at its centre, and on a
    // floor seen at a grazing angle one pixel spans a long stretch of it, so the floor a
    // sample is compared against can be half a pixel's depth span nearer than the floor under
    // the sample. A ray that sets off from the floor itself under a low sun rises more slowly
    // than that, finds the floor in front of it and shadows everything past a few metres. Half
    // a pixel's width times the sine of the angle between the view and the normal clears the
    // span; the lift is twice that, and half a pixel more for the curve of a rounded surface
    // near its terminator, which the depth buffer steps across too. Seen face on that is half
    // a pixel, and a contact the camera looks straight at stays as tight as the march can make
    // it.
    let at_pixel = view_position(in.uv, depth);
    // A pixel's width at that distance: the clip w (the distance under a perspective, 1 under
    // an orthographic projection) over the projection's vertical scale, per pixel.
    let w = abs(params.projection[2][3] * at_pixel.z + params.projection[3][3]);
    let footprint = 2.0 * w / (params.projection[1][1] * params.texel.w);
    let normal = surface_normal(pixel, size, at_pixel);
    let facing = abs(dot(normal, normalize(at_pixel)));
    let edge_on = sqrt(max(1.0 - facing * facing, 0.0));
    let origin = at_pixel + normal * (footprint * (0.5 + edge_on));
    // Towards the light, which is the way the light did not travel.
    let towards = normalize(-params.light_direction.xyz);
    let steps = max(params.settings.z, 1.0);
    let step = params.settings.x / steps;
    let thickness = params.settings.y;
    // Start a step out, so the surface does not find itself, and dither the start by half a
    // step across a 2x2 block. That trades the banding of a fixed start for a pattern the
    // temporal filter resolves, and it repeats: it is the pixel's own parity, not a seed.
    let parity = f32((pixel.x + pixel.y) & 1) * 0.5;
    var travelled = step * (1.0 + parity);
    var occlusion = 0.0;
    for (var i = 0u; i < 32u; i++) {
        if f32(i) >= steps {
            break;
        }
        let sample_view = origin + towards * travelled;
        let clip = params.projection * vec4<f32>(sample_view, 1.0);
        if clip.w <= 0.0 {
            break;
        }
        let ndc = clip.xyz / clip.w;
        let uv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
        // Off screen: the march has left what the camera can see, and the cascades take over.
        if uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0 {
            break;
        }
        let at = clamp(vec2<i32>(uv * params.texel.zw), vec2<i32>(0, 0), size - 1);
        let scene = view_position(uv, depth_at(at));
        // The surface the depth buffer holds here is in front of the ray: something stands
        // between this pixel and the light. Past `thickness` it is a different object seen
        // edge on rather than a blocker, and the march walks through it.
        let difference = scene.z - sample_view.z;
        if difference > 0.0 && difference < thickness {
            occlusion = 1.0;
            break;
        }
        travelled += step;
    }
    return 1.0 - occlusion;
}

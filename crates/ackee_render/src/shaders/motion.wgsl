// Depth and motion pre-pass (screen_space.rs): opaque geometry's depth, for ambient occlusion
// and temporal anti-aliasing, and each pixel's motion since the last frame in normalized device
// coordinates (current minus previous, without the jitter). Previous positions come from last
// frame's model matrices and joint palettes. Depth is also written to a color target
// (common/depth.wgsl), because WebGL2 can't read depth textures texel by texel.

#include "common/object.wgsl"
#include "common/material.wgsl"
#include "common/depth.wgsl"

struct MotionView {
    // This frame's view-projection with the TAA jitter (what the forward pass draws with).
    view_proj: mat4x4<f32>,
    // This frame's and last frame's view-projection without jitter.
    current: mat4x4<f32>,
    previous: mat4x4<f32>,
};

@group(0) @binding(0) var<uniform> view: MotionView;

#ifdef TIER_FULL
@group(2) @binding(1) var<storage, read> previous_models: array<mat4x4<f32>>;

fn previous_model(instance: u32) -> mat4x4<f32> {
    return previous_models[instance];
}
#else
// One chunk, like `objects` (OBJECT_CHUNK in gpu_scene.rs).
struct PreviousModels {
    models: array<mat4x4<f32>, 128>,
};

@group(2) @binding(1) var<uniform> previous_models: PreviousModels;

fn previous_model(instance: u32) -> mat4x4<f32> {
    return previous_models.models[instance];
}
#endif

@group(3) @binding(0) var<uniform> skin: Skin;
@group(3) @binding(1) var<uniform> previous_skin: Skin;

struct MotionOut {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) current: vec4<f32>,
    @location(1) previous: vec4<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) uv1: vec2<f32>,
};

fn motion_out(world: vec4<f32>, previous_world: vec4<f32>, uv: vec2<f32>, uv1: vec2<f32>) -> MotionOut {
    var out: MotionOut;
    out.clip_position = view.view_proj * world;
    out.current = view.current * world;
    out.previous = view.previous * previous_world;
    out.uv = uv;
    out.uv1 = uv1;
    return out;
}

@vertex
fn vs_motion(
    @location(0) position: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(6) uv1: vec2<f32>,
    @builtin(instance_index) instance: u32,
) -> MotionOut {
    let object = objects[instance];
    let local = vec4<f32>(position, 1.0);
    return motion_out(object.model * local, previous_model(instance) * local, uv, uv1);
}

@vertex
fn vs_motion_skinned(
    @location(0) position: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(6) uv1: vec2<f32>,
    @location(3) joints: vec4<u32>,
    @location(4) weights: vec4<f32>,
    @builtin(instance_index) instance: u32,
) -> MotionOut {
    let object = objects[instance];
    let local = vec4<f32>(position, 1.0);
    let deform = skin_deform(joints, weights);
    let previous_deform = previous_skin.joints[joints.x] * weights.x
        + previous_skin.joints[joints.y] * weights.y
        + previous_skin.joints[joints.z] * weights.z
        + previous_skin.joints[joints.w] * weights.w;
    return motion_out(object.model * deform * local, previous_model(instance) * previous_deform * local, uv, uv1);
}

struct MotionTargets {
    @location(0) velocity: vec4<f32>,
    // The depth buffer's value.
    @location(1) depth: vec4<f32>,
};

fn motion_targets(in: MotionOut) -> MotionTargets {
    var out: MotionTargets;
    let motion = in.current.xy / in.current.w - in.previous.xy / in.previous.w;
    out.velocity = vec4<f32>(motion, 0.0, 1.0);
    out.depth = pack_depth(in.clip_position.z);
    return out;
}

@fragment
fn fs_motion(in: MotionOut) -> MotionTargets {
    return motion_targets(in);
}

@fragment
fn fs_motion_masked(in: MotionOut) -> MotionTargets {
    if material_albedo(in.uv, in.uv1).a < material.alpha.x {
        discard;
    }
    return motion_targets(in);
}

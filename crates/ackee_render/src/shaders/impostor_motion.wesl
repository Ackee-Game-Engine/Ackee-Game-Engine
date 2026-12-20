// Impostors in the depth and motion pre-pass (motion.wgsl): the same billboards and the same
// depth as the forward pass gives them, standing still, so their motion is the camera's.

import package::common::depth::pack_depth;
import package::common::octahedral::octahedral_encode;
import package::common::foliage::foliage_keeps;
import package::common::impostor;
import package::common::impostor_draw::{
    ImpostorInstance, ImpostorOut, impostor, impostor_cut, impostor_nearest, impostor_surface,
    impostor_vertex
};

struct MotionView {
    view_proj: mat4x4<f32>,
    current: mat4x4<f32>,
    previous: mat4x4<f32>,
};

@group(0) @binding(0) var<uniform> view: MotionView;

// The forward pass's output, with the quad's point and a metre towards the camera in this
// frame's and last frame's clip space too, for the motion.
struct MotionOut {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) world_position: vec3<f32>,
    @location(1) uv01: vec4<f32>,
    @location(2) uv2: vec3<f32>,
    @location(3) @interpolate(flat) weights: vec4<f32>,
    @location(4) @interpolate(flat) rotation: vec4<f32>,
    @location(5) @interpolate(flat) toward: vec4<f32>,
    @location(6) @interpolate(flat) cells: vec4<f32>,
    @location(7) @interpolate(flat) third: vec4<f32>,
    @location(8) clip_base: vec4<f32>,
    @location(9) @interpolate(flat) clip_toward: vec4<f32>,
    @location(10) current_base: vec4<f32>,
    @location(11) @interpolate(flat) current_toward: vec4<f32>,
    @location(12) previous_base: vec4<f32>,
    @location(13) @interpolate(flat) previous_toward: vec4<f32>,
};

@vertex
fn vs_impostor_motion(@builtin(vertex_index) index: u32, instance: ImpostorInstance) -> MotionOut {
    return motion_vertex(impostor_vertex(index, instance, view.view_proj));
}

// The quad at the nearest depth its surface can have, for `fs_impostor_motion_early`.
@vertex
fn vs_impostor_motion_nearest(@builtin(vertex_index) index: u32, instance: ImpostorInstance) -> MotionOut {
    let v = impostor_vertex(index, instance, view.view_proj);
    var out = motion_vertex(v);
    out.clip_position = impostor_nearest(v);
    return out;
}

fn motion_vertex(v: ImpostorOut) -> MotionOut {
    var out: MotionOut;
    out.clip_position = v.clip_position;
    out.world_position = v.world_position;
    out.uv01 = v.uv01;
    out.uv2 = v.uv2;
    out.weights = v.weights;
    out.rotation = v.rotation;
    out.toward = v.toward;
    out.cells = v.cells;
    out.third = v.third;
    out.clip_base = v.clip_base;
    out.clip_toward = v.clip_toward;
    let world = vec4<f32>(v.world_position, 1.0);
    let toward = vec4<f32>(v.toward.xyz, 0.0);
    // An impostor stands still: last frame it was where it is now.
    out.current_base = view.current * world;
    out.current_toward = view.current * toward;
    out.previous_base = view.previous * world;
    out.previous_toward = view.previous * toward;
    return out;
}

struct MotionTargets {
    @location(0) velocity: vec4<f32>,
    @location(1) depth: vec4<f32>,
    // rg: the octahedral normal, b: the roughness.
    @location(2) normal: vec4<f32>,
    // The scatter split's tint, which an impostor never takes.
    @location(3) scatter: vec4<f32>,
    @builtin(frag_depth) frag_depth: f32,
};

@fragment
fn fs_impostor_motion(m: MotionOut) -> MotionTargets {
    return motion_targets(m);
}

// The same, where the GPU drops what is hidden whole before the shader runs: from the quads of
// `vs_impostor_motion_nearest`. The trees come from near to far, so in a wood that is most of them.
@if(CONSERVATIVE_DEPTH)
@fragment @early_depth_test(greater_equal)
fn fs_impostor_motion_early(m: MotionOut) -> MotionTargets {
    return motion_targets(m);
}

fn motion_targets(m: MotionOut) -> MotionTargets {
    let in = ImpostorOut(
        m.clip_position,
        m.world_position,
        m.uv01,
        m.uv2,
        m.weights,
        m.rotation,
        m.toward,
        m.cells,
        m.third,
        m.clip_base,
        m.clip_toward,
    );
    let surface = impostor_surface(in);
    if surface.coverage < impostor_cut() || !foliage_keeps(in.clip_position.xy, in.weights.w) {
        discard;
    }
    let current = m.current_base + m.current_toward * surface.offset;
    let previous = m.previous_base + m.previous_toward * surface.offset;
    var out: MotionTargets;
    out.velocity = vec4<f32>(current.xy / current.w - previous.xy / previous.w, 0.0, 1.0);
    out.depth = pack_depth(surface.depth);
    out.normal = vec4<f32>(octahedral_encode(surface.normal), clamp(impostor.info.w, 0.0, 1.0), 0.0);
    out.scatter = vec4<f32>(1.0);
    out.frag_depth = surface.depth;
    return out;
}

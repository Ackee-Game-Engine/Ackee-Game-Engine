// Terrain in the depth and motion pre-pass (motion.wgsl): terrain doesn't move, so its motion
// is the camera's.

import package::common::terrain::{TerrainVertex, terrain_hole, terrain_normal, terrain_point, terrain_seen_through};
import package::common::depth::pack_depth;
import package::common::octahedral::octahedral_encode;

struct MotionView {
    view_proj: mat4x4<f32>,
    current: mat4x4<f32>,
    previous: mat4x4<f32>,
};

@group(0) @binding(0) var<uniform> view: MotionView;

struct MotionOut {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) current: vec4<f32>,
    @location(1) previous: vec4<f32>,
    @location(2) cell: vec2<f32>,
    @location(3) @interpolate(flat) slot: u32,
};

@vertex
fn vs_terrain_motion(v: TerrainVertex) -> MotionOut {
    let point = terrain_point(v);
    let world = vec4<f32>(point.world, 1.0);
    var out: MotionOut;
    out.clip_position = view.view_proj * world;
    out.current = view.current * world;
    out.previous = view.previous * world;
    out.cell = point.cell;
    out.slot = point.slot;
    return out;
}

struct MotionTargets {
    @location(0) velocity: vec4<f32>,
    @location(1) depth: vec4<f32>,
    // rg: the octahedral normal, b: the roughness.
    @location(2) normal: vec4<f32>,
    // The scatter split's tint. Ground is not a volume the blur ever runs over, so this is one
    // and the multiply it feeds changes nothing.
    @location(3) scatter: vec4<f32>,
};

@fragment
fn fs_terrain_motion(in: MotionOut) -> MotionTargets {
    if terrain_hole(in.slot, in.cell) || terrain_seen_through(in.clip_position.xy) {
        discard;
    }
    var out: MotionTargets;
    let motion = in.current.xy / in.current.w - in.previous.xy / in.previous.w;
    out.velocity = vec4<f32>(motion, 0.0, 1.0);
    out.depth = pack_depth(in.clip_position.z);
    // The height field's normal, and a roughness of 1: blending the layers' roughness maps is
    // the forward pass's work and would double the cost of a pre-pass that exists for depth.
    // Ground therefore sits past the reflection cut and keeps the probes and the sky, which is
    // what it had before this target existed.
    out.normal = vec4<f32>(octahedral_encode(terrain_normal(in.slot, in.cell)), 1.0, 1.0);
    out.scatter = vec4<f32>(1.0);
    return out;
}

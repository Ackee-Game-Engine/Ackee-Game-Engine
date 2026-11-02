// VAT crowds in the depth and motion pre-pass (motion.wgsl): each vertex's motion is where its
// instance's frames put it last frame to where they put it now.

import package::common::material::{
    material, material_albedo, material_roughness_factor, material_screen_gradients,
    material_subsurface_code
};
import package::common::depth::pack_depth;
import package::common::vat::{
    VatVertex, vat_keeps, vat_previous_world, vat_world, vat_world_normal
};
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
    @location(2) uv: vec2<f32>,
    @location(3) uv1: vec2<f32>,
    @location(4) normal: vec3<f32>,
    // How much of the member draws, as the forward pass keeps it (Phase 67c).
    @location(5) @interpolate(flat) fade: f32,
};

@vertex
fn vs_vat_motion(v: VatVertex) -> MotionOut {
    let world = vec4<f32>(vat_world(v), 1.0);
    let previous = vec4<f32>(vat_previous_world(v), 1.0);
    var out: MotionOut;
    out.clip_position = view.view_proj * world;
    out.current = view.current * world;
    out.previous = view.previous * previous;
    out.uv = v.uv;
    out.uv1 = v.uv1;
    out.normal = vat_world_normal(v);
    out.fade = 1.0 - v.frames.w;
    return out;
}

struct MotionTargets {
    @location(0) velocity: vec4<f32>,
    @location(1) depth: vec4<f32>,
    // rg: the octahedral normal, b: the roughness.
    @location(2) normal: vec4<f32>,
    // The scatter split's tint, which a crowd never takes: it is never marked for the blur, so
    // this is the one that changes nothing.
    @location(3) scatter: vec4<f32>,
};

fn motion_targets(in: MotionOut) -> MotionTargets {
    var out: MotionTargets;
    let motion = in.current.xy / in.current.w - in.previous.xy / in.previous.w;
    out.velocity = vec4<f32>(motion, 0.0, 1.0);
    out.depth = pack_depth(in.clip_position.z);
    // The animated normal and the material's roughness factor.
    out.normal = vec4<f32>(
        octahedral_encode(normalize(in.normal)),
        clamp(material_roughness_factor(), 0.0, 1.0),
        material_subsurface_code(),
    );
    out.scatter = vec4<f32>(1.0);
    return out;
}

@fragment
fn fs_vat_motion(in: MotionOut) -> MotionTargets {
    if !vat_keeps(in.clip_position.xy, in.fade) {
        discard;
    }
    return motion_targets(in);
}

@fragment
fn fs_vat_motion_masked(in: MotionOut) -> MotionTargets {
    material_screen_gradients(in.uv, in.uv1);
    if material_albedo(in.uv, in.uv1).a < material.alpha.x || !vat_keeps(in.clip_position.xy, in.fade) {
        discard;
    }
    return motion_targets(in);
}

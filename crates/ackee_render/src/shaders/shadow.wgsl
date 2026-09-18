// Depth-only pass rendering scene geometry from the directional light. Masked materials
// cut out texels below their alpha cutoff here too.

#define SKINNING
#include "common/object.wgsl"
#include "common/material.wgsl"

struct Light {
    view_proj: mat4x4<f32>,
};

@group(0) @binding(0) var<uniform> light: Light;

@group(3) @binding(0) var<uniform> skin: Skin;

@vertex
fn vs_shadow_skinned(
    @location(0) position: vec3<f32>,
    @location(3) joints: vec4<u32>,
    @location(4) weights: vec4<f32>,
    @builtin(instance_index) instance: u32,
) -> @builtin(position) vec4<f32> {
    let object = objects[instance];
    let deform = skin_deform(joints, weights);
    return light.view_proj * object.model * deform * vec4<f32>(position, 1.0);
}

@vertex
fn vs_shadow(
    @location(0) position: vec3<f32>,
    @builtin(instance_index) instance: u32,
) -> @builtin(position) vec4<f32> {
    let object = objects[instance];
    return light.view_proj * object.model * vec4<f32>(position, 1.0);
}

struct MaskedOut {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) uv1: vec2<f32>,
};

@vertex
fn vs_shadow_masked(
    @location(0) position: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(6) uv1: vec2<f32>,
    @builtin(instance_index) instance: u32,
) -> MaskedOut {
    let object = objects[instance];
    var out: MaskedOut;
    out.clip_position = light.view_proj * object.model * vec4<f32>(position, 1.0);
    out.uv = uv;
    out.uv1 = uv1;
    return out;
}

@vertex
fn vs_shadow_masked_skinned(
    @location(0) position: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(6) uv1: vec2<f32>,
    @location(3) joints: vec4<u32>,
    @location(4) weights: vec4<f32>,
    @builtin(instance_index) instance: u32,
) -> MaskedOut {
    let object = objects[instance];
    let deform = skin_deform(joints, weights);
    var out: MaskedOut;
    out.clip_position = light.view_proj * object.model * deform * vec4<f32>(position, 1.0);
    out.uv = uv;
    out.uv1 = uv1;
    return out;
}

@fragment
fn fs_shadow_masked(in: MaskedOut) {
    material_screen_gradients(in.uv, in.uv1);
    if material_albedo(in.uv, in.uv1).a < material.alpha.x {
        discard;
    }
}

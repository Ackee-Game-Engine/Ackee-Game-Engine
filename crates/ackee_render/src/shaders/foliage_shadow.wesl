// Foliage into a shadow map, swaying like it draws; masked materials cut out their texels.

// A shadow map is not drawn at the render size, so an upscaler's mip bias is not for it.
import package::common::material::{material, material_albedo, material_screen_gradients};
import package::common::foliage::{FoliageVertex, foliage, foliage_world};

struct Light {
    view_proj: mat4x4<f32>,
};

@group(0) @binding(0) var<uniform> light: Light;

struct ShadowOut {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) uv1: vec2<f32>,
};

@vertex
fn vs_foliage_shadow(v: FoliageVertex) -> ShadowOut {
    var out: ShadowOut;
    out.clip_position = light.view_proj * vec4<f32>(foliage_world(v, foliage.wind.z), 1.0);
    out.uv = v.uv;
    out.uv1 = v.uv1;
    return out;
}

@fragment
fn fs_foliage_shadow_masked(in: ShadowOut) {
    material_screen_gradients(in.uv, in.uv1);
    if material_albedo(in.uv, in.uv1).a < material.alpha.x {
        discard;
    }
}

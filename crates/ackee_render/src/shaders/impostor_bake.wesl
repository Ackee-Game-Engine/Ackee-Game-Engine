// Baking an octahedral impostor (impostor.rs): a mesh drawn with its material into one frame of
// the atlas at a time, orthographic over the sphere around it, from the frame's direction.
// Colour goes out with full coverage (premultiplied: the cleared background is all zeros), and
// the mesh-space normal with how far towards the viewer the surface is.

// The atlas is not drawn at the render size, so an upscaler's mip bias is not for it.
import package::common::material::{material, material_albedo, material_screen_gradients};
import package::common::impostor;

struct BakeView {
    view_proj: mat4x4<f32>,
    // xyz: from the centre towards the viewer, w: the sphere's radius
    toward: vec4<f32>,
    // xyz: the sphere's centre in the mesh's space, w: how much the second UV set's x, the share
    // of the sky a vertex sees, darkens the colour (ImpostorSettings::occlusion)
    center: vec4<f32>,
};

@group(0) @binding(0) var<uniform> bake: BakeView;

struct BakeVertex {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(5) tangent: vec4<f32>,
    @location(6) uv1: vec2<f32>,
};

struct BakeOut {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) local: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) uv1: vec2<f32>,
};

@vertex
fn vs_bake(v: BakeVertex) -> BakeOut {
    var out: BakeOut;
    out.clip_position = bake.view_proj * vec4<f32>(v.position, 1.0);
    out.local = v.position;
    out.normal = v.normal;
    out.uv = v.uv;
    out.uv1 = v.uv1;
    return out;
}

struct BakeTargets {
    @location(0) albedo: vec4<f32>,
    @location(1) normal_depth: vec4<f32>,
};

fn bake_targets(in: BakeOut, front_facing: bool, albedo: vec4<f32>) -> BakeTargets {
    // A leaf seen from behind shows its back: the normal faces the viewer.
    let n = normalize(select(-in.normal, in.normal, front_facing));
    let closeness = dot(in.local - bake.center.xyz, bake.toward.xyz) / bake.toward.w * 0.5 + 0.5;
    var out: BakeTargets;
    let open = mix(1.0, clamp(in.uv1.x, 0.0, 1.0), bake.center.w);
    out.albedo = vec4<f32>(albedo.rgb * open, 1.0);
    out.normal_depth = vec4<f32>(n * 0.5 + vec3<f32>(0.5), clamp(closeness, 0.0, 1.0));
    return out;
}

@fragment
fn fs_bake(in: BakeOut, @builtin(front_facing) front_facing: bool) -> BakeTargets {
    material_screen_gradients(in.uv, in.uv1);
    return bake_targets(in, front_facing, material_albedo(in.uv, in.uv1));
}

// Masked materials cut out their texels, as they do when drawn.
@fragment
fn fs_bake_masked(in: BakeOut, @builtin(front_facing) front_facing: bool) -> BakeTargets {
    material_screen_gradients(in.uv, in.uv1);
    let albedo = material_albedo(in.uv, in.uv1);
    if albedo.a < material.alpha.x {
        discard;
    }
    return bake_targets(in, front_facing, albedo);
}

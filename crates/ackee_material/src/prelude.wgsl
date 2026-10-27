// The stand-alone prelude (ackee_material): what a generated graph needs from the pass that
// runs it, bound plainly, so a graph can be validated, measured and run with no renderer --
// by the compiler's own checks, the instruction estimate, the editor's node previews and the
// GPU tests that hold the generated code to the CPU evaluator.
//
// Textures are sampled at their first level, which is how the CPU evaluator samples them; the
// renderer's prelude (common/material_graph_prelude.wgsl) samples with the mesh's derivatives
// and the material's UV mapping instead.

struct GraphBlock {
    parameters: array<vec4<f32>, 32>,
    globals: array<vec4<f32>, 8>,
    // rgb: what Scene Color reads; w: how far behind the point the scene's depth is
    scene: vec4<f32>,
    // x: the surface's wetness
    extra: vec4<f32>,
    // rgb: the dynamic GI's irradiance
    irradiance: vec4<f32>,
};

@group(0) @binding(0) var<uniform> gm_block: GraphBlock;
@group(0) @binding(1) var material_sampler: sampler;
@group(0) @binding(2) var base_color_texture: texture_2d<f32>;
@group(0) @binding(3) var normal_texture: texture_2d<f32>;
@group(0) @binding(4) var metallic_roughness_texture: texture_2d<f32>;
@group(0) @binding(5) var occlusion_texture: texture_2d<f32>;
@group(0) @binding(6) var emissive_texture: texture_2d<f32>;
@group(0) @binding(7) var clearcoat_texture: texture_2d<f32>;
@group(0) @binding(8) var sheen_texture: texture_2d<f32>;
#ifdef TIER_FULL
@group(0) @binding(9) var layer_texture: texture_2d<f32>;
@group(0) @binding(10) var height_texture: texture_2d<f32>;
@group(0) @binding(11) var detail_normal_texture: texture_2d<f32>;
#endif

fn gm_sample(t: texture_2d<f32>, map: u32, uv: vec2<f32>, uv1: vec2<f32>) -> vec4<f32> {
    return textureSampleLevel(t, material_sampler, uv, 0.0);
}

fn gm_sample_at(t: texture_2d<f32>, uv: vec2<f32>) -> vec4<f32> {
    return textureSampleLevel(t, material_sampler, uv, 0.0);
}

fn gm_param(i: u32) -> vec4<f32> {
    return gm_block.parameters[i];
}

fn gm_global(i: u32) -> vec4<f32> {
    return gm_block.globals[i];
}

fn gm_scene_color(c: GraphContext, offset: vec2<f32>) -> vec3<f32> {
    return gm_block.scene.rgb;
}

fn gm_depth_fade(c: GraphContext, distance: f32) -> f32 {
    return clamp(gm_block.scene.w / distance, 0.0, 1.0);
}

fn gm_wetness(c: GraphContext) -> f32 {
    return gm_block.extra.x;
}

fn gm_irradiance(c: GraphContext) -> vec3<f32> {
    return gm_block.irradiance.rgb;
}

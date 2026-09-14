// A material's uniforms and texture maps (bind group 1), shared by the forward and shadow
// shaders.

struct Material {
    base_color: vec4<f32>,
    // x: metallic, y: roughness, z: normal map scale, w: occlusion strength
    params: vec4<f32>,
    emissive: vec4<f32>,
    // x: 1 when there is a normal map. y: one bit per map sampled with the second UV set
    // (MAP_BASE_COLOR and so on).
    maps: vec4<u32>,
    // x: alpha cutoff (masked materials)
    alpha: vec4<f32>,
};

const MAP_BASE_COLOR: u32 = 1u;
const MAP_NORMAL: u32 = 2u;
const MAP_METALLIC_ROUGHNESS: u32 = 4u;
const MAP_OCCLUSION: u32 = 8u;
const MAP_EMISSIVE: u32 = 16u;

@group(1) @binding(0) var<uniform> material: Material;
@group(1) @binding(1) var base_color_texture: texture_2d<f32>;
@group(1) @binding(2) var material_sampler: sampler;
// Linear: tangent-space normal (glTF: +Y along the bitangent). Only X and Y are read, so
// two-channel (BC5) normal maps work.
@group(1) @binding(3) var normal_texture: texture_2d<f32>;
// Linear: roughness in G, metallic in B.
@group(1) @binding(4) var metallic_roughness_texture: texture_2d<f32>;
// Linear: ambient occlusion in R.
@group(1) @binding(5) var occlusion_texture: texture_2d<f32>;
@group(1) @binding(6) var emissive_texture: texture_2d<f32>;

// The UV set a map is sampled with.
fn map_uv(map: u32, uv: vec2<f32>, uv1: vec2<f32>) -> vec2<f32> {
    return select(uv, uv1, (material.maps.y & map) != 0u);
}

// Base color texture times the base color factor.
fn material_albedo(uv: vec2<f32>, uv1: vec2<f32>) -> vec4<f32> {
    return textureSample(base_color_texture, material_sampler, map_uv(MAP_BASE_COLOR, uv, uv1)) * material.base_color;
}

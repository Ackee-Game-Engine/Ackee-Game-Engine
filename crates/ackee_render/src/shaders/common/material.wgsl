// A material's uniforms and texture maps (bind group 1), shared by the forward and shadow
// shaders.

#include "common/parameters.wgsl"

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
    // Global material parameters this material multiplies by, as slot + 1 (0: none).
    // x: base colour, y: roughness, z: emissive.
    parameters: vec4<u32>,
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

// How fast the two UV sets move across the screen, which is what picks a map's mip level.
//
// Every fragment shader that samples a material sets these first, and every sample is a
// `textureSampleGrad` rather than a `textureSample`. On the ordinary paths the gradients come
// from `dpdx`/`dpdy` of the interpolated UVs, which is exactly what implicit sampling would
// have worked out — the same texels, the same anisotropy.
//
// The visibility resolve is why they are explicit. It shades a whole screen in one pass, and
// the pixel beside a given one may belong to a different triangle of a different cluster of a
// different model, so the difference between their UVs means nothing at all. It reconstructs
// the gradients from the triangle it is shading instead, which is exact everywhere rather than
// exact away from edges.
var<private> material_uv_ddx: vec2<f32>;
var<private> material_uv_ddy: vec2<f32>;
var<private> material_uv1_ddx: vec2<f32>;
var<private> material_uv1_ddy: vec2<f32>;

// The gradients of interpolated UVs, for a fragment shader that has them.
fn material_screen_gradients(uv: vec2<f32>, uv1: vec2<f32>) {
    material_uv_ddx = dpdx(uv);
    material_uv_ddy = dpdy(uv);
    material_uv1_ddx = dpdx(uv1);
    material_uv1_ddy = dpdy(uv1);
}

// The gradients worked out some other way, for a pass whose neighbours are not its own.
fn material_set_gradients(ddx: vec2<f32>, ddy: vec2<f32>, ddx1: vec2<f32>, ddy1: vec2<f32>) {
    material_uv_ddx = ddx;
    material_uv_ddy = ddy;
    material_uv1_ddx = ddx1;
    material_uv1_ddy = ddy1;
}

// One of a material's maps, at the UV set it asked for and the gradients that were set.
fn material_map(
    map_texture: texture_2d<f32>,
    map: u32,
    uv: vec2<f32>,
    uv1: vec2<f32>,
) -> vec4<f32> {
    let second = (material.maps.y & map) != 0u;
    return textureSampleGrad(
        map_texture,
        material_sampler,
        map_uv(map, uv, uv1),
        select(material_uv_ddx, material_uv1_ddx, second),
        select(material_uv_ddy, material_uv1_ddy, second),
    );
}

// Base color texture times the base color factor, times the global parameter it names.
fn material_albedo(uv: vec2<f32>, uv1: vec2<f32>) -> vec4<f32> {
    let map = material_map(base_color_texture, MAP_BASE_COLOR, uv, uv1);
    return map * material.base_color * material_parameter(material.parameters.x);
}

// The material's roughness factor, times the global parameter it names.
fn material_roughness_factor() -> f32 {
    return material.params.y * material_parameter(material.parameters.y).x;
}

// The material's emissive factor, times the global parameter it names.
fn material_emissive_factor() -> vec3<f32> {
    return material.emissive.rgb * material_parameter(material.parameters.z).rgb;
}

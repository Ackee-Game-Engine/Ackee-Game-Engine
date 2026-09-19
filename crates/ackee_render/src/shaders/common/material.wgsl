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
    // The layers over the base slab (MaterialUniform in renderer.rs).
    // x: clearcoat, y: clearcoat roughness, z: sheen roughness, w: specular
    layers: vec4<f32>,
    // rgb: sheen colour, w: the dielectric F0 the index of refraction gives
    sheen: vec4<f32>,
    // rgb: specular colour, w: emissive strength
    specular: vec4<f32>,
    // x: anisotropy, y: its rotation, z: transmission, w: volume thickness
    anisotropy: vec4<f32>,
    // rgb: the Beer-Lambert coefficient per meter, w: 1 when the volume attenuates
    volume: vec4<f32>,
    // x: iridescence, y: its index of refraction, z and w: the film's thickness in nanometers
    // where its map is black and where it is white
    iridescence: vec4<f32>,
    // xy: the texture transform's scale, zw: its offset
    transform: vec4<f32>,
    // x: sin of the transform's rotation, y: cos, z: a bit per layer that is present, as a
    // number rather than as bits -- a bit pattern of 2 is a subnormal float, and a GPU that
    // flushes subnormals reads it as nothing at all
    transform_extra: vec4<f32>,
    // rgb: what tints light that goes all the way through a thin part, w: the thickness scale
    subsurface: vec4<f32>,
    // x: how deep the height map goes in UV units (0: no parallax), y: how many times the
    // detail normal tiles, z: how strongly it counts
    surface: vec4<f32>,
};

// Which layers this material has (renderer.rs). A material with none of them takes exactly
// the path it took before there were layers, which is what keeps a plain scene identical.
const LAYER_CLEARCOAT: u32 = 1u;
const LAYER_SHEEN: u32 = 2u;
const LAYER_ANISOTROPY: u32 = 4u;
const LAYER_TRANSMISSION: u32 = 8u;
const LAYER_IRIDESCENCE: u32 = 16u;
const LAYER_TRANSFORM: u32 = 32u;

fn material_layers() -> u32 {
    return u32(material.transform_extra.z + 0.5);
}

fn material_has(layer: u32) -> bool {
    return (material_layers() & layer) != 0u;
}

const MAP_BASE_COLOR: u32 = 1u;
const MAP_NORMAL: u32 = 2u;
const MAP_METALLIC_ROUGHNESS: u32 = 4u;
const MAP_OCCLUSION: u32 = 8u;
const MAP_EMISSIVE: u32 = 16u;
const MAP_CLEARCOAT: u32 = 32u;
const MAP_SHEEN: u32 = 64u;
const MAP_LAYERS: u32 = 128u;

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
// Linear: clearcoat in R, its roughness in G.
@group(1) @binding(8) var clearcoat_texture: texture_2d<f32>;
// sRGB sheen colour, linear sheen roughness in A.
@group(1) @binding(9) var sheen_texture: texture_2d<f32>;
#ifdef TIER_FULL
// Linear: transmission in R, volume thickness in G, iridescence thickness in B, anisotropy
// strength in A. One map for four extensions, the way the ORM map is one for three channels.
@group(1) @binding(10) var layer_texture: texture_2d<f32>;
// R: how far below the surface each texel sits, from 0 at the bottom of the relief to 1 at
// the top. Parallax walks it; without one the surface is flat and the walk is skipped.
@group(1) @binding(11) var height_texture: texture_2d<f32>;
// Tangent-space normals tiled over the surface, for grain a base map has no resolution for.
@group(1) @binding(12) var detail_normal_texture: texture_2d<f32>;
#endif

// How deep the height map goes, in UV units; 0 turns parallax off.
fn material_height_scale() -> f32 {
    return material.surface.x;
}

// How many times the detail normal tiles across the base UVs, and how strongly it counts.
fn material_detail_scale() -> f32 {
    return material.surface.y;
}

fn material_detail_strength() -> f32 {
    return material.surface.z;
}

// Parallax occlusion mapping: where the eye really lands on a surface with relief in it.
//
// A normal map lies about the shading and tells the truth about nothing else: a brick wall
// seen at a glancing angle still looks painted on, because the mortar never hides behind the
// brick. This walks the view ray down through the height map in fixed steps until it passes
// under the surface, then splits the last step where the two meet. Grazing angles travel
// further for the same depth, so they take more steps, which is exactly where the effect
// matters and where a fixed count would stair-step.
fn parallax_uv(uv: vec2<f32>, view_tangent: vec3<f32>) -> vec2<f32> {
#ifndef TIER_FULL
    // The Downlevel tier binds no height map: a surface there is as flat as its normal map
    // says it is, which is what every other tier difference in this renderer amounts to.
    return uv;
#else
    let scale = material_height_scale();
    if scale <= 0.0 {
        return uv;
    }
    // Straight on, eight steps is plenty; edge on, the ray crosses many texels and needs the
    // full thirty-two.
    let steepness = clamp(abs(view_tangent.z), 0.05, 1.0);
    let steps = mix(32.0, 8.0, steepness);
    let step_depth = 1.0 / steps;
    // How far across the surface the ray moves for a full depth of relief.
    let across = view_tangent.xy / max(abs(view_tangent.z), 0.05) * scale;
    let step_uv = across * step_depth;

    var depth = 0.0;
    var current = uv;
    var height = 1.0 - textureSample(height_texture, material_sampler, current).r;
    for (var i = 0; i < 32; i++) {
        if depth >= height || f32(i) >= steps {
            break;
        }
        current -= step_uv;
        height = 1.0 - textureSample(height_texture, material_sampler, current).r;
        depth += step_depth;
    }
    // Split the last step where the ray and the surface crossed, so the result is smooth
    // rather than quantized to the step size.
    let previous = current + step_uv;
    let after = height - depth;
    let before = (1.0 - textureSample(height_texture, material_sampler, previous).r)
        - (depth - step_depth);
    let t = after / max(after - before, 1e-5);
    return mix(current, previous, clamp(t, 0.0, 1.0));
#endif
}

// The detail normal over the base one, in tangent space: a whole-normal blend that keeps the
// base's direction and adds the detail's slope to it.
fn apply_detail_normal(base: vec3<f32>, uv: vec2<f32>) -> vec3<f32> {
#ifndef TIER_FULL
    return base;
#else
    let strength = material_detail_strength();
    if strength <= 0.0 {
        return base;
    }
    let sampled = textureSample(detail_normal_texture, material_sampler, uv * material_detail_scale()).xyz * 2.0 - 1.0;
    let detail = normalize(mix(vec3<f32>(0.0, 0.0, 1.0), sampled, strength));
    // Whiteout blending: add the slopes rather than the vectors, which keeps a detail normal
    // from flattening a steep base one.
    return normalize(vec3<f32>(base.xy + detail.xy, base.z * detail.z));
#endif
}

// KHR_texture_transform: scale, then rotate, then offset. The identity is the common case
// and is branched around, so a material without one samples the UV it was given.
fn material_transform(uv: vec2<f32>) -> vec2<f32> {
    if !material_has(LAYER_TRANSFORM) {
        return uv;
    }
    let scaled = uv * material.transform.xy;
    let sin_r = material.transform_extra.x;
    let cos_r = material.transform_extra.y;
    return vec2<f32>(
        cos_r * scaled.x + sin_r * scaled.y,
        -sin_r * scaled.x + cos_r * scaled.y,
    ) + material.transform.zw;
}

// The UV set a map is sampled with, transformed.
fn map_uv(map: u32, uv: vec2<f32>, uv1: vec2<f32>) -> vec2<f32> {
    return material_transform(select(uv, uv1, (material.maps.y & map) != 0u));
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

// The material's emissive factor, times the global parameter it names and the emissive
// strength KHR_materials_emissive_strength gave it.
fn material_emissive_factor() -> vec3<f32> {
    return material.emissive.rgb
        * material_parameter(material.parameters.z).rgb
        * material.specular.w;
}

// ----- the layers over the base slab -------------------------------------------------------

// The clearcoat's weight and roughness at a point, factor times map.
fn material_clearcoat(uv: vec2<f32>, uv1: vec2<f32>) -> vec2<f32> {
    if !material_has(LAYER_CLEARCOAT) {
        return vec2<f32>(0.0, 0.0);
    }
    let map = material_map(clearcoat_texture, MAP_CLEARCOAT, uv, uv1);
    return vec2<f32>(
        clamp(material.layers.x * map.r, 0.0, 1.0),
        clamp(material.layers.y * map.g, 0.0, 1.0),
    );
}

// The sheen's colour and roughness, factor times map.
fn material_sheen(uv: vec2<f32>, uv1: vec2<f32>) -> vec4<f32> {
    if !material_has(LAYER_SHEEN) {
        return vec4<f32>(0.0);
    }
    let map = material_map(sheen_texture, MAP_SHEEN, uv, uv1);
    return vec4<f32>(
        material.sheen.rgb * map.rgb,
        clamp(material.layers.z * map.a, 0.0, 1.0),
    );
}

// The packed layer map: transmission, thickness, iridescence thickness, anisotropy.
//
// White on the Downlevel tier, which has no slot to bind it in: every reader multiplies a
// factor by a channel, so white is the factor on its own. The glass is still glass; what is
// lost is glass that is thicker in one place than another.
fn material_layer_map(uv: vec2<f32>, uv1: vec2<f32>) -> vec4<f32> {
#ifdef TIER_FULL
    return material_map(layer_texture, MAP_LAYERS, uv, uv1);
#else
    return vec4<f32>(1.0, 1.0, 1.0, 1.0);
#endif
}

// How much light passes through the surface rather than reflecting off it.
fn material_transmission(layer_map: vec4<f32>) -> f32 {
    if !material_has(LAYER_TRANSMISSION) {
        return 0.0;
    }
    return clamp(material.anisotropy.z * layer_map.r, 0.0, 1.0);
}

// How thick the volume behind the surface is, in meters. Zero is a thin surface with no
// volume at all -- a window pane rather than a bottle.
fn material_thickness(layer_map: vec4<f32>) -> f32 {
    return max(material.anisotropy.w * layer_map.g, 0.0);
}

// The anisotropy's strength and the direction it stretches the highlight in, in tangent space.
fn material_anisotropy(layer_map: vec4<f32>) -> vec3<f32> {
    if !material_has(LAYER_ANISOTROPY) {
        return vec3<f32>(1.0, 0.0, 0.0);
    }
    let strength = clamp(material.anisotropy.x * layer_map.a, -1.0, 1.0);
    let angle = material.anisotropy.y;
    return vec3<f32>(cos(angle), sin(angle), strength);
}

// The thin film's strength and its thickness in nanometers.
fn material_iridescence(layer_map: vec4<f32>) -> vec2<f32> {
    if !material_has(LAYER_IRIDESCENCE) {
        return vec2<f32>(0.0, 0.0);
    }
    let thickness = mix(material.iridescence.z, material.iridescence.w, layer_map.b);
    return vec2<f32>(clamp(material.iridescence.x, 0.0, 1.0), thickness);
}

// The diffusion profile this material scatters with, as index + 1 (0: it does not scatter).
//
// The pre-pass writes this into the alpha of its normal target, which is how the subsurface
// blur knows which pixels share a profile without a stencil buffer.
fn material_subsurface_code() -> f32 {
    return f32(material.parameters.w);
}

fn material_scatters() -> bool {
    return material.parameters.w != 0u;
}

// What tints light that goes all the way through a thin part -- an ear, a leaf, a hand over
// a torch -- and how thick the material's map says that part is.
fn material_transmission_tint() -> vec3<f32> {
    return material.subsurface.rgb;
}

fn material_thickness_scale() -> f32 {
    return material.subsurface.w;
}

// The reflectance of the base slab at normal incidence.
//
// A metal reflects its own colour; a dielectric reflects the amount its index of refraction
// gives, tinted and scaled by KHR_materials_specular. The 0.04 every metallic-roughness
// shader hard-codes is what an index of 1.5 comes out at, so a material that says nothing
// about either is the material it always was.
fn material_f0(albedo: vec3<f32>, metallic: f32) -> vec3<f32> {
    let dielectric = material.sheen.w * material.layers.w * material.specular.rgb;
    return mix(dielectric, albedo, metallic);
}

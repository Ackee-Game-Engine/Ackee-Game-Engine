// A material's uniforms and texture maps (bind group 1), shared by the forward and shadow
// shaders.

import package::common::parameters::{material_bias_gradient, material_parameter};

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
    // detail normal tiles, z: how strongly it counts, w: how much darker this surface goes
    // when it is wet (its porosity, 0 to 1), or a negative number for a material that takes no
    // weather at all
    surface: vec4<f32>,
    // Skin: x the second specular lobe's roughness as a fraction of the first's, y how much of
    // the specular it is, z how many times the pore normal tiles, w how strongly it counts
    skin_lobes: vec4<f32>,
    // Skin: x cavity strength, y specular occlusion, z peach fuzz, w how tightly the fuzz is
    // held to grazing angles
    skin_detail: vec4<f32>,
    // Skin: what each channel of the region mask multiplies the roughness by
    skin_regions: vec4<f32>,
    // Skin: xyz this frame's three wrinkle weights, w how strongly the wrinkle normals count
    skin_wrinkles: vec4<f32>,
    // Eye: x how far behind the cornea the iris sits in UV units, y the cornea's index of
    // refraction, z the iris radius in UV units, w the limbus band's width
    eye_iris: vec4<f32>,
    // Eye: xy where the iris sits in the mesh's UVs, z this frame's pupil radius as a fraction
    // of the iris radius, w how bright the caustic on the far side of the iris is
    eye_pupil: vec4<f32>,
    // x: which surface this is (SurfaceKind in faces.rs), y: the metres at which the pores have
    // faded out, z: the vein strength, w: how much darker the back of the mouth is, or how much
    // the occlusion shell darkens what is behind it
    character: vec4<f32>,
    // x and y: where along v the teeth's darkening begins and is complete, z: the pupil radius
    // the iris texture was painted with
    character_extra: vec4<f32>,
    // Texture streaming (Phase 28i): per map, in MaterialDesc::maps order, 0 for a map that
    // does not stream, else (slot + 1) << 5 | the level its texture's first level is. Read
    // only by texture_feedback_map.
    streams: array<vec4<u32>, 3>,
    // A graph material's parameter block (Phase 74: ackee_material::ParameterBlock, a value per
    // scalar or vector parameter) and the global parameters it reads, as slot + 1.
    @if(MATERIAL_GRAPH)
    graph: array<vec4<f32>, 32>,
    @if(MATERIAL_GRAPH)
    graph_globals: array<vec4<u32>, 2>,
};

// What a material is a surface of (SurfaceKind in faces.rs). A face's maps ride in the slots
// the emissive, clearcoat and sheen maps would have taken, because a WebGL2-class device has no
// seventeenth sampled texture to give them: this is what says which is which.
const SURFACE_STANDARD: u32 = 0u;
const SURFACE_SKIN: u32 = 1u;
const SURFACE_EYE: u32 = 2u;
const SURFACE_TEETH: u32 = 3u;
const SURFACE_TEARLINE: u32 = 4u;
const SURFACE_EYE_OCCLUSION: u32 = 5u;

// Whether this material is a first-person view model (MaterialDesc::view_model in
// renderer.rs): its depth is squeezed towards the near plane, and it takes no decals.
fn material_is_view_model() -> bool {
    return material.alpha.y > 0.5;
}

// A number rather than a bit pattern, for the reason the layer flags are.
fn surface_kind() -> u32 {
    @if(LEAN)
    return SURFACE_STANDARD;
    @if(!LEAN)
    return u32(material.character.x + 0.5);
}

// Wrinkle maps stacked in the rows of the sheen slot's texture (WRINKLE_MAPS in faces.rs).
const WRINKLE_ROWS: f32 = 3.0;

// Which layers this material has (renderer.rs). A material with none of them takes exactly
// the path it took before there were layers, which is what keeps a plain scene identical.
const LAYER_CLEARCOAT: u32 = 1u;
const LAYER_SHEEN: u32 = 2u;
const LAYER_ANISOTROPY: u32 = 4u;
const LAYER_TRANSMISSION: u32 = 8u;
const LAYER_IRIDESCENCE: u32 = 16u;
const LAYER_TRANSFORM: u32 = 32u;
const LAYER_DUAL_LOBE: u32 = 64u;

fn material_layers() -> u32 {
    @if(LEAN)
    return 0u;
    @if(!LEAN)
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

// The deferred lighting pass (deferred_lighting.wgsl): the material of the pixel being shaded,
// copied out of the frame's material table by its slot, so every function below answers there
// as it does in the forward pass.
@if(MATERIAL_TABLE)
var<private> material: Material;
@if(!MATERIAL_TABLE)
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
// Linear: transmission in R, volume thickness in G, iridescence thickness in B, anisotropy
// strength in A. One map for four extensions, the way the ORM map is one for three channels.
@if(TIER_FULL)
@group(1) @binding(10) var layer_texture: texture_2d<f32>;
// R: how far below the surface each texel sits, from 0 at the bottom of the relief to 1 at
// the top. Parallax walks it; without one the surface is flat and the walk is skipped.
@if(TIER_FULL)
@group(1) @binding(11) var height_texture: texture_2d<f32>;
// Tangent-space normals tiled over the surface, for grain a base map has no resolution for.
@if(TIER_FULL)
@group(1) @binding(12) var detail_normal_texture: texture_2d<f32>;
// Texture streaming's feedback (Phase 28i, texture_streaming.rs): one word per streamed
// texture, 32 minus the finest level any of the main camera's pixels sampled, 0 where none did.
// One buffer every material binds; cleared each frame and read back two frames later.
@if(TEXTURE_FEEDBACK)
@group(1) @binding(13) var<storage, read_write> texture_feedback_words: array<atomic<u32>>;

// How deep the height map goes, in UV units; 0 turns parallax off.
fn material_height_scale() -> f32 {
    return material.surface.x;
}

// How many times the detail normal tiles across the base UVs, and how strongly it counts.
fn material_detail_scale() -> f32 {
    return material.surface.y;
}

fn material_detail_strength() -> f32 {
    @if(LEAN)
    return 0.0;
    @if(!LEAN)
    return material.surface.z;
}

// How much darker this surface goes when it is wet: the fraction of the light that gets into
// the pores and does not come back out. Half is stone, brick, concrete and cloth; zero is
// glass and painted metal, which get the gloss of a wet surface without the darkening.
//
// Negative is `weather: false` -- a material the weather does not touch at all, which is what
// everything indoors is set to, and what skin, an eye, teeth and hair always are.
fn material_porosity() -> f32 {
    if surface_kind() != SURFACE_STANDARD {
        return -1.0;
    }
    return material.surface.w;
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
    // The Downlevel tier binds no height map: a surface there is as flat as its normal map
    // says it is, which is what every other tier difference in this renderer amounts to.
    @if(!TIER_FULL)
    return uv;
    @if(TIER_FULL && LEAN)
    let scale = 0.0;
    @if(TIER_FULL && !LEAN)
    let scale = material_height_scale();
    @if(TIER_FULL)
    if scale <= 0.0 {
        return uv;
    }
    // Straight on, eight steps is plenty; edge on, the ray crosses many texels and needs the
    // full thirty-two.
    @if(TIER_FULL)
    let steepness = clamp(abs(view_tangent.z), 0.05, 1.0);
    @if(TIER_FULL)
    let steps = mix(32.0, 8.0, steepness);
    @if(TIER_FULL)
    let step_depth = 1.0 / steps;
    // How far across the surface the ray moves for a full depth of relief.
    @if(TIER_FULL)
    let across = view_tangent.xy / max(abs(view_tangent.z), 0.05) * scale;
    @if(TIER_FULL)
    let step_uv = across * step_depth;

    @if(TIER_FULL)
    var depth = 0.0;
    @if(TIER_FULL)
    var current = uv;
    @if(TIER_FULL)
    var height = 1.0 - textureSample(height_texture, material_sampler, current).r;
    @if(TIER_FULL)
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
    @if(TIER_FULL)
    let previous = current + step_uv;
    @if(TIER_FULL)
    let after = height - depth;
    @if(TIER_FULL)
    let before = (1.0 - textureSample(height_texture, material_sampler, previous).r)
        - (depth - step_depth);
    @if(TIER_FULL)
    let t = after / max(after - before, 1e-5);
    @if(TIER_FULL)
    return mix(current, previous, clamp(t, 0.0, 1.0));
}

// The detail normal over the base one, in tangent space: a whole-normal blend that keeps the
// base's direction and adds the detail's slope to it.
fn apply_detail_normal(base: vec3<f32>, uv: vec2<f32>) -> vec3<f32> {
    @if(!TIER_FULL)
    return base;
    @if(TIER_FULL)
    let strength = material_detail_strength();
    @if(TIER_FULL)
    if strength <= 0.0 {
        return base;
    }
    @if(TIER_FULL)
    let sampled = textureSample(detail_normal_texture, material_sampler, uv * material_detail_scale()).xyz * 2.0 - 1.0;
    @if(TIER_FULL)
    let detail = normalize(mix(vec3<f32>(0.0, 0.0, 1.0), sampled, strength));
    // Whiteout blending: add the slopes rather than the vectors, which keeps a detail normal
    // from flattening a steep base one.
    @if(TIER_FULL)
    return normalize(vec3<f32>(base.xy + detail.xy, base.z * detail.z));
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

// A UV gradient under the transform: its scale and rotation without the offset (Phase 75d).
// A map the transform shrinks -- an atlas, a UDIM set's tiles -- is sampled at the level its
// own texels are on screen at, not the level the untransformed UVs would pick.
fn material_transform_gradient(g: vec2<f32>) -> vec2<f32> {
    if !material_has(LAYER_TRANSFORM) {
        return g;
    }
    let scaled = g * material.transform.xy;
    let sin_r = material.transform_extra.x;
    let cos_r = material.transform_extra.y;
    return vec2<f32>(
        cos_r * scaled.x + sin_r * scaled.y,
        -sin_r * scaled.x + cos_r * scaled.y,
    );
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
        material_transform_gradient(
            material_bias_gradient(select(material_uv_ddx, material_uv1_ddx, second)),
        ),
        material_transform_gradient(
            material_bias_gradient(select(material_uv_ddy, material_uv1_ddy, second)),
        ),
    );
}

// The level of a streamed map this pixel samples, as the full texture counts its levels,
// written to the feedback buffer if it is finer than any written there yet this frame.
//
// `dims` is the size of the texture as bound -- its resident first level, which is level `top`
// of the whole chain -- and `scale` what the UVs are multiplied by on the way to the sample
// (the detail normal's tiling, skin's pores). The level is the one a sampler with 16×
// anisotropy picks, from the same biased gradients `material_map` samples with: it takes as many
// taps as the footprint's longer axis is longer than its shorter one, rounded up (a twentieth
// is forgiven, so float noise on a square footprint is not a second tap) and at most sixteen,
// and the level is the longer axis over the taps. A quarter of a level finer than that is asked
// for. Measured against D3D12's own sampler feedback (`examples/sampler_feedback_probe.rs`), this
// is never coarser than what the sampler reads, and the same level nine times in ten.
@if(TEXTURE_FEEDBACK)
fn texture_feedback_map(index: u32, dims: vec2<u32>, scale: f32) {
    let stream = material.streams[index / 4u][index % 4u];
    if stream == 0u {
        return;
    }
    let slot = (stream >> 5u) - 1u;
    let top = i32(stream & 31u);
    let second = (material.maps.y & (1u << index)) != 0u;
    let size = vec2<f32>(dims) * scale;
    let ddx = material_transform_gradient(
        material_bias_gradient(select(material_uv_ddx, material_uv1_ddx, second)),
    ) * size;
    let ddy = material_transform_gradient(
        material_bias_gradient(select(material_uv_ddy, material_uv1_ddy, second)),
    ) * size;
    let major = max(length(ddx), length(ddy));
    let minor = max(min(length(ddx), length(ddy)), 1e-8);
    let taps = clamp(ceil(major / minor - 0.05), 1.0, 16.0);
    let lod = log2(max(major / taps, 1e-8));
    let level = clamp(top + i32(floor(lod - 0.25)), 0, 31);
    let word = 32u - u32(level);
    // Most pixels of a texture ask for what an earlier one already asked for: a read first
    // keeps those off the atomic.
    if atomicLoad(&texture_feedback_words[slot]) < word {
        atomicMax(&texture_feedback_words[slot], word);
    }
}

// Every streamed map of the material, for one pixel in sixteen: the one of each 4×4 block the
// frame's phase picks, turned per block so the pattern does not crawl. `control` is the frame
// uniform's word (bit 31: feedback on for this view, low four bits: the frame's phase).
@if(TEXTURE_FEEDBACK)
fn texture_feedback_maps(pixel: vec2<f32>, control: u32) {
    if (control & 0x80000000u) == 0u {
        return;
    }
    let p = vec2<u32>(pixel);
    let block = (p.x >> 2u) * 5u + (p.y >> 2u) * 3u;
    if ((p.x & 3u) | ((p.y & 3u) << 2u)) != ((control + block) & 15u) {
        return;
    }
    texture_feedback_map(0u, textureDimensions(base_color_texture), 1.0);
    texture_feedback_map(1u, textureDimensions(normal_texture), 1.0);
    texture_feedback_map(2u, textureDimensions(metallic_roughness_texture), 1.0);
    texture_feedback_map(3u, textureDimensions(occlusion_texture), 1.0);
    texture_feedback_map(4u, textureDimensions(emissive_texture), 1.0);
    // Skin's pores tile over the face; every other use of the slot samples it as it is.
    let pores = select(1.0, material.skin_lobes.z, surface_kind() == SURFACE_SKIN);
    texture_feedback_map(5u, textureDimensions(clearcoat_texture), pores);
    texture_feedback_map(6u, textureDimensions(sheen_texture), 1.0);
    @if(TIER_FULL)
    texture_feedback_map(7u, textureDimensions(layer_texture), 1.0);
    @if(TIER_FULL)
    texture_feedback_map(8u, textureDimensions(height_texture), 1.0);
    @if(TIER_FULL)
    texture_feedback_map(9u, textureDimensions(detail_normal_texture), material_detail_scale());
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
    if surface_kind() != SURFACE_STANDARD {
        // Skin's peach fuzz is this lobe with a grazing bias on it, and it has no map: the
        // sheen slot on a face is carrying the wrinkle normals.
        return vec4<f32>(material.sheen.rgb, clamp(material.layers.z, 0.0, 1.0));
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
    @if(TIER_FULL && !LEAN)
    return material_map(layer_texture, MAP_LAYERS, uv, uv1);
    @if(!TIER_FULL || LEAN)
    return vec4<f32>(1.0, 1.0, 1.0, 1.0);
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

// The diffusion profile this material scatters with, as index + 1 (0: it does not scatter),
// over 255.
//
// The pre-pass writes this into the alpha of its normal target, which is how the subsurface
// blur knows which pixels share a profile without a stencil buffer. That target is
// `Rgba8Unorm` (screen_space.rs), so what a fragment writes is clamped to zero and one on its
// way in: an index written as a plain count came back as one whatever it was, every scattering
// surface in the frame read as profile zero, and the blur could not tell a cheek from the white
// of an eye -- it ran skin's profile over both and carried one into the other. Scaling by 255
// is what the channel can actually hold; `MAX_DIFFUSION_PROFILES` is sixteen, so there is room
// to spare and every index survives the round trip exactly.
fn material_subsurface_code() -> f32 {
    return f32(material.parameters.w) / 255.0;
}

// The darkest albedo the scatter split will divide by, so the division stays bounded.
const SCATTER_ALBEDO_FLOOR: f32 = 0.06;

// The root of the albedo a scattering surface is shaded with.
//
// The subsurface blur moves light sideways across the frame, and the frame it moves is the lit
// one -- albedo and all. Light really does wander four millimetres through a cheek, but the red
// of a lip is pigment sitting on the surface, not a colour the light carries with it: blur the
// two together and the pigment is carried those four millimetres as well, which is why a mouth
// came out as a soft red band with no edge anywhere in it.
//
// The fix is the split every separable implementation of this uses. The shading multiplies by
// the root of the albedo instead of the whole of it, the blur runs, and the blur's last act is
// to multiply by that root again. Light that stayed where it landed is multiplied by the same
// albedo it always was; light that moved is tinted half by where it went in and half by where
// it came out, which is what actually happens. What the blur can carry across an edge is then
// the root of the contrast rather than the whole of it, and the painted edge stays put.
//
// Both the shading and the pre-pass work this out, and they have to agree: the pre-pass writes
// it into a target of its own and the shading divides the colour it writes by it. The floor
// bounds the division -- an eyelash or a pupil is dark enough that dividing by its albedo would
// cost the frame's precision, and a surface that dark scatters nothing anyone can see anyway.
fn material_scatter_albedo(uv: vec2<f32>, uv1: vec2<f32>) -> vec3<f32> {
    let albedo = material_albedo(uv, uv1).rgb;
    return sqrt(clamp(albedo, vec3<f32>(SCATTER_ALBEDO_FLOOR), vec3<f32>(1.0)));
}

fn material_scatters() -> bool {
    @if(LEAN)
    return false;
    @if(!LEAN)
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

// ----- skin, eyes and teeth ----------------------------------------------------------------
//
// Which slot carries what, per surface (the table is repeated in docs/book/src/rendering.md):
//
//   slot              standard             Skin                  Eye
//   base colour       albedo               albedo                sclera albedo
//   normal            normal               normal                normal
//   metallic-rough.   roughness, metal     roughness in G        roughness in G
//   occlusion         AO in R              AO in R, cavity in G  AO in R
//   emissive          emissive             region mask, RGBA     iris
//   clearcoat         coat in R, rough G   pore normal, XY       vein map in R
//   sheen             sheen RGB, rough A   wrinkles: XY normal,  --
//                                          B region, per row
//
// Teeth, the tearline and the occlusion shell use only the first four.

// The pore normal over the base one, tiled and faded out with distance.
//
// A pore map tiled two dozen times over a face is far below a pixel by the time the face is
// across a room, and a normal map below a pixel is noise that crawls under a temporal filter.
// It fades to nothing over `micro_fade` metres instead, which costs exactly what it was worth
// at that range.
fn skin_micro_normal(base: vec3<f32>, uv: vec2<f32>, view_depth: f32) -> vec3<f32> {
    let strength = material.skin_lobes.w;
    if strength <= 0.0 {
        return base;
    }
    let fade = clamp(1.0 - view_depth / max(material.character.y, 1e-3), 0.0, 1.0);
    let weight = strength * fade;
    if weight <= 0.0 {
        return base;
    }
    let tiling = material.skin_lobes.z;
    let sampled = textureSampleGrad(
        clearcoat_texture,
        material_sampler,
        uv * tiling,
        material_uv_ddx * tiling,
        material_uv_ddy * tiling,
    ).xy * 2.0 - 1.0;
    // Whiteout blending, as the detail normal uses: the slopes add, so the pores sit on the
    // base normal rather than flattening it.
    let detail = vec3<f32>(sampled * weight, 1.0);
    return normalize(vec3<f32>(base.xy + detail.xy, base.z * detail.z));
}

// One wrinkle map, blended in where its own region mask and its own driving shape agree.
//
// The three maps are the rows of one texture -- row `row` covers v in [row/3, (row+1)/3) --
// because three bindings is three the Downlevel tier has not got. X and Y of a row are its
// tangent-space normal and the blue is the region it belongs to, so a brow shape creases a brow
// and leaves the cheek under it alone.
fn skin_wrinkle_row(base: vec3<f32>, uv: vec2<f32>, row: f32, weight: f32) -> vec3<f32> {
    if weight <= 0.0 {
        return base;
    }
    let row_uv = vec2<f32>(uv.x, (fract(uv.y) + row) / WRINKLE_ROWS);
    let ddx = vec2<f32>(material_uv_ddx.x, material_uv_ddx.y / WRINKLE_ROWS);
    let ddy = vec2<f32>(material_uv_ddy.x, material_uv_ddy.y / WRINKLE_ROWS);
    let sampled = textureSampleGrad(sheen_texture, material_sampler, row_uv, ddx, ddy);
    let amount = clamp(weight, 0.0, 1.0) * sampled.b;
    if amount <= 0.0 {
        return base;
    }
    let wrinkle = vec3<f32>((sampled.xy * 2.0 - 1.0) * amount, 1.0);
    return normalize(vec3<f32>(base.xy + wrinkle.xy, base.z * wrinkle.z));
}

// All three of them, in order.
fn skin_wrinkle_normal(base: vec3<f32>, uv: vec2<f32>) -> vec3<f32> {
    let strength = material.skin_wrinkles.w;
    if strength <= 0.0 {
        return base;
    }
    var n = skin_wrinkle_row(base, uv, 0.0, material.skin_wrinkles.x * strength);
    n = skin_wrinkle_row(n, uv, 1.0, material.skin_wrinkles.y * strength);
    return skin_wrinkle_row(n, uv, 2.0, material.skin_wrinkles.z * strength);
}

// The roughness a region mask asks for.
//
// A forehead is shinier than a cheek and a cheek is shinier than a lip, and a roughness map
// that says so per texel is a map somebody has to paint and nobody can tune afterwards. A mask
// with a region in each channel and four numbers beside it says the same thing and can be moved
// at runtime. The channels are normalized by their own sum, so a texel two regions both claim
// blends between them rather than multiplying both; a texel no region claims keeps the
// material's own roughness, which is what makes an unpainted mask cost nothing.
fn skin_region_roughness(roughness: f32, mask: vec4<f32>) -> f32 {
    let total = mask.r + mask.g + mask.b + mask.a;
    if total <= 1e-4 {
        return roughness;
    }
    return roughness * dot(mask, material.skin_regions) / total;
}

// How much of the environment's reflection a crease can actually see.
//
// Ambient occlusion answers the question for diffuse light arriving from everywhere; a
// reflection comes from one direction and a crease hides a different amount of it. Lagarde and
// de Rousiers' term ("Moving Frostbite to Physically Based Rendering", SIGGRAPH 2014) is the
// one every engine settled on: it falls off with the occlusion and with how far the view is
// from the normal, and it leaves a smooth surface alone.
fn skin_specular_occlusion(n_dot_v: f32, occlusion: f32, roughness: f32) -> f32 {
    return clamp(
        pow(n_dot_v + occlusion, exp2(-16.0 * roughness - 1.0)) - 1.0 + occlusion,
        0.0,
        1.0,
    );
}

// How rough the cornea is.
//
// The front of an eye is a tear film over clear collagen -- wet glass -- and is far smoother
// than the white around it, whatever roughness a material gave that white. It is what puts the
// single small hard highlight in an eye, and that highlight is most of what separates a face
// that is looking at you from a mannequin. The tearline takes 0.03; the cornea is the same
// surface a millimetre further in.
const CORNEA_ROUGHNESS: f32 = 0.05;

// How much of a point on an eye is cornea rather than white, 1 inside and 0 outside.
//
// This is anatomy and not parallax, so it is asked of the mesh's own uv and never of the
// refracted one: the limbus is the ring where the cornea meets the sclera, and it is a place on
// the surface. The iris slides under it as the head turns -- that is what `eye_iris_uv` is for
// -- and the ring it slides under does not move, exactly as it does not move on a face. Asking
// it of the refracted uv instead would carry the whole iris out over the white at a grazing
// angle, which no eye does.
//
// Both the shading and the pre-pass ask this, and they have to get the same answer: the shading
// composites the iris over the white with it, and the pre-pass withholds the diffusion profile
// with it.
fn eye_iris_coverage(uv: vec2<f32>) -> f32 {
    let radius = max(material.eye_iris.z, 1e-4);
    let limbus = max(material.eye_iris.w, 1e-5);
    return 1.0 - smoothstep(radius - limbus, radius, length(uv - material.eye_pupil.xy));
}

// Where the iris really is, seen through the cornea.
//
// The cornea is a clear dome of index 1.376 over an anterior chamber about three millimetres
// deep, and the iris hangs at the back of that chamber. So the view ray does not reach the iris
// in a straight line: it refracts as it enters and travels the depth of the chamber before it
// lands, which is why a real iris slides under the cornea as the head turns and a flat iris
// texture painted on the front of the eye never does. In tangent space, with the surface normal
// at (0, 0, 1) and `view_tangent` pointing from the surface towards the eye:
//
//     r   = refract(-view_tangent, (0, 0, 1), 1 / ior)
//     t   = iris_depth / max(-r.z, 1e-4)
//     uv' = uv + r.xy * t
//
// The Downlevel tier takes the same shift to first order. Expanding `refract` for a small angle
// gives r.xy = -view_tangent.xy / ior and -r.z close to one, so the offset is the view vector's
// own tangent-space xy times the depth over the index -- one multiply against a refraction, and
// within a texel of it everywhere but the very rim of the cornea.
fn eye_iris_uv(uv: vec2<f32>, view_tangent: vec3<f32>) -> vec2<f32> {
    let depth = material.eye_iris.x;
    if depth <= 0.0 {
        return uv;
    }
    let v = normalize(view_tangent);
    let ior = max(material.eye_iris.y, 1.0);
    @if(TIER_FULL)
    let r = refract(-v, vec3<f32>(0.0, 0.0, 1.0), 1.0 / ior);
    @if(TIER_FULL)
    return uv + r.xy * depth / max(-r.z, 1e-4);
    @if(!TIER_FULL)
    return uv - v.xy * depth / ior;
}

// Where a texel of the iris reads from once the pupil has dilated.
//
// The texture was painted with a pupil of `character_extra.z` and the light is asking for
// `eye_pupil.z`. Dilating stretches the disc inside the pupil and compresses the ring outside
// it, so the pattern moves with the sphincter and the limbus -- which is anatomy, not muscle --
// stays exactly where it is. `radius` is the distance from the iris centre in units of the iris
// radius, and what comes back is the same thing at the radius the texture has it at.
fn eye_pupil_warp(radius: f32) -> f32 {
    let painted = clamp(material.character_extra.z, 1e-3, 0.95);
    let pupil = clamp(material.eye_pupil.z, 1e-3, 0.95);
    if radius < pupil {
        return radius / pupil * painted;
    }
    return painted + (radius - pupil) / max(1.0 - pupil, 1e-3) * (1.0 - painted);
}

// The diffusion profile a point scatters with, as index + 1, for a pass that knows the point.
//
// The white of an eye scatters: it is collagen under a wet membrane, and the profile is what
// softens it where the lid meets it. The cornea does not. It is a clear dome over three
// millimetres of aqueous humour with the iris hanging at the back of them, and nothing in that
// stack carries light sideways. Handing the blur the whole eyeball is what made an eye read
// dead: the blur's radius is millimetres and a pupil is four of them across, so it filled the
// pupil in, mixed the white into the iris until what was left was one pale disc, and smeared
// the highlight the cornea should hold in a point over the whole of it.
//
// So the cornea's footprint takes no profile at all and comes out of the blur exactly as it was
// shaded. The white around it still scatters, and cannot reach in past the limbus: the blur
// counts a tap only where the profile matches, and inside the cornea there is none.
fn material_subsurface_code_at(uv: vec2<f32>) -> f32 {
    @if(LEAN)
    return 0.0;
    let kind = surface_kind();
    if kind == SURFACE_EYE && eye_iris_coverage(uv) > 0.0 {
        return 0.0;
    }
    // The two shells around an eye are not volumes either, and they are alpha blended, so the
    // pre-pass never draws them: saying here that they do not scatter keeps the shading and the
    // pre-pass agreeing about every pixel rather than about most of them.
    if kind == SURFACE_TEARLINE || kind == SURFACE_EYE_OCCLUSION {
        return 0.0;
    }
    return material_subsurface_code();
}

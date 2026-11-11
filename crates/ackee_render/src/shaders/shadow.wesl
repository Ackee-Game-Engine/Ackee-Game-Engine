// Depth-only pass rendering scene geometry from the directional light. Masked materials
// cut out texels below their alpha cutoff here too, and a draw under an appearance override's
// opacity (common/appearance.wgsl) keeps the share of the map's texels it keeps on screen.

import package::common::object::{
    Object, SkinInfluences, morph_delta, object_coverage, objects, skin_deform, wind_sway
};
import package::common::material::{material, material_albedo, material_screen_gradients};
@if(MATERIAL_GRAPH) import package::common::material_graph_prelude::gm_context;
@if(MATERIAL_GRAPH) import package::generated::material_graph;
import package::common::appearance::{coverage_keeps, ordered_dither};

// A shadow map is not drawn at the render size, so an upscaler's mip bias is not for it.

struct Light {
    view_proj: mat4x4<f32>,
    // The frame's wind, as the frame uniform carries it (ShadowViewUniform in renderer.rs): a
    // caster that sways has to bend here by exactly what it bends by in the forward pass, or a
    // banner waves while its shadow stands still.
    wind: vec4<f32>,
    // x: this frame's wind time in seconds, y: the appearance override's dither phase.
    wind_time: vec4<f32>,
};

@group(0) @binding(0) var<uniform> light: Light;

@vertex
fn vs_shadow_skinned(
    @location(0) position: vec3<f32>,
    influences: SkinInfluences,
    @builtin(instance_index) instance: u32,
) -> @builtin(position) vec4<f32> {
    let object = objects[instance];
    let deform = skin_deform(influences);
    return light.view_proj * object.model * deform * vec4<f32>(position, 1.0);
}

@vertex
fn vs_shadow(
    @location(0) position: vec3<f32>,
    @builtin(instance_index) instance: u32,
) -> @builtin(position) vec4<f32> {
    let object = objects[instance];
    let placed = object.model * vec4<f32>(position, 1.0);
    let world = wind_sway(object, placed.xyz, light.wind, light.wind_time.x);
    return light.view_proj * vec4<f32>(world, placed.w);
}

struct MaskedOut {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) uv1: vec2<f32>,
    // The object's appearance coverage (object_coverage), with the frame's dither phase added
    // to its offset here, where the light's uniform is visible: zero for a draw without one.
    @location(2) @interpolate(flat) coverage: vec2<f32>,
    // Where the point is, for a graph material's mask (Phase 74).
    @if(MATERIAL_GRAPH)
    @location(3) world_position: vec3<f32>,
};

fn shadow_coverage(object: Object) -> vec2<f32> {
    return object_coverage(object) + vec2<f32>(0.0, light.wind_time.y);
}

@vertex
fn vs_shadow_masked(
    @location(0) position: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(6) uv1: vec2<f32>,
    @builtin(instance_index) instance: u32,
) -> MaskedOut {
    let object = objects[instance];
    let placed = object.model * vec4<f32>(position, 1.0);
    let world = wind_sway(object, placed.xyz, light.wind, light.wind_time.x);
    var out: MaskedOut;
    out.clip_position = light.view_proj * vec4<f32>(world, placed.w);
    out.uv = uv;
    out.uv1 = uv1;
    out.coverage = shadow_coverage(object);
    @if(MATERIAL_GRAPH)
    out.world_position = world;
    return out;
}

@vertex
fn vs_shadow_masked_skinned(
    @location(0) position: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(6) uv1: vec2<f32>,
    influences: SkinInfluences,
    @builtin(instance_index) instance: u32,
) -> MaskedOut {
    let object = objects[instance];
    let deform = skin_deform(influences);
    var out: MaskedOut;
    out.clip_position = light.view_proj * object.model * deform * vec4<f32>(position, 1.0);
    out.uv = uv;
    out.uv1 = uv1;
    out.coverage = shadow_coverage(object);
    @if(MATERIAL_GRAPH)
    out.world_position = (object.model * deform * vec4<f32>(position, 1.0)).xyz;
    return out;
}

// The same four again with the shapes applied first (common/object.wgsl). A face's silhouette
// is what casts, and a jaw that has dropped in the forward pass and not in the cascade throws a
// shadow of the neutral head across the chin.
@vertex
fn vs_shadow_morphed(
    @location(0) position: vec3<f32>,
    @location(9) morph_row: u32,
    @builtin(instance_index) instance: u32,
) -> @builtin(position) vec4<f32> {
    let object = objects[instance];
    let delta = morph_delta(morph_row);
    return light.view_proj * object.model * vec4<f32>(position + delta.position, 1.0);
}

@vertex
fn vs_shadow_skinned_morphed(
    @location(0) position: vec3<f32>,
    influences: SkinInfluences,
    @location(9) morph_row: u32,
    @builtin(instance_index) instance: u32,
) -> @builtin(position) vec4<f32> {
    let object = objects[instance];
    let delta = morph_delta(morph_row);
    let deform = skin_deform(influences);
    return light.view_proj * object.model * deform * vec4<f32>(position + delta.position, 1.0);
}

@vertex
fn vs_shadow_masked_morphed(
    @location(0) position: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(6) uv1: vec2<f32>,
    @location(9) morph_row: u32,
    @builtin(instance_index) instance: u32,
) -> MaskedOut {
    let object = objects[instance];
    let delta = morph_delta(morph_row);
    var out: MaskedOut;
    out.clip_position = light.view_proj * object.model * vec4<f32>(position + delta.position, 1.0);
    out.uv = uv;
    out.uv1 = uv1;
    out.coverage = shadow_coverage(object);
    return out;
}

@vertex
fn vs_shadow_masked_skinned_morphed(
    @location(0) position: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(6) uv1: vec2<f32>,
    influences: SkinInfluences,
    @location(9) morph_row: u32,
    @builtin(instance_index) instance: u32,
) -> MaskedOut {
    let object = objects[instance];
    let delta = morph_delta(morph_row);
    let deform = skin_deform(influences);
    var out: MaskedOut;
    out.clip_position =
        light.view_proj * object.model * deform * vec4<f32>(position + delta.position, 1.0);
    out.uv = uv;
    out.uv1 = uv1;
    out.coverage = shadow_coverage(object);
    return out;
}

// The coloured shadow layer: what a transparent caster leaves of the light behind it.
//
// A depth map can only say "something is here"; a pane of red glass is not something, it is a
// filter. So transparent casters are drawn a second time into a colour layer, multiplying what
// they transmit into it, and the shading multiplies the light by what it finds there.
//
// What gets through is the base colour where the surface is opaque and white where it is not:
// a sheet at alpha 0 tints nothing, one at alpha 1 tints fully. It is not Beer-Lambert through
// a thickness -- the layer has one value per texel and no depth to integrate over -- but it is
// the difference between a red window and a black rectangle.
@fragment
fn fs_shadow_tint(in: MaskedOut) -> @location(0) vec4<f32> {
    material_screen_gradients(in.uv, in.uv1);
    let albedo = material_albedo(in.uv, in.uv1);
    let transmitted = mix(vec3<f32>(1.0), albedo.rgb, clamp(albedo.a, 0.0, 1.0));
    return vec4<f32>(transmitted, 1.0);
}

// Whether a caster under an appearance override keeps this texel of the map: the same share
// of the cells the camera's view keeps of the surface, so the shadow thins as the surface
// does.
fn shadow_coverage_keeps(in: MaskedOut) -> bool {
    if in.coverage.x <= 0.0 {
        return true;
    }
    return coverage_keeps(ordered_dither(in.clip_position.xy), 1.0, in.coverage, 0.0);
}


@fragment
fn fs_shadow_masked(in: MaskedOut) {
    material_screen_gradients(in.uv, in.uv1);
    // A graph material's mask (Phase 74), at the point as the light sees it: the pass has no
    // normal or eye, so those read straight up and head on.
    @if(MATERIAL_GRAPH)
    let up = vec3<f32>(0.0, 1.0, 0.0);
    @if(MATERIAL_GRAPH)
    let coverage = graph_opacity_mask(gm_context(
        in.clip_position,
        in.world_position,
        up,
        in.uv,
        in.uv1,
        up,
        vec3<f32>(0.0, 0.0, 1.0),
        in.world_position + up,
        0.0,
        vec2<f32>(1.0),
    ));
    @if(MATERIAL_GRAPH)
    if coverage < material.alpha.x || !shadow_coverage_keeps(in) {
        discard;
    }
    @if(!MATERIAL_GRAPH)
    if material_albedo(in.uv, in.uv1).a < material.alpha.x || !shadow_coverage_keeps(in) {
        discard;
    }
}

// An opaque caster under an appearance override's opacity: the dither alone, on the masked
// vertex stages (which hand it the coverage).
@fragment
fn fs_shadow_dithered(in: MaskedOut) {
    if !shadow_coverage_keeps(in) {
        discard;
    }
}

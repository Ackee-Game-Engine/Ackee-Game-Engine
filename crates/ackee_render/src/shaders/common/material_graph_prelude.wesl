// The renderer's side of a material graph (Phase 74, ADR 0117): what a generated graph asks of
// the pass that runs it, answered from the material's bind group and the frame.
//
// Built only into a graph material's own copy of a shader (`MATERIAL_GRAPH`, after
// common/material.wgsl): `generated/material_graph.wgsl` is ackee_material's library and the
// graph's generated functions, and this file comes before it. Template materials never see any
// of it, which is what keeps their shaders the text they were.
//
// `GRAPH_DEPTH_PASS` is the shadow and motion passes' build: they bind no frame group, so what a
// graph reads from the frame (the scene behind it, the weather, the GI) reads nothing there.
// Those passes only need the opacity mask and, in the pre-pass, the normal and roughness.

// A map, sampled as a template samples its maps: the UV set and texture transform the material
// gave the slot, and the mesh UV's derivatives (`material_map`).
@if(!GRAPH_DEPTH_PASS && TIER_FULL) import package::common::frame::scene_colour;
@if(!GRAPH_DEPTH_PASS && TIER_FULL) import package::common::lighting::ddgi_irradiance;
import package::common::material::{material, material_map, material_sampler};
import package::common::parameters::{
    material_bias_gradient, material_parameter, material_parameters
};
@if(!GRAPH_DEPTH_PASS) import package::common::surface_state::surface_at;

fn gm_sample(t: texture_2d<f32>, map: u32, uv: vec2<f32>, uv1: vec2<f32>) -> vec4<f32> {
    return material_map(t, map, uv, uv1);
}

// A texture at a coordinate of the graph's own: its own derivatives pick the mip.
fn gm_sample_at(t: texture_2d<f32>, uv: vec2<f32>) -> vec4<f32> {
    return textureSampleGrad(
        t,
        material_sampler,
        uv,
        material_bias_gradient(dpdx(uv)),
        material_bias_gradient(dpdy(uv)),
    );
}

// The material's parameter block (ackee_material::ParameterBlock).
fn gm_param(i: u32) -> vec4<f32> {
    return material.graph[i];
}

// A global material parameter (Phase 19), by the graph's index of it.
fn gm_global(i: u32) -> vec4<f32> {
    return material_parameter(material.graph_globals[i / 4u][i % 4u]);
}

// The game's time in seconds, as the engine writes it beside the mip bias.
fn gm_time() -> f32 {
    return material_parameters.engine.z;
}

@if(GRAPH_DEPTH_PASS)
fn gm_scene_color(c: GraphContext, offset: vec2<f32>) -> vec3<f32> {
    return vec3<f32>(0.0);
}

@if(GRAPH_DEPTH_PASS)
fn gm_wetness(c: GraphContext) -> f32 {
    return 0.0;
}

@if(GRAPH_DEPTH_PASS)
fn gm_irradiance(c: GraphContext) -> vec3<f32> {
    return vec3<f32>(0.0);
}
// The frame behind the point: the copy transmission reads, which is the frame before.
@if(!GRAPH_DEPTH_PASS)
fn gm_scene_color(c: GraphContext, offset: vec2<f32>) -> vec3<f32> {
    @if(TIER_FULL)
    let size = vec2<f32>(textureDimensions(scene_colour));
    @if(TIER_FULL)
    let uv = clamp(c.screen_uv + offset, vec2<f32>(0.0), vec2<f32>(1.0));
    @if(TIER_FULL)
    return textureLoad(scene_colour, clamp(vec2<i32>(uv * size), vec2<i32>(0), vec2<i32>(size) - 1), 0).rgb;
    @if(!TIER_FULL)
    return vec3<f32>(0.0);
}

@if(!GRAPH_DEPTH_PASS)
fn gm_wetness(c: GraphContext) -> f32 {
    return surface_at(c.world_position.xz).wetness;
}

@if(!GRAPH_DEPTH_PASS)
fn gm_irradiance(c: GraphContext) -> vec3<f32> {
    @if(TIER_FULL)
    let probes = ddgi_irradiance(c.world_position, c.geometry_normal, c.to_eye);
    @if(TIER_FULL)
    return probes.rgb * probes.a;
    @if(!TIER_FULL)
    return vec3<f32>(0.0);
}

// Depth Fade's renderer half is not wired: the forward pass binds no copy of the scene's depth
// to read it from (ADR 0117), so a fade reads fully opaque.
fn gm_depth_fade(c: GraphContext, distance: f32) -> f32 {
    return 1.0;
}

// The point as the graph reads it, from what every surface pass knows: the interpolated
// attributes, the geometry normal (facing the eye on a back face), the tangent frame, the eye.
fn gm_context(
    clip_position: vec4<f32>,
    world_position: vec3<f32>,
    geometry_normal: vec3<f32>,
    uv: vec2<f32>,
    uv1: vec2<f32>,
    to_eye: vec3<f32>,
    view_tangent: vec3<f32>,
    camera_position: vec3<f32>,
    view_depth: f32,
    screen_size: vec2<f32>,
) -> GraphContext {
    var c: GraphContext;
    c.uv = uv;
    c.uv1 = uv1;
    c.world_position = world_position;
    c.geometry_normal = geometry_normal;
    c.to_eye = to_eye;
    c.view_tangent = view_tangent;
    c.camera_position = camera_position;
    c.screen_uv = clip_position.xy / max(screen_size, vec2<f32>(1.0));
    c.view_depth = view_depth;
    c.time = gm_time();
    // No mesh in the engine carries a vertex colour or paint weights to the material passes yet
    // (Phase 78's paint layers are follow-up work): white and unpainted.
    c.vertex_color = vec4<f32>(1.0);
    c.paint = vec4<f32>(0.0);
    c.clip_position = clip_position;
    return c;
}

// The graph's surface as the lit passes' `MaterialSurface` (common/forward_shading.wgsl), with
// its normal taken out of tangent space as a template's normal map is.
fn gm_tangent_normal(
    normal: vec3<f32>,
    geometry_normal: vec3<f32>,
    base_tangent: vec3<f32>,
    base_bitangent: vec3<f32>,
) -> vec3<f32> {
    return normalize(base_tangent * normal.x + base_bitangent * normal.y + geometry_normal * normal.z);
}

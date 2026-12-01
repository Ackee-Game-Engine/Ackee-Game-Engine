// Ackee forward shader: metallic-roughness PBR (Cook-Torrance GGX) with glTF texture maps, a
// main directional light with a PCF-filtered shadow map, up to three more directional lights,
// point and spot lights from the fragment's light cluster, indirect light from a baked light
// probe volume, image-based lighting from the environment (or a hemisphere ambient term without
// one) and emissive. Light values are in kilolux.
// Writes linear HDR color; post.wgsl adds bloom and tonemaps.
//
// Fragment entry points per material template: fs_main (lit and transparent), fs_unlit and
// fs_masked.

import package::common::object::{
    SkinInfluences, morph_delta, object_appearance, object_coverage, object_fade,
    object_handedness, objects, skin_deform, view_model_clip, wind_sway
};
import package::common::material;
import package::common::lighting;
import package::common::forward_shading::{MESHLET_NONE, VertexOut};
import package::common::frame::frame;

struct VertexIn {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    // xyz: tangent, w: bitangent sign
    @location(5) tangent: vec4<f32>,
    @location(6) uv1: vec2<f32>,
    @builtin(instance_index) instance: u32,
};


@vertex
fn vs_main(in: VertexIn) -> VertexOut {
    let object = objects[in.instance];
    // The only path that sways: a skinned or morphing mesh is already being moved by
    // something that knows what it is (common/object.wgsl).
    let placed = object.model * vec4<f32>(in.position, 1.0);
    let world = vec4<f32>(
        wind_sway(object, placed.xyz, frame.wind, frame.wind_time.x),
        placed.w,
    );
    var out: VertexOut;
    out.clip_position = view_model_clip(object, frame.view_proj * world);
    out.world_position = world.xyz;
    out.world_normal = (object.normal_matrix * vec4<f32>(in.normal, 0.0)).xyz;
    out.uv = in.uv;
    out.world_tangent = vec4<f32>(
        (object.model * vec4<f32>(in.tangent.xyz, 0.0)).xyz,
        in.tangent.w * object_handedness(object),
    );
    out.uv1 = in.uv1;
    out.meshlet = MESHLET_NONE;
    out.fade = object_fade(object);
    out.appearance = object_appearance(object);
    out.coverage = object_coverage(object);
    return out;
}

@vertex
fn vs_skinned(
    in: VertexIn,
    influences: SkinInfluences,
) -> VertexOut {
    let object = objects[in.instance];
    let deform = skin_deform(influences);
    let local = deform * vec4<f32>(in.position, 1.0);
    let world = object.model * local;
    var out: VertexOut;
    out.clip_position = view_model_clip(object, frame.view_proj * world);
    out.world_position = world.xyz;
    out.world_normal = (object.normal_matrix * (deform * vec4<f32>(in.normal, 0.0))).xyz;
    out.uv = in.uv;
    let tangent = object.model * (deform * vec4<f32>(in.tangent.xyz, 0.0));
    out.world_tangent = vec4<f32>(tangent.xyz, in.tangent.w * object_handedness(object));
    out.uv1 = in.uv1;
    out.meshlet = MESHLET_NONE;
    out.fade = object_fade(object);
    out.appearance = object_appearance(object);
    out.coverage = object_coverage(object);
    return out;
}

// A morphing mesh with no skeleton behind it. The deltas move the position and the normal and
// leave the tangent alone: the fragment stage re-orthogonalises the tangent against the shading
// normal anyway, so a tangent delta would be re-derived away in most of the surface and cost a
// third of the table everywhere.
@vertex
fn vs_morphed(in: VertexIn, @location(9) morph_row: u32) -> VertexOut {
    let object = objects[in.instance];
    let delta = morph_delta(morph_row);
    let world = object.model * vec4<f32>(in.position + delta.position, 1.0);
    var out: VertexOut;
    out.clip_position = view_model_clip(object, frame.view_proj * world);
    out.world_position = world.xyz;
    out.world_normal = (object.normal_matrix * vec4<f32>(in.normal + delta.normal, 0.0)).xyz;
    out.uv = in.uv;
    out.world_tangent = vec4<f32>(
        (object.model * vec4<f32>(in.tangent.xyz, 0.0)).xyz,
        in.tangent.w * object_handedness(object),
    );
    out.uv1 = in.uv1;
    out.meshlet = MESHLET_NONE;
    out.fade = object_fade(object);
    out.appearance = object_appearance(object);
    out.coverage = object_coverage(object);
    return out;
}

// A face: the shapes first, then the joints, which is the order the compute path applies them
// in and the order the format means. A jaw that has dropped is carried by the jaw bone, not the
// other way round.
@vertex
fn vs_skinned_morphed(
    in: VertexIn,
    influences: SkinInfluences,
    @location(9) morph_row: u32,
) -> VertexOut {
    let object = objects[in.instance];
    let delta = morph_delta(morph_row);
    let deform = skin_deform(influences);
    let local = deform * vec4<f32>(in.position + delta.position, 1.0);
    let world = object.model * local;
    var out: VertexOut;
    out.clip_position = view_model_clip(object, frame.view_proj * world);
    out.world_position = world.xyz;
    out.world_normal =
        (object.normal_matrix * (deform * vec4<f32>(in.normal + delta.normal, 0.0))).xyz;
    out.uv = in.uv;
    let tangent = object.model * (deform * vec4<f32>(in.tangent.xyz, 0.0));
    out.world_tangent = vec4<f32>(tangent.xyz, in.tangent.w * object_handedness(object));
    out.uv1 = in.uv1;
    out.meshlet = MESHLET_NONE;
    out.fade = object_fade(object);
    out.appearance = object_appearance(object);
    out.coverage = object_coverage(object);
    return out;
}

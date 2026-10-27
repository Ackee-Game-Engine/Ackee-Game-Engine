// Depth and motion pre-pass (screen_space.rs): opaque geometry's depth, for ambient occlusion
// and temporal anti-aliasing, and each pixel's motion since the last frame in normalized device
// coordinates (current minus previous, without the jitter). Previous positions come from last
// frame's model matrices and joint palettes. Depth is also written to a color target
// (common/depth.wgsl), because WebGL2 can't read depth textures texel by texel.
//
// A third target carries the shading normal (octahedral) and the roughness, which is what the
// ray-traced reflections sample their lobe around. It costs a normal-map and a
// metallic-roughness sample in what used to be a depth-only pass, so the material is bound for
// every draw here rather than for the masked ones alone.
//
// Built with `RR_GUIDES` it writes three targets more, for DLSS Ray Reconstruction
// (ray_reconstruction.rs): the diffuse albedo, the Fresnel reflectance at normal incidence and
// the depth again, so the guide pass can tell the pixels these draws won from the ones a later
// pass drew over. Only the permutation of the pipelines a frame with Ray Reconstruction uses is
// built that way; every other frame draws with the four targets it always had.
//
// Built with `OBJECT_IDS` (Phase 81c) it is also the object id pass an offline capture asks
// for: the same vertex stages, and a fragment stage writing the object's index + 1 into one
// R32Uint target over the pre-pass's depth, so a pixel holds the object the pre-pass kept
// there and 0 where none was drawn. Only an offline capture builds it.

#define SKINNING
#define SKIN_PREVIOUS
#include "common/object.wgsl"
#include "common/material.wgsl"
#include "common/depth.wgsl"
#include "common/octahedral.wgsl"

struct MotionView {
    // This frame's view-projection with the TAA jitter (what the forward pass draws with).
    view_proj: mat4x4<f32>,
    // This frame's and last frame's view-projection without jitter.
    current: mat4x4<f32>,
    previous: mat4x4<f32>,
    // The frame's wind, as the frame uniform carries it (MotionView in screen_space.rs).
    wind: vec4<f32>,
    // x: this frame's wind time in seconds, y: last frame's. A swaying surface stands still in
    // both matrices, so the difference these two make is the whole of its motion vector.
    // z: the appearance override's dither phase, as the forward pass has it (`frame.debug.y`).
    wind_time: vec4<f32>,
};

@group(0) @binding(0) var<uniform> view: MotionView;

#ifdef OBJECT_IDS
// The object the vertex stage is drawing, for the id it hands the fragment stage.
var<private> object_index: u32;
#endif

#ifdef TIER_FULL
@group(2) @binding(1) var<storage, read> previous_models: array<mat4x4<f32>>;

fn previous_model(instance: u32) -> mat4x4<f32> {
    return previous_models[instance];
}
#else
// One chunk, like `objects` (OBJECT_CHUNK in gpu_scene.rs).
struct PreviousModels {
    models: array<mat4x4<f32>, 128>,
};

@group(2) @binding(1) var<uniform> previous_models: PreviousModels;

fn previous_model(instance: u32) -> mat4x4<f32> {
    return previous_models.models[instance];
}
#endif

struct MotionOut {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) current: vec4<f32>,
    @location(1) previous: vec4<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) uv1: vec2<f32>,
    @location(4) normal: vec3<f32>,
    @location(5) tangent: vec4<f32>,
    // How much of this draw's dither survives (common/object.wgsl). The pre-pass has to
    // discard exactly what the forward pass will, or a model crossing between two levels of
    // detail writes the fine level's depth over the whole silhouette and the coarse level
    // loses the depth test everywhere -- which is a crossover with only one level in it.
    @location(6) @interpolate(flat) fade: f32,
    // The appearance override (common/appearance.wgsl), as the forward pass gets it: the
    // pre-pass keeps exactly the cells the forward pass will, and the tint goes into Ray
    // Reconstruction's albedo guide.
    @location(7) @interpolate(flat) appearance: vec4<f32>,
    @location(8) @interpolate(flat) coverage: vec2<f32>,
#ifdef MATERIAL_GRAPH
    // Where the point is, for a graph material's mask and normal (Phase 74).
    @location(9) world_position: vec3<f32>,
#endif
#ifdef OBJECT_IDS
    // The object's index + 1 (Phase 81c). Its own location, clear of a graph's world position.
    @location(10) @interpolate(flat) object_id: u32,
#endif
};

fn motion_out(
    object: Object,
    world: vec4<f32>,
    previous_world: vec4<f32>,
    uv: vec2<f32>,
    uv1: vec2<f32>,
    normal: vec3<f32>,
    tangent: vec4<f32>,
    fade: f32,
) -> MotionOut {
    var out: MotionOut;
    // A view model's depth is squeezed exactly as the forward pass squeezes it, so the two
    // agree on which surface won. `current` keeps the true depth, which is what the depth
    // target gets (motion_targets).
    out.clip_position = view_model_clip(object, view.view_proj * world);
    out.current = view.current * world;
    out.previous = view.previous * previous_world;
    out.uv = uv;
    out.uv1 = uv1;
    out.normal = normal;
    out.tangent = tangent;
    out.fade = fade;
#ifdef MATERIAL_GRAPH
    out.world_position = world.xyz;
#endif
    out.appearance = object_appearance(object);
    // The frame's dither phase rides in the offset: the view uniform is the vertex stage's.
    out.coverage = object_coverage(object) + vec2<f32>(0.0, view.wind_time.z);
#ifdef OBJECT_IDS
    out.object_id = object_index + 1u;
#endif
    return out;
}

// The forward pass's test (`lod_keeps` in common/forward_shading.wgsl), on the same 4x4
// ordered dither and the same phase.
fn motion_lod_keeps(in: MotionOut) -> bool {
    if in.fade >= 1.0 && in.coverage.x <= 0.0 {
        return true;
    }
    return coverage_keeps(
        ordered_dither(in.clip_position.xy),
        in.fade,
        in.coverage,
        0.0,
    );
}

@vertex
fn vs_motion(
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(5) tangent: vec4<f32>,
    @location(6) uv1: vec2<f32>,
    @builtin(instance_index) instance: u32,
) -> MotionOut {
    let object = objects[instance];
#ifdef OBJECT_IDS
    object_index = instance;
#endif
    let local = vec4<f32>(position, 1.0);
    // The unskinned path is the one that sways (common/object.wgsl), and it sways twice: this
    // frame's time for where the vertex is and last frame's for where it was.
    let placed = object.model * local;
    let placed_before = previous_model(instance) * local;
    return motion_out(
        object,
        vec4<f32>(
            wind_sway(object, placed.xyz, view.wind, view.wind_time.x),
            placed.w,
        ),
        vec4<f32>(
            wind_sway(object, placed_before.xyz, view.wind, view.wind_time.y),
            placed_before.w,
        ),
        uv,
        uv1,
        (object.normal_matrix * vec4<f32>(normal, 0.0)).xyz,
        vec4<f32>((object.model * vec4<f32>(tangent.xyz, 0.0)).xyz, tangent.w),
        object_fade(object),
    );
}

@vertex
fn vs_motion_skinned(
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(5) tangent: vec4<f32>,
    @location(6) uv1: vec2<f32>,
    influences: SkinInfluences,
    @builtin(instance_index) instance: u32,
) -> MotionOut {
    let object = objects[instance];
#ifdef OBJECT_IDS
    object_index = instance;
#endif
    let local = vec4<f32>(position, 1.0);
    let deform = skin_deform(influences);
    let previous_deform = previous_skin_deform(influences);
    let posed = object.model * deform;
    return motion_out(
        object,
        posed * local,
        previous_model(instance) * previous_deform * local,
        uv,
        uv1,
        (posed * vec4<f32>(normal, 0.0)).xyz,
        vec4<f32>((posed * vec4<f32>(tangent.xyz, 0.0)).xyz, tangent.w),
        object_fade(object),
    );
}

// A face on the vertex path. Last frame's shapes are bound beside this frame's, because a
// talking head has motion of its own: the model matrix says where it stood and the palette says
// how it was carried, and neither of them says the mouth opened. Without this a face that is
// only morphing hands the temporal filter a zero velocity and ghosts across its own lips.
@vertex
fn vs_motion_morphed(
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(5) tangent: vec4<f32>,
    @location(6) uv1: vec2<f32>,
    @location(9) morph_row: u32,
    @builtin(instance_index) instance: u32,
) -> MotionOut {
    let object = objects[instance];
#ifdef OBJECT_IDS
    object_index = instance;
#endif
    let delta = morph_delta(morph_row);
    let previous_delta = previous_morph_delta(morph_row);
    let local = vec4<f32>(position + delta.position, 1.0);
    return motion_out(
        object,
        object.model * local,
        previous_model(instance) * vec4<f32>(position + previous_delta.position, 1.0),
        uv,
        uv1,
        (object.normal_matrix * vec4<f32>(normal + delta.normal, 0.0)).xyz,
        vec4<f32>((object.model * vec4<f32>(tangent.xyz, 0.0)).xyz, tangent.w),
        object_fade(object),
    );
}

@vertex
fn vs_motion_skinned_morphed(
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(5) tangent: vec4<f32>,
    @location(6) uv1: vec2<f32>,
    influences: SkinInfluences,
    @location(9) morph_row: u32,
    @builtin(instance_index) instance: u32,
) -> MotionOut {
    let object = objects[instance];
#ifdef OBJECT_IDS
    object_index = instance;
#endif
    let delta = morph_delta(morph_row);
    let previous_delta = previous_morph_delta(morph_row);
    let deform = skin_deform(influences);
    let previous_deform = previous_skin_deform(influences);
    let posed = object.model * deform;
    return motion_out(
        object,
        posed * vec4<f32>(position + delta.position, 1.0),
        previous_model(instance)
            * previous_deform
            * vec4<f32>(position + previous_delta.position, 1.0),
        uv,
        uv1,
        (posed * vec4<f32>(normal + delta.normal, 0.0)).xyz,
        vec4<f32>((posed * vec4<f32>(tangent.xyz, 0.0)).xyz, tangent.w),
        object_fade(object),
    );
}

// A copy the skinning pass posed (skinning.rs). Its vertices are already deformed, so this is
// the static path in every way but one: where the vertex *was*. Last frame's model matrix does
// not say — the character's own motion is in the vertices, not in the matrix — so last frame's
// copy is bound as a second vertex buffer and the position comes straight out of it.
@vertex
fn vs_motion_posed(
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(5) tangent: vec4<f32>,
    @location(6) uv1: vec2<f32>,
    @location(9) previous_position: vec3<f32>,
    @builtin(instance_index) instance: u32,
) -> MotionOut {
    let object = objects[instance];
#ifdef OBJECT_IDS
    object_index = instance;
#endif
    return motion_out(
        object,
        object.model * vec4<f32>(position, 1.0),
        previous_model(instance) * vec4<f32>(previous_position, 1.0),
        uv,
        uv1,
        (object.normal_matrix * vec4<f32>(normal, 0.0)).xyz,
        vec4<f32>((object.model * vec4<f32>(tangent.xyz, 0.0)).xyz, tangent.w),
        object_fade(object),
    );
}

struct MotionTargets {
    @location(0) velocity: vec4<f32>,
    // The depth buffer's value.
    @location(1) depth: vec4<f32>,
    // rg: the octahedral shading normal, b: the roughness.
    @location(2) normal: vec4<f32>,
    // The root of the albedo a scattering surface was shaded with, which the subsurface blur
    // multiplies back once it has finished moving the light about.
    @location(3) scatter: vec4<f32>,
#ifdef RR_GUIDES
    // rgb: the diffuse albedo, `base colour * (1 - metallic)`, linear.
    @location(4) diffuse_albedo: vec4<f32>,
    // rgb: the reflectance at normal incidence the shading uses (`material_f0`). The guide
    // pass turns it into the view-dependent specular albedo.
    @location(5) specular_f0: vec4<f32>,
    // The depth copy's value again: where it still matches the final one, these albedos are
    // the visible surface's.
    @location(6) guide_depth: vec4<f32>,
#endif
};

#ifdef MATERIAL_GRAPH
#define GRAPH_DEPTH_PASS
#include "common/material_graph_prelude.wgsl"
#include "generated/material_graph.wgsl"

// A graph material's point as the pre-pass knows it. The pass binds no frame, so the eye is
// taken to be straight along the normal: a mask or a normal that turns on the view direction
// (a Fresnel) reads it head on here.
fn motion_graph_context(in: MotionOut, front_facing: bool) -> GraphContext {
    var n = normalize(in.normal);
    if !front_facing {
        n = -n;
    }
    return gm_context(
        in.clip_position,
        in.world_position,
        n,
        in.uv,
        in.uv1,
        n,
        vec3<f32>(0.0, 0.0, 1.0),
        in.world_position + n,
        in.current.w,
        vec2<f32>(1.0),
    );
}
#endif

// The shading normal, with the material's normal map applied the way the forward shader does.
fn motion_normal(in: MotionOut, front_facing: bool) -> vec3<f32> {
    var n = normalize(in.normal);
    if !front_facing {
        n = -n;
    }
    if material.maps.x != 0u {
        let sampled = material_map(normal_texture, MAP_NORMAL, in.uv, in.uv1).xy * 2.0
            - vec2<f32>(1.0);
        let scaled = sampled * material.params.z;
        let t = normalize(in.tangent.xyz - n * dot(n, in.tangent.xyz));
        let b = cross(n, t) * in.tangent.w;
        n = normalize(t * scaled.x + b * scaled.y + n * sqrt(max(1.0 - dot(scaled, scaled), 0.0)));
    }
    return n;
}

fn motion_targets(in: MotionOut, front_facing: bool) -> MotionTargets {
    material_screen_gradients(in.uv, in.uv1);
    var out: MotionTargets;
    let motion = in.current.xy / in.current.w - in.previous.xy / in.previous.w;
    out.velocity = vec4<f32>(motion, 0.0, 1.0);
    // The depth buffer's value -- except under a view model, where the buffer holds the
    // squeezed depth that let it win and the screen-space passes are given the true one
    // instead: the unjittered clip position's depth, which the jitter never touches. Ambient
    // occlusion, contact shadows, reflections, the outline and the rain then see the gun half
    // a metre from the eye, where it is lit, rather than flattened against the near plane.
    var depth = in.clip_position.z;
    if material_is_view_model() {
        depth = clamp(in.current.z / in.current.w, 0.0, 1.0);
    }
    out.depth = pack_depth(depth);
#ifdef MATERIAL_GRAPH
    // A graph material's normal and roughness are its graph's, as the forward pass shades them.
    let graph = graph_surface(motion_graph_context(in, front_facing));
    let roughness = max(graph.roughness, 0.04);
    var shading_normal = normalize(in.normal);
    if !front_facing {
        shading_normal = -shading_normal;
    }
    if GRAPH_HAS_NORMAL {
        let t = normalize(in.tangent.xyz - shading_normal * dot(shading_normal, in.tangent.xyz));
        let b = cross(shading_normal, t) * in.tangent.w;
        shading_normal = gm_tangent_normal(graph.normal, shading_normal, t, b);
    }
    out.normal = vec4<f32>(
        octahedral_encode(shading_normal),
#else
    // The map is white where the material has none, so this is the factor either way.
    let roughness = material_roughness_factor()
        * material_map(metallic_roughness_texture, MAP_METALLIC_ROUGHNESS, in.uv, in.uv1).g;
    out.normal = vec4<f32>(
        octahedral_encode(motion_normal(in, front_facing)),
#endif
        clamp(roughness, 0.0, 1.0),
        // The alpha is the diffusion profile this surface scatters with, as index + 1: the
        // subsurface blur reads it to know which pixels share a profile. At a point, because
        // an eye's cornea scatters nothing and the rest of the eyeball does.
        material_subsurface_code_at(in.uv),
    );
    // Its alpha is the surface's opacity under an appearance override, 1 for everything else
    // (and where nothing was drawn): the outline reads it to tell a dithered surface's gaps
    // from its silhouette.
    out.scatter = vec4<f32>(material_scatter_albedo(in.uv, in.uv1), 1.0 - in.coverage.x);
#ifdef RR_GUIDES
    // The surface as the forward shader starts from it, before decals and the weather: a face
    // (skin, an eye, a tooth) is shaded as a dielectric whatever its map says.
    let base = apply_appearance(material_albedo(in.uv, in.uv1).rgb, in.appearance);
    var metallic = material.params.x
        * material_map(metallic_roughness_texture, MAP_METALLIC_ROUGHNESS, in.uv, in.uv1).b;
    if surface_kind() != SURFACE_STANDARD {
        metallic = 0.0;
    }
    out.diffuse_albedo = vec4<f32>(base * (1.0 - metallic), 1.0);
    out.specular_f0 = vec4<f32>(material_f0(base, metallic), 1.0);
    out.guide_depth = out.depth;
#endif
    return out;
}

@fragment
fn fs_motion(in: MotionOut, @builtin(front_facing) front_facing: bool) -> MotionTargets {
    if !motion_lod_keeps(in) {
        discard;
    }
    return motion_targets(in, front_facing);
}

@fragment
fn fs_motion_masked(in: MotionOut, @builtin(front_facing) front_facing: bool) -> MotionTargets {
    material_screen_gradients(in.uv, in.uv1);
#ifdef MATERIAL_GRAPH
    if graph_opacity_mask(motion_graph_context(in, front_facing)) < material.alpha.x
        || !motion_lod_keeps(in) {
#else
    if material_albedo(in.uv, in.uv1).a < material.alpha.x || !motion_lod_keeps(in) {
#endif
        discard;
    }
    return motion_targets(in, front_facing);
}

#ifdef OBJECT_IDS
// The object id pass (Phase 81c): drawn over the pre-pass's depth with an equal-or-nearer test
// and no depth write, discarding what the pre-pass discarded, so the id is the surface's the
// pre-pass kept.
@fragment
fn fs_object_id(in: MotionOut) -> @location(0) u32 {
    if !motion_lod_keeps(in) {
        discard;
    }
    return in.object_id;
}

@fragment
fn fs_object_id_masked(in: MotionOut) -> @location(0) u32 {
    material_screen_gradients(in.uv, in.uv1);
    if material_albedo(in.uv, in.uv1).a < material.alpha.x || !motion_lod_keeps(in) {
        discard;
    }
    return in.object_id;
}
#endif

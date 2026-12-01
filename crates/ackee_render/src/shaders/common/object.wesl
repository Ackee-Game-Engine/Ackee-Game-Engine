// Per-object data (bind group 2) and skinning, shared by the forward, shadow, motion and
// meshlet shaders. Vertex shaders read their object as `objects[instance_index]`.
//
// Skinning is only compiled for a shader that asks for it with `#define SKINNING` before the
// include, which also declares the palette at bind group 3; the pre-pass adds
// `#define SKIN_PREVIOUS` for last frame's palette beside it. The GPU-driven meshlet path asks
// for neither: it never draws a skinned mesh, and bind group 3 is its own tables.

import package::common::appearance;

struct Object {
    model: mat4x4<f32>,
    // Inverse-transpose of the model matrix (upper 3x3 used). Its fourth column is
    // [0, 0, 0, 1] for every affine transform and no shader reads it, so the level-of-detail
    // fade rides in its first component (gpu_scene.rs).
    normal_matrix: mat4x4<f32>,
};

// 1, or -1 for an object whose model matrix mirrors its mesh: a negative determinant, as a
// scale of (-1, 1, 1) has. A mirror turns the mesh's handedness round, so the bitangent a
// tangent's `w` stands for points the other way (a vertex stage multiplies `w` by this), and
// its triangles wind the other way on screen (the vertex path draws a mirrored object through
// pipelines whose front face is clockwise, `PipelineKey::mirrored` in renderer.rs).
fn object_handedness(object: Object) -> f32 {
    let m = object.model;
    let mirrored = determinant(mat3x3<f32>(m[0].xyz, m[1].xyz, m[2].xyz)) < 0.0;
    return select(1.0, -1.0, mirrored);
}

// How much of an object's dither survives: 1 draws it whole.
fn object_fade(object: Object) -> f32 {
    return object.normal_matrix[3].x;
}

// How far this object's material leans in the wind, in meters per meter of height, at the
// reference wind speed. Zero for everything that does not sway, which is almost everything
// (ObjectUniform::faded in gpu_scene.rs).
fn object_sway(object: Object) -> f32 {
    return object.normal_matrix[3].y;
}

// The share of the depth range a first-person view model is squeezed into, nearest the
// camera (VIEW_MODEL_DEPTH in renderer.rs).
const VIEW_MODEL_DEPTH: f32 = 0.1;

// Whether this object is a first-person view model: the column's third component is -1 or
// below for one, 0 or above for everything else (ObjectUniform::drawn in gpu_scene.rs).
fn object_is_view_model(object: Object) -> bool {
    return object.normal_matrix[3].z < -0.5;
}

// The appearance override (common/appearance.wgsl) as the object carries it, zero for none:
// rgb one minus the tint, w how much of the base colour the tint colour replaces.
fn object_appearance(object: Object) -> vec4<f32> {
    return vec4<f32>(
        object.normal_matrix[0].w,
        object.normal_matrix[1].w,
        object.normal_matrix[2].w,
        object.normal_matrix[3].w,
    );
}

// The same override's coverage, zero for none: x one minus the opacity, y the dither's
// offset (0 to 15). The column's third component holds `(1 - opacity) + 2 * offset`, negated
// and less one for a view model.
fn object_coverage(object: Object) -> vec2<f32> {
    let z = object.normal_matrix[3].z;
    let v = select(z, -z - 1.0, z < -0.5);
    let dither = floor(v * 0.5);
    return vec2<f32>(v - 2.0 * dither, dither);
}

// Where a vertex lands in clip space, with a view model's depth squeezed into the first
// VIEW_MODEL_DEPTH of the range. Scaling z and not w leaves the position on the screen alone
// and keeps the depth monotonic, so the gun still depth-tests against itself; and since the
// world is never nearer than the near plane (depth 0), everything it draws is behind the gun.
// Every other object comes back exactly as it went in.
fn view_model_clip(object: Object, clip: vec4<f32>) -> vec4<f32> {
    if object_is_view_model(object) {
        return vec4<f32>(clip.xy, clip.z * VIEW_MODEL_DEPTH, clip.w);
    }
    return clip;
}

// The wind speed a sway amplitude is quoted at, and how far past it the wind can push
// (WIND_REFERENCE_SPEED and WIND_MAX_SCALE in renderer.rs).
const WIND_REFERENCE_SPEED: f32 = 10.0;
const WIND_MAX_SCALE: f32 = 2.0;
// How many times a second a banner waves. Slower than grass: cloth hung on a pole is heavier
// than a blade of grass and turns over more slowly.
const SWAY_HZ: f32 = 0.6;

// Where a vertex of a swaying material really lands, in world space: everything above the
// object's own origin leans along the wind, further the higher it is, and each object's phase
// comes from where it stands so that two banners on one wall don't wave in lockstep.
//
// The height is measured in world space (the vertex's height above the object's origin), so a
// banner scaled to twice the size leans twice as far, which is what scaling a banner means.
//
// `wind` is the frame's: xy the direction, z the speed, w the gust. `seconds` is the time to
// sway at -- this frame's in the forward and shadow passes, and last frame's for the previous
// position the pre-pass subtracts, so that the waving shows up as motion and the frame doesn't.
fn wind_sway(object: Object, world: vec3<f32>, wind: vec4<f32>, seconds: f32) -> vec3<f32> {
    let amplitude = object_sway(object);
    if amplitude <= 0.0 {
        return world;
    }
    let scale = clamp(wind.z / WIND_REFERENCE_SPEED, 0.0, WIND_MAX_SCALE) * (1.0 + wind.w);
    let origin = object.model[3];
    let height = max(world.y - origin.y, 0.0);
    let phase = dot(origin.xz, vec2<f32>(0.37, 0.23));
    let bend = sin(seconds * SWAY_HZ * 6.2831855 + phase) * amplitude * scale * height;
    return world + vec3<f32>(wind.x, 0.0, wind.y) * bend;
}


// Every object of the frame.
@if(TIER_FULL)
@group(2) @binding(0) var<storage, read> objects: array<Object>;
// One chunk of objects, bound at its dynamic offset (OBJECT_CHUNK in gpu_scene.rs).
@if(!TIER_FULL)
@group(2) @binding(0) var<uniform> objects: array<Object, 128>;

// Skinned meshes only: model-space joint matrices, one block per character bound at a dynamic
// offset. The Full tier reads the block out of a storage buffer as a runtime-sized array, as
// long as the frame's longest skeleton (PaletteLayout in renderer.rs), so a face rig of a few
// hundred bones or a film rig of thousands is drawn whole. A WebGL2-class device has no storage
// buffer to read and promises only sixteen kilobytes of uniform block, which is
// MAX_JOINTS_DOWNLEVEL matrices: a character above that is split into skin sections at cook,
// each drawn with a block of its own.
@if(SKINNING && TIER_FULL)
struct Skin {
    joints: array<mat4x4<f32>>,
};

@if(SKINNING && TIER_FULL)
@group(3) @binding(0) var<storage, read> skin: Skin;
@if(SKINNING && TIER_FULL && SKIN_PREVIOUS)
@group(3) @binding(1) var<storage, read> previous_skin: Skin;
@if(SKINNING && !TIER_FULL)
struct Skin {
    joints: array<mat4x4<f32>, 192>,
};

@if(SKINNING && !TIER_FULL)
@group(3) @binding(0) var<uniform> skin: Skin;
@if(SKINNING && !TIER_FULL && SKIN_PREVIOUS)
@group(3) @binding(1) var<uniform> previous_skin: Skin;

// What a skinned vertex is bound to (SkinVertex in renderer.rs): two sets of four joints and
// their weights everywhere, and on the Full tier a third set, for a vertex bound to up to twelve
// joints as Unreal allows by default. A WebGL2-class device promises sixteen vertex attributes
// and the skinned vertex already uses most of them, so it reads the first two sets only, and a
// mesh with a third set is drawn there from a copy folded into its eight strongest.
@if(SKINNING)
struct SkinInfluences {
    @location(3) joints: vec4<u32>,
    @location(4) weights: vec4<f32>,
    @location(7) joints1: vec4<u32>,
    @location(8) weights1: vec4<f32>,
    @if(TIER_FULL)
    @location(10) joints2: vec4<u32>,
    @if(TIER_FULL)
    @location(11) weights2: vec4<f32>,
};

// The blended joint matrix for a vertex. A character's shoulder or jaw is bound to more than
// four bones, so a vertex carries two sets of four and both are summed here; the weights add up
// to one across the pair, and a mesh with four influences has zeros in the second set, which
// leaves it exactly the sum it was. The third set is added only where a vertex has one, so an
// eight-influence vertex is exactly the sum it was before there was a third set to add.
@if(SKINNING)
fn skin_deform(influences: SkinInfluences) -> mat4x4<f32> {
    let joints = influences.joints;
    let weights = influences.weights;
    let joints1 = influences.joints1;
    let weights1 = influences.weights1;
    let eight = skin.joints[joints.x] * weights.x + skin.joints[joints.y] * weights.y
        + skin.joints[joints.z] * weights.z + skin.joints[joints.w] * weights.w
        + skin.joints[joints1.x] * weights1.x + skin.joints[joints1.y] * weights1.y
        + skin.joints[joints1.z] * weights1.z + skin.joints[joints1.w] * weights1.w;
    @if(TIER_FULL)
    let joints2 = influences.joints2;
    @if(TIER_FULL)
    let weights2 = influences.weights2;
    @if(TIER_FULL)
    if any(weights2 != vec4<f32>(0.0)) {
        return eight + skin.joints[joints2.x] * weights2.x + skin.joints[joints2.y] * weights2.y
            + skin.joints[joints2.z] * weights2.z + skin.joints[joints2.w] * weights2.w;
    }
    return eight;
}

// The same blend through last frame's palette, which is where a character's own motion comes
// from: the model matrix only says where it stood.
@if(SKINNING && SKIN_PREVIOUS)
fn previous_skin_deform(influences: SkinInfluences) -> mat4x4<f32> {
    let joints = influences.joints;
    let weights = influences.weights;
    let joints1 = influences.joints1;
    let weights1 = influences.weights1;
    let eight = previous_skin.joints[joints.x] * weights.x
        + previous_skin.joints[joints.y] * weights.y
        + previous_skin.joints[joints.z] * weights.z
        + previous_skin.joints[joints.w] * weights.w
        + previous_skin.joints[joints1.x] * weights1.x
        + previous_skin.joints[joints1.y] * weights1.y
        + previous_skin.joints[joints1.z] * weights1.z
        + previous_skin.joints[joints1.w] * weights1.w;
    @if(TIER_FULL)
    let joints2 = influences.joints2;
    @if(TIER_FULL)
    let weights2 = influences.weights2;
    @if(TIER_FULL)
    if any(weights2 != vec4<f32>(0.0)) {
        return eight + previous_skin.joints[joints2.x] * weights2.x
            + previous_skin.joints[joints2.y] * weights2.y
            + previous_skin.joints[joints2.z] * weights2.z
            + previous_skin.joints[joints2.w] * weights2.w;
    }
    return eight;
}

// Blendshapes for a shader that has to apply them itself (morphs.rs). The Full tier poses a
// morphing mesh in a compute pass and hands this shader an ordinary mesh; a WebGL2-class
// device has no compute pass, and the Full tier lands here too whenever GPU skinning is off or
// the arena had no room for a copy.
//
// The deltas are a texture: a column per vertex some shape moves, a slot per shape, two texels
// a pair -- position then normal. The vertex carries the start of its own column, so the only
// arithmetic here is `row + slot * 2`, and the width comes back from the texture rather than
// from a per-mesh constant nobody would have anywhere to put.
//
// Eight shapes reach a draw; which eight is decided on the CPU each frame, largest absolute
// weight first. A pair at zero is skipped, so a face at rest costs eight comparisons.
@if(SKINNING)
struct MorphPairs {
    // Two (slot, weight) pairs to a vector.
    pairs: array<vec4<f32>, 4>,
};

@if(SKINNING && SKIN_PREVIOUS)
@group(3) @binding(2) var<uniform> morph_pairs: MorphPairs;
@if(SKINNING && SKIN_PREVIOUS)
@group(3) @binding(3) var<uniform> previous_morph_pairs: MorphPairs;
@if(SKINNING && SKIN_PREVIOUS)
@group(3) @binding(4) var morph_deltas: texture_2d<f32>;
@if(SKINNING && !SKIN_PREVIOUS)
@group(3) @binding(1) var<uniform> morph_pairs: MorphPairs;
@if(SKINNING && !SKIN_PREVIOUS)
@group(3) @binding(2) var morph_deltas: texture_2d<f32>;

// A vertex no shape moves (NO_MORPH_ROW in morphs.rs).
@if(SKINNING)
const MORPH_NO_ROW: u32 = 0xffffffffu;

@if(SKINNING)
struct MorphDelta {
    position: vec3<f32>,
    normal: vec3<f32>,
};

@if(SKINNING)
fn morph_texel(index: u32, width: u32) -> vec3<f32> {
    return textureLoad(morph_deltas, vec2<u32>(index % width, index / width), 0).xyz;
}

// The pairs arrive one vector at a time rather than as the block itself: a uniform struct
// copied into a function is more than the GL backend has to be asked for when four vectors say
// the same thing.
@if(SKINNING)
fn morph_delta_of(
    row: u32,
    p0: vec4<f32>,
    p1: vec4<f32>,
    p2: vec4<f32>,
    p3: vec4<f32>,
) -> MorphDelta {
    var out: MorphDelta;
    out.position = vec3<f32>(0.0);
    out.normal = vec3<f32>(0.0);
    if row == MORPH_NO_ROW {
        return out;
    }
    let width = textureDimensions(morph_deltas).x;
    var pairs = array<vec4<f32>, 4>(p0, p1, p2, p3);
    for (var i = 0u; i < 4u; i = i + 1u) {
        let pair = pairs[i];
        if pair.y != 0.0 {
            let at = row + u32(pair.x) * 2u;
            out.position = out.position + morph_texel(at, width) * pair.y;
            out.normal = out.normal + morph_texel(at + 1u, width) * pair.y;
        }
        if pair.w != 0.0 {
            let at = row + u32(pair.z) * 2u;
            out.position = out.position + morph_texel(at, width) * pair.w;
            out.normal = out.normal + morph_texel(at + 1u, width) * pair.w;
        }
    }
    return out;
}

@if(SKINNING)
fn morph_delta(row: u32) -> MorphDelta {
    return morph_delta_of(
        row,
        morph_pairs.pairs[0],
        morph_pairs.pairs[1],
        morph_pairs.pairs[2],
        morph_pairs.pairs[3],
    );
}

// Last frame's eight shapes, which is where a talking face's own motion vectors come from: the
// model matrix and the palette both say the head stood still.
@if(SKINNING && SKIN_PREVIOUS)
fn previous_morph_delta(row: u32) -> MorphDelta {
    return morph_delta_of(
        row,
        previous_morph_pairs.pairs[0],
        previous_morph_pairs.pairs[1],
        previous_morph_pairs.pairs[2],
        previous_morph_pairs.pairs[3],
    );
}

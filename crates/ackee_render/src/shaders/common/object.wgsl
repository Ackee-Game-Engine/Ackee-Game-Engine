// Per-object data (bind group 2) and skinning, shared by the forward, shadow, motion and
// meshlet shaders. Vertex shaders read their object as `objects[instance_index]`.
//
// Skinning is only compiled for a shader that asks for it with `#define SKINNING` before the
// include, which also declares the palette at bind group 3; the pre-pass adds
// `#define SKIN_PREVIOUS` for last frame's palette beside it. The GPU-driven meshlet path asks
// for neither: it never draws a skinned mesh, and bind group 3 is its own tables.

struct Object {
    model: mat4x4<f32>,
    // Inverse-transpose of the model matrix (upper 3x3 used). Its fourth column is
    // [0, 0, 0, 1] for every affine transform and no shader reads it, so the level-of-detail
    // fade rides in its first component (gpu_scene.rs).
    normal_matrix: mat4x4<f32>,
};

// How much of an object's dither survives: 1 draws it whole.
fn object_fade(object: Object) -> f32 {
    return object.normal_matrix[3].x;
}


#ifdef TIER_FULL
// Every object of the frame.
@group(2) @binding(0) var<storage, read> objects: array<Object>;
#else
// One chunk of objects, bound at its dynamic offset (OBJECT_CHUNK in gpu_scene.rs).
@group(2) @binding(0) var<uniform> objects: array<Object, 128>;
#endif

#ifdef SKINNING
// Skinned meshes only: model-space joint matrices, one block per character bound at a dynamic
// offset. A face rig is a few hundred bones, so the block holds MAX_JOINTS of them
// (components.rs) and the Full tier reads it out of a storage buffer. A WebGL2-class device has
// no storage buffer to read and promises only sixteen kilobytes of uniform block, which is
// MAX_JOINTS_DOWNLEVEL matrices: a character above that is drawn by its first 192 joints
// rather than refused.
#ifdef TIER_FULL
struct Skin {
    joints: array<mat4x4<f32>, 256>,
};

@group(3) @binding(0) var<storage, read> skin: Skin;
#ifdef SKIN_PREVIOUS
@group(3) @binding(1) var<storage, read> previous_skin: Skin;
#endif
#else
struct Skin {
    joints: array<mat4x4<f32>, 192>,
};

@group(3) @binding(0) var<uniform> skin: Skin;
#ifdef SKIN_PREVIOUS
@group(3) @binding(1) var<uniform> previous_skin: Skin;
#endif
#endif

// The blended joint matrix for a vertex. A character's shoulder or jaw is bound to more than
// four bones, so a vertex carries two sets of four and both are summed here; the weights add up
// to one across the pair, and a mesh with four influences has zeros in the second set, which
// leaves it exactly the sum it was.
fn skin_deform(
    joints: vec4<u32>,
    weights: vec4<f32>,
    joints1: vec4<u32>,
    weights1: vec4<f32>,
) -> mat4x4<f32> {
    return skin.joints[joints.x] * weights.x + skin.joints[joints.y] * weights.y
        + skin.joints[joints.z] * weights.z + skin.joints[joints.w] * weights.w
        + skin.joints[joints1.x] * weights1.x + skin.joints[joints1.y] * weights1.y
        + skin.joints[joints1.z] * weights1.z + skin.joints[joints1.w] * weights1.w;
}

#ifdef SKIN_PREVIOUS
// The same blend through last frame's palette, which is where a character's own motion comes
// from: the model matrix only says where it stood.
fn previous_skin_deform(
    joints: vec4<u32>,
    weights: vec4<f32>,
    joints1: vec4<u32>,
    weights1: vec4<f32>,
) -> mat4x4<f32> {
    return previous_skin.joints[joints.x] * weights.x
        + previous_skin.joints[joints.y] * weights.y
        + previous_skin.joints[joints.z] * weights.z
        + previous_skin.joints[joints.w] * weights.w
        + previous_skin.joints[joints1.x] * weights1.x
        + previous_skin.joints[joints1.y] * weights1.y
        + previous_skin.joints[joints1.z] * weights1.z
        + previous_skin.joints[joints1.w] * weights1.w;
}
#endif
#endif

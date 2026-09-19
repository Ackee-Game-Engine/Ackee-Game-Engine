// Per-object data (bind group 2) and skinning, shared by the forward, shadow, motion and
// meshlet shaders. Vertex shaders read their object as `objects[instance_index]`.
//
// Skinning is only compiled for a shader that asks for it with `#define SKINNING` before the
// include, and such a shader declares the `skin` uniform itself at bind group 3. The GPU-driven
// meshlet path does not: it never draws a skinned mesh, and bind group 3 is its own tables.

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
// Skinned meshes only: model-space joint matrices.
struct Skin {
    joints: array<mat4x4<f32>, 64>,
};

// The blended joint matrix for a vertex.
fn skin_deform(joints: vec4<u32>, weights: vec4<f32>) -> mat4x4<f32> {
    return skin.joints[joints.x] * weights.x + skin.joints[joints.y] * weights.y
        + skin.joints[joints.z] * weights.z + skin.joints[joints.w] * weights.w;
}
#endif

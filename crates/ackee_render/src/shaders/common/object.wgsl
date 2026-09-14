// Per-object data (bind group 2) and skinning, shared by the forward and shadow shaders. The
// including shader declares the `skin` uniform at bind group 3. Vertex shaders read their
// object as `objects[instance_index]`.

struct Object {
    model: mat4x4<f32>,
    // Inverse-transpose of the model matrix (upper 3x3 used).
    normal_matrix: mat4x4<f32>,
};

#ifdef TIER_FULL
// Every object of the frame.
@group(2) @binding(0) var<storage, read> objects: array<Object>;
#else
// One chunk of objects, bound at its dynamic offset (OBJECT_CHUNK in gpu_scene.rs).
@group(2) @binding(0) var<uniform> objects: array<Object, 128>;
#endif

// Skinned meshes only: model-space joint matrices.
struct Skin {
    joints: array<mat4x4<f32>, 64>,
};

// The blended joint matrix for a vertex.
fn skin_deform(joints: vec4<u32>, weights: vec4<f32>) -> mat4x4<f32> {
    return skin.joints[joints.x] * weights.x + skin.joints[joints.y] * weights.y
        + skin.joints[joints.z] * weights.z + skin.joints[joints.w] * weights.w;
}

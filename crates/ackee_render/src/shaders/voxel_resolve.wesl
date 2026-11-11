// voxel_resolve: unpacks the clipmap's atomic buffer into the albedo and normal textures the
// injection and tracing passes read. The cascades stack along Z, so one texture serves all of
// them. The emissive light a surface carries stays packed in the buffer: the injection pass is
// the only thing that reads it, and it adds it to the radiance it writes.

import package::common::voxel::{
    VOXEL_ALBEDO, VOXEL_CASCADES, VOXEL_NORMAL, VOXEL_RESOLUTION, unpack_voxel_albedo,
    unpack_voxel_normal, voxel_channel, voxel_index
};

@group(0) @binding(0) var<storage, read> voxels: array<u32>;
@group(0) @binding(1) var albedo_texture: texture_storage_3d<rgba8unorm, write>;
@group(0) @binding(2) var normal_texture: texture_storage_3d<rgba8snorm, write>;

@compute @workgroup_size(4, 4, 4)
fn cs_resolve(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= VOXEL_RESOLUTION || id.y >= VOXEL_RESOLUTION
        || id.z >= VOXEL_RESOLUTION * VOXEL_CASCADES {
        return;
    }
    let cascade = id.z / VOXEL_RESOLUTION;
    let voxel = voxel_index(cascade, vec3<u32>(id.x, id.y, id.z % VOXEL_RESOLUTION));
    let texel = vec3<i32>(id);
    // The albedo's fourth channel is the voxel's opacity: 1 where a surface wrote it, 0 where
    // none did.
    let albedo = unpack_voxel_albedo(voxels[voxel_channel(VOXEL_ALBEDO, voxel)]);
    let normal = unpack_voxel_normal(voxels[voxel_channel(VOXEL_NORMAL, voxel)]);
    textureStore(albedo_texture, texel, albedo);
    textureStore(normal_texture, texel, vec4<f32>(normal, 0.0));
}

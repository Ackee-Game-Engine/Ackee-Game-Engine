// voxel_clear: empties the clipmap's atomic buffer before a frame voxelizes into it.

#include "common/voxel.wgsl"

@group(0) @binding(0) var<storage, read_write> voxels: array<atomic<u32>>;

@compute @workgroup_size(64)
fn cs_clear(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= VOXELS_PER_CASCADE * VOXEL_CASCADES * 3u {
        return;
    }
    atomicStore(&voxels[id.x], 0u);
}

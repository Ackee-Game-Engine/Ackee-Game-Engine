// voxel_terrain: puts a terrain tile's ground into one cascade of the clipmap, a thread per
// voxel column.
//
// Terrain never reaches the mesh voxelizer: it has no vertex buffer, only height samples the
// vertex shader displaces a shared grid with. A height field also has exactly one surface per
// column, so a column is a thread and there is nothing to rasterize.
//
// Writes use the same `atomicMax` packing as voxel_scene.wgsl, into the same buffer, so ground
// and meshes settle a shared voxel the same way and in any order.

import package::common::voxel::{
    VOXEL_ALBEDO, VOXEL_NORMAL, VOXEL_RESOLUTION, VoxelFrame, pack_voxel_albedo, pack_voxel_normal,
    voxel_channel, voxel_index
};
import package::common::terrain::{
    TERRAIN_SAMPLES, terrain, terrain_height, terrain_hole, terrain_normal, terrain_sampler,
    terrain_splat
};

struct VoxelTerrain {
    // xy: the first column of the cascade this dispatch covers, zw: how many columns
    columns: vec4<u32>,
    // x: the cascade to write into, y: the tile's texture slot
    into: vec4<u32>,
    // xy: the (-X, -Z) corner of this tile in world space
    tile: vec4<f32>,
};

@group(2) @binding(0) var<uniform> frame: VoxelFrame;
@group(2) @binding(1) var<uniform> ground: VoxelTerrain;
@group(2) @binding(2) var<storage, read_write> voxels: array<atomic<u32>>;

// The splat-weighted albedo of the terrain's layers. Layer textures are left out on purpose:
// they tile at a metre or two, a voxel is a quarter of one, and bounced light wants the
// average anyway.
fn terrain_voxel_albedo(slot: u32, cell: vec2<f32>) -> vec3<f32> {
    let uv = cell / f32(TERRAIN_SAMPLES - 1);
    let first = textureSampleLevel(terrain_splat, terrain_sampler, uv, i32(slot) * 2, 0.0);
    let second = textureSampleLevel(terrain_splat, terrain_sampler, uv, i32(slot) * 2 + 1, 0.0);
    let weights = array<f32, 8>(
        first.r, first.g, first.b, first.a,
        second.r, second.g, second.b, second.a,
    );
    var albedo = vec3<f32>(0.0);
    var total = 0.0;
    for (var layer = 0u; layer < u32(terrain.params.w); layer++) {
        albedo += terrain.layers[layer].look.rgb * weights[layer];
        total += weights[layer];
    }
    return albedo / max(total, 1e-4);
}

@compute @workgroup_size(8, 8)
fn cs_terrain(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= ground.columns.z || id.y >= ground.columns.w {
        return;
    }
    let cascade = ground.into.x;
    let slot = ground.into.y;
    let placement = frame.cascades[cascade];
    // The middle of this column, in world space.
    let column = ground.columns.xy + id.xy;
    let xz = placement.xz + (vec2<f32>(column) + vec2<f32>(0.5)) * placement.w;
    let cell = (xz - ground.tile.xy) / terrain.params.y;
    if any(cell < vec2<f32>(0.0)) || any(cell > vec2<f32>(f32(TERRAIN_SAMPLES - 1))) {
        return;
    }
    if terrain_hole(slot, cell) {
        return;
    }
    let height = terrain.origin.z + terrain_height(slot, cell);
    let y = (height - placement.y) / placement.w;
    if y < 0.0 || y >= f32(VOXEL_RESOLUTION) {
        return;
    }
    let coord = vec3<u32>(column.x, u32(y), column.y);
    let voxel = voxel_index(cascade, coord);
    atomicMax(
        &voxels[voxel_channel(VOXEL_ALBEDO, voxel)],
        pack_voxel_albedo(terrain_voxel_albedo(slot, cell)),
    );
    atomicMax(
        &voxels[voxel_channel(VOXEL_NORMAL, voxel)],
        pack_voxel_normal(terrain_normal(slot, cell)),
    );
}

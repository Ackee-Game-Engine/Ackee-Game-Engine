// Terrain into a shadow map: CDLOD geometry (common/terrain.wgsl) from the light, with holes
// cut out.

import package::common::terrain::{TerrainVertex, terrain_hole, terrain_point, terrain_seen_through};

struct Light {
    view_proj: mat4x4<f32>,
};

@group(0) @binding(0) var<uniform> light: Light;

struct ShadowOut {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) cell: vec2<f32>,
    @location(1) @interpolate(flat) slot: u32,
};

@vertex
fn vs_terrain_shadow(v: TerrainVertex) -> ShadowOut {
    let point = terrain_point(v);
    var out: ShadowOut;
    out.clip_position = light.view_proj * vec4<f32>(point.world, 1.0);
    out.cell = point.cell;
    out.slot = point.slot;
    return out;
}

@fragment
fn fs_terrain_shadow(in: ShadowOut) {
    // Ground seen through lets the light through as well, or what is under it would be black.
    if terrain_hole(in.slot, in.cell) || terrain_seen_through(in.clip_position.xy) {
        discard;
    }
}

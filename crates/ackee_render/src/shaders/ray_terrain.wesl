// A terrain tile as triangles a ray can meet (ray_scene.rs).
//
// The forward pass draws terrain from a quadtree of morphing grids whose vertices are worked
// out per frame from the camera's distance. None of that survives the pass, and a reflection
// is not looking from the camera anyway, so a tile gets one flat grid of its own in the
// geometry arena: `RAY_TERRAIN_SAMPLES` across, every fourth height sample, written once when
// the tile is streamed in or edited. A quarter of the resolution is 4,225 vertices and 8,192
// triangles a tile against 66,049 and 131,072, and a reflection of the ground at a metre's
// resolution is not something a player can tell from one at 25 centimetres.
//
// A hole in the tile becomes a degenerate triangle -- its three vertices are written at the
// same point -- rather than a gap in the index buffer, so every tile shares one index range
// and a hole costs nothing to build.

import package::common::terrain::{TERRAIN_SAMPLES, terrain_height, terrain_hole, terrain_normal};

struct TerrainRayParams {
    // xy: the tile's minimum corner in world space, z: the terrain entity's height, w: metres
    // per sample
    origin: vec4<f32>,
    // x: the tile's texture slot, y: the arena vertex the grid starts at
    tile: vec4<u32>,
};

@group(0) @binding(0) var<uniform> ray_terrain: TerrainRayParams;
@group(0) @binding(1) var<storage, read_write> vertices: array<f32>;

// ARENA_VERTEX_FLOATS in ray_scene.rs.
const FLOATS: u32 = 14u;

// Samples across a tile's ray grid, and height samples between two of them. Must match
// `RAY_TERRAIN_SAMPLES` and `RAY_TERRAIN_STRIDE` in ray_scene.rs.
const RAY_TERRAIN_SAMPLES: u32 = 65u;
const RAY_TERRAIN_STRIDE: f32 = 4.0;

@compute @workgroup_size(8, 8)
fn cs_terrain(@builtin(global_invocation_id) id: vec3<u32>) {
    let samples = RAY_TERRAIN_SAMPLES;
    if id.x >= samples || id.y >= samples {
        return;
    }
    let slot = ray_terrain.tile.x;
    // In height samples, which is what `terrain_height` and the hole map are indexed by.
    let cell = vec2<f32>(f32(id.x), f32(id.y)) * RAY_TERRAIN_STRIDE;
    let height = terrain_height(slot, cell);
    let xz = ray_terrain.origin.xy + cell * ray_terrain.origin.w;
    let normal = terrain_normal(slot, cell);
    // The one place a hole shows: its samples collapse onto the tile's corner, so every
    // triangle touching it has no area and no ray can hit it.
    var position = vec3<f32>(xz.x, ray_terrain.origin.z + height, xz.y);
    if terrain_hole(slot, cell) {
        position = vec3<f32>(ray_terrain.origin.x, ray_terrain.origin.z, ray_terrain.origin.y);
    }

    let at = (ray_terrain.tile.y + id.y * samples + id.x) * FLOATS;
    vertices[at] = position.x;
    vertices[at + 1u] = position.y;
    vertices[at + 2u] = position.z;
    vertices[at + 3u] = normal.x;
    vertices[at + 4u] = normal.y;
    vertices[at + 5u] = normal.z;
    // The UVs a hit reads are the tile's, which is what the terrain shader's layers use.
    let uv = cell / f32(TERRAIN_SAMPLES - 1);
    vertices[at + 6u] = uv.x;
    vertices[at + 7u] = uv.y;
    // A tangent along +X, with the usual bitangent sign: the ray scene has no terrain normal
    // maps to apply, and a tangent of zero would make a NaN out of the Gram-Schmidt.
    vertices[at + 8u] = 1.0;
    vertices[at + 9u] = 0.0;
    vertices[at + 10u] = 0.0;
    vertices[at + 11u] = 1.0;
    vertices[at + 12u] = uv.x;
    vertices[at + 13u] = uv.y;
}

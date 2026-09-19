// Terrain geometry (terrain.rs), shared by the terrain's forward, shadow and motion shaders:
// the terrain's bind group (group 1) and the CDLOD vertex placement.
//
// Every node of the quadtree draws the same grid of GRID × GRID quads (plus a skirt along each
// side), instanced with the node's tile, first cell, level, texture slot, skirt sides and
// morph range. Heights come from the tile's 16-bit samples with textureLoad, filtered by hand,
// so the vertex stage never samples a texture (the Downlevel tier can't).

struct Terrain {
    // xy: the (-X, -Z) corner of tile (0, 0) in world space, z: world height of sample 0,
    // w: tile size
    origin: vec4<f32>,
    // x: height scale, y: cell size, z: skirt depth per level-0 cell, w: layers
    params: vec4<f32>,
    // xyz: the camera the level of detail is chosen from
    camera: vec4<f32>,
    // x: height blend depth, y: macro variation, z: distance where triplanar mapping ends on
    // the Downlevel tier
    material: vec4<f32>,
    layers: array<TerrainLayer, 8>,
};

struct TerrainLayer {
    // rgb: linear albedo multiplier, w: roughness multiplier
    look: vec4<f32>,
    // x: texture repeats per meter, y: normal scale, z and w: the global material parameter
    // codes for this layer's albedo and roughness, as bits of a float (0: no parameter)
    tiling: vec4<f32>,
};

// The terrain's group has no binding array, so the parameters are a uniform here as they are
// for a material -- at binding 9, after the layer textures.
#define PARAMETERS_TERRAIN
#include "common/parameters.wgsl"

// The albedo and roughness multipliers of a layer, with the global parameters it names.
fn terrain_layer_albedo(layer: TerrainLayer) -> vec3<f32> {
    return layer.look.rgb * material_parameter(bitcast<u32>(layer.tiling.z)).rgb;
}

fn terrain_layer_roughness(layer: TerrainLayer) -> f32 {
    return layer.look.w * material_parameter(bitcast<u32>(layer.tiling.w)).x;
}

@group(1) @binding(0) var<uniform> terrain: Terrain;
// 257 × 257 height samples per tile slot.
@group(1) @binding(1) var terrain_heights: texture_2d_array<u32>;
// 256 × 256 cells per tile slot: nonzero for holes.
@group(1) @binding(2) var terrain_holes: texture_2d_array<u32>;
// Two 257 × 257 layer weight maps per tile slot (layers 0-3, then 4-7).
@group(1) @binding(3) var terrain_splat: texture_2d_array<f32>;
@group(1) @binding(4) var terrain_sampler: sampler;
// Per layer: sRGB albedo with height in alpha, tangent-space normal (xy), and occlusion,
// roughness and metallic.
@group(1) @binding(5) var terrain_albedo: texture_2d_array<f32>;
@group(1) @binding(6) var terrain_normals: texture_2d_array<f32>;
@group(1) @binding(7) var terrain_orm: texture_2d_array<f32>;
// Repeating, mipmapped and anisotropic.
@group(1) @binding(8) var terrain_layer_sampler: sampler;

const TERRAIN_SAMPLES: i32 = 257;

struct TerrainVertex {
    // xy: grid position (0 to GRID), z: the skirt side bit (0 for the surface)
    @location(0) grid: vec3<u32>,
    // xy: tile, zw: the node's first cell in the tile
    @location(1) node: vec4<u32>,
    // x: level, y: texture slot, z: sides with skirts
    @location(2) info: vec4<u32>,
    // Distances where vertices start and finish morphing to the next coarser grid, for the
    // node's level and the two above it
    @location(3) morph_start: vec3<f32>,
    @location(4) morph_end: vec3<f32>,
};

struct TerrainPoint {
    world: vec3<f32>,
    // Position in the tile, in cells
    cell: vec2<f32>,
    slot: u32,
};

// A height sample in meters above sample 0.
fn terrain_sample(slot: u32, column: i32, row: i32) -> f32 {
    let at = clamp(vec2<i32>(column, row), vec2<i32>(0), vec2<i32>(TERRAIN_SAMPLES - 1));
    return f32(textureLoad(terrain_heights, at, i32(slot), 0).r) / 65535.0 * terrain.params.x;
}

// The height at a position in a tile, filtered bilinearly between samples.
fn terrain_height(slot: u32, cell: vec2<f32>) -> f32 {
    let base = floor(cell);
    let f = cell - base;
    let c = vec2<i32>(base);
    let h00 = terrain_sample(slot, c.x, c.y);
    let h10 = terrain_sample(slot, c.x + 1, c.y);
    let h01 = terrain_sample(slot, c.x, c.y + 1);
    let h11 = terrain_sample(slot, c.x + 1, c.y + 1);
    return mix(mix(h00, h10, f.x), mix(h01, h11, f.x), f.y);
}

// Where a node's grid vertex lands: odd vertices slide onto their even neighbours as the
// camera moves away, until the node matches the next coarser level; skirt vertices drop below
// the surface on the sides that have skirts.
//
// A vertex that has finished morphing goes on with the next coarser level from the sample it
// landed on, measuring the distance from there. A coarser node's vertex at that sample does
// the same, so wherever nodes of two levels share an edge, both put its vertices in the same
// place, bit for bit.
fn terrain_point(v: TerrainVertex) -> TerrainPoint {
    let level = v.info.x;
    let slot = v.info.y;
    let tile_min = terrain.origin.xy + vec2<f32>(v.node.xy) * terrain.origin.w;
    // The sample the vertex stands on, and where it has moved to.
    var at = v.node.zw + v.grid.xy * (1u << level);
    var cell = vec2<f32>(at);
    for (var stage = 0u; stage < 3u && level + stage < 3u; stage++) {
        let spacing = 1u << (level + stage);
        let odd = (at / spacing) % vec2<u32>(2u);
        let xz = tile_min + vec2<f32>(at) * terrain.params.y;
        let height = terrain_sample(slot, i32(at.x), i32(at.y));
        let distance = distance(vec3<f32>(xz.x, terrain.origin.z + height, xz.y), terrain.camera.xyz);
        let morph = clamp(
            (distance - v.morph_start[stage]) / (v.morph_end[stage] - v.morph_start[stage]),
            0.0,
            1.0,
        );
        cell = vec2<f32>(at) - vec2<f32>(odd * spacing) * morph;
        if morph < 1.0 {
            break;
        }
        at -= odd * spacing;
    }
    var height = terrain_height(slot, cell);
    if (v.grid.z & v.info.z) != 0u {
        height -= terrain.params.z * f32(1u << level);
    }
    let xz = tile_min + cell * terrain.params.y;
    var point: TerrainPoint;
    point.world = vec3<f32>(xz.x, terrain.origin.z + height, xz.y);
    point.cell = cell;
    point.slot = slot;
    return point;
}

// Whether the cell under a position is a hole.
fn terrain_hole(slot: u32, cell: vec2<f32>) -> bool {
    let at = clamp(vec2<i32>(floor(cell)), vec2<i32>(0), vec2<i32>(TERRAIN_SAMPLES - 2));
    return textureLoad(terrain_holes, at, i32(slot), 0).r != 0u;
}

// The surface normal under a position, from the finest samples whatever the level drawn: the
// slope of the cell's bilinear patch.
fn terrain_normal(slot: u32, cell: vec2<f32>) -> vec3<f32> {
    let base = clamp(floor(cell), vec2<f32>(0.0), vec2<f32>(f32(TERRAIN_SAMPLES - 2)));
    let f = clamp(cell - base, vec2<f32>(0.0), vec2<f32>(1.0));
    let c = vec2<i32>(base);
    let h00 = terrain_sample(slot, c.x, c.y);
    let h10 = terrain_sample(slot, c.x + 1, c.y);
    let h01 = terrain_sample(slot, c.x, c.y + 1);
    let h11 = terrain_sample(slot, c.x + 1, c.y + 1);
    let dx = mix(h10 - h00, h11 - h01, f.y) / terrain.params.y;
    let dz = mix(h01 - h00, h11 - h10, f.x) / terrain.params.y;
    return normalize(vec3<f32>(-dx, 1.0, -dz));
}

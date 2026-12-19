// Terrain geometry (terrain.rs), shared by the terrain's forward, shadow and motion shaders:
// the terrain's bind group (group 1) and the CDLOD vertex placement.
//
// Every node of the quadtree draws the same grid of GRID × GRID quads (plus a skirt along each
// side), instanced with the node's tile, first cell, level, texture slot, skirt sides and
// morph range. Heights come from the tile's 16-bit samples with textureLoad, filtered by hand,
// so the vertex stage never samples a texture (the Downlevel tier can't).

import package::common::parameters::material_parameter;

struct Terrain {
    // xy: the (-X, -Z) corner of tile (0, 0) in world space, z: world height of sample 0,
    // w: tile size
    origin: vec4<f32>,
    // x: height scale, y: cell size, z: skirt depth per level-0 cell, w: layers
    params: vec4<f32>,
    // xyz: the camera the level of detail is chosen from, w: how strongly the ground mirrors
    // light, as a share of a smooth dielectric's
    camera: vec4<f32>,
    // x: height blend depth, y: macro variation, z: distance where triplanar mapping ends on
    // the Downlevel tier, w: how many times larger the layers' textures are laid in the distance
    // (0 to lay them as they are everywhere)
    material: vec4<f32>,
    // The surface-state window, the same four numbers the frame uniform carries (x and y its
    // (-X, -Z) corner, z metres a texel, w texels across, 0 for none). The terrain has its own
    // copy because the shadow and motion passes bind a light's or a view's uniform at group 0
    // and not the frame's, and all three have to place a vertex in the same place.
    surface: vec4<f32>,
    layers: array<TerrainLayer, 8>,
    // The ground map's window: xy the terrain's corner in the world, zw one over its size;
    // zeros for none
    ground: vec4<f32>,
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
// The surface state (surface_state.rs), for the vertex stage alone: what has been trodden into
// the snow, which is what lowers a vertex. The fragment stage reads the same texture from the
// frame group, so this binding is declared to the vertex stage only and costs the fragment
// stage's sixteen-texture budget nothing.
@group(1) @binding(10) var terrain_surface_state: texture_2d_array<f32>;

// The ground map (Renderer::set_terrain_ground_map), over the whole terrain: rgb the colour the
// layers are multiplied by, half leaving them as they are; a how much of the sky and of the far
// sun the ground sees. Read with the splat's clamped sampler.
@group(1) @binding(11) var terrain_ground: texture_2d<f32>;

const TERRAIN_SAMPLES: i32 = 257;

// MAX_SNOW_DEPTH in ackee_engine::surface, repeated here because the shadow and motion passes
// include this file without the shading that declares it.
const TERRAIN_MAX_SNOW_DEPTH: f32 = 0.5;

// How far the snow at a world position has been trodden down, in metres.
//
// Read with textureLoad and filtered by hand for the reason the heights are: a Downlevel
// vertex stage cannot sample a texture. Zero outside the window and with no surface state at
// all, which is what keeps a scene without weather at exactly the heights it always had.
fn terrain_track_depth(world_xz: vec2<f32>) -> f32 {
    let across = terrain.surface.w;
    if across <= 0.0 {
        return 0.0;
    }
    // Texel centres, so the corner texels are not half a texel out.
    let at = (world_xz - terrain.surface.xy) / terrain.surface.z - 0.5;
    if at.x < 0.0 || at.y < 0.0 || at.x > across - 1.0 || at.y > across - 1.0 {
        return 0.0;
    }
    let base = floor(at);
    let f = at - base;
    let c = vec2<i32>(base);
    let s00 = textureLoad(terrain_surface_state, c, 0, 0);
    let s10 = textureLoad(terrain_surface_state, c + vec2<i32>(1, 0), 0, 0);
    let s01 = textureLoad(terrain_surface_state, c + vec2<i32>(0, 1), 0, 0);
    let s11 = textureLoad(terrain_surface_state, c + vec2<i32>(1, 1), 0, 0);
    let s = mix(mix(s00, s10, f.x), mix(s01, s11, f.x), f.y);
    // B is how far down it has been pressed, G how much snow there was to press.
    var depth = s.b * s.g * TERRAIN_MAX_SNOW_DEPTH;
    // Phase 53f: a rut in the mud goes down too (layer 2's G), and deep snow comes up
    // (layer 3, its own finer window) -- both zero in a scene without `surfaces`.
    let d00 = textureLoad(terrain_surface_state, c, 2, 0).g;
    let d10 = textureLoad(terrain_surface_state, c + vec2<i32>(1, 0), 2, 0).g;
    let d01 = textureLoad(terrain_surface_state, c + vec2<i32>(0, 1), 2, 0).g;
    let d11 = textureLoad(terrain_surface_state, c + vec2<i32>(1, 1), 2, 0).g;
    depth += mix(mix(d00, d10, f.x), mix(d01, d11, f.x), f.y) * TERRAIN_MUD_DEPTH;
    depth -= terrain_deep_snow(world_xz, across);
    return depth;
}

// MUD_DEPTH and DEEP_PACK_MAX in ackee_engine::surface_details; DEEP_CELL_SIZE is a texel of
// the deep layer, whose window of `across` texels is centred where the surface window is.
const TERRAIN_MUD_DEPTH: f32 = 0.08;
const TERRAIN_DEEP_PACK_MAX: f32 = 2.0;
const TERRAIN_DEEP_CELL: f32 = 0.25;

// How far deep snow raises the ground at a world position, metres (Phase 53f).
fn terrain_deep_snow(world_xz: vec2<f32>, across: f32) -> f32 {
    let centre = terrain.surface.xy + vec2<f32>(terrain.surface.z * across * 0.5);
    let corner = centre - vec2<f32>(TERRAIN_DEEP_CELL * across * 0.5);
    let at = (world_xz - corner) / TERRAIN_DEEP_CELL - 0.5;
    if at.x < 0.0 || at.y < 0.0 || at.x > across - 1.0 || at.y > across - 1.0 {
        return 0.0;
    }
    let base = floor(at);
    let f = at - base;
    let c = vec2<i32>(base);
    let s00 = textureLoad(terrain_surface_state, c, 3, 0).r;
    let s10 = textureLoad(terrain_surface_state, c + vec2<i32>(1, 0), 3, 0).r;
    let s01 = textureLoad(terrain_surface_state, c + vec2<i32>(0, 1), 3, 0).r;
    let s11 = textureLoad(terrain_surface_state, c + vec2<i32>(1, 1), 3, 0).r;
    return mix(mix(s00, s10, f.x), mix(s01, s11, f.x), f.y) * TERRAIN_DEEP_PACK_MAX;
}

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
    // A footprint is a hole in the snow, so the ground goes down by what was pressed into it.
    // The same function of world position at every level of detail, so two nodes that share an
    // edge still put its vertices in the same place; and the same in the forward, shadow and
    // motion passes, which is why it is here rather than in the forward shader.
    height -= terrain_track_depth(xz);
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

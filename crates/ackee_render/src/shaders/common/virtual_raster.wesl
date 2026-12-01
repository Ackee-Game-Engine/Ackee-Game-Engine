// What the two rasters of virtual geometry share (virtual_raster.rs): the parameters a raster,
// shadow or resolve pass is told, the cluster data they read, and the fetches out of a page.
//
// `virtual_raster.wgsl` draws a bin with an indirect draw and a vertex shader, and
// `virtual_mesh.wgsl` draws the same bin with a mesh shader where the device has them. Both
// include this, so a vertex is fetched and placed by the same code whichever drew it, which is
// what lets the two write the same visibility buffer.

// What one draw or resolve pass is told. Must match `RasterUniform` in virtual_raster.rs.
import package::common::appearance::{coverage_keeps, ordered_dither};
import package::common::material::{material, material_screen_gradients};
@if(!MATERIAL_GRAPH) import package::common::material::material_albedo;
@if(MATERIAL_GRAPH) import package::common::material_graph_prelude::gm_context;
import package::common::virtual_geometry::{
    Cluster, VG_PAGE_WORDS, VG_VERTEX_FLOATS, VgVertex, VirtualInstance, VirtualObject,
    VirtualPair, vg_local_index, vg_mirrored, vg_slot, vg_slot_has, vg_sway, vg_sway_factor
};

struct VirtualRaster {
    // x: the first entry of the bin being drawn, y: entries the bin holds, z: the material
    // this pass shades (the resolve), or the bin's entry in the mesh arguments (a raster or
    // shadow pass), w: 1 when every material is shaded (there is only one)
    bin: vec4<u32>,
    // The screen in pixels, and one over it.
    screen: vec4<f32>,
    // What a shadow view draws with. The camera's matrix comes from the frame uniform, but a
    // cascade's cannot: the light matrix the vertex path binds sits at group 0 binding 0,
    // which is where the frame uniform already is, and two globals cannot share a binding. It
    // rides in this uniform instead, which is per view anyway.
    view_proj: mat4x4<f32>,
    // The camera's, for the motion pass, which has no frame uniform to read them from: what
    // the visibility buffer was drawn with (jittered), and this frame's and last frame's
    // without the jitter, which is what a velocity is the difference of.
    jittered: mat4x4<f32>,
    current: mat4x4<f32>,
    previous: mat4x4<f32>,
    // The frame's wind (xy the direction, z the speed, w the gust), and x: this frame's sway
    // time, y: last frame's, z: `SWAY_AMPLITUDE`, which a swaying material leans by (Phase 86b).
    wind: vec4<f32>,
    wind_time: vec4<f32>,
};

@group(3) @binding(0) var<uniform> vg_raster: VirtualRaster;
@group(3) @binding(1) var<storage, read> vg_clusters: array<Cluster>;
@group(3) @binding(2) var<storage, read> vg_pages: array<u32>;
@group(3) @binding(3) var<storage, read> vg_page_table: array<u32>;
@group(3) @binding(4) var<storage, read> vg_instances: array<VirtualInstance>;
@group(3) @binding(5) var<storage, read> vg_lists: array<VirtualPair>;
@group(3) @binding(7) var<storage, read> vg_objects: array<VirtualObject>;

// Where a cluster's geometry starts in the resident page buffer. A cluster the traversal
// selected always has its page resident — that is what the traversal checks — so this is a
// lookup and not a test.
fn vg_page_base(cluster: Cluster) -> u32 {
    return vg_page_table[cluster.page] * VG_PAGE_WORDS;
}

// The `local`th vertex of a cluster, out of its page.
fn vg_vertex(base: u32, cluster: Cluster, local: u32) -> VgVertex {
    let at = base + cluster.vertex_offset + local * VG_VERTEX_FLOATS;
    var v: VgVertex;
    v.position = vec3<f32>(
        bitcast<f32>(vg_pages[at]),
        bitcast<f32>(vg_pages[at + 1u]),
        bitcast<f32>(vg_pages[at + 2u]),
    );
    v.normal = vec3<f32>(
        bitcast<f32>(vg_pages[at + 3u]),
        bitcast<f32>(vg_pages[at + 4u]),
        bitcast<f32>(vg_pages[at + 5u]),
    );
    v.uv = vec2<f32>(bitcast<f32>(vg_pages[at + 6u]), bitcast<f32>(vg_pages[at + 7u]));
    v.tangent = vec4<f32>(
        bitcast<f32>(vg_pages[at + 8u]),
        bitcast<f32>(vg_pages[at + 9u]),
        bitcast<f32>(vg_pages[at + 10u]),
        bitcast<f32>(vg_pages[at + 11u]),
    );
    v.uv1 = vec2<f32>(bitcast<f32>(vg_pages[at + 12u]), bitcast<f32>(vg_pages[at + 13u]));
    return v;
}

// Where a vertex of a cluster lands in the world: placed by its object, and leant by the wind
// at `seconds` when its material slot sways (Phase 86b), as the vertex path's `wind_sway` leans
// it.
fn vg_world(object: VirtualObject, sways: bool, position: vec3<f32>, seconds: f32) -> vec4<f32> {
    let placed = object.model * vec4<f32>(position, 1.0);
    if !sways {
        return placed;
    }
    let factor = vg_sway_factor(object.model, vg_raster.wind, seconds, vg_raster.wind_time.z);
    return vec4<f32>(vg_sway(object.model, placed.xyz, vg_raster.wind, factor), placed.w);
}

// Where a vertex of a cluster lands in a view. A material that does not sway is placed by the
// product of the two matrices, as it always was, so its bits are the ones it always had.
fn vg_clip(
    view_proj: mat4x4<f32>,
    object: VirtualObject,
    sways: bool,
    position: vec3<f32>,
    seconds: f32,
) -> vec4<f32> {
    if !sways {
        return view_proj * object.model * vec4<f32>(position, 1.0);
    }
    return view_proj * vg_world(object, true, position, seconds);
}

// Whether a cut-out material covers a point: its alpha (or a graph's opacity mask) against its
// cutoff, as the vertex path's masked passes test it. Shared by the material bin's vertex and
// mesh rasters (Phase 86a).
fn vg_covers(
    clip_position: vec4<f32>,
    world_position: vec3<f32>,
    uv: vec2<f32>,
    uv1: vec2<f32>,
) -> bool {
    material_screen_gradients(uv, uv1);
    // The point as a depth pass knows it: no normal and no eye, so those read straight up and
    // head on, as a graph's shadow does (shadow.wgsl).
    @if(MATERIAL_GRAPH)
    let up = vec3<f32>(0.0, 1.0, 0.0);
    @if(MATERIAL_GRAPH)
    let coverage = graph_opacity_mask(gm_context(
        clip_position,
        world_position,
        up,
        uv,
        uv1,
        up,
        vec3<f32>(0.0, 0.0, 1.0),
        world_position + up,
        0.0,
        vec2<f32>(1.0),
    ));
    @if(MATERIAL_GRAPH)
    return coverage >= material.alpha.x;
    @if(!MATERIAL_GRAPH)
    return material_albedo(uv, uv1).a >= material.alpha.x;
}

// Whether an appearance override's dither keeps a cell.
fn vg_dither_keeps(clip_position: vec4<f32>, coverage: vec2<f32>) -> bool {
    return coverage.x <= 0.0
        || coverage_keeps(ordered_dither(clip_position.xy), 1.0, coverage, 0.0);
}

// Whether a bin entry's cluster leans in the wind.
fn vg_sways(instance: VirtualInstance, cluster: Cluster) -> bool {
    return vg_slot_has(instance.slots.z, vg_slot(cluster));
}

// A triangle's three local vertex indices, out of the packed table in its page.
fn vg_triangle(base: u32, cluster: Cluster, triangle: u32) -> vec3<u32> {
    let first = triangle * 3u;
    var corners = vec3<u32>(0u);
    for (var corner = 0u; corner < 3u; corner++) {
        let at = first + corner;
        let word = vg_pages[base + cluster.triangle_offset + at / 4u];
        corners[corner] = vg_local_index(word, at);
    }
    return corners;
}

// A triangle's corners in the order an object placed by `model` draws them: as the page has
// them, and the other way round for a model matrix that mirrors the mesh (a negative
// determinant), whose triangles would otherwise wind backwards on screen and be culled, and
// lit, as their own far sides. Every raster of the visibility buffer and every reader of it
// takes its corners here, so they agree which way a triangle faces.
fn vg_triangle_placed(
    base: u32,
    cluster: Cluster,
    triangle: u32,
    model: mat4x4<f32>,
) -> vec3<u32> {
    let corners = vg_triangle(base, cluster, triangle);
    if vg_mirrored(model) {
        return corners.xzy;
    }
    return corners;
}

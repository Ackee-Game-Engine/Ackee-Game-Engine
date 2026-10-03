// What the two rasters of virtual geometry share (virtual_raster.rs): the parameters a raster,
// shadow or resolve pass is told, the cluster data they read, and the fetches out of a page.
//
// `virtual_raster.wgsl` draws a bin with an indirect draw and a vertex shader, and
// `virtual_mesh.wgsl` draws the same bin with a mesh shader where the device has them. Both
// include this, so a vertex is fetched and placed by the same code whichever drew it, which is
// what lets the two write the same visibility buffer.

// What one draw or resolve pass is told. Must match `RasterUniform` in virtual_raster.rs.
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

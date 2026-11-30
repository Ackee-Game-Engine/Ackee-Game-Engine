// What virtual geometry's passes share: the resident cluster data, and the tests that decide
// which clusters a frame draws (virtual_geometry.rs, virtual_cull.rs).
//
// A cooked cluster DAG is three arrays that stay resident — the clusters, the groups they
// expand into, and the group's children — and a pile of 128 KiB pages that stream. A cluster
// names its page; the page table says which slot of the resident buffer that page is in, or
// VG_NOT_RESIDENT. Nothing but the page table changes when a page moves, which is what lets a
// page be evicted and streamed back somewhere else without rewriting a descriptor.

// Must match `ClusterGpu` in virtual_geometry.rs.
struct Cluster {
    // A sphere containing the cluster's vertices, in the model's own space.
    center: vec3<f32>,
    radius: f32,
    // The sphere the *error* is measured against: the whole group's, so every cluster a group
    // produced reaches the same answer about whether it is fine enough. Two clusters of one
    // group that disagreed would leave a crack along a boundary nothing locked.
    lod_center: vec3<f32>,
    lod_radius: f32,
    cone_axis: vec3<f32>,
    // dot(axis, view direction) above this means every triangle faces away. 1 never culls.
    cone_cutoff: f32,
    // How far this cluster's geometry has drifted from the source mesh, in model units, and
    // the same for the clusters it would be replaced by one level coarser.
    error: f32,
    parent_error: f32,
    // Into the whole page table.
    page: u32,
    // Into the whole group array, or VG_NO_GROUP at level 0.
    group: u32,
    // Where the cluster's vertices and triangle words sit inside its page, in words.
    vertex_offset: u32,
    triangle_offset: u32,
    vertex_count: u32,
    triangle_count: u32,
    level: u32,
    material: u32,
};

// Must match `GroupGpu` in virtual_geometry.rs.
struct ClusterGroup {
    first_child: u32,
    child_count: u32,
    error: f32,
    pad: u32,
};

// Must match `InstanceGpu` in virtual_cull.rs: one virtual model the frame offers.
struct VirtualInstance {
    // The model's own bounds, for culling the whole thing at once.
    bounds_min: vec4<f32>,
    bounds_max: vec4<f32>,
    // x: the object index (its model matrix), y: its first root in the child-and-root array,
    // z: how many roots, w: where its claims start
    data: vec4<u32>,
    // x: the asset, for a page request, y: the asset's first page-table entry,
    // z: the asset's first group, w: the material bucket its first slot's pixels are shaded in
    asset: vec4<u32>,
    // The material bucket each of the model's material slots is shaded in (Phase 86a): slot
    // `s` is the 16 bits at `(s % 2) * 16` of word `s / 2`. See `vg_bucket`.
    buckets: vec4<u32>,
    // A bit per material slot. x: cut out (a masked material, alpha-tested in the raster),
    // y: drawn from both sides, z: leans in the wind, w: casts no shadow.
    slots: vec4<u32>,
};

// Material slots a virtual model has at most. A cluster whose material index is past the last
// is drawn with the last. Must match `MAX_VIRTUAL_MATERIALS` in virtual_geometry.rs.
const VG_MAX_SLOTS: u32 = 8u;

// Which of its model's material slots a cluster is drawn with.
fn vg_slot(cluster: Cluster) -> u32 {
    return min(cluster.material, VG_MAX_SLOTS - 1u);
}

// The material bucket a slot of an instance is shaded in.
fn vg_bucket(instance: VirtualInstance, slot: u32) -> u32 {
    return (instance.buckets[slot / 2u] >> ((slot % 2u) * 16u)) & 0xffffu;
}

// Whether a slot's bit of a slot mask is set.
fn vg_slot_has(mask: u32, slot: u32) -> bool {
    return ((mask >> slot) & 1u) != 0u;
}

// How far a swaying material leans this frame, per metre of height above its object's
// origin: `wind_sway` in common/object.wgsl, split so the traversal can bound it. `wind` is the
// frame's (xy the direction, z the speed, w the gust); `seconds` the time to sway at;
// `amplitude` `SWAY_AMPLITUDE`. The arithmetic is `wind_sway`'s, in its order.
fn vg_sway_factor(model: mat4x4<f32>, wind: vec4<f32>, seconds: f32, amplitude: f32) -> f32 {
    // WIND_REFERENCE_SPEED, WIND_MAX_SCALE and SWAY_HZ, as common/object.wgsl has them.
    let scale = clamp(wind.z / 10.0, 0.0, 2.0) * (1.0 + wind.w);
    let origin = model[3];
    let phase = dot(origin.xz, vec2<f32>(0.37, 0.23));
    return sin(seconds * 0.6 * 6.2831855 + phase) * amplitude * scale;
}

// A world-space point of a swaying material, leant by `factor` (`vg_sway_factor`).
fn vg_sway(model: mat4x4<f32>, world: vec3<f32>, wind: vec4<f32>, factor: f32) -> vec3<f32> {
    let height = max(world.y - model[3].y, 0.0);
    return world + vec3<f32>(wind.x, 0.0, wind.y) * (factor * height);
}

// A world-space sphere around everything a swaying sphere's points can lean to. The centre
// leans as a point does, and since the lean is the factor times a height clamped at zero, no
// point of the sphere leans more than `|factor| * radius` further than the centre does (the
// wind's direction is unit length). Exact, so a swaying model is culled no more loosely than
// it has to be.
fn vg_sway_sphere(model: mat4x4<f32>, sphere: vec4<f32>, wind: vec4<f32>, factor: f32) -> vec4<f32> {
    return vec4<f32>(vg_sway(model, sphere.xyz, wind, factor), sphere.w * (1.0 + abs(factor)));
}

// An object's placement, as the frame's object buffer holds it. Declared here rather than
// taken from `common/object.wgsl` because virtual geometry's passes bind it in a group of
// their own: the resolve reads a model matrix in the *fragment* stage, and the object group the
// vertex path binds is visible to the vertex stage alone.
struct VirtualObject {
    model: mat4x4<f32>,
    normal_matrix: mat4x4<f32>,
};

// The object's appearance override, as `object_appearance` in common/object.wgsl reads it.
fn vg_object_appearance(object: VirtualObject) -> vec4<f32> {
    return vec4<f32>(
        object.normal_matrix[0].w,
        object.normal_matrix[1].w,
        object.normal_matrix[2].w,
        object.normal_matrix[3].w,
    );
}

// Its coverage, as `object_coverage` reads it: x one minus the opacity, y the dither's offset.
// A virtual model is never a view model, so the column holds the plain encoding.
fn vg_object_coverage(object: VirtualObject) -> vec2<f32> {
    let v = max(object.normal_matrix[3].z, 0.0);
    let dither = floor(v * 0.5);
    return vec2<f32>(v - 2.0 * dither, dither);
}

// What a cluster's page table entry holds when it is not in the resident buffer. Must match
// `NOT_RESIDENT` in virtual_geometry.rs.
const VG_NOT_RESIDENT: u32 = 0xffffffffu;
// What `Cluster.group` holds at level 0. Must match `NO_GROUP` in virtual_geometry.rs.
const VG_NO_GROUP: u32 = 0xffffffffu;

// Floats per page vertex, which is the geometry arena's layout (`VERTEX_FLOATS`).
const VG_VERTEX_FLOATS: u32 = 14u;
// Words a page holds, which is also a slot of the resident buffer (`PAGE_WORDS`).
const VG_PAGE_WORDS: u32 = 32768u;

// A candidate or a selected cluster: x is the instance, y is the cluster.
alias VirtualPair = vec2<u32>;

// The largest the model matrix scales any axis, which is what a model-space length becomes in
// the world. Taking the largest keeps every test conservative under a non-uniform scale.
fn vg_model_scale(model: mat4x4<f32>) -> f32 {
    return sqrt(max(
        max(dot(model[0].xyz, model[0].xyz), dot(model[1].xyz, model[1].xyz)),
        dot(model[2].xyz, model[2].xyz),
    ));
}

// Whether a world-space sphere is inside, or crossing, all six planes. The planes are not
// normalized (`Frustum::planes`), so the radius is scaled by each normal's length.
fn vg_in_frustum(planes: array<vec4<f32>, 6>, sphere: vec4<f32>) -> bool {
    var inside = true;
    for (var p = 0u; p < 6u; p++) {
        let plane = planes[p];
        inside = inside && dot(plane.xyz, sphere.xyz) + plane.w >= -sphere.w * length(plane.xyz);
    }
    return inside;
}

// Pixels a model-space error of `error` covers, measured against the sphere it belongs to.
//
// The distance is to the near side of the sphere, so a camera inside it projects an unbounded
// error and the cluster is always expanded — which is right: from inside a cluster, its error
// is the whole screen.
//
// `perspective` is 1 for a camera and 0 for a shadow cascade. An orthographic view has no
// falloff with distance at all: a metre is the same number of texels wherever it is, so
// dividing by the distance would make far clusters look finer than near ones and the far
// cascade would draw the most triangles of all.
fn vg_projected_error(
    sphere: vec4<f32>,
    error: f32,
    camera: vec3<f32>,
    pixels_per_unit: f32,
    perspective: f32,
) -> f32 {
    let distance = max(length(sphere.xyz - camera) - sphere.w, 1e-4);
    return error * pixels_per_unit / mix(1.0, distance, perspective);
}

// Whether every triangle of a cluster faces away from `camera`, widened by the angle the
// cluster's sphere subtends so a cluster with extent is never culled while a viewer can see it.
//
// In the model's own space, all of it: the cooked axis, cutoff and sphere, and the camera
// brought there (`vg_local_camera`). A stretched model turns each normal by a different amount,
// so a cone carried into the world by the model matrix is no longer the cone its normals have.
fn vg_cone_culled(
    axis: vec3<f32>,
    cutoff: f32,
    sphere: vec4<f32>,
    camera: vec3<f32>,
) -> bool {
    let to_cluster = sphere.xyz - camera;
    let distance = length(to_cluster);
    if distance <= sphere.w {
        return false;
    }
    return dot(to_cluster / distance, axis) > cutoff + sphere.w / distance;
}

// A world-space point in the model's own space. The object's normal matrix is the inverse
// transpose of its model matrix, so its upper three by three, transposed, is the inverse; its
// fourth row and column carry other things and are not read.
fn vg_local_camera(
    model: mat4x4<f32>,
    normal_matrix: mat4x4<f32>,
    camera: vec3<f32>,
) -> vec3<f32> {
    let from_origin = camera - model[3].xyz;
    return vec3<f32>(
        dot(normal_matrix[0].xyz, from_origin),
        dot(normal_matrix[1].xyz, from_origin),
        dot(normal_matrix[2].xyz, from_origin),
    );
}

// Whether a model matrix mirrors what it places: its triangles then wind the other way on
// screen, and the faces a cone calls hidden are the ones the rasterizer keeps.
fn vg_mirrored(model: mat4x4<f32>) -> bool {
    return determinant(mat3x3<f32>(model[0].xyz, model[1].xyz, model[2].xyz)) < 0.0;
}

// The screen-space radius of a world-space sphere, in pixels: what the two rasterizer bins are
// chosen by.
fn vg_screen_radius(
    sphere: vec4<f32>,
    camera: vec3<f32>,
    pixels_per_unit: f32,
    perspective: f32,
) -> f32 {
    let distance = max(length(sphere.xyz - camera) - sphere.w, 1e-4);
    return sphere.w * pixels_per_unit / mix(1.0, distance, perspective);
}

// One local triangle index out of a page word, which packs four of them a byte each.
fn vg_local_index(word: u32, at: u32) -> u32 {
    return (word >> ((at % 4u) * 8u)) & 0xffu;
}

// A vertex as a page holds it: the geometry arena's layout, fourteen floats.
struct VgVertex {
    position: vec3<f32>,
    normal: vec3<f32>,
    uv: vec2<f32>,
    tangent: vec4<f32>,
    uv1: vec2<f32>,
};

// A cluster's visibility id: the cluster and the triangle within it, in one word. Zero means
// nothing was drawn there, so the cluster is stored one higher than it is.
fn vg_pack_id(cluster: u32, triangle: u32) -> u32 {
    return ((cluster + 1u) << 7u) | (triangle & 0x7fu);
}

fn vg_unpack_cluster(id: u32) -> u32 {
    return (id >> 7u) - 1u;
}

fn vg_unpack_triangle(id: u32) -> u32 {
    return id & 0x7fu;
}

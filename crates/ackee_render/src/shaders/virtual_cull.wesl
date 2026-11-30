// Picking a frame's cut of the cluster DAGs (virtual_cull.rs), in two compute entry points.
//
// 1. `cs_vg_instance_cull`: one thread per virtual model, testing its whole bounds against the
//    view frustum and appending the roots of the ones that survive as the first wave of
//    candidates.
// 2. `cs_vg_traverse`: one thread per candidate, run once per wave. A candidate is drawn,
//    dropped, or expanded into the children of the group that produced it — which is the next
//    wave. Level 0 has nothing to expand into, so the waves always end.
//
// The rule, which `virtual_geometry_cpu.rs` mirrors and the tests compare against:
//
//   - Outside the view, facing away, or behind something already drawn? Drop it, and its whole
//     subtree with it. That is what makes the cost proportional to what is on the screen rather
//     than to what the model holds.
//   - Fine enough — its error, projected against its *group's* sphere, under the threshold?
//     Draw it, into the hardware bin or the software one by how large it is on the screen.
//   - Too coarse, and every child's page is resident? Expand.
//   - Too coarse, and a child's page has not arrived? Draw it anyway and ask for the pages. A
//     frame is never allowed to have a hole in it because a disk was slow.
//
// # Why a group is claimed and not a cluster
//
// Every cluster a group produced expands to the same children. Left alone, a group with three
// parents would push its children three times and the next wave would be three times too big —
// compounding, wave after wave. So the expansion is claimed: an atomic exchange on a word per
// (instance, group), tagged with the frame and view so nothing has to be cleared, and the
// thread that finds its own tag already there simply drops. It is *one* group's claim, so two
// copies of the same statue traverse it independently, which they must: they are at different
// distances and want different cuts.

import package::common::virtual_geometry::{
    Cluster, ClusterGroup, VG_NOT_RESIDENT, VG_NO_GROUP, VirtualInstance, VirtualObject,
    VirtualPair, vg_cone_culled, vg_in_frustum, vg_local_camera, vg_mirrored, vg_model_scale,
    vg_projected_error, vg_screen_radius, vg_slot, vg_slot_has, vg_sway_factor, vg_sway_sphere
};

struct VirtualCull {
    // Inward-facing frustum planes: dot(xyz, point) + w >= 0 inside.
    planes: array<vec4<f32>, 6>,
    // xyz: the camera, w: pixels one world unit covers at one unit from it
    camera: vec4<f32>,
    // x: instances offered, y: the wave this dispatch is walking, z: candidates a wave block
    // holds, w: 1 when the normal cone test runs
    counts: vec4<u32>,
    // x: the screen error a cluster is allowed, in pixels, y: the screen radius in pixels below
    // which a cluster goes to the software rasterizer, z: 1 for a perspective view and 0 for an
    // orthographic one, w: unused
    limits: vec4<f32>,
    // x: this view's first control word, y: its first candidate pair, z: its first hardware-bin
    // entry, w: its first software-bin entry
    offsets: vec4<u32>,
    // x: the tag this view's claims are made with, y: 1 when the depth pyramid is bound,
    // z: 1 when the view asks for pages, w: entries each visible bin holds
    flags: vec4<u32>,
    // x and y: the pyramid's top level in texels, z: its level count, w: unused
    pyramid: vec4<f32>,
    // Where the shared blocks of the control buffer are. x: the first request word, y: request
    // pairs there is room for, z: the first claim word, w: this view's first material-bin
    // entry. The requests and claims are shared rather than per view because only the camera
    // view asks for pages, and the claims are told apart by their tag.
    blocks: vec4<u32>,
    // What the pyramid's depths were rendered with.
    pyramid_view_proj: mat4x4<f32>,
    // The frame's wind (xy the direction, z the speed, w the gust).
    wind: vec4<f32>,
    // x: the time a swaying material leans at, y: `SWAY_AMPLITUDE`, z: 1 for a shadow view,
    // w: unused (Phase 86).
    wind_time: vec4<f32>,
};

// Control words, per view, at `cull.offsets.x`. See `CONTROL_*` in virtual_cull.rs.
const VG_CONTROL_REQUESTS: u32 = 0u;
const VG_CONTROL_HARDWARE: u32 = 1u;
const VG_CONTROL_SOFTWARE: u32 = 2u;
const VG_CONTROL_DRAWN: u32 = 3u;
const VG_CONTROL_WANTED: u32 = 4u;
const VG_CONTROL_OVERFLOW: u32 = 5u;
// Clusters in the material bin: the cut-out and two-sided ones (Phase 86a).
const VG_CONTROL_MATERIAL: u32 = 6u;
// A word per wave for the candidates it holds, then one per wave for the workgroups the next
// dispatch needs. Must match `MAX_WAVES` and the offsets in virtual_cull.rs.
const VG_CONTROL_WAVE: u32 = 8u;
const VG_MAX_WAVES: u32 = 32u;
const VG_CONTROL_GROUPS: u32 = VG_CONTROL_WAVE + VG_MAX_WAVES;
const VG_CONTROL_WORDS: u32 = VG_CONTROL_GROUPS + VG_MAX_WAVES;

// Threads per workgroup. Must match `CULL_WORKGROUP` in virtual_cull.rs.
const VG_WORKGROUP: u32 = 64u;

@group(0) @binding(0) var<uniform> cull: VirtualCull;
@group(0) @binding(1) var<storage, read> vg_clusters: array<Cluster>;
@group(0) @binding(2) var<storage, read> vg_groups: array<ClusterGroup>;
// The groups' children, and then every asset's roots: one array, because a compute stage is
// only promised eight storage buffers and this pass needs every one of them.
@group(0) @binding(3) var<storage, read> vg_children: array<u32>;
@group(0) @binding(4) var<storage, read> vg_page_table: array<u32>;
@group(0) @binding(5) var<storage, read> vg_instances: array<VirtualInstance>;
@group(0) @binding(6) var<storage, read> vg_objects: array<VirtualObject>;
// The candidate waves and the two visible bins, in blocks of one buffer.
@group(0) @binding(7) var<storage, read_write> vg_lists: array<VirtualPair>;
// Counters, the page requests and the claims, in blocks of one buffer.
@group(0) @binding(8) var<storage, read_write> vg_control: array<atomic<u32>>;
@group(0) @binding(9) var vg_pyramid: texture_2d<f32>;

fn vg_control_word(word: u32) -> u32 {
    return cull.offsets.x + word;
}

fn vg_request_base() -> u32 {
    return cull.blocks.x;
}

fn vg_request_capacity() -> u32 {
    return cull.blocks.y;
}

fn vg_claim_base() -> u32 {
    return cull.blocks.z;
}

// The world-space sphere of a cluster: its model-space sphere, placed and scaled.
fn vg_world_sphere(model: mat4x4<f32>, scale: f32, center: vec3<f32>, radius: f32) -> vec4<f32> {
    let world = (model * vec4<f32>(center, 1.0)).xyz;
    return vec4<f32>(world, radius * scale);
}

// Whether a world-space sphere is hidden behind what the depth pyramid holds.
//
// The sphere is projected to a screen rectangle, the pyramid level whose texels are about as
// large as that rectangle is read, and the sphere is hidden when even the furthest depth there
// is in front of the sphere's nearest point. Erring towards "visible" is the only safe way to
// be wrong, which is why the pyramid holds the furthest depth of each block rather than the
// nearest.
fn vg_occluded(sphere: vec4<f32>, camera: vec3<f32>) -> bool {
    if cull.flags.y == 0u {
        return false;
    }
    let to_sphere = sphere.xyz - camera;
    let distance = length(to_sphere);
    // A camera inside the sphere sees it whatever the depth buffer says.
    if distance <= sphere.w {
        return false;
    }
    // The sphere's screen rectangle, from its eight-corner bounding box: cheap and
    // conservative, which is the right way round.
    var least = vec2<f32>(1e30);
    var most = vec2<f32>(-1e30);
    var nearest = 1.0;
    for (var corner = 0u; corner < 8u; corner++) {
        let offset = vec3<f32>(
            select(-sphere.w, sphere.w, (corner & 1u) != 0u),
            select(-sphere.w, sphere.w, (corner & 2u) != 0u),
            select(-sphere.w, sphere.w, (corner & 4u) != 0u),
        );
        let clip = cull.pyramid_view_proj * vec4<f32>(sphere.xyz + offset, 1.0);
        if clip.w <= 0.0 {
            return false;
        }
        let ndc = clip.xyz / clip.w;
        let uv = ndc.xy * vec2<f32>(0.5, -0.5) + vec2<f32>(0.5);
        least = min(least, uv);
        most = max(most, uv);
        nearest = min(nearest, ndc.z);
    }
    if any(most < vec2<f32>(0.0)) || any(least > vec2<f32>(1.0)) {
        return false;
    }
    let size = (most - least) * cull.pyramid.xy;
    let level = clamp(
        ceil(log2(max(max(size.x, size.y), 1.0))),
        0.0,
        cull.pyramid.z - 1.0,
    );
    // The level's own size (a level is the one below halved and rounded down), with both ends
    // clamped into it: a rectangle at the right or bottom edge must not read no texels at all.
    let texels = vec2<f32>(textureDimensions(vg_pyramid, i32(level)));
    let last = vec2<i32>(texels) - 1;
    let low = min(vec2<i32>(clamp(least, vec2<f32>(0.0), vec2<f32>(1.0)) * texels), last);
    let high = min(vec2<i32>(clamp(most, vec2<f32>(0.0), vec2<f32>(1.0)) * texels), last);
    var furthest = 0.0;
    for (var y = low.y; y <= high.y; y++) {
        for (var x = low.x; x <= high.x; x++) {
            furthest = max(
                furthest,
                textureLoad(vg_pyramid, vec2<i32>(x, y), i32(level)).r,
            );
        }
    }
    // Reverse-Z is not in use here: the pre-pass writes clip-space depth, where nearer is
    // smaller, so the sphere is hidden when everything already there is nearer than its front.
    return furthest < nearest;
}

// Appends a cluster to the wave `wave`, and keeps that wave's workgroup count up to date.
fn vg_push(wave: u32, pair: VirtualPair) {
    if wave >= VG_MAX_WAVES {
        return;
    }
    let at = atomicAdd(&vg_control[vg_control_word(VG_CONTROL_WAVE + wave)], 1u);
    if at >= cull.counts.z {
        // The wave is full. Dropping a candidate loses detail for a frame rather than drawing
        // something wrong, and the overflow counter says it happened so the buffer can grow.
        atomicAdd(&vg_control[vg_control_word(VG_CONTROL_OVERFLOW)], 1u);
        return;
    }
    vg_lists[cull.offsets.y + (wave % 2u) * cull.counts.z + at] = pair;
    atomicMax(
        &vg_control[vg_control_word(VG_CONTROL_GROUPS + wave)],
        (at + VG_WORKGROUP) / VG_WORKGROUP,
    );
}

// Puts a cluster in one of the three rasterizer bins: a cut-out or two-sided material's
// clusters into the material bin, which is drawn a material at a time with that material bound
// (Phase 86a), and the rest into the hardware or the software bin by how large they are on the
// screen. A shadow view draws both faces of everything, so only a cut-out slot sends a cluster
// to its material bin there.
fn vg_draw(pair: VirtualPair, screen_radius: f32, instance: VirtualInstance, slot: u32) {
    if cull.wind_time.z != 0.0 && vg_slot_has(instance.slots.w, slot) {
        // A material that casts no shadow, in a shadow view.
        return;
    }
    atomicAdd(&vg_control[vg_control_word(VG_CONTROL_DRAWN)], 1u);
    let material = vg_slot_has(instance.slots.x, slot)
        || (cull.wind_time.z == 0.0 && vg_slot_has(instance.slots.y, slot));
    let software = !material && screen_radius < cull.limits.y;
    var counter = select(VG_CONTROL_HARDWARE, VG_CONTROL_SOFTWARE, software);
    var base = select(cull.offsets.z, cull.offsets.w, software);
    if material {
        counter = VG_CONTROL_MATERIAL;
        base = cull.blocks.w;
    }
    let at = atomicAdd(&vg_control[vg_control_word(counter)], 1u);
    if at >= cull.flags.w {
        atomicAdd(&vg_control[vg_control_word(VG_CONTROL_OVERFLOW)], 1u);
        return;
    }
    vg_lists[base + at] = pair;
}

// Asks for a page, if this view asks for pages at all and there is room left to ask.
fn vg_request(asset: u32, page: u32) {
    if cull.flags.z == 0u {
        return;
    }
    let at = atomicAdd(&vg_control[vg_control_word(VG_CONTROL_REQUESTS)], 1u);
    if at >= vg_request_capacity() {
        return;
    }
    let base = vg_request_base() + at * 2u;
    atomicStore(&vg_control[base], asset);
    atomicStore(&vg_control[base + 1u], page);
}

@compute @workgroup_size(VG_WORKGROUP)
fn cs_vg_instance_cull(@builtin(global_invocation_id) id: vec3<u32>) {
    let index = id.x;
    if index >= cull.counts.x {
        return;
    }
    let instance = vg_instances[index];
    let model = vg_objects[instance.data.x].model;
    // The model's whole bounds as a world sphere: one test that can drop a statue and every
    // cluster in it.
    let center = (instance.bounds_min.xyz + instance.bounds_max.xyz) * 0.5;
    let radius = length(instance.bounds_max.xyz - center);
    var sphere = vg_world_sphere(model, vg_model_scale(model), center, radius);
    if instance.slots.z != 0u {
        // Something of it sways: the bounds go where the wind takes them (Phase 86b).
        let factor = vg_sway_factor(model, cull.wind, cull.wind_time.x, cull.wind_time.y);
        sphere = vg_sway_sphere(model, sphere, cull.wind, factor);
    }
    if !vg_in_frustum(cull.planes, sphere) {
        return;
    }
    for (var root = 0u; root < instance.data.z; root++) {
        vg_push(0u, VirtualPair(index, vg_children[instance.data.y + root]));
    }
}

@compute @workgroup_size(VG_WORKGROUP)
fn cs_vg_traverse(@builtin(global_invocation_id) id: vec3<u32>) {
    let wave = cull.counts.y;
    let count = min(
        atomicLoad(&vg_control[vg_control_word(VG_CONTROL_WAVE + wave)]),
        cull.counts.z,
    );
    if id.x >= count {
        return;
    }
    let pair = vg_lists[cull.offsets.y + (wave % 2u) * cull.counts.z + id.x];
    let instance = vg_instances[pair.x];
    let cluster = vg_clusters[pair.y];
    let model = vg_objects[instance.data.x].model;
    let scale = vg_model_scale(model);
    let camera = cull.camera.xyz;
    let pixels = cull.camera.w;

    let slot = vg_slot(cluster);
    var sphere = vg_world_sphere(model, scale, cluster.center, cluster.radius);
    if vg_slot_has(instance.slots.z, slot) {
        // A swaying material's cluster is wherever the wind has leant it this frame, which is
        // a bounded distance from where it was cooked (Phase 86b). The LOD sphere is left where
        // it is: it decides how fine to draw, not whether, and moving it for one slot and not
        // another would let two clusters of one group disagree.
        let factor = vg_sway_factor(model, cull.wind, cull.wind_time.x, cull.wind_time.y);
        sphere = vg_sway_sphere(model, sphere, cull.wind, factor);
    }
    if !vg_in_frustum(cull.planes, sphere) {
        return;
    }
    // The LOD sphere is the group's, so every cluster the group produced agrees.
    let lod = vg_world_sphere(model, scale, cluster.lod_center, cluster.lod_radius);
    let error = vg_projected_error(lod, cluster.error * scale, camera, pixels, cull.limits.z);
    if error <= cull.limits.x {
        // Fine enough to draw. The cone and the depth pyramid only ever drop a cluster that is
        // being drawn: a coarse cluster that is expanded has children facing other ways and in
        // front of other things.
        // Not a cut-out or two-sided material's, whose back faces show (as the meshlet path's
        // `cone_cullable`).
        let shows_back = vg_slot_has(instance.slots.x | instance.slots.y, slot);
        // Nor a swaying material's: the wind leans its triangles, and the cone was cooked for
        // them standing straight. Nor a mirrored model's.
        let leans = vg_slot_has(instance.slots.z, slot);
        if cull.counts.w == 1u
            && !shows_back
            && !leans
            && cluster.cone_cutoff < 1.0
            && !vg_mirrored(model)
            && vg_cone_culled(
                cluster.cone_axis,
                cluster.cone_cutoff,
                vec4<f32>(cluster.center, cluster.radius),
                vg_local_camera(model, vg_objects[instance.data.x].normal_matrix, camera),
            )
        {
            return;
        }
        if vg_occluded(sphere, camera) {
            return;
        }
        vg_draw(pair, vg_screen_radius(sphere, camera, pixels, cull.limits.z), instance, slot);
        return;
    }
    // Too coarse. A cluster the pyramid has hidden takes its subtree with it, which is the
    // hierarchical win the occlusion test is for.
    if vg_occluded(sphere, camera) {
        return;
    }
    if cluster.group == VG_NO_GROUP {
        // Level 0: there is nothing finer, however large the error projects.
        vg_draw(pair, vg_screen_radius(sphere, camera, pixels, cull.limits.z), instance, slot);
        return;
    }
    let group = vg_groups[cluster.group];
    var resident = true;
    for (var child = 0u; child < group.child_count; child++) {
        let page = vg_clusters[vg_children[group.first_child + child]].page;
        if vg_page_table[page] == VG_NOT_RESIDENT {
            resident = false;
            vg_request(instance.asset.x, page - instance.asset.y);
        }
    }
    if !resident {
        atomicAdd(&vg_control[vg_control_word(VG_CONTROL_WANTED)], 1u);
        vg_draw(pair, vg_screen_radius(sphere, camera, pixels, cull.limits.z), instance, slot);
        return;
    }
    // Every cluster this group produced would push these same children, so the first one here
    // does it for all of them.
    let claim = vg_claim_base() + instance.data.w + (cluster.group - instance.asset.z);
    if atomicExchange(&vg_control[claim], cull.flags.x) == cull.flags.x {
        return;
    }
    for (var child = 0u; child < group.child_count; child++) {
        vg_push(wave + 1u, VirtualPair(pair.x, vg_children[group.first_child + child]));
    }
}

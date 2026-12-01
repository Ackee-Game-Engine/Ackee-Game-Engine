// Drawing a frame's cut of the cluster DAGs into a visibility buffer, and shading it
// (virtual_raster.rs).
//
// Two stages, and the split is the point of the whole approach.
//
// The **raster** draws geometry and writes nothing but an id: which cluster and which triangle
// of it covers this pixel. No texture is sampled, no light is evaluated, nothing is shaded. A
// statue whose front is drawn over by a wall costs the depth test and not a single texture
// fetch.
//
// The **resolve** then shades each pixel exactly once. It reads the id, fetches the triangle's
// three vertices back out of the page they live in, works out where inside the triangle the
// pixel is, and hands the result to the same `shade_lit` the forward path uses. What comes out
// is the same lighting, the same maps, the same shadows — arrived at from an id rather than
// from an interpolated vertex.
//
// # Why the barycentrics are worked out rather than interpolated
//
// A rasterizer interpolates for free, and a resolve pass has nothing to interpolate: every
// pixel of the screen is one fragment of one full-screen triangle. So the three clip positions
// are rebuilt and the pixel's place among them is solved for. The same arithmetic, one pixel
// over, gives the texture gradients — which is not a nicety: the pixel beside this one may be a
// different triangle of a different cluster of a different model, and `dpdx` of anything would
// be noise. `material_set_gradients` is how they reach the sampler.

import package::common::material::{
    MAP_METALLIC_ROUGHNESS, MAP_NORMAL, material, material_map, material_roughness_factor,
    material_scatter_albedo, material_set_gradients, material_subsurface_code_at,
    metallic_roughness_texture, normal_texture
};
import package::common::lighting;
import package::common::forward_shading::{VertexOut, shade_lit};
import package::common::virtual_geometry::{
    VirtualObject, vg_bucket, vg_mirrored, vg_object_appearance, vg_object_coverage,
    vg_pack_id, vg_slot, vg_slot_has, vg_unpack_cluster, vg_unpack_triangle
};
import package::common::depth::pack_depth;
import package::common::octahedral::octahedral_encode;
import package::common::virtual_raster::{
    vg_clip, vg_clusters, vg_covers, vg_dither_keeps, vg_instances, vg_lists, vg_objects,
    vg_page_base, vg_page_table, vg_raster, vg_sways, vg_triangle, vg_triangle_placed,
    vg_vertex, vg_world
};
import package::common::frame::{frame, screen_occlusion};
import package::common::appearance::{coverage_keeps, ordered_dither};


@group(3) @binding(6) var vg_visibility: texture_2d<u32>;

// What the raster stage hands the fragment: two ids, flat, and nothing else. A visibility
// buffer carries no interpolated anything — that is the whole saving.
struct RasterOut {
    @builtin(position) clip_position: vec4<f32>,
    // The cluster and the triangle, packed; zero where nothing was drawn.
    @location(0) @interpolate(flat) id: u32,
    // Which instance drew it. A second channel rather than more bits of the first: two copies
    // of one statue share every cluster index and differ only here, and the resolve needs the
    // model matrix.
    @location(1) @interpolate(flat) instance: u32,
    // The instance's appearance coverage (common/appearance.wgsl), the frame's dither phase in
    // its offset: zero without an override. Only the dithered raster pipeline reads it.
    @location(2) @interpolate(flat) coverage: vec2<f32>,
};

// A triangle the cluster has not got: three corners at one point, so it covers no pixels. The
// draw asks for a fixed number of triangles per cluster and folds away the ones past the end,
// which is one indirect draw for the whole bin rather than one per cluster.
fn vg_degenerate() -> RasterOut {
    var out: RasterOut;
    out.clip_position = vec4<f32>(0.0, 0.0, 0.0, 1.0);
    out.id = 0u;
    out.instance = 0u;
    return out;
}

@vertex
fn vs_vg_raster(
    @builtin(vertex_index) vertex: u32,
    @builtin(instance_index) slot: u32,
) -> RasterOut {
    if slot >= vg_raster.bin.y {
        return vg_degenerate();
    }
    let pair = vg_lists[vg_raster.bin.x + slot];
    let cluster = vg_clusters[pair.y];
    let triangle = vertex / 3u;
    if triangle >= cluster.triangle_count {
        return vg_degenerate();
    }
    let base = vg_page_base(cluster);
    let instance = vg_instances[pair.x];
    let object = vg_objects[instance.data.x];
    let corners = vg_triangle_placed(base, cluster, triangle, object.model);
    let v = vg_vertex(base, cluster, corners[vertex % 3u]);

    var out: RasterOut;
    out.clip_position = vg_clip(
        frame.view_proj,
        object,
        vg_sways(instance, cluster),
        v.position,
        vg_raster.wind_time.x,
    );
    out.id = vg_pack_id(pair.y, triangle);
    out.instance = pair.x;
    out.coverage = vg_object_coverage(object) + vec2<f32>(0.0, f32(frame.debug.y));
    return out;
}

@fragment
fn fs_vg_raster(in: RasterOut) -> @location(0) vec2<u32> {
    return vec2<u32>(in.id, in.instance);
}

// The same, for a frame with a virtual model under an appearance override's opacity: the
// visibility buffer keeps the cells the override keeps, so the resolve, the pre-pass and the
// outline all see the dither as the vertex path draws it. A pipeline of its own because a
// discard costs every model in the pass its early depth test.
@fragment
fn fs_vg_raster_dithered(in: RasterOut) -> @location(0) vec2<u32> {
    if in.coverage.x > 0.0
        && !coverage_keeps(ordered_dither(in.clip_position.xy), 1.0, in.coverage, 0.0) {
        discard;
    }
    return vec2<u32>(in.id, in.instance);
}

// ----- the resolve -------------------------------------------------------------------------

// A full-screen triangle, which is one vertex shader and no vertex buffer.
@vertex
fn vs_vg_resolve(@builtin(vertex_index) vertex: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32((vertex << 1u) & 2u), f32(vertex & 2u));
    return vec4<f32>(uv * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0), 0.0, 1.0);
}

// A readable colour per number: away from full saturation, so a patch of it is a shape rather
// than a sticker.
fn vg_debug_hash(value: u32) -> vec3<f32> {
    let hash = value * 2654435761u;
    let rgb = vec3<f32>(
        f32((hash >> 16u) & 0xffu),
        f32((hash >> 8u) & 0xffu),
        f32(hash & 0xffu),
    ) / 255.0;
    return mix(vec3<f32>(0.15), rgb, 0.85);
}

// Where a pixel is inside a triangle, perspective-correct, from the three clip positions.
//
// The affine weights of the pixel among the three projected corners are solved first, and then
// divided by each corner's `w` and renormalized — which is what a rasterizer's interpolation
// does and why a value interpolated in screen space alone would be wrong.
fn vg_barycentric(clip: array<vec4<f32>, 3>, pixel: vec2<f32>) -> vec3<f32> {
    let a = clip[0].xy / clip[0].w;
    let b = clip[1].xy / clip[1].w;
    let c = clip[2].xy / clip[2].w;
    let area = (b.x - a.x) * (c.y - a.y) - (c.x - a.x) * (b.y - a.y);
    // A triangle with no area on screen covers no pixel; the first corner stands in so the
    // arithmetic downstream has something finite to work with.
    if abs(area) < 1e-12 {
        return vec3<f32>(1.0, 0.0, 0.0);
    }
    let w0 = ((b.x - pixel.x) * (c.y - pixel.y) - (c.x - pixel.x) * (b.y - pixel.y)) / area;
    let w1 = ((c.x - pixel.x) * (a.y - pixel.y) - (a.x - pixel.x) * (c.y - pixel.y)) / area;
    let w2 = 1.0 - w0 - w1;
    let over_w = vec3<f32>(w0 / clip[0].w, w1 / clip[1].w, w2 / clip[2].w);
    return over_w / max(over_w.x + over_w.y + over_w.z, 1e-20);
}

// The pixel's position in normalized device coordinates, which is what the barycentrics are
// solved in.
fn vg_ndc(pixel: vec2<f32>) -> vec2<f32> {
    return (pixel * vg_raster.screen.zw) * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0);
}

@fragment
fn fs_vg_resolve(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let seen = textureLoad(vg_visibility, vec2<i32>(position.xy), 0).rg;
    if seen.x == 0u {
        discard;
    }
    let instance = vg_instances[seen.y];
    // A pass shades one material; the pixels of the others are somebody else's. A frame with
    // one material in it shades every pixel in one pass and skips the test. Which material a
    // pixel is depends on its cluster's material slot (Phase 86a), tested below.
    let index = vg_unpack_cluster(seen.x);
    let cluster = vg_clusters[index];
    if vg_raster.bin.w == 0u && vg_bucket(instance, vg_slot(cluster)) != vg_raster.bin.z {
        discard;
    }
    let object = vg_objects[instance.data.x];

    let base = vg_page_base(cluster);
    let corners =
        vg_triangle_placed(base, cluster, vg_unpack_triangle(seen.x), object.model);
    let v0 = vg_vertex(base, cluster, corners[0]);
    let v1 = vg_vertex(base, cluster, corners[1]);
    let v2 = vg_vertex(base, cluster, corners[2]);
    let sways = vg_sways(instance, cluster);
    let now = vg_raster.wind_time.x;
    let world = array<vec4<f32>, 3>(
        vg_world(object, sways, v0.position, now),
        vg_world(object, sways, v1.position, now),
        vg_world(object, sways, v2.position, now),
    );
    let clip = array<vec4<f32>, 3>(
        frame.view_proj * world[0],
        frame.view_proj * world[1],
        frame.view_proj * world[2],
    );

    let here = vg_barycentric(clip, vg_ndc(position.xy));
    // One pixel over, in each direction: the difference is the gradient the sampler needs.
    let across = vg_barycentric(clip, vg_ndc(position.xy + vec2<f32>(1.0, 0.0)));
    let down = vg_barycentric(clip, vg_ndc(position.xy + vec2<f32>(0.0, 1.0)));
    let uv = here.x * v0.uv + here.y * v1.uv + here.z * v2.uv;
    let uv1 = here.x * v0.uv1 + here.y * v1.uv1 + here.z * v2.uv1;
    material_set_gradients(
        (across.x * v0.uv + across.y * v1.uv + across.z * v2.uv) - uv,
        (down.x * v0.uv + down.y * v1.uv + down.z * v2.uv) - uv,
        (across.x * v0.uv1 + across.y * v1.uv1 + across.z * v2.uv1) - uv1,
        (down.x * v0.uv1 + down.y * v1.uv1 + down.z * v2.uv1) - uv1,
    );

    // The views that are about the clusters themselves are answered here, where the cluster
    // is: `shade_lit` is handed a surface and knows nothing about which page it came out of.
    switch frame.debug.x {
        case 12u: {
            return vec4<f32>(vg_debug_hash(index), 1.0);
        }
        case 13u: {
            // Green at the source triangles, through yellow, to red at the root.
            let t = clamp(f32(cluster.level) / 8.0, 0.0, 1.0);
            return vec4<f32>(t, 1.0 - t * 0.6, 0.15, 1.0);
        }
        case 14u: {
            // A colour per *slot* of the resident buffer, not per page: a page that streams
            // out and back lands somewhere else, and seeing that is the point.
            return vec4<f32>(vg_debug_hash(vg_page_table[cluster.page]), 1.0);
        }
        default: {}
    }

    var out: VertexOut;
    out.clip_position = position;
    out.world_position = (here.x * world[0] + here.y * world[1] + here.z * world[2]).xyz;
    let normal = here.x * v0.normal + here.y * v1.normal + here.z * v2.normal;
    out.world_normal = (object.normal_matrix * vec4<f32>(normal, 0.0)).xyz;
    out.uv = uv;
    let tangent = here.x * v0.tangent + here.y * v1.tangent + here.z * v2.tangent;
    out.world_tangent = vec4<f32>(
        (object.model * vec4<f32>(tangent.xyz, 0.0)).xyz,
        v0.tangent.w * select(1.0, -1.0, vg_mirrored(object.model)),
    );
    out.uv1 = uv1;
    // The cluster, so the Meshlets debug view gives a cluster one colour. It is the arena-wide
    // index, which is stable for as long as the asset is loaded.
    out.meshlet = index;
    out.fade = 1.0;
    // The override's tint; its dither is already in the visibility buffer.
    out.appearance = vg_object_appearance(object);

    // Which way the triangle faces on screen, which is what `front_facing` would have been.
    //
    // The cross product is worked out in normalized device coordinates, where Y points up; a
    // front face is counter-clockwise there, and so has a positive one. Getting the sign the
    // other way round is not a subtle mistake: `shade_lit` flips the normal of a back face, so
    // every surface in the frame would be lit from the wrong side.
    let a = clip[0].xy / clip[0].w;
    let b = clip[1].xy / clip[1].w;
    let c = clip[2].xy / clip[2].w;
    let front = ((b.x - a.x) * (c.y - a.y) - (c.x - a.x) * (b.y - a.y)) > 0.0;
    return shade_lit(out, front, screen_occlusion(position));
}

// ----- the motion pass ---------------------------------------------------------------------

// The depth and motion pre-pass, for the pixels the visibility buffer already holds.
//
// The pre-pass draws the scene a second time so that ambient occlusion, the reflections and the
// temporal filter have depth, velocity and a shading normal to work from. A virtual model has
// nothing to draw a second time — the cut is chosen and rasterized already — so this is the
// resolve again, a full-screen pass per material, writing those three targets and its own
// `frag_depth` instead of a colour. Without it a statue is a hole in every one of them: no
// ambient occlusion where it meets the floor, no reflection of it, and a temporal filter
// reprojecting last frame's pixels by a velocity of zero, which is a smear.
//
// Its bindings are not the resolve's. A fragment stage is promised eight storage buffers and
// the lighting group spends most of them, so this pass binds no frame uniform at all: the three
// matrices it needs ride in `VirtualRaster`, and last frame's model matrices are binding 8 of
// its own group.

@group(3) @binding(8) var<storage, read> vg_previous: array<mat4x4<f32>>;

struct VgMotionTargets {
    @location(0) velocity: vec4<f32>,
    // The depth buffer's value, as a colour both tiers can read texel by texel.
    @location(1) depth: vec4<f32>,
    // rg: the octahedral shading normal, b: the roughness.
    @location(2) normal: vec4<f32>,
    // The root of the albedo a scattering surface was shaded with, for the subsurface blur.
    @location(3) scatter: vec4<f32>,
    // The pre-pass has a depth buffer of its own, and this pass covers the screen: what a
    // rasterizer would have written has to be written by hand.
    @builtin(frag_depth) frag_depth: f32,
};

@fragment
fn fs_vg_motion(@builtin(position) position: vec4<f32>) -> VgMotionTargets {
    let seen = textureLoad(vg_visibility, vec2<i32>(position.xy), 0).rg;
    if seen.x == 0u {
        discard;
    }
    let instance = vg_instances[seen.y];
    let cluster = vg_clusters[vg_unpack_cluster(seen.x)];
    if vg_raster.bin.w == 0u && vg_bucket(instance, vg_slot(cluster)) != vg_raster.bin.z {
        discard;
    }
    let object = vg_objects[instance.data.x];

    let base = vg_page_base(cluster);
    let corners =
        vg_triangle_placed(base, cluster, vg_unpack_triangle(seen.x), object.model);
    let v0 = vg_vertex(base, cluster, corners[0]);
    let v1 = vg_vertex(base, cluster, corners[1]);
    let v2 = vg_vertex(base, cluster, corners[2]);
    let local = array<vec4<f32>, 3>(
        vec4<f32>(v0.position, 1.0),
        vec4<f32>(v1.position, 1.0),
        vec4<f32>(v2.position, 1.0),
    );
    let sways = vg_sways(instance, cluster);
    let now = vg_raster.wind_time.x;
    let world = array<vec4<f32>, 3>(
        vg_world(object, sways, v0.position, now),
        vg_world(object, sways, v1.position, now),
        vg_world(object, sways, v2.position, now),
    );
    // The same matrix the raster drew with, so the pixel lands where the visibility buffer
    // says it did — jitter and all.
    let clip = array<vec4<f32>, 3>(
        vg_raster.jittered * world[0],
        vg_raster.jittered * world[1],
        vg_raster.jittered * world[2],
    );

    let here = vg_barycentric(clip, vg_ndc(position.xy));
    let across = vg_barycentric(clip, vg_ndc(position.xy + vec2<f32>(1.0, 0.0)));
    let down = vg_barycentric(clip, vg_ndc(position.xy + vec2<f32>(0.0, 1.0)));
    let uv = here.x * v0.uv + here.y * v1.uv + here.z * v2.uv;
    let uv1 = here.x * v0.uv1 + here.y * v1.uv1 + here.z * v2.uv1;
    material_set_gradients(
        (across.x * v0.uv + across.y * v1.uv + across.z * v2.uv) - uv,
        (down.x * v0.uv + down.y * v1.uv + down.z * v2.uv) - uv,
        (across.x * v0.uv1 + across.y * v1.uv1 + across.z * v2.uv1) - uv1,
        (down.x * v0.uv1 + down.y * v1.uv1 + down.z * v2.uv1) - uv1,
    );

    // Where this surface point is now and where the same point on the same model was last
    // frame. The model matrix is the instance's, which is what makes a turning statue's
    // velocity its own rather than the camera's.
    let world_here = here.x * world[0] + here.y * world[1] + here.z * world[2];
    let local_here = here.x * local[0] + here.y * local[1] + here.z * local[2];
    var previous_world = vg_previous[instance.data.x] * local_here;
    if sways {
        // Where the wind had the same point last frame, by last frame's matrix and sway time:
        // the waving is motion, as the vertex path's pre-pass has it.
        var last: VirtualObject;
        last.model = vg_previous[instance.data.x];
        let then = vg_raster.wind_time.y;
        previous_world = here.x * vg_world(last, true, v0.position, then)
            + here.y * vg_world(last, true, v1.position, then)
            + here.z * vg_world(last, true, v2.position, then);
    }
    let current = vg_raster.current * world_here;
    let before = vg_raster.previous * previous_world;
    let drawn = vg_raster.jittered * world_here;

    var out: VgMotionTargets;
    out.velocity = vec4<f32>(current.xy / current.w - before.xy / before.w, 0.0, 1.0);
    out.frag_depth = drawn.z / drawn.w;
    out.depth = pack_depth(out.frag_depth);

    let a = clip[0].xy / clip[0].w;
    let b = clip[1].xy / clip[1].w;
    let c = clip[2].xy / clip[2].w;
    let front = ((b.x - a.x) * (c.y - a.y) - (c.x - a.x) * (b.y - a.y)) > 0.0;
    let normal = here.x * v0.normal + here.y * v1.normal + here.z * v2.normal;
    var n = normalize((object.normal_matrix * vec4<f32>(normal, 0.0)).xyz);
    if !front {
        n = -n;
    }
    if material.maps.x != 0u {
        let tangent = here.x * v0.tangent + here.y * v1.tangent + here.z * v2.tangent;
        let world_tangent = (object.model * vec4<f32>(tangent.xyz, 0.0)).xyz;
        let sampled = material_map(normal_texture, MAP_NORMAL, uv, uv1).xy * 2.0
            - vec2<f32>(1.0);
        let scaled = sampled * material.params.z;
        let t = normalize(world_tangent - n * dot(n, world_tangent));
        let bt = cross(n, t) * v0.tangent.w * select(1.0, -1.0, vg_mirrored(object.model));
        n = normalize(t * scaled.x + bt * scaled.y + n * sqrt(max(1.0 - dot(scaled, scaled), 0.0)));
    }
    // The map is white where the material has none, so this is the factor either way.
    let roughness = material_roughness_factor()
        * material_map(metallic_roughness_texture, MAP_METALLIC_ROUGHNESS, uv, uv1).g;
    out.normal = vec4<f32>(
        octahedral_encode(n),
        clamp(roughness, 0.0, 1.0),
        // The diffusion profile, as index + 1, for the subsurface blur. At a point, because an
        // eye's cornea scatters nothing and the rest of the eyeball does.
        material_subsurface_code_at(uv),
    );
    // The alpha marks a dithered surface's opacity for the outline, as the vertex path's does.
    out.scatter = vec4<f32>(material_scatter_albedo(uv, uv1), 1.0 - vg_object_coverage(object).x);
    return out;
}

// ----- the shadow pass ---------------------------------------------------------------------

// A cascade's depth, drawn from the clusters the traversal kept for that cascade's own view.
//
// Depth only, and the cone test was off for the view that selected these: a caster is drawn
// from both sides, so a cluster whose triangles all face away from the light still writes the
// depth the far side of the object would have. Dropping it would let light through a wall.
//
// The cascade's matrix comes from this pass's own uniform rather than from the light group the
// vertex path binds — see `VirtualRaster.view_proj`.

@vertex
fn vs_vg_shadow(
    @builtin(vertex_index) vertex: u32,
    @builtin(instance_index) slot: u32,
) -> @builtin(position) vec4<f32> {
    return vg_shadow_position(vertex, slot);
}

// Where a caster's vertex lands in the cascade, for both shadow entry points.
fn vg_shadow_position(vertex: u32, slot: u32) -> vec4<f32> {
    if slot >= vg_raster.bin.y {
        return vec4<f32>(0.0, 0.0, 0.0, 1.0);
    }
    let pair = vg_lists[vg_raster.bin.x + slot];
    let cluster = vg_clusters[pair.y];
    let triangle = vertex / 3u;
    if triangle >= cluster.triangle_count {
        return vec4<f32>(0.0, 0.0, 0.0, 1.0);
    }
    let base = vg_page_base(cluster);
    let corners = vg_triangle(base, cluster, triangle);
    let v = vg_vertex(base, cluster, corners[vertex % 3u]);
    let instance = vg_instances[pair.x];
    let object = vg_objects[instance.data.x];
    return vg_clip(
        vg_raster.view_proj,
        object,
        vg_sways(instance, cluster),
        v.position,
        vg_raster.wind_time.x,
    );
}

// A cascade's depth for a frame with a virtual model under an appearance override's opacity:
// the same, with the coverage handed on to a fragment stage that keeps the override's share
// of the map's texels (a still pattern: the light's uniform is this pass's own).
struct VgShadowOut {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) @interpolate(flat) coverage: vec2<f32>,
};

@vertex
fn vs_vg_shadow_dithered(
    @builtin(vertex_index) vertex: u32,
    @builtin(instance_index) slot: u32,
) -> VgShadowOut {
    var out: VgShadowOut;
    out.clip_position = vg_shadow_position(vertex, slot);
    if slot < vg_raster.bin.y {
        let pair = vg_lists[vg_raster.bin.x + slot];
        out.coverage = vg_object_coverage(vg_objects[vg_instances[pair.x].data.x]);
    }
    return out;
}

@fragment
fn fs_vg_shadow_dithered(in: VgShadowOut) {
    if in.coverage.x > 0.0
        && !coverage_keeps(ordered_dither(in.clip_position.xy), 1.0, in.coverage, 0.0) {
        discard;
    }
}

// ----- the material bin (Phase 86a) ----------------------------------------------------------

// The clusters of a cut-out or two-sided material, which the traversal keeps in a bin of their
// own: drawn a material bucket at a time with the material bound, so a cut-out material's
// coverage can be tested where the visibility buffer is written, and a two-sided one's back
// faces kept. Every pass walks the whole bin and keeps only its own bucket's clusters, which
// costs the vertex stage a bucket's worth of early exits per other bucket; a scene's cut-out
// and two-sided materials are few.
struct RasterMaterialOut {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) @interpolate(flat) id: u32,
    @location(1) @interpolate(flat) instance: u32,
    // The appearance coverage, as `RasterOut` carries it.
    @location(2) @interpolate(flat) coverage: vec2<f32>,
    @location(3) uv: vec2<f32>,
    @location(4) uv1: vec2<f32>,
    // Where the point is, for a graph material's mask.
    @location(5) world_position: vec3<f32>,
};

fn vg_material_degenerate() -> RasterMaterialOut {
    var out: RasterMaterialOut;
    out.clip_position = vec4<f32>(0.0, 0.0, 0.0, 1.0);
    out.id = 0u;
    out.instance = 0u;
    return out;
}

// A material-bin vertex, placed by `view_proj` (the camera's or a cascade's), with `phase`
// added to the dither's offset.
fn vg_material_vertex(vertex: u32, slot: u32, view_proj: mat4x4<f32>, phase: f32) -> RasterMaterialOut {
    if slot >= vg_raster.bin.y {
        return vg_material_degenerate();
    }
    let pair = vg_lists[vg_raster.bin.x + slot];
    let cluster = vg_clusters[pair.y];
    let instance = vg_instances[pair.x];
    let material_slot = vg_slot(cluster);
    let triangle = vertex / 3u;
    // This pass draws one bucket's clusters of the bin.
    if triangle >= cluster.triangle_count
        || vg_bucket(instance, material_slot) != vg_raster.bin.w {
        return vg_material_degenerate();
    }
    let base = vg_page_base(cluster);
    let object = vg_objects[instance.data.x];
    let corners = vg_triangle_placed(base, cluster, triangle, object.model);
    let v = vg_vertex(base, cluster, corners[vertex % 3u]);
    let world = vg_world(
        object,
        vg_slot_has(instance.slots.z, material_slot),
        v.position,
        vg_raster.wind_time.x,
    );
    var out: RasterMaterialOut;
    out.clip_position = view_proj * world;
    out.id = vg_pack_id(pair.y, triangle);
    out.instance = pair.x;
    out.coverage = vg_object_coverage(object) + vec2<f32>(0.0, phase);
    out.uv = v.uv;
    out.uv1 = v.uv1;
    out.world_position = world.xyz;
    return out;
}

@vertex
fn vs_vg_raster_material(
    @builtin(vertex_index) vertex: u32,
    @builtin(instance_index) slot: u32,
) -> RasterMaterialOut {
    return vg_material_vertex(vertex, slot, frame.view_proj, f32(frame.debug.y));
}

@vertex
fn vs_vg_shadow_material(
    @builtin(vertex_index) vertex: u32,
    @builtin(instance_index) slot: u32,
) -> RasterMaterialOut {
    // A cascade's dither is a still pattern, as `vs_vg_shadow_dithered`'s is.
    return vg_material_vertex(vertex, slot, vg_raster.view_proj, 0.0);
}

fn vg_material_covers(in: RasterMaterialOut) -> bool {
    return vg_covers(in.clip_position, in.world_position, in.uv, in.uv1);
}

fn vg_material_dither_keeps(in: RasterMaterialOut) -> bool {
    return vg_dither_keeps(in.clip_position, in.coverage);
}

@fragment
fn fs_vg_raster_masked(in: RasterMaterialOut) -> @location(0) vec2<u32> {
    if !vg_material_covers(in) || !vg_material_dither_keeps(in) {
        discard;
    }
    return vec2<u32>(in.id, in.instance);
}

@fragment
fn fs_vg_raster_two_sided(in: RasterMaterialOut) -> @location(0) vec2<u32> {
    if !vg_material_dither_keeps(in) {
        discard;
    }
    return vec2<u32>(in.id, in.instance);
}

@fragment
fn fs_vg_shadow_masked(in: RasterMaterialOut) {
    if !vg_material_covers(in) || !vg_material_dither_keeps(in) {
        discard;
    }
}

// The scene a ray can see (ray_scene.rs): the geometry arena, the material table and the
// acceleration structures, and what to do with a hit.
//
// The forward shader knows what it is drawing: a mesh is bound, a material is bound, the
// vertex shader interpolated the normal. A ray knows none of that. It comes back with an
// instance, a primitive and two barycentrics, and everything else has to be looked up:
//
//   instance -> RayObject -> the mesh's place in the arena and the material's slot
//   primitive + arena -> the triangle's three vertices
//   barycentrics -> the normal, tangent and UVs at the hit
//   material slot -> the factors, and the texture slots to sample the maps from
//
// `ray_hit_surface` does that and hands back the same values `shade_lit` works from;
// `shade_hit` lights them with the main light and a shadow ray, the extra directional lights,
// the clustered lights where the hit is inside the view frustum, and ambient light from the
// probes or the sky. Included after `common/lighting.wgsl`, whose bind group 0 it reads.
//
// Only built where the device has ray queries (`RAY_QUERY`).

enable wgpu_ray_query;
enable wgpu_binding_array;

// Must match `RayObject` in ray_scene.rs.
struct RayObject {
    vertex_offset: u32,
    index_offset: u32,
    material: u32,
    // Bit 0: masked, so a candidate hit is alpha tested. Bit 1: double sided.
    flags: u32,
    previous_model: mat4x4<f32>,
};

const RAY_OBJECT_MASKED: u32 = 1u;
const RAY_OBJECT_DOUBLE_SIDED: u32 = 2u;

// Must match `RayMaterial` in ray_scene.rs.
struct RayMaterial {
    base_color: vec4<f32>,
    // rgb: emissive, w: alpha cutoff
    emissive: vec4<f32>,
    // x: metallic, y: roughness, z: normal scale, w: occlusion strength
    params: vec4<f32>,
    // Texture slots: base colour, normal, metallic-roughness, occlusion.
    textures: vec4<u32>,
    // x: the emissive slot, y: a bit per map using the second UV set, z: the template,
    // w: 1 when double sided
    extra: vec4<u32>,
    // Global material parameters, as slot + 1 (0: none): x base colour, y roughness,
    // z emissive. The same codes the rasterized path uses.
    parameters: vec4<u32>,
};

// What `textures`/`extra.x` hold where the material has no map of that kind.
const RAY_NO_TEXTURE: u32 = 0xffffffffu;
// MaterialTemplate in ackee_scene::format, as `extra.z`.
const RAY_TEMPLATE_UNLIT: u32 = 1u;

// Floats per arena vertex (ARENA_VERTEX_FLOATS in ray_scene.rs).
const RAY_VERTEX_FLOATS: u32 = 14u;

@group(1) @binding(0) var<storage, read> ray_vertices: array<f32>;
@group(1) @binding(1) var<storage, read> ray_indices: array<u32>;
@group(1) @binding(2) var<storage, read> ray_objects: array<RayObject>;
@group(1) @binding(3) var<storage, read> ray_materials: array<RayMaterial>;
@group(1) @binding(4) var ray_textures: binding_array<texture_2d<f32>>;
@group(1) @binding(5) var ray_sampler: sampler;
@group(1) @binding(6) var ray_scene: acceleration_structure;

#define PARAMETERS_STORAGE
#include "common/parameters.wgsl"

struct RayVertex {
    position: vec3<f32>,
    normal: vec3<f32>,
    uv: vec2<f32>,
    tangent: vec4<f32>,
    uv1: vec2<f32>,
};

fn ray_vertex(index: u32) -> RayVertex {
    let at = index * RAY_VERTEX_FLOATS;
    var v: RayVertex;
    v.position = vec3<f32>(ray_vertices[at], ray_vertices[at + 1u], ray_vertices[at + 2u]);
    v.normal = vec3<f32>(ray_vertices[at + 3u], ray_vertices[at + 4u], ray_vertices[at + 5u]);
    v.uv = vec2<f32>(ray_vertices[at + 6u], ray_vertices[at + 7u]);
    v.tangent = vec4<f32>(
        ray_vertices[at + 8u],
        ray_vertices[at + 9u],
        ray_vertices[at + 10u],
        ray_vertices[at + 11u],
    );
    v.uv1 = vec2<f32>(ray_vertices[at + 12u], ray_vertices[at + 13u]);
    return v;
}

// The three vertex indices of a triangle. A BLAS is built with `first_vertex`, so the indices
// the arena holds are mesh-local and the mesh's own offset goes back on here.
fn ray_triangle(object: RayObject, primitive: u32) -> vec3<u32> {
    let at = object.index_offset + primitive * 3u;
    return vec3<u32>(
        ray_indices[at] + object.vertex_offset,
        ray_indices[at + 1u] + object.vertex_offset,
        ray_indices[at + 2u] + object.vertex_offset,
    );
}

#ifdef MEGA_GEOMETRY
// RTX Mega Geometry (mega_geometry.rs): a virtual model traced through its cluster BLAS. Its
// CLAS were built straight from the resident page buffer, each with its cluster's row in the
// cluster table as its geometry index, so a hit goes
//
//   geometry index -> RayCluster -> the page slot's vertices and one-byte indices
//
// where an ordinary mesh goes object -> arena range -> vertices. The object's
// `index_offset` and `vertex_offset` are where its materials start in the same table and how
// many there are; a cluster's own material indexes them.
struct RayCluster {
    // The cluster's first vertex float in the page buffer (a material row: the material's slot).
    vertex: u32,
    // The cluster's first triangle word: one-byte local indices, four a word.
    triangles: u32,
    // The asset's own material index.
    material: u32,
    pad: u32,
};

const RAY_OBJECT_CLUSTERS: u32 = 4u;

@group(1) @binding(8) var<storage, read> ray_pages: array<u32>;
@group(1) @binding(9) var<storage, read> ray_clusters: array<RayCluster>;

// A vertex in the page buffer, laid out as the arena lays one.
fn ray_page_vertex(at: u32) -> RayVertex {
    var v: RayVertex;
    v.position = vec3<f32>(
        bitcast<f32>(ray_pages[at]),
        bitcast<f32>(ray_pages[at + 1u]),
        bitcast<f32>(ray_pages[at + 2u]),
    );
    v.normal = vec3<f32>(
        bitcast<f32>(ray_pages[at + 3u]),
        bitcast<f32>(ray_pages[at + 4u]),
        bitcast<f32>(ray_pages[at + 5u]),
    );
    v.uv = vec2<f32>(bitcast<f32>(ray_pages[at + 6u]), bitcast<f32>(ray_pages[at + 7u]));
    v.tangent = vec4<f32>(
        bitcast<f32>(ray_pages[at + 8u]),
        bitcast<f32>(ray_pages[at + 9u]),
        bitcast<f32>(ray_pages[at + 10u]),
        bitcast<f32>(ray_pages[at + 11u]),
    );
    v.uv1 = vec2<f32>(bitcast<f32>(ray_pages[at + 12u]), bitcast<f32>(ray_pages[at + 13u]));
    return v;
}

// Where one corner of a cluster's triangles starts in the page buffer: byte `corner` of the
// cluster's index bytes is a vertex of the cluster.
fn ray_cluster_corner(cluster: RayCluster, corner: u32) -> u32 {
    let word = ray_pages[cluster.triangles + (corner >> 2u)];
    let local = (word >> ((corner & 3u) * 8u)) & 0xffu;
    return cluster.vertex + local * RAY_VERTEX_FLOATS;
}

struct RayCorners {
    v0: RayVertex,
    v1: RayVertex,
    v2: RayVertex,
};

// The three vertices of the triangle a hit landed on, from the arena or from a page.
fn ray_hit_corners(object: RayObject, geometry: u32, primitive: u32) -> RayCorners {
    var out: RayCorners;
    if (object.flags & RAY_OBJECT_CLUSTERS) != 0u {
        let cluster = ray_clusters[geometry];
        let first = primitive * 3u;
        out.v0 = ray_page_vertex(ray_cluster_corner(cluster, first));
        out.v1 = ray_page_vertex(ray_cluster_corner(cluster, first + 1u));
        out.v2 = ray_page_vertex(ray_cluster_corner(cluster, first + 2u));
    } else {
        let tri = ray_triangle(object, primitive);
        out.v0 = ray_vertex(tri.x);
        out.v1 = ray_vertex(tri.y);
        out.v2 = ray_vertex(tri.z);
    }
    return out;
}

// The material table slot a hit shades with: a cluster's own, through its model's list, and the
// object's where there is none.
fn ray_hit_material(object: RayObject, geometry: u32) -> u32 {
    if (object.flags & RAY_OBJECT_CLUSTERS) != 0u {
        let index = ray_clusters[geometry].material;
        if index < object.vertex_offset {
            return ray_clusters[object.index_offset + index].vertex;
        }
    }
    return object.material;
}
#endif

// A map's UV set, the way `map_uv` picks one in the forward shader.
fn ray_map_uv(material: RayMaterial, map: u32, uv: vec2<f32>, uv1: vec2<f32>) -> vec2<f32> {
    return select(uv, uv1, (material.extra.y & map) != 0u);
}

// A material map, or `fallback` where the material has none. `mip` comes from the ray cone:
// a compute shader has no derivatives, so the level is worked out rather than inferred.
fn ray_map(slot: u32, uv: vec2<f32>, mip: f32, fallback: vec4<f32>) -> vec4<f32> {
    if slot == RAY_NO_TEXTURE {
        return fallback;
    }
    return textureSampleLevel(ray_textures[slot], ray_sampler, uv, mip);
}

// What a ray met.
struct RayHit {
    hit: bool,
    // Distance along the ray.
    t: f32,
    // The instance's ray object.
    object: u32,
    primitive: u32,
#ifdef MEGA_GEOMETRY
    // The geometry index: a cluster's row in the cluster table on a cluster BLAS.
    geometry: u32,
#endif
    barycentrics: vec2<f32>,
    object_to_world: mat4x3<f32>,
    world_to_object: mat4x3<f32>,
    front_facing: bool,
};

// Whether a candidate hit on a masked material passes its alpha test. Only a masked
// material's geometry reaches here: every other material's BLAS is built opaque (Phase 28h),
// and a ray commits a hit on it without a candidate. Where the masked mesh has an opacity
// micromap, only the micro-triangles its bake could not decide do. The flag is still checked,
// for the structures that are not marked (RTX Mega Geometry's clusters, ACKEE_RAY_OPAQUE_GEOMETRY).
//
// The alpha is read at mip RAY_ALPHA_MIP (8.0 below), which must match
// `ackee_geometry::micromap::RAY_ALPHA_MIP`: the micromap is baked from that level.
#ifdef MEGA_GEOMETRY
fn ray_alpha_passes(object_index: u32, geometry: u32, primitive: u32, barycentrics: vec2<f32>) -> bool {
    let object = ray_objects[object_index];
    if (object.flags & RAY_OBJECT_MASKED) == 0u {
        return true;
    }
    let material = ray_materials[ray_hit_material(object, geometry)];
    let corners = ray_hit_corners(object, geometry, primitive);
    let w = vec3<f32>(1.0 - barycentrics.x - barycentrics.y, barycentrics.x, barycentrics.y);
    let uv = corners.v0.uv * w.x + corners.v1.uv * w.y + corners.v2.uv * w.z;
    let uv1 = corners.v0.uv1 * w.x + corners.v1.uv1 * w.y + corners.v2.uv1 * w.z;
    let map = ray_map(material.textures.x, ray_map_uv(material, 1u, uv, uv1), 8.0, vec4<f32>(1.0));
    return map.a * material.base_color.a >= material.emissive.w;
}
#else
fn ray_alpha_passes(object_index: u32, primitive: u32, barycentrics: vec2<f32>) -> bool {
    let object = ray_objects[object_index];
    if (object.flags & RAY_OBJECT_MASKED) == 0u {
        return true;
    }
    let material = ray_materials[object.material];
    let tri = ray_triangle(object, primitive);
    let w = vec3<f32>(1.0 - barycentrics.x - barycentrics.y, barycentrics.x, barycentrics.y);
    let uv = ray_vertex(tri.x).uv * w.x + ray_vertex(tri.y).uv * w.y + ray_vertex(tri.z).uv * w.z;
    let uv1 = ray_vertex(tri.x).uv1 * w.x + ray_vertex(tri.y).uv1 * w.y + ray_vertex(tri.z).uv1 * w.z;
    // The coarsest mip: an alpha test only has to know roughly how opaque the texel is, and a
    // candidate hit is the hot path.
    let map = ray_map(material.textures.x, ray_map_uv(material, 1u, uv, uv1), 8.0, vec4<f32>(1.0));
    return map.a * material.base_color.a >= material.emissive.w;
}
#endif

#ifdef RAY_COUNT_CANDIDATES
// The candidate hits the traces made so far gave the shader (`trace_rays.wgsl`, for the tests
// that count what opaque geometry and opacity micromaps take off the alpha test).
var<private> ray_candidates: u32;
#endif

// The ray flags every query here starts from: none. On a device made with opacity micromaps
// (OPACITY_MICROMAPS, Phase 28h) the same zero is read from a private variable rather than
// written as a constant, which makes every shader that traces a module of its own there.
// NVIDIA's Vulkan driver keeps the pipelines it compiles on disk, one cache per executable,
// keyed without the device's extensions: a pipeline it compiled on a device made without
// `VK_EXT_opacity_micromap` it hands to one made with it, where the traversal reads all but a
// few micro-triangles as unknown (seen with driver 617.14 on an RTX 4070). Every hit is still
// right -- the alpha test answers the unknown ones -- but most of what the micromaps take off
// the shader is back on it, and which process happened to compile a shader first decides it.
// With modules of their own, the two kinds of device never share a compiled pipeline.
#ifdef OPACITY_MICROMAPS
var<private> ray_query_flags: u32 = 0u;
#else
const ray_query_flags: u32 = 0u;
#endif

// Traces the scene. Masked materials are alpha tested at each candidate, which is why the
// query is driven by hand rather than left to `rayQueryProceed` alone.
fn ray_trace(origin: vec3<f32>, direction: vec3<f32>, tmin: f32, tmax: f32) -> RayHit {
    var rq: ray_query;
    rayQueryInitialize(&rq, ray_scene, RayDesc(ray_query_flags, 0xffu, tmin, tmax, origin, direction));
    loop {
        if !rayQueryProceed(&rq) {
            break;
        }
        let candidate = rayQueryGetCandidateIntersection(&rq);
#ifdef RAY_COUNT_CANDIDATES
        ray_candidates += 1u;
#endif
#ifdef MEGA_GEOMETRY
        if candidate.kind == RAY_QUERY_INTERSECTION_TRIANGLE
            && ray_alpha_passes(candidate.instance_custom_data, candidate.geometry_index, candidate.primitive_index, candidate.barycentrics)
        {
#else
        if candidate.kind == RAY_QUERY_INTERSECTION_TRIANGLE
            && ray_alpha_passes(candidate.instance_custom_data, candidate.primitive_index, candidate.barycentrics)
        {
#endif
            rayQueryConfirmIntersection(&rq);
        }
    }
    let committed = rayQueryGetCommittedIntersection(&rq);
    var out: RayHit;
    out.hit = committed.kind == RAY_QUERY_INTERSECTION_TRIANGLE;
    out.t = committed.t;
    out.object = committed.instance_custom_data;
    out.primitive = committed.primitive_index;
#ifdef MEGA_GEOMETRY
    out.geometry = committed.geometry_index;
#endif
    out.barycentrics = committed.barycentrics;
    out.object_to_world = committed.object_to_world;
    out.world_to_object = committed.world_to_object;
    out.front_facing = committed.front_face;
    return out;
}

// Whether anything at all stands between `origin` and a point `distance` away along
// `direction`. Used for the shadow ray at a hit, where only occlusion matters: so the first hit
// that counts ends the search (RAY_FLAG_TERMINATE_ON_FIRST_HIT) rather than the closest being
// looked for, which answers the same question sooner.
fn ray_occluded(origin: vec3<f32>, direction: vec3<f32>, tmin: f32, distance: f32) -> bool {
    var rq: ray_query;
    rayQueryInitialize(
        &rq,
        ray_scene,
        RayDesc(RAY_FLAG_TERMINATE_ON_FIRST_HIT | ray_query_flags, 0xffu, tmin, distance, origin, direction),
    );
    loop {
        if !rayQueryProceed(&rq) {
            break;
        }
        let candidate = rayQueryGetCandidateIntersection(&rq);
#ifdef MEGA_GEOMETRY
        if candidate.kind == RAY_QUERY_INTERSECTION_TRIANGLE
            && ray_alpha_passes(candidate.instance_custom_data, candidate.geometry_index, candidate.primitive_index, candidate.barycentrics)
        {
#else
        if candidate.kind == RAY_QUERY_INTERSECTION_TRIANGLE
            && ray_alpha_passes(candidate.instance_custom_data, candidate.primitive_index, candidate.barycentrics)
        {
#endif
            rayQueryConfirmIntersection(&rq);
        }
    }
    return rayQueryGetCommittedIntersection(&rq).kind == RAY_QUERY_INTERSECTION_TRIANGLE;
}

// The surface at a hit, in the same terms `shade_lit` works from.
struct RaySurface {
    position: vec3<f32>,
    // The shading normal, flipped for a back face on a double-sided material.
    normal: vec3<f32>,
    // The triangle's own normal, for offsetting shadow rays.
    geometric_normal: vec3<f32>,
    albedo: vec3<f32>,
    metallic: f32,
    roughness: f32,
    occlusion: f32,
    emissive: vec3<f32>,
    unlit: bool,
    // How far the ray travelled to reach it, which is what the shadow ray's offset scales by.
    distance: f32,
    // Where this point stood last frame, for reprojecting the reflection.
    previous_position: vec3<f32>,
};

// The mip a hit samples its maps at, from the ray cone: a ray that has travelled further, or
// spread wider, covers more texels. `spread` is the cone's half-angle in radians.
fn ray_cone_mip(slot: u32, uv_area: f32, world_area: f32, t: f32, spread: f32) -> f32 {
    if slot == RAY_NO_TEXTURE {
        return 0.0;
    }
    let size = vec2<f32>(textureDimensions(ray_textures[slot], 0));
    // Texels across a metre of the surface, from the triangle's UV area against its area.
    let density = sqrt(max(uv_area, 1e-12) / max(world_area, 1e-12)) * max(size.x, size.y);
    // The cone's width where it lands, in metres.
    let width = max(2.0 * t * spread, 1e-4);
    return clamp(log2(width * density), 0.0, 12.0);
}

fn ray_hit_surface(hit: RayHit, direction: vec3<f32>, spread: f32) -> RaySurface {
    let object = ray_objects[hit.object];
#ifdef MEGA_GEOMETRY
    let material = ray_materials[ray_hit_material(object, hit.geometry)];
    let corners = ray_hit_corners(object, hit.geometry, hit.primitive);
    let v0 = corners.v0;
    let v1 = corners.v1;
    let v2 = corners.v2;
#else
    let material = ray_materials[object.material];
    let tri = ray_triangle(object, hit.primitive);
    let v0 = ray_vertex(tri.x);
    let v1 = ray_vertex(tri.y);
    let v2 = ray_vertex(tri.z);
#endif
    let w = vec3<f32>(1.0 - hit.barycentrics.x - hit.barycentrics.y, hit.barycentrics.x, hit.barycentrics.y);

    let local = v0.position * w.x + v1.position * w.y + v2.position * w.z;
    let uv = v0.uv * w.x + v1.uv * w.y + v2.uv * w.z;
    let uv1 = v0.uv1 * w.x + v1.uv1 * w.y + v2.uv1 * w.z;

    var out: RaySurface;
    out.distance = hit.t;
    out.position = hit.object_to_world * vec4<f32>(local, 1.0);
    // The previous transform is the object's whole model matrix, so the point goes back into
    // object space first. A static object lands on itself, which is what the denoiser wants.
    let object_space = hit.world_to_object * vec4<f32>(out.position, 1.0);
    out.previous_position = (object.previous_model * vec4<f32>(object_space, 1.0)).xyz;

    // Normals go through the inverse transpose; `world_to_object` is that inverse, so its
    // transpose is the matrix wanted, which is what multiplying from the left does.
    let smooth_normal = v0.normal * w.x + v1.normal * w.y + v2.normal * w.z;
    var n = normalize(smooth_normal * mat3x3<f32>(
        hit.world_to_object[0],
        hit.world_to_object[1],
        hit.world_to_object[2],
    ));
    let e1 = (hit.object_to_world * vec4<f32>(v1.position - v0.position, 0.0));
    let e2 = (hit.object_to_world * vec4<f32>(v2.position - v0.position, 0.0));
    // An instance whose transform mirrors the mesh (a negative determinant) winds its
    // triangles the other way in the world: two edges' cross product points into the surface
    // there, and the bitangent a tangent's `w` stands for points the other way too.
    let handed = select(
        1.0,
        -1.0,
        determinant(mat3x3<f32>(
            hit.object_to_world[0],
            hit.object_to_world[1],
            hit.object_to_world[2],
        )) < 0.0,
    );
    let face = cross(e1, e2) * handed;
    let world_area = length(face) * 0.5;
    var geometric = normalize(face);
    // A back face on a double-sided material shades with both normals flipped; on a
    // single-sided one the ray has gone through the inside of something and the flip is what
    // keeps the shading from turning black.
    if dot(geometric, direction) > 0.0 {
        geometric = -geometric;
        n = -n;
    }
    out.geometric_normal = geometric;

    let uv_edge1 = v1.uv - v0.uv;
    let uv_edge2 = v2.uv - v0.uv;
    let uv_area = abs(uv_edge1.x * uv_edge2.y - uv_edge1.y * uv_edge2.x) * 0.5;

    let base_uv = ray_map_uv(material, 1u, uv, uv1);
    let base_mip = ray_cone_mip(material.textures.x, uv_area, world_area, hit.t, spread);
    let base = ray_map(material.textures.x, base_uv, base_mip, vec4<f32>(1.0)) * material.base_color
        * material_parameter(material.parameters.x);
    out.albedo = base.rgb;

    let mr_uv = ray_map_uv(material, 4u, uv, uv1);
    let mr_mip = ray_cone_mip(material.textures.z, uv_area, world_area, hit.t, spread);
    let mr = ray_map(material.textures.z, mr_uv, mr_mip, vec4<f32>(1.0));
    out.metallic = clamp(material.params.x * mr.b, 0.0, 1.0);
    out.roughness = clamp(material.params.y * material_parameter(material.parameters.y).x * mr.g, 0.04, 1.0);

    let occlusion_uv = ray_map_uv(material, 8u, uv, uv1);
    let occlusion_mip = ray_cone_mip(material.textures.w, uv_area, world_area, hit.t, spread);
    let occlusion_map = ray_map(material.textures.w, occlusion_uv, occlusion_mip, vec4<f32>(1.0)).r;
    out.occlusion = mix(1.0, occlusion_map, clamp(material.params.w, 0.0, 1.0));

    let emissive_uv = ray_map_uv(material, 16u, uv, uv1);
    let emissive_mip = ray_cone_mip(material.extra.x, uv_area, world_area, hit.t, spread);
    out.emissive = material.emissive.rgb
        * material_parameter(material.parameters.z).rgb
        * ray_map(material.extra.x, emissive_uv, emissive_mip, vec4<f32>(1.0)).rgb;

    // The normal map, with the interpolated tangent. A reflection at a distance rarely needs
    // it, but a tiled floor without it reflects as a mirror instead of as tiles.
    if material.textures.y != RAY_NO_TEXTURE {
        let tangent = v0.tangent * w.x + v1.tangent * w.y + v2.tangent * w.z;
        let world_tangent = normalize(hit.object_to_world * vec4<f32>(tangent.xyz, 0.0));
        let normal_uv = ray_map_uv(material, 2u, uv, uv1);
        let normal_mip = ray_cone_mip(material.textures.y, uv_area, world_area, hit.t, spread);
        let sampled = ray_map(material.textures.y, normal_uv, normal_mip, vec4<f32>(0.5, 0.5, 1.0, 1.0)).xy
            * 2.0 - vec2<f32>(1.0);
        let scaled = sampled * material.params.z;
        let t = normalize(world_tangent - n * dot(n, world_tangent));
        let b = cross(n, t) * tangent.w * handed;
        n = normalize(t * scaled.x + b * scaled.y + n * sqrt(max(1.0 - dot(scaled, scaled), 0.0)));
    }
    out.normal = n;
    out.unlit = material.extra.z == RAY_TEMPLATE_UNLIT;
    return out;
}

// Whether a world point is inside the camera's frustum, which is where the light clusters
// hold anything: the cluster grid is built for the view, so a hit behind the camera would
// read some other part of the screen's lights.
fn ray_inside_view(position: vec3<f32>) -> bool {
    let clip = frame.view_proj * vec4<f32>(position, 1.0);
    if clip.w <= 0.0 {
        return false;
    }
    let ndc = clip.xyz / clip.w;
    return all(abs(ndc.xy) <= vec2<f32>(1.0)) && ndc.z >= 0.0 && ndc.z <= 1.0;
}

// The light leaving a hit toward the ray it came in on: the main light behind a shadow ray,
// the extra directional lights, the clustered lights where the cluster grid covers the point,
// the ambient light the probes or the sky give, and whatever the surface emits.
//
// Deliberately not here: a second bounce. A reflected surface's own reflection comes from the
// probes and the sky, so two mirrors facing each other show one bounce and then the room.
fn shade_hit(surface: RaySurface, direction: vec3<f32>) -> vec3<f32> {
    if surface.unlit {
        return surface.albedo + surface.emissive;
    }
    let v = -direction;
    let n = surface.normal;
    let f0 = mix(vec3<f32>(0.04), surface.albedo, surface.metallic);
    var color = surface.emissive;

    // The main light, with a shadow ray in place of the shadow maps: a cascade covers the
    // camera's view and a reflection may be looking somewhere else entirely.
    let l = -frame.light_direction.xyz;
    let n_dot_l = dot(n, l);
    if n_dot_l > 0.0 && any(frame.light_color.rgb > vec3<f32>(0.0)) {
        var shadow = 1.0;
        if frame.shadow_params.x >= 0.5 {
            // The offset grows with how far the ray came: a hit fifty metres out is a hit
            // whose position is only good to a few millimetres, and a shadow ray that starts
            // inside its own triangle is the speckled acne that gave ray tracing its
            // reputation. A thousandth of the distance is the usual rule and is what a large
            // flat floor needs to come out clean.
            let bias = 0.01 + surface.distance * 0.001;
            let offset = surface.position + surface.geometric_normal * bias;
            shadow = select(1.0, 0.0, ray_occluded(offset, l, bias, 1e4));
        }
        if shadow > 0.0 {
            color += light_contribution(
                n, v, l, frame.light_color.rgb * shadow,
                surface.albedo, surface.metallic, surface.roughness, f0,
            );
        }
    }
    for (var i = 0u; i < frame.light_counts.x; i++) {
        let direction_i = -frame.extra_directions[i].xyz;
        color += light_contribution(
            n, v, direction_i, frame.extra_colors[i].rgb,
            surface.albedo, surface.metallic, surface.roughness, f0,
        );
    }
    // The point and spot lights. Inside the camera's frustum the cluster grid is exactly the
    // list of lights that reach this point, and reading it is a few texels. Outside it there
    // is no grid -- it was built for the view -- and a reflection or a probe ray spends most of
    // its time out there, so the frame's lights are walked instead. That is O(lights) at a hit
    // rather than O(lights in a cluster), which is the price of lighting what the camera
    // cannot see; the roadmap's plan was to light nothing there, and a room lit by one lamp
    // showed what that costs (the probes held four fifths of the light the path tracer found).
    // The list is the frame's own: lights whose range reaches the view at all.
    if ray_inside_view(surface.position) {
        let clip = frame.view_proj * vec4<f32>(surface.position, 1.0);
        let ndc = clip.xy / clip.w;
        // `cluster_of` wants a pixel, which is what the fragment shader hands it.
        let pixel = vec4<f32>(
            (ndc.x * 0.5 + 0.5) / frame.screen.x,
            (0.5 - ndc.y * 0.5) / frame.screen.y,
            0.0,
            1.0,
        );
        let range = cluster_range(cluster_of(pixel, surface.position));
        for (var i = 0u; i < range.y; i++) {
            let light = local_light(cluster_light(range.x + i));
            color += local_light_contribution(
                light, surface.position, n, v,
                surface.albedo, surface.metallic, surface.roughness, f0,
            );
        }
    } else {
        for (var i = 0u; i < frame.light_counts.y; i++) {
            let light = local_light(i);
            // The range check the cluster grid would have done.
            if distance(light.position_range.xyz, surface.position) > light.position_range.w {
                continue;
            }
            color += local_light_contribution(
                light, surface.position, n, v,
                surface.albedo, surface.metallic, surface.roughness, f0,
            );
        }
    }

    // Ambient light: the dynamic probes where they reach, the baked volume otherwise, and the
    // sky behind both. A hit's own specular is the prefiltered environment -- tracing a second
    // ray for it is where this stops.
    let n_dot_v = max(dot(n, v), 1e-4);
    let fresnel = f0 + (max(vec3<f32>(1.0 - surface.roughness), f0) - f0) * pow(1.0 - n_dot_v, 5.0);
    let irradiance = ray_ambient_irradiance(surface.position, n);
    let diffuse = irradiance * surface.albedo * (vec3<f32>(1.0) - fresnel) * (1.0 - surface.metallic);
    var specular = frame.ambient_color.rgb * f0 * 0.5;
    if frame.environment.x > 0.0 {
        let prefiltered = textureSampleLevel(
            environment_specular, environment_sampler,
            env_dir(reflect(-v, n)), surface.roughness * frame.environment.y,
        ).rgb * frame.environment_tint.rgb;
        let brdf = textureSampleLevel(brdf_lut, environment_sampler, vec2<f32>(n_dot_v, surface.roughness), 0.0).rg;
        specular = prefiltered * (f0 * brdf.x + brdf.y) * frame.environment.x;
    }
    let probed = probe_reflection(surface.position, reflect(-v, n), surface.roughness);
    if probed.a > 0.0 {
        let brdf = textureSampleLevel(brdf_lut, environment_sampler, vec2<f32>(n_dot_v, surface.roughness), 0.0).rg;
        specular = mix(specular, probed.rgb * (f0 * brdf.x + brdf.y), probed.a);
    }
    return color + (diffuse + specular) * surface.occlusion;
}

// Irradiance / PI at a hit: the dynamic probes where they reach, else the baked volume, else
// the sky. The same order the forward shader's ambient light follows.
fn ray_ambient_irradiance(position: vec3<f32>, n: vec3<f32>) -> vec3<f32> {
    let sky = ambient_sky(n);
    let dynamic = ddgi_irradiance(position, n, n);
    if dynamic.a > 0.0 {
        return mix(sky, dynamic.rgb, dynamic.a);
    }
    let baked = probe_light(position, n);
    return mix(sky, baked.rgb, baked.a);
}

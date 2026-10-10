// The frame's lights and the shading they do, shared by the forward shader and lit particles:
// the frame uniform (bind group 0), the clustered point and spot lights, shadow maps, image-based
// lighting, light probes and screen-space ambient occlusion, with the Cook-Torrance GGX terms and
// the ambient light functions built on them.

struct Frame {
    view_proj: mat4x4<f32>,
    camera_position: vec4<f32>,
    // xyz: direction the light travels (world space)
    light_direction: vec4<f32>,
    // rgb: color * intensity
    light_color: vec4<f32>,
    ambient_color: vec4<f32>,
    // The main light's shadow cascades (SHADOW_CASCADES in shadows.rs).
    cascade_view_proj: array<mat4x4<f32>, 4>,
    // Per cascade: x where it ends (view depth), y world-space texel size, z depth range
    cascade_params: array<vec4<f32>, 4>,
    // x: shadows on (0/1), y: cascades, z: 1 / cascade map size, w: 1 / spot and point map size
    shadow_params: vec4<f32>,
    camera_forward: vec4<f32>,
    // x: near distance, y: slices per unit of ln(depth / near), z: tiles per pixel across,
    // w: tiles per pixel down
    cluster_params: vec4<f32>,
    // x: extra directional lights, y: local lights, z: decals, w: bit 0 when the decals are
    // binned into the clusters, bit 1 when the fog volumes are (both only under a perspective
    // camera; otherwise every one is walked)
    light_counts: vec4<u32>,
    // Directional lights after the main one: direction they travel, and color * intensity.
    extra_directions: array<vec4<f32>, 3>,
    extra_colors: array<vec4<f32>, 3>,
    // The environment's irradiance / PI as L2 spherical harmonics (rgb).
    sh: array<vec4<f32>, 9>,
    // x: sky intensity (0 without an environment), y: the specular cube map's last mip,
    // z: the sky's rotation around +Y in radians (Phase 50), w: how much of the image sky
    // lights a frame that has a computed sky too, 0 to 1 (Phase 50d)
    environment: vec4<f32>,
    // The light probe volume: first probe (w: 1 when there is a volume), distance between
    // probes, probes along each axis.
    probe_min: vec4<f32>,
    probe_cell: vec4<f32>,
    probe_counts: vec4<u32>,
    // x: 1 / width, y: 1 / height, z: 1 when screen-space ambient occlusion is on,
    // w: the roughness past which the screen-space trace stops counting (0 when off)
    screen: vec4<f32>,
    // x: the roughness past which the ray-traced reflections stop counting (0 when they are
    // off), y: 1 / the traced width, z: 1 / the traced height
    reflections: vec4<f32>,
    // x: the debug view (DebugView in renderer.rs; 0 draws the scene)
    debug: vec4<u32>,
    // x: how wide the sun's penumbra grows per metre between a surface and what shadows it
    // (0: hard shadows), y: 1 when a local light's radius softens its shadow, z: how far the
    // contact shadows march, in metres (0: off), w: the near plane of a local light's shadow
    // projection, which turns its depth back into metres.
    soft_shadows: vec4<f32>,
    // x: 1 when a procedural sky lights the scene, y: how far the aerial-perspective froxels
    // reach in world units, z: the mip of the sky-view table the ambient light reads, w: the
    // last mip there is
    atmosphere: vec4<f32>,
    // x: the fog's density, y: the height it is quoted at, z: how fast it thins going up,
    // w: how forward it scatters
    fog: vec4<f32>,
    // rgb: what the fog scatters, w: how far the froxels reach in world units (0: no fog)
    fog_albedo: vec4<f32>,
    // x and y: which way the wind blows (horizontal and unit length), z: how fast, in meters
    // a second, w: how strong the gust on top of it is now
    wind: vec4<f32>,
    // x: this frame's wind time in seconds, y: last frame's (the pre-pass's)
    wind_time: vec4<f32>,
    // The surface-state window (surface_state.rs): x and y the (-X, -Z) corner in world
    // space, z metres a texel, w texels across. All zero when the scene has no surface state,
    // and w is what every shader tests before it reads a texel of it.
    surface: vec4<f32>,
    // x: the seconds the puddles ripple at, y: how hard it is raining, 0 to 1 (0: not),
    // z: 1 while snow is falling
    surface_weather: vec4<f32>,
    // The cloud deck (clouds.rs), as `common/clouds.wgsl` unpacks it. All zero with no
    // clouds, and `cloud_slab.w` is the switch every cloud term tests.
    cloud_slab: vec4<f32>,
    cloud_weather: vec4<f32>,
    cloud_detail: vec4<f32>,
    // The cloud shadow map's window: x and y the (-X, -Z) corner in world space, z how wide
    // it is in metres, w 1 while the deck throws a shadow at all.
    cloud_shadow: vec4<f32>,
    // Toon shading (toon.rs): x how many bands the light is cut into (0: toon shading is
    // off), y how soft a band's edge is, z how much of the light the darkest band keeps, w how
    // bright the rim is
    toon: vec4<f32>,
    // rgb: the tint of the side a light does not reach, w: how bright the one highlight is
    toon_shadow: vec4<f32>,
    // rgb: the rim's colour, w: how large the highlight is
    toon_rim: vec4<f32>,
    // rgb: what the specular cube is multiplied by (a sky asset's tint, Phase 50a; one through a
    // blend, whose cube has each sky's tint in it already). The harmonics come tinted.
    environment_tint: vec4<f32>,
};

// A point, spot or area light.
struct LocalLight {
    // xyz: world position, w: range
    position_range: vec4<f32>,
    // rgb: color * candela / 1000, w: the kind (LightKind in renderer.rs)
    color: vec4<f32>,
    // xyz: where a spot light points, w: the source radius in meters
    direction: vec4<f32>,
    // x: angle scale, y: angle offset
    spot: vec4<f32>,
    // Area lights: xyz the light's own X axis in world space, w its half width (a disc's
    // radius). Spot lights: w is the photometric profile's layer plus one (0: a plain cone).
    axis_x: vec4<f32>,
    // Area lights: xyz the Y axis, w the half height, negative when the light is two-sided
    axis_y: vec4<f32>,
};

const LIGHT_POINT: u32 = 0u;
const LIGHT_SPOT: u32 = 1u;
const LIGHT_RECT: u32 = 2u;
const LIGHT_DISC: u32 = 3u;

fn light_kind(light: LocalLight) -> u32 {
    return u32(light.color.w + 0.5);
}

// The light clusters (see clustered/mod.rs): a 16 x 9 x 24 grid; each cluster's range is an
// offset and a count into the cluster light indices.
const CLUSTER_TILES_X: u32 = 16u;
const CLUSTER_TILES_Y: u32 = 9u;
const CLUSTER_SLICES: u32 = 24u;

#ifdef TIER_FULL
// The lights, and after the first FULL_LIGHTS of them the decals (decal_at below).
@group(0) @binding(3) var<storage, read> local_lights: array<LocalLight>;
// Per cluster: where its lights start in cluster_indices, and how many lights, decals and fog
// volumes it lists. The decals' and the fog volumes' lists sit after every cluster's lights, at
// fixed strides, so they need no offsets of their own.
@group(0) @binding(4) var<storage, read> cluster_ranges: array<vec4<u32>>;
@group(0) @binding(5) var<storage, read> cluster_indices: array<u32>;

// The Full tier's list layout (clustered/mod.rs and clustered/gpu.rs): FULL_LIGHTS,
// CLUSTER_COUNT, FULL_LIGHTS_PER_CLUSTER, FULL_DECALS_PER_CLUSTER and
// FULL_FOG_VOLUMES_PER_CLUSTER there.
const DECAL_BASE: u32 = 4096u;
const CLUSTER_COUNT: u32 = CLUSTER_TILES_X * CLUSTER_TILES_Y * CLUSTER_SLICES;
const LIGHTS_PER_CLUSTER: u32 = 128u;
const DECALS_PER_CLUSTER: u32 = 64u;
const FOG_VOLUMES_PER_CLUSTER: u32 = 32u;
const DECAL_LISTS: u32 = CLUSTER_COUNT * LIGHTS_PER_CLUSTER;
const FOG_VOLUME_LISTS: u32 = DECAL_LISTS + CLUSTER_COUNT * DECALS_PER_CLUSTER;

fn local_light(i: u32) -> LocalLight {
    return local_lights[i];
}

fn cluster_range(cluster: u32) -> vec2<u32> {
    return cluster_ranges[cluster].xy;
}

fn cluster_light(i: u32) -> u32 {
    return cluster_indices[i];
}
#else
// DOWNLEVEL_LIGHTS in clustered/mod.rs.
struct LocalLights {
    lights: array<LocalLight, 170>,
};

@group(0) @binding(3) var<uniform> local_lights: LocalLights;
// The cluster lists, 4096 per row: DOWNLEVEL_LIGHTS_PER_CLUSTER slots a cluster, one after
// another, so a cluster's offset is its index times the stride and needs no table of its own.
// The first slot of each run carries the run's length in its high sixteen bits, which is how
// the count that used to be a second texture rides along in this one: a light index is at most
// DOWNLEVEL_LIGHTS, which is well inside sixteen bits.
//
// One texture rather than two, because the Downlevel forward pass is allowed sixteen sampled
// textures a stage and spends every one of them; the surface state is what the freed slot went
// to (see crates/ackee_render/tests/binding_budget.rs).
@group(0) @binding(4) var cluster_indices: texture_2d<u32>;

const CLUSTER_STRIDE: u32 = 32u;
const CLUSTER_ROW: u32 = 4096u;

fn local_light(i: u32) -> LocalLight {
    return local_lights.lights[i];
}

fn cluster_slot(i: u32) -> u32 {
    return textureLoad(cluster_indices, vec2<i32>(i32(i % CLUSTER_ROW), i32(i / CLUSTER_ROW)), 0).r;
}

fn cluster_range(cluster: u32) -> vec2<u32> {
    let base = cluster * CLUSTER_STRIDE;
    return vec2<u32>(base, cluster_slot(base) >> 16u);
}

fn cluster_light(i: u32) -> u32 {
    return cluster_slot(i) & 0xffffu;
}
#endif

// Spot and point light shadows: FULL_LOCAL_SHADOWS x 6 layers at most.
struct LocalShadowMatrices {
    matrices: array<mat4x4<f32>, 48>,
};

@group(0) @binding(6) var<uniform> local_shadow_views: LocalShadowMatrices;
@group(0) @binding(7) var local_shadow_maps: texture_depth_2d_array;

// Image-based lighting: the sky prefiltered for GGX (roughness 0 to 1 across the mips) and the
// split-sum BRDF lookup table (x: n.v, y: roughness).
@group(0) @binding(8) var environment_specular: texture_cube<f32>;
@group(0) @binding(9) var brdf_lut: texture_2d<f32>;
@group(0) @binding(10) var environment_sampler: sampler;

// Light probes (probes.rs): four texels per probe along Z. Block 0: constant SH term and mean
// distance; 1: Y term and validity; 2: Z term; 3: X term.
@group(0) @binding(11) var light_probes: texture_3d<f32>;

// Screen-space ambient occlusion at half resolution (screen_space.rs); 1x1 white when off.
@group(0) @binding(12) var ambient_occlusion_texture: texture_2d<f32>;

#ifdef TIER_FULL
// The dynamic probes (ddgi.rs): where their cascades sit, the two atlases they keep and the
// texel a probe that says where it moved to and whether it counts. 1x1 placeholders when the
// probes are off, which read as no coverage.
@group(0) @binding(13) var<uniform> probe_frame: ProbeFrame;
// The irradiance atlas's lower rows carry where each probe moved to and whether it counts.
@group(0) @binding(14) var probe_irradiance_atlas: texture_2d<f32>;
@group(0) @binding(15) var probe_distance_atlas: texture_2d<f32>;
// The screen-space reflections traced before this pass (ssr.wgsl), at half resolution: the
// colour a mirror ray found and how much it is to be believed. 1x1 empty when they are off.
@group(0) @binding(16) var reflections_texture: texture_2d<f32>;

// The reflection probes (reflection_probes.rs): a box each, and a cube map each traced from
// the voxel clipmap. A probe with w = 0 in its position is not in use.
struct ReflectionProbeBox {
    // xyz: where the probe stands, w: 1 while it is in use
    position: vec4<f32>,
    // xyz: half the box it answers for, w: how far inside the edge it fades out
    extents: vec4<f32>,
};

// MAX_REFLECTION_PROBES in reflection_probes.rs. The slots in use are the first ones, with no
// gaps, so a walk over them stops at the first that is not.
const MAX_REFLECTION_PROBES: i32 = 32;

struct ReflectionProbeBoxes {
    probes: array<ReflectionProbeBox, MAX_REFLECTION_PROBES>,
};

@group(0) @binding(17) var<uniform> reflection_probes: ReflectionProbeBoxes;
@group(0) @binding(18) var reflection_cubes: texture_cube_array<f32>;
#ifdef RAY_QUERY
// The ray-traced reflections (ray_reflections.rs), denoised, at the traced resolution: the
// radiance arriving in the surface's GGX lobe, and how far the ray went (0 where none did).
// 1x1 empty in a frame that traced nothing, which reads as no confidence everywhere. Unlike
// the rest of this group the binding follows the capability, not the tier: a WebGPU-class GPU
// is promised sixteen sampled textures a stage and the terrain shader already uses them all.
@group(0) @binding(19) var traced_reflections: texture_2d<f32>;
#endif

#ifdef TIER_FULL
// The lit frame a transmissive surface shows through itself: the frame before this one, which
// is the same copy the screen-space reflections march. A forward pass cannot read the target
// it is writing, so refraction is a frame behind; with a still camera it is exact.
@group(0) @binding(20) var scene_colour: texture_2d<f32>;
// The photometric profiles a spot light can be shaped by: one layer each, vertical angle down
// the rows and horizontal across (ies.rs).
@group(0) @binding(21) var photometric_profiles: texture_2d_array<f32>;
// How much of the main light reaches each pixel after the screen-space contact march
// (contact_shadows.wgsl): 1 where nothing short of the shadow map's reach blocked it.
@group(0) @binding(22) var contact_shadow_mask: texture_2d<f32>;
// What a transparent caster left of the light, per cascade: white where nothing tinted it.
@group(0) @binding(23) var shadow_tint_maps: texture_2d_array<f32>;
#endif
#endif

fn screen_occlusion(frag_coord: vec4<f32>) -> f32 {
    return textureSampleLevel(ambient_occlusion_texture, environment_sampler, frag_coord.xy * frame.screen.xy, 0.0).r;
}

// The cluster a fragment falls in, from its pixel and its distance along the view direction.
fn cluster_of(frag_coord: vec4<f32>, world_position: vec3<f32>) -> u32 {
    let near = frame.cluster_params.x;
    let depth = max(dot(world_position - frame.camera_position.xyz, frame.camera_forward.xyz), near);
    let slice = u32(clamp(floor(log(depth / near) * frame.cluster_params.y), 0.0, f32(CLUSTER_SLICES - 1u)));
    let x = min(u32(frag_coord.x * frame.cluster_params.z), CLUSTER_TILES_X - 1u);
    let y = min(u32(frag_coord.y * frame.cluster_params.w), CLUSTER_TILES_Y - 1u);
    return x + y * CLUSTER_TILES_X + slice * CLUSTER_TILES_X * CLUSTER_TILES_Y;
}

@group(0) @binding(0) var<uniform> frame: Frame;
@group(0) @binding(1) var shadow_map: texture_depth_2d_array;
@group(0) @binding(2) var shadow_sampler: sampler_comparison;
// The procedural sky (atmosphere.wgsl): the sky itself as a lat-long table whose mips are the
// blurred sky, and what the air between the camera and a surface adds and takes away. 1x1
// black where a scene has no atmosphere, which reads as no sky and no haze.
@group(0) @binding(24) var sky_view_table: texture_2d<f32>;
@group(0) @binding(26) var sky_sampler: sampler;

// The cloud deck as a field: the weather map and the sun's way down through it. Pure
// functions of the frame uniform above, which is what lets a tier with no binding left for
// the cloud shadow map work the same answer out for itself.
#include "common/clouds.wgsl"
#ifdef TIER_FULL
// What the deck leaves of the sun over each square of ground around the camera (clouds.rs).
// The Full tier's alone -- the Downlevel tier's sixteen sampled textures a stage are spent
// (`tests/binding_budget.rs`) and it evaluates the field instead.
@group(0) @binding(32) var cloud_shadow_map: texture_2d<f32>;
#endif

// The surface state around the camera and what wet, puddled and snowy do to a surface. It
// needs the frame uniform above it and the environment sampler it is read with, so it is
// pasted here rather than at the top.
#include "common/surface_state.wgsl"
#ifdef TIER_FULL
@group(0) @binding(25) var aerial_perspective: texture_3d<f32>;
#endif
// The volumetric fog, integrated along the view (fog.wgsl): rgb is what scattered in before
// this point and a is what is left of what comes from it. 1x1x1 on the Downlevel tier and
// wherever a scene has no fog, which reads as nothing scattered and nothing lost.
#ifdef TIER_FULL
@group(0) @binding(27) var fog_volume: texture_3d<f32>;

// Decals: a box projected onto whatever surface is inside it (decals.rs). The Full tier's,
// because a decal is a record in the lights' storage buffer, a list in the clusters and two
// array textures, and the Downlevel tier has neither the buffers nor the texture budget.
struct Decal {
    // World space into the projector's own, where the box is the unit cube and the projection
    // runs down -Z.
    world_to_local: mat4x4<f32>,
    // rgba: the colour it paints, times its texture
    colour: vec4<f32>,
    // x: roughness, y: metallic, z: how strongly its normal map counts, w: its atlas layer
    // plus one (0: no texture)
    surface: vec4<f32>,
    // x: how much of the base colour it replaces, y: how much of the roughness and metallic,
    // z: the cosine below which a surface is too edge-on to take it, w: how far in from the
    // box's faces it fades
    blend: vec4<f32>,
};

@group(0) @binding(29) var decal_albedo: texture_2d_array<f32>;
@group(0) @binding(30) var decal_normal: texture_2d_array<f32>;

// The `i`-th decal of the frame. It is stored in one light's worth of the lights buffer, the
// world-to-projector matrix as its three rows in the first three vectors (DecalRecord in
// decals.rs), and put back together here with the same values in the same places -- the row
// the record leaves out is one nothing reads, since only the `xyz` of what the matrix
// transforms is used.
fn decal_at(i: u32) -> Decal {
    let packed = local_lights[DECAL_BASE + i];
    let x = packed.position_range;
    let y = packed.color;
    let z = packed.direction;
    var decal: Decal;
    decal.world_to_local = mat4x4<f32>(
        vec4<f32>(x.x, y.x, z.x, 0.0),
        vec4<f32>(x.y, y.y, z.y, 0.0),
        vec4<f32>(x.z, y.z, z.z, 0.0),
        vec4<f32>(x.w, y.w, z.w, 1.0),
    );
    decal.colour = packed.spot;
    decal.surface = packed.axis_x;
    decal.blend = packed.axis_y;
    return decal;
}

// What the decals in this frame do to a surface, in place.
//
// The decals walked are the ones the fragment's cluster lists (clustered/mod.rs), in the
// frame's order: every decal whose box could hold the fragment, and in the order walking all
// of them would have met them, so they blend exactly as they did when every decal was tested
// against every fragment. Under a camera whose clusters were not binned (an orthographic one)
// every decal is walked instead.
struct Decalled {
    albedo: vec4<f32>,
    roughness: f32,
    metallic: f32,
    normal: vec3<f32>,
};

fn apply_decals(
    frag_coord: vec4<f32>,
    world_position: vec3<f32>,
    geometry_normal: vec3<f32>,
    tangent: vec3<f32>,
    bitangent: vec3<f32>,
    albedo_in: vec4<f32>,
    roughness_in: f32,
    metallic_in: f32,
    normal_in: vec3<f32>,
) -> Decalled {
    var out: Decalled;
    out.albedo = albedo_in;
    out.roughness = roughness_in;
    out.metallic = metallic_in;
    out.normal = normal_in;
    let clustered = (frame.light_counts.w & 1u) != 0u;
    var count = frame.light_counts.z;
    var list = 0u;
    if clustered {
        let cluster = cluster_of(frag_coord, world_position);
        count = cluster_ranges[cluster].z;
        list = DECAL_LISTS + cluster * DECALS_PER_CLUSTER;
    }
    for (var k = 0u; k < count; k++) {
        var i = k;
        if clustered {
            i = cluster_indices[list + k];
        }
        let decal = decal_at(i);
        let local = (decal.world_to_local * vec4<f32>(world_position, 1.0)).xyz;
        if any(abs(local) > vec3<f32>(1.0)) {
            continue;
        }
        // A decal sticks to surfaces facing its projector and not to the walls of the hole it
        // would otherwise paint down: the sticker on a floor must not run up the skirting.
        //
        // The matrix is world-to-local, so its rows are the projector's axes: the third row is
        // the projector's own +Z in world space, which is the way a surface has to face to be
        // looking back at a projector that points down -Z.
        let towards = normalize(vec3<f32>(
            decal.world_to_local[0].z,
            decal.world_to_local[1].z,
            decal.world_to_local[2].z,
        ));
        let facing = dot(geometry_normal, towards);
        if facing < decal.blend.z {
            continue;
        }
        let angle_fade = smoothstep(decal.blend.z, min(decal.blend.z + 0.3, 1.0), facing);
        // Fade in from the faces of the box, so a decal has no visible edge where it ends.
        let inset = decal.blend.w;
        let edge = min(
            min(1.0 - smoothstep(1.0 - inset, 1.0, abs(local.x)),
                1.0 - smoothstep(1.0 - inset, 1.0, abs(local.y))),
            1.0 - smoothstep(1.0 - inset, 1.0, abs(local.z)),
        );
        let uv = local.xy * vec2<f32>(0.5, -0.5) + vec2<f32>(0.5);
        var colour = decal.colour;
        var mapped_normal = vec3<f32>(0.0, 0.0, 1.0);
        let layer = i32(decal.surface.w + 0.5) - 1;
        if layer >= 0 {
            colour *= textureSampleLevel(decal_albedo, environment_sampler, uv, layer, 0.0);
            mapped_normal = normalize(
                textureSampleLevel(decal_normal, environment_sampler, uv, layer, 0.0).xyz * 2.0 - 1.0,
            );
        }
        let coverage = clamp(colour.a * angle_fade * edge, 0.0, 1.0);
        if coverage <= 0.0 {
            continue;
        }
        out.albedo = vec4<f32>(
            mix(out.albedo.rgb, colour.rgb, coverage * decal.blend.x),
            out.albedo.a,
        );
        out.roughness = mix(out.roughness, decal.surface.x, coverage * decal.blend.y);
        out.metallic = mix(out.metallic, decal.surface.y, coverage * decal.blend.y);
        if decal.surface.z > 0.0 && layer >= 0 {
            // The decal's normal is in its own tangent frame, which is the surface's: a dent
            // painted on a curved panel bends with the panel.
            let world_normal = normalize(
                tangent * mapped_normal.x + bitangent * mapped_normal.y + out.normal * mapped_normal.z,
            );
            out.normal = normalize(mix(out.normal, world_normal, coverage * decal.surface.z));
        }
    }
    return out;
}
#endif

// Where a direction falls in the sky-view table. The horizon is stretched, so the few degrees
// either side of it -- which is where a sky does everything interesting -- get the rows.
fn sky_table_uv(direction: vec3<f32>) -> vec2<f32> {
    let elevation = asin(clamp(direction.y, -1.0, 1.0));
    let azimuth = atan2(direction.x, -direction.z);
    let l = elevation / 1.5707963;
    return vec2<f32>(azimuth / 6.2831853 + 0.5, sqrt(abs(l)) * sign(l) * 0.5 + 0.5);
}

// The sky in a direction, blurred by `mip`: mip 0 is the sky as it is, and the higher mips are
// the sky averaged over wider and wider cones, which is what a rough surface reflects.
fn sky_radiance_at(direction: vec3<f32>, mip: f32) -> vec3<f32> {
    return textureSampleLevel(sky_view_table, sky_sampler, sky_table_uv(direction), mip).rgb;
}

// Whether a procedural sky is what lights this frame.
fn has_atmosphere() -> bool {
    return frame.atmosphere.x > 0.5;
}

// The sky's own irradiance over pi, which is what the rest of the ambient path expects.
//
// One blurred tap along the normal is not it: a cone around the normal is not a hemisphere,
// and for a wall it would miss the bright band along the horizon entirely. So this is eight
// cosine-weighted directions over the hemisphere -- the same weighting the integral wants, so
// each one counts the same -- read off a mip blurred enough that eight taps cover the sky.
fn sky_ambient(n: vec3<f32>) -> vec3<f32> {
    // Any two axes across the normal; which is which only spins the samples about it.
    var helper = vec3<f32>(0.0, 1.0, 0.0);
    if abs(n.y) > 0.9 {
        helper = vec3<f32>(1.0, 0.0, 0.0);
    }
    let tangent = normalize(cross(helper, n));
    let bitangent = cross(n, tangent);
    let mip = frame.atmosphere.z;
    var total = vec3<f32>(0.0);
    let count = 8u;
    for (var i = 0u; i < count; i++) {
        let t = (f32(i) + 0.5) / f32(count);
        let radius = sqrt(t);
        let phi = f32(i) * 3.14159265 * (3.0 - sqrt(5.0));
        let direction = tangent * (radius * cos(phi))
            + bitangent * (radius * sin(phi))
            + n * sqrt(max(1.0 - t, 0.0));
        total += sky_radiance_at(direction, mip);
    }
    return total / f32(count);
}

// What the air between the camera and a point does to what is behind it: rgb is what it
// scattered in on the way, and a is what is left of the light that started there.
//
// The froxels are square in distance, so the near slices -- where a metre of air matters most
// -- are packed together and the far ones are spread out.
fn aerial_haze(frag_coord: vec4<f32>, view_depth: f32) -> vec4<f32> {
#ifdef TIER_FULL
    if !has_atmosphere() {
        return vec4<f32>(0.0, 0.0, 0.0, 1.0);
    }
    let slice = sqrt(clamp(view_depth / max(frame.atmosphere.y, 1e-3), 0.0, 1.0));
    let uv = frag_coord.xy * frame.screen.xy;
    return textureSampleLevel(aerial_perspective, sky_sampler, vec3<f32>(uv, slice), 0.0);
#else
    // The Downlevel tier has no froxel table to read. Its sky is still the real one; what it
    // loses is the air in front of the hills, which is the same trade its fog makes.
    return vec4<f32>(0.0, 0.0, 0.0, 1.0);
#endif
}

#ifdef TIER_FULL
#include "common/probes.wgsl"
#include "common/probe_read.wgsl"
#endif

const PI: f32 = 3.14159265;

fn distribution_ggx(n_dot_h: f32, roughness: f32) -> f32 {
    let a = roughness * roughness;
    let a2 = a * a;
    let d = n_dot_h * n_dot_h * (a2 - 1.0) + 1.0;
    return a2 / (PI * d * d);
}

fn geometry_smith(n_dot_v: f32, n_dot_l: f32, roughness: f32) -> f32 {
    let k = (roughness + 1.0) * (roughness + 1.0) / 8.0;
    let gv = n_dot_v / (n_dot_v * (1.0 - k) + k);
    let gl = n_dot_l / (n_dot_l * (1.0 - k) + k);
    return gv * gl;
}

// Height-correlated Smith visibility (Heitz 2014), with the 1 / (4 n.v n.l) of the microfacet
// denominator folded in. It accounts for the shadowing and the masking being correlated --
// the same bumps hide a facet from the light and from the eye -- which the separable form
// above does not, and which shows up as too little light at grazing angles.
fn visibility_smith(n_dot_v: f32, n_dot_l: f32, roughness: f32) -> f32 {
    let a2 = roughness * roughness * roughness * roughness;
    let v = n_dot_l * sqrt(n_dot_v * n_dot_v * (1.0 - a2) + a2);
    let l = n_dot_v * sqrt(n_dot_l * n_dot_l * (1.0 - a2) + a2);
    return 0.5 / max(v + l, 1e-5);
}

// Anisotropic GGX: the roughness differs along the tangent and the bitangent, so the highlight
// stretches into a streak rather than staying a disk. `at` and `ab` are the two roughnesses.
fn distribution_ggx_anisotropic(
    t_dot_h: f32,
    b_dot_h: f32,
    n_dot_h: f32,
    at: f32,
    ab: f32,
) -> f32 {
    let a = vec3<f32>(ab * t_dot_h, at * b_dot_h, at * ab * n_dot_h);
    let a2 = dot(a, a);
    let w = at * ab / max(a2, 1e-8);
    return at * ab * w * w / PI;
}

// The two roughnesses an anisotropy gives. Strength runs -1 to 1: positive stretches along
// the tangent, negative across it.
fn anisotropic_roughness(roughness: f32, strength: f32) -> vec2<f32> {
    let a = max(roughness * roughness, 1e-4);
    let s = clamp(abs(strength), 0.0, 0.95);
    let at = clamp(a * (1.0 + s), 1e-4, 1.0);
    let ab = clamp(a * (1.0 - s), 1e-4, 1.0);
    return select(vec2<f32>(ab, at), vec2<f32>(at, ab), strength >= 0.0);
}

// The energy a single-scattering GGX lobe loses, put back (Fdez-Aguera 2019).
//
// A microfacet BRDF that bounces light once loses more of it the rougher the surface is --
// a rough metal comes out visibly too dark. The split-sum table already knows how much is
// lost; this is the multiplier that returns it.
fn energy_compensation(f0: vec3<f32>, dfg: vec2<f32>) -> vec3<f32> {
    let single = dfg.x + dfg.y;
    return vec3<f32>(1.0) + f0 * (1.0 / max(single, 1e-3) - 1.0);
}

// Estevez and Kulla's "Charlie" sheen distribution: the retroreflective glow cloth has at
// grazing angles, where a GGX lobe has nothing.
fn distribution_charlie(n_dot_h: f32, roughness: f32) -> f32 {
    let a = max(roughness, 0.07);
    let inv = 1.0 / a;
    let sin2 = max(1.0 - n_dot_h * n_dot_h, 1e-5);
    return (2.0 + inv) * pow(sin2, inv * 0.5) / (2.0 * PI);
}

// Ashikhmin's visibility term for the sheen lobe: cheap, and what glTF's sample viewer uses.
fn visibility_sheen(n_dot_v: f32, n_dot_l: f32) -> f32 {
    return 1.0 / max(4.0 * (n_dot_l + n_dot_v - n_dot_l * n_dot_v), 1e-4);
}

// Thin-film interference over a surface, after Belcour and Barla, as a tint on the
// reflectance rather than a full spectral integration.
//
// A film of thickness d over a substrate makes the two reflections -- off the film and off
// what is under it -- interfere. Which wavelengths cancel depends on the path difference, so
// the reflection takes on a colour that shifts with the angle: the oil-on-water look.
fn iridescent_f0(f0: vec3<f32>, n_dot_v: f32, film_ior: f32, thickness_nm: f32) -> vec3<f32> {
    if thickness_nm <= 0.0 {
        return f0;
    }
    // The angle inside the film, by Snell.
    let sin2 = (1.0 - n_dot_v * n_dot_v) / max(film_ior * film_ior, 1e-4);
    if sin2 >= 1.0 {
        return f0;
    }
    let cos_film = sqrt(1.0 - sin2);
    // Optical path difference, and the phase it is at the three primaries. The wavelengths
    // are the usual stand-ins for red, green and blue.
    let opd = 2.0 * film_ior * thickness_nm * cos_film;
    let wavelengths = vec3<f32>(610.0, 550.0, 465.0);
    let phase = 2.0 * PI * opd / wavelengths;
    // Two reflections interfering: the amplitude is 1 + cos(phase), normalized to average one
    // so the film tints the reflection rather than brightening it.
    let interference = 0.5 + 0.5 * cos(phase);
    return clamp(f0 * (0.5 + interference), vec3<f32>(0.0), vec3<f32>(1.0));
}

// Roughness raised so that a normal map's variation across a pixel does not alias.
//
// A surface whose normal changes quickly across one pixel is, to that pixel, a rougher
// surface than its roughness says: the sub-pixel normals scatter the highlight the way the
// microfacets do. Kaplanyan's filter measures that variation from the screen-space
// derivatives of the normal and folds it into the roughness, which turns a shimmering
// specular edge into a slightly duller steady one.
fn filter_roughness(normal: vec3<f32>, roughness: f32) -> f32 {
    let dx = dpdx(normal);
    let dy = dpdy(normal);
    let variance = 0.25 * (dot(dx, dx) + dot(dy, dy));
    if variance <= 0.0 {
        return roughness;
    }
    let a = roughness * roughness;
    let kernel = min(2.0 * variance, 0.18);
    return clamp(sqrt(sqrt(a * a + kernel)), roughness, 1.0);
}

fn fresnel_schlick(cos_theta: f32, f0: vec3<f32>) -> vec3<f32> {
    return f0 + (vec3<f32>(1.0) - f0) * pow(clamp(1.0 - cos_theta, 0.0, 1.0), 5.0);
}

// 3x3 PCF on one layer of a shadow map array; 1 outside the map.
fn pcf(maps: texture_depth_2d_array, layer: u32, clip: vec4<f32>, bias: f32, texel: f32) -> f32 {
    let ndc = clip.xyz / clip.w;
    let uv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
    if uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0 || ndc.z > 1.0 || ndc.z < 0.0 {
        return 1.0;
    }
    let depth = ndc.z - bias;
    var lit = 0.0;
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            lit += textureSampleCompareLevel(maps, shadow_sampler, uv + vec2<f32>(f32(x), f32(y)) * texel, i32(layer), depth);
        }
    }
    return lit / 9.0;
}

// A point of a disk of `count` points, spiralling out at the golden angle: an even cover with
// no repeats and no table. The phase is fixed, so two renders of a frame agree bit for bit --
// a rotation per pixel would trade this ring's faint banding for noise, and Ackee's frames
// have to repeat.
fn vogel_disk(index: u32, count: u32) -> vec2<f32> {
    let angle = f32(index) * 2.3999632;
    let radius = sqrt((f32(index) + 0.5) / f32(count));
    return vec2<f32>(cos(angle), sin(angle)) * radius;
}

#ifdef TIER_FULL
// Taps of the blocker search, and of the filter that follows it.
const BLOCKER_TAPS: u32 = 16u;
const PENUMBRA_TAPS: u32 = 24u;
// How wide a penumbra the filter will resolve, in texels of the map it reads. Past this the
// shadow stops softening rather than growing a kernel no frame can afford.
const MAX_PENUMBRA: f32 = 20.0;

// Where a uv falls in a shadow map of `size` texels, clamped inside it.
fn shadow_texel(uv: vec2<f32>, offset: vec2<f32>, size: f32) -> vec2<i32> {
    return clamp(
        vec2<i32>(uv * size + offset),
        vec2<i32>(0, 0),
        vec2<i32>(i32(size) - 1, i32(size) - 1),
    );
}

// Percentage-closer soft shadows in one cascade of the main light.
//
// A real shadow is sharp where an object touches the floor and soft far from it, because the
// sun is a disc and not a point: the penumbra is as wide as the sun looks, times the distance
// to what casts the shadow. So the filter is sized by what it finds -- the average of the
// blockers in a search radius -- rather than being the same 3x3 everywhere.
fn pcss_cascade(
    cascade: u32,
    clip: vec4<f32>,
    bias: f32,
    texel_world: f32,
    depth_range: f32,
) -> f32 {
    let ndc = clip.xyz / clip.w;
    let uv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
    if uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0 || ndc.z > 1.0 || ndc.z < 0.0 {
        return 1.0;
    }
    let receiver = ndc.z - bias;
    let size = 1.0 / frame.shadow_params.z;
    let scale = frame.soft_shadows.x;
    // Look as far as the widest penumbra this cascade could resolve: a blocker past that gives
    // a kernel the clamp below would cut back anyway.
    let search = clamp(scale * depth_range / texel_world, 1.0, MAX_PENUMBRA);
    var sum = 0.0;
    var found = 0.0;
    for (var i = 0u; i < BLOCKER_TAPS; i++) {
        let at = shadow_texel(uv, vogel_disk(i, BLOCKER_TAPS) * search, size);
        let depth = textureLoad(shadow_map, at, i32(cascade), 0);
        if depth < receiver {
            sum += depth;
            found += 1.0;
        }
    }
    // Nothing between the surface and the sun: lit, and no filter to run.
    if found == 0.0 {
        return 1.0;
    }
    // How far away the blocker is, in metres, and the half-width of the penumbra it throws.
    let blocker = (receiver - sum / found) * depth_range;
    let radius = clamp(scale * blocker * 0.5 / texel_world, 0.75, MAX_PENUMBRA);
    var lit = 0.0;
    for (var i = 0u; i < PENUMBRA_TAPS; i++) {
        let offset = vogel_disk(i, PENUMBRA_TAPS) * radius * frame.shadow_params.z;
        lit += textureSampleCompareLevel(shadow_map, shadow_sampler, uv + offset, i32(cascade), receiver);
    }
    return lit / f32(PENUMBRA_TAPS);
}

// The same, for a spot or point light whose bulb has a radius. Its projection is perspective,
// so a depth has to be turned back into metres before a penumbra means anything: the curve is
// z = a + b / d, which is 0 at the near plane and 1 at the light's range.
fn pcss_local(light: LocalLight, layer: u32, clip: vec4<f32>, axis_depth: f32) -> f32 {
    let ndc = clip.xyz / clip.w;
    let uv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
    if uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0 || ndc.z > 1.0 || ndc.z < 0.0 {
        return 1.0;
    }
    let near = max(frame.soft_shadows.w, 1e-4);
    let far = max(light.position_range.w, near * 2.0);
    let a = far / (far - near);
    let b = -near * far / (far - near);
    let receiver = ndc.z - 0.0001;
    let size = 1.0 / frame.shadow_params.w;
    // A texel of this map covers `spot.w` metres per metre of distance, so the search radius
    // is the bulb itself, measured in texels at the surface.
    let bulb = light.direction.w;
    let texel_world = max(axis_depth * light.spot.w, 1e-6);
    let search = clamp(bulb / texel_world, 1.0, MAX_PENUMBRA);
    var sum = 0.0;
    var found = 0.0;
    for (var i = 0u; i < BLOCKER_TAPS; i++) {
        let at = shadow_texel(uv, vogel_disk(i, BLOCKER_TAPS) * search, size);
        let depth = textureLoad(local_shadow_maps, at, i32(layer), 0);
        if depth < receiver {
            sum += depth;
            found += 1.0;
        }
    }
    if found == 0.0 {
        return 1.0;
    }
    let blocker = b / (sum / found - a);
    // The similar triangles a bulb of radius `bulb` makes: the penumbra grows with the gap
    // behind the blocker and shrinks as the blocker approaches the surface.
    let penumbra = bulb * max(axis_depth - blocker, 0.0) / max(blocker, 1e-4);
    let radius = clamp(penumbra * 0.5 / texel_world, 0.75, MAX_PENUMBRA);
    var lit = 0.0;
    for (var i = 0u; i < PENUMBRA_TAPS; i++) {
        let offset = vogel_disk(i, PENUMBRA_TAPS) * radius * frame.shadow_params.w;
        lit += textureSampleCompareLevel(local_shadow_maps, shadow_sampler, uv + offset, i32(layer), receiver);
    }
    return lit / f32(PENUMBRA_TAPS);
}
#endif

// 0 = fully shadowed, 1 = lit, in one cascade of the main light's shadow. The sample point moves
// out along the normal by `lift` texels of this cascade, and slope-scaled depth bias covers the
// rest.
fn cascade_shadow(cascade: u32, world_position: vec3<f32>, normal: vec3<f32>, n_dot_l: f32, lift: f32) -> f32 {
    let params = frame.cascade_params[cascade];
    let clip = frame.cascade_view_proj[cascade] * vec4<f32>(world_position + normal * params.y * lift, 1.0);
    let bias = params.y * (1.0 + 2.0 * (1.0 - n_dot_l)) / params.z;
#ifdef TIER_FULL
    if frame.soft_shadows.x > 0.0 {
        return pcss_cascade(cascade, clip, bias, params.y, params.z);
    }
#endif
    return pcf(shadow_map, cascade, clip, bias, frame.shadow_params.z);
}

// The cascade `depth` along the view falls in, or the cascade count past the last one.
fn cascade_index(depth: f32) -> u32 {
    let count = u32(frame.shadow_params.y);
    var cascade = count;
    for (var i = 0u; i < count; i++) {
        if depth < frame.cascade_params[i].x {
            cascade = i;
            break;
        }
    }
    return cascade;
}

// What the cloud deck leaves of the sun here: 1 in open sun, towards 0 under a cloud.
//
// The Full tier reads the cloud shadow map, which is a column of the weather map integrated
// up the sun ray and filtered to eight metres a texel. Past the map's window -- and on the
// Downlevel tier, which has no sampled texture left to bind it with -- the same function the
// map was made of is evaluated here, which costs six taps of a 2D gradient noise and no
// binding at all. The two agree to within the map's own filtering, which is what makes the
// tier split a matter of where the answer comes from rather than of what the answer is.
fn cloud_shadow(world_position: vec3<f32>) -> f32 {
    if frame.cloud_shadow.w <= 0.0 || !has_clouds(frame.cloud_slab) {
        return 1.0;
    }
#ifdef TIER_FULL
    let uv = (world_position.xz - frame.cloud_shadow.xy) / max(frame.cloud_shadow.z, 1.0);
    if uv.x >= 0.0 && uv.x <= 1.0 && uv.y >= 0.0 && uv.y <= 1.0 {
        return textureSampleLevel(cloud_shadow_map, sky_sampler, uv, 0.0).r;
    }
#endif
    let field = cloud_field(frame.cloud_slab, frame.cloud_weather, frame.cloud_detail);
    return cloud_sun_transmittance(field, world_position, normalize(-frame.light_direction.xyz));
}

// The main light's shadow at `depth` along the view: whatever the cascades left of it, times
// whatever the clouds left of it.
//
// The cloud term is here rather than in `main_light_shadow` because it belongs to every
// surface the sun reaches and not only to the ones the forward shader draws: the terrain and
// the lit particles call this directly, and a valley whose ground was in open sun while the
// hut on it was under a cloud would be worse than no cloud shadow at all.
fn shadow_factor(world_position: vec3<f32>, normal: vec3<f32>, n_dot_l: f32, depth: f32) -> f32 {
    return cascade_factor(world_position, normal, n_dot_l, depth) * cloud_shadow(world_position);
}

// How many texels of its cascade a surface is looked up away from itself, along its normal.
const CASCADE_LIFT: f32 = 1.5;

// What the main light's shadow cascades leave of it at `depth` along the view: the cascade
// that depth falls in, blended into the next over the last tenth of it, fading out past the
// last one.
fn cascade_factor(world_position: vec3<f32>, normal: vec3<f32>, n_dot_l: f32, depth: f32) -> f32 {
    return lifted_cascade_factor(world_position, normal, n_dot_l, depth, CASCADE_LIFT);
}

// The same, looked up `lift` texels out along the normal -- of whichever cascade is read, so
// that the blend into the next one moves as far out in that one's texels.
fn lifted_cascade_factor(world_position: vec3<f32>, normal: vec3<f32>, n_dot_l: f32, depth: f32, lift: f32) -> f32 {
    let count = u32(frame.shadow_params.y);
    if frame.shadow_params.x < 0.5 || count == 0u {
        return 1.0;
    }
    let cascade = cascade_index(depth);
    if cascade == count {
        return 1.0;
    }
    var shadow = cascade_shadow(cascade, world_position, normal, n_dot_l, lift);
    let end = frame.cascade_params[cascade].x;
    var start = 0.0;
    if cascade > 0u {
        start = frame.cascade_params[cascade - 1u].x;
    }
    let band = (end - start) * 0.1;
    let t = clamp((depth - (end - band)) / band, 0.0, 1.0);
    if t > 0.0 {
        var next = 1.0;
        if cascade + 1u < count {
            next = cascade_shadow(cascade + 1u, world_position, normal, n_dot_l, lift);
        }
        shadow = mix(shadow, next, t);
    }
    return shadow;
}

// A spot or point light's shadow: its layer (a point light picks the face its direction to the
// surface falls in: +X, -X, +Y, -Y, +Z, -Z), PCF, and a normal offset that grows with distance.
fn local_shadow(light: LocalLight, world_position: vec3<f32>, normal: vec3<f32>) -> f32 {
    if light.spot.z < 0.5 {
        return 1.0;
    }
    var layer = u32(light.spot.z) - 1u;
    let to_surface = world_position - light.position_range.xyz;
    if light.color.w < 0.5 {
        let a = abs(to_surface);
        if a.x >= a.y && a.x >= a.z {
            layer += select(1u, 0u, to_surface.x > 0.0);
        } else if a.y >= a.z {
            layer += select(3u, 2u, to_surface.y > 0.0);
        } else {
            layer += select(5u, 4u, to_surface.z > 0.0);
        }
    }
    let offset = normal * length(to_surface) * light.spot.w * 1.5;
    let clip = local_shadow_views.matrices[layer] * vec4<f32>(world_position + offset, 1.0);
#ifdef TIER_FULL
    // A bulb with a size throws a penumbra; a point does not, and neither does a light the
    // scene left at radius zero.
    if frame.soft_shadows.y > 0.0 && light.direction.w > 0.0 {
        // How far along the shadow projection's own axis the surface is. A point light's
        // faces look down the six axes, so the face this layer belongs to is the one the
        // largest component of the offset picks -- which is the component itself.
        var axis_depth = dot(to_surface, light.direction.xyz);
        if light.color.w < 0.5 {
            axis_depth = max(max(abs(to_surface.x), abs(to_surface.y)), abs(to_surface.z));
        }
        return pcss_local(light, layer, clip, max(axis_depth, 1e-4));
    }
#endif
    return pcf(local_shadow_maps, layer, clip, 0.0001, frame.shadow_params.w);
}

// How much of the main light survives the screen-space contact march at this pixel.
//
// A cascade covering eighty metres in 2048 texels cannot resolve the gap where a box meets the
// floor: the bias that stops the floor shadowing itself is wider than the gap. The march walks
// the depth buffer towards the light instead, and finds what the map could not.
fn contact_shadow(clip_position: vec4<f32>) -> f32 {
#ifdef TIER_FULL
    if frame.soft_shadows.z > 0.0 {
        return textureLoad(contact_shadow_mask, vec2<i32>(clip_position.xy), 0).r;
    }
#endif
    return 1.0;
}

// What a transparent caster left of the main light here: white where nothing did.
//
// The shadow map holds only depths, so a pane of glass is either a caster or it is not; the
// tint layer is drawn separately, every transparent caster multiplying what it transmits into
// it. Red glass leaves a red shadow.
fn shadow_tint(world_position: vec3<f32>, depth: f32) -> vec3<f32> {
#ifdef TIER_FULL
    let count = u32(frame.shadow_params.y);
    if frame.shadow_params.x < 0.5 || count == 0u {
        return vec3<f32>(1.0);
    }
    let cascade = cascade_index(depth);
    if cascade == count {
        return vec3<f32>(1.0);
    }
    let clip = frame.cascade_view_proj[cascade] * vec4<f32>(world_position, 1.0);
    let ndc = clip.xyz / clip.w;
    let uv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
    if uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0 {
        return vec3<f32>(1.0);
    }
    return textureSampleLevel(shadow_tint_maps, environment_sampler, uv, i32(cascade), 0.0).rgb;
#else
    return vec3<f32>(1.0);
#endif
}

// What the fog between the camera and a point does to what comes from it: rgb is what
// scattered in on the way, a is what is left of what started there.
//
// On the Full tier this is one texel of the froxel volume, with the shadows and the lamps
// already in it. On Downlevel there is no volume to read, so it is exponential height fog
// integrated in closed form with one scattering term for the sun: the same fog, without the
// shadows -- no shafts of light, and a lamp lights no cone.
fn fog_at(frag_coord: vec4<f32>, world_position: vec3<f32>, view_depth: f32) -> vec4<f32> {
    if frame.fog_albedo.w <= 0.0 {
        return vec4<f32>(0.0, 0.0, 0.0, 1.0);
    }
#ifdef TIER_FULL
    let slice = sqrt(clamp(view_depth / frame.fog_albedo.w, 0.0, 1.0));
    let uv = frag_coord.xy * frame.screen.xy;
    return textureSampleLevel(fog_volume, sky_sampler, vec3<f32>(uv, slice), 0.0);
#else
    let camera = frame.camera_position.xyz;
    let offset = world_position - camera;
    let distance = length(offset);
    if distance < 1e-4 {
        return vec4<f32>(0.0, 0.0, 0.0, 1.0);
    }
    // The integral of density * exp(-k * (y - h)) along the segment, which has a closed form
    // because the only thing that varies is the height.
    let k = max(frame.fog.z, 1e-6);
    let start = exp(-max(camera.y - frame.fog.y, 0.0) * k);
    let end = exp(-max(world_position.y - frame.fog.y, 0.0) * k);
    let rise = (world_position.y - camera.y) * k;
    var optical = frame.fog.x * distance * start;
    if abs(rise) > 1e-4 {
        optical = frame.fog.x * distance * (start - end) / rise;
    }
    let transmittance = exp(-max(optical, 0.0));
    // What the sun puts into the view along the way. One term, no shadow: the closed form has
    // no room for one.
    let view = offset / distance;
    let to_sun = normalize(-frame.light_direction.xyz);
    let cos_theta = dot(view, to_sun);
    let g = clamp(frame.fog.w, -0.9, 0.9);
    let denominator = 1.0 + g * g - 2.0 * g * cos_theta;
    let phase = (1.0 - g * g) / (12.566371 * pow(max(denominator, 1e-4), 1.5));
    let in_scatter = frame.fog_albedo.rgb * frame.light_color.rgb * phase * (1.0 - transmittance);
    return vec4<f32>(in_scatter, transmittance);
#endif
}

// Everything between the main light and this surface, as the colour that reaches it: the
// cascades, the contact march and whatever a transparent caster tinted on the way.
fn main_light_shadow(
    clip_position: vec4<f32>,
    world_position: vec3<f32>,
    normal: vec3<f32>,
    n_dot_l: f32,
    depth: f32,
) -> vec3<f32> {
    let shadow = shadow_factor(world_position, normal, n_dot_l, depth) * contact_shadow(clip_position);
    return vec3<f32>(shadow) * shadow_tint(world_position, depth);
}

// Cook-Torrance GGX for one light: radiance arriving from direction `l`, times n.l.
//
// Height-correlated Smith rather than the separable form, and the energy a single bounce
// loses put back from the split-sum table: both are the same BRDF said more accurately, so
// they apply to every lit surface rather than only to the ones with layers on them.
fn light_contribution(n: vec3<f32>, v: vec3<f32>, l: vec3<f32>, radiance: vec3<f32>, albedo: vec3<f32>, metallic: f32, roughness: f32, f0: vec3<f32>) -> vec3<f32> {
    let h = normalize(l + v);
    let n_dot_l = max(dot(n, l), 0.0);
    let n_dot_v = max(dot(n, v), 1e-4);
    let n_dot_h = max(dot(n, h), 0.0);
    let fresnel = fresnel_schlick(max(dot(h, v), 0.0), f0);
    let dfg = textureSampleLevel(brdf_lut, environment_sampler, vec2<f32>(n_dot_v, roughness), 0.0).rg;
    let specular = distribution_ggx(n_dot_h, roughness)
        * visibility_smith(n_dot_v, n_dot_l, roughness)
        * fresnel
        * energy_compensation(f0, dfg);
    let diffuse = (vec3<f32>(1.0) - fresnel) * (1.0 - metallic) * albedo / PI;
    return (diffuse + specular) * radiance * n_dot_l;
}

// A surface with layers on it: the base slab, and whatever a material's extensions put over
// it. Everything here is already the value at this pixel -- factor times map -- so the
// shading does not have to know where any of it came from.
struct LayeredSurface {
    // The base slab.
    normal: vec3<f32>,
    albedo: vec3<f32>,
    metallic: f32,
    roughness: f32,
    f0: vec3<f32>,
    // Tangent frame, for the anisotropic lobe.
    tangent: vec3<f32>,
    bitangent: vec3<f32>,
    anisotropy: f32,
    // The clearcoat: its weight, its roughness, and its own normal.
    clearcoat: f32,
    clearcoat_roughness: f32,
    clearcoat_normal: vec3<f32>,
    // The sheen: its colour and its roughness.
    sheen_color: vec3<f32>,
    sheen_roughness: f32,
    // Skin's second specular lobe: its roughness as a fraction of the first's, and how much of
    // the specular it is. A mix of zero is the one lobe every other material has.
    lobe_ratio: f32,
    lobe_mix: f32,
    // How tightly the sheen lobe is held to grazing angles. Zero is a fabric, whose sheen is
    // there face on as well; skin's peach fuzz is only at the silhouette.
    fuzz_bias: f32,
};

// One light on a layered surface.
//
// The order is the physical one: light meets the clearcoat first, so what passes it is
// attenuated by the coat's Fresnel; the sheen sits over the base slab and takes its own share;
// and the base -- anisotropic where the material asked for it -- gets what is left.
fn layered_light_contribution(
    surface: LayeredSurface,
    v: vec3<f32>,
    l: vec3<f32>,
    radiance: vec3<f32>,
) -> vec3<f32> {
    let n = surface.normal;
    let h = normalize(l + v);
    let n_dot_l = max(dot(n, l), 0.0);
    let n_dot_v = max(dot(n, v), 1e-4);
    let n_dot_h = max(dot(n, h), 0.0);
    let v_dot_h = max(dot(v, h), 0.0);
    let fresnel = fresnel_schlick(v_dot_h, surface.f0);
    let dfg = textureSampleLevel(brdf_lut, environment_sampler, vec2<f32>(n_dot_v, surface.roughness), 0.0).rg;

    // The base slab's specular lobe, stretched along the tangent where it is anisotropic.
    var distribution = distribution_ggx(n_dot_h, surface.roughness);
    if surface.anisotropy != 0.0 {
        let ab = anisotropic_roughness(surface.roughness, surface.anisotropy);
        distribution = distribution_ggx_anisotropic(
            dot(surface.tangent, h),
            dot(surface.bitangent, h),
            n_dot_h,
            ab.x,
            ab.y,
        );
    }
    var lobe = distribution * visibility_smith(n_dot_v, n_dot_l, surface.roughness);
    if surface.lobe_mix > 0.0 {
        // Two lobes rather than one. Skin's specular is a thin oil film over a much rougher
        // surface and does not fit a single GGX: `roughness` is the film's, tight and wet, and
        // this is the broad skirt the layer under it puts around it. d'Eon and Luebke fit two
        // (GPU Gems 3, chapter 14) and every skin shader since has. A single lobe can only get
        // the skirt by being rough everywhere, which loses the point of light in the middle.
        let broad = clamp(surface.roughness * surface.lobe_ratio, 0.02, 1.0);
        let second = distribution_ggx(n_dot_h, broad) * visibility_smith(n_dot_v, n_dot_l, broad);
        lobe = mix(lobe, second, surface.lobe_mix);
    }
    var specular = lobe * fresnel * energy_compensation(surface.f0, dfg);
    var diffuse = (vec3<f32>(1.0) - fresnel) * (1.0 - surface.metallic) * surface.albedo / PI;
    var color = (diffuse + specular) * n_dot_l;

    // The sheen, over the base slab. Its own lobe, and the base dimmed by what it took.
    if any(surface.sheen_color > vec3<f32>(0.0)) {
        var sheen = surface.sheen_color
            * distribution_charlie(n_dot_h, surface.sheen_roughness)
            * visibility_sheen(n_dot_v, n_dot_l);
        if surface.fuzz_bias > 0.0 {
            // Peach fuzz: the vellus hair on a cheek is invisible face on and a bright rim at
            // the silhouette, because that is where the view crosses the most of it.
            sheen *= pow(clamp(1.0 - n_dot_v, 0.0, 1.0), surface.fuzz_bias);
        }
        // The albedo-scaling a sheen lobe owes the layer under it: what the fuzz reflects is
        // not available to the slab.
        let taken = max(max(surface.sheen_color.r, surface.sheen_color.g), surface.sheen_color.b);
        color = color * (1.0 - taken * 0.157) + sheen * n_dot_l;
    }

    // The clearcoat, over everything. Light meets it first and what gets past is dimmed by
    // its Fresnel, which is why a coated surface looks darker as well as shinier.
    if surface.clearcoat > 0.0 {
        let cn = surface.clearcoat_normal;
        let cn_dot_l = max(dot(cn, l), 0.0);
        let cn_dot_v = max(dot(cn, v), 1e-4);
        let cn_dot_h = max(dot(cn, h), 0.0);
        // A lacquer is a dielectric at an index of about 1.5, so its reflectance is 0.04.
        let coat_fresnel = 0.04 + 0.96 * pow(clamp(1.0 - v_dot_h, 0.0, 1.0), 5.0);
        let coat = distribution_ggx(cn_dot_h, max(surface.clearcoat_roughness, 0.03))
            * visibility_smith(cn_dot_v, cn_dot_l, max(surface.clearcoat_roughness, 0.03))
            * coat_fresnel
            * surface.clearcoat;
        color = color * (1.0 - surface.clearcoat * coat_fresnel) + vec3<f32>(coat) * cn_dot_l;
    }
    return color * radiance;
}

// Everything a point or spot light comes to at one surface point with no BRDF in it: where its
// light arrives from, how much survives the falloff, the cone, the profile and the shadow, and
// -- for a bulb with a radius -- the representative point its highlight is taken from.
//
// A slab and a layered surface want exactly this same geometry and differ only in what they do
// with it afterwards, so it is worked out once here rather than twice below.
struct PunctualGeometry {
    l: vec3<f32>,
    // Where the specular lobe is taken from, which is `l` unless the bulb has a radius.
    l_spec: vec3<f32>,
    attenuation: f32,
    // The roughness the widened lobe uses, and what widening it costs its energy.
    widened: f32,
    spread: f32,
    // Whether the highlight is a disc rather than a point, which is what splits the shading in
    // two: the diffuse from the centre of the bulb, the specular from the representative point.
    sphere: bool,
};

// The geometry of a point or spot light at `position`: inverse-square falloff windowed to its
// range, and for spot lights a smooth cone.
fn punctual_geometry(light: LocalLight, position: vec3<f32>, n: vec3<f32>, v: vec3<f32>, roughness: f32) -> PunctualGeometry {
    let kind = light_kind(light);
    let to_light = light.position_range.xyz - position;
    let distance_squared = max(dot(to_light, to_light), 1e-4);
    let l = to_light * inverseSqrt(distance_squared);
    let range = light.position_range.w;
    let ratio = distance_squared / (range * range);
    let window = clamp(1.0 - ratio * ratio, 0.0, 1.0);
    var attenuation = window * window / distance_squared * local_shadow(light, position, n);
    if kind == LIGHT_SPOT {
        let cone = clamp(dot(-l, light.direction.xyz) * light.spot.x + light.spot.y, 0.0, 1.0);
        attenuation *= cone * cone;
#ifdef TIER_FULL
        // A photometric profile replaces the cone's shape with a real luminaire's: the
        // vertical angle from the light's axis picks a row, and the horizontal angle about it
        // picks a column. The cone still bounds it, so a profile cannot light what is behind
        // the lamp.
        let layer = i32(light.axis_x.w + 0.5) - 1;
        if layer >= 0 {
            let axis = light.direction.xyz;
            let vertical = acos(clamp(dot(-l, axis), -1.0, 1.0)) / 3.14159265;
            // Any two axes across the lamp's own direction; which is which only rotates the
            // profile about its axis, and a luminaire has no preferred roll.
            let side = normalize(cross(axis, select(vec3<f32>(0.0, 1.0, 0.0), vec3<f32>(1.0, 0.0, 0.0), abs(axis.y) > 0.9)));
            let up = cross(axis, side);
            let horizontal = (atan2(dot(-l, up), dot(-l, side)) / 6.2831853) + 0.5;
            attenuation *= textureSampleLevel(
                photometric_profiles,
                environment_sampler,
                vec2<f32>(horizontal, vertical),
                layer,
                0.0,
            ).r;
        }
#endif
    }
    var geometry: PunctualGeometry;
    geometry.l = l;
    geometry.attenuation = attenuation;
    // A bulb with a radius is a sphere light: its highlight is a disc rather than a point.
    // Karis' representative point moves the light to the closest point on the sphere to the
    // reflected ray and widens the lobe by how much of it the sphere covers, which is the
    // cheap way to make a lamp look like a lamp instead of a pinprick.
    let radius = light.direction.w;
    if radius > 0.0 {
        let reflected = reflect(-v, n);
        let centre_to_ray = dot(to_light, reflected) * reflected - to_light;
        let closest = to_light + centre_to_ray
            * clamp(radius * inverseSqrt(max(dot(centre_to_ray, centre_to_ray), 1e-8)), 0.0, 1.0);
        let l_area = normalize(closest);
        let widened = clamp(roughness + radius / (2.0 * sqrt(distance_squared)), 0.0, 1.0);
        // The wider lobe spreads the same energy over more of the surface.
        let normalization = roughness / max(widened, 1e-4);
        let spread = normalization * normalization;
        geometry.l_spec = l_area;
        geometry.widened = widened;
        geometry.spread = spread;
        geometry.sphere = true;
    } else {
        geometry.l_spec = l;
        geometry.widened = roughness;
        geometry.spread = 1.0;
        geometry.sphere = false;
    }
    return geometry;
}

// A point or spot light on an ordinary surface.
fn local_light_contribution(light: LocalLight, position: vec3<f32>, n: vec3<f32>, v: vec3<f32>, albedo: vec3<f32>, metallic: f32, roughness: f32, f0: vec3<f32>) -> vec3<f32> {
    let kind = light_kind(light);
    if kind >= LIGHT_RECT {
        return area_light_contribution(light, position, n, v, albedo, metallic, roughness, f0);
    }
    let geometry = punctual_geometry(light, position, n, v, roughness);
    if geometry.sphere {
        let diffuse_part = light_contribution(n, v, geometry.l, light.color.rgb * geometry.attenuation, albedo, metallic, 1.0, vec3<f32>(0.0));
        let specular_part = light_contribution(n, v, geometry.l_spec, light.color.rgb * geometry.attenuation * geometry.spread, vec3<f32>(0.0), 1.0, geometry.widened, f0);
        return diffuse_part + specular_part;
    }
    return light_contribution(n, v, geometry.l, light.color.rgb * geometry.attenuation, albedo, metallic, roughness, f0);
}

// The same surface with everything but its diffuse taken off it.
//
// A shape of light is shaded in two halves -- the diffuse from where the shape is, the specular
// from the point on it the view reflects towards -- and this is the half that carries the
// albedo. `f0` of zero leaves the Fresnel at zero, so the specular lobe multiplies out to
// nothing and the diffuse is what an unlayered slab's would have been.
fn diffuse_slab(surface: LayeredSurface) -> LayeredSurface {
    var only = surface;
    only.f0 = vec3<f32>(0.0);
    only.roughness = 1.0;
    only.anisotropy = 0.0;
    only.lobe_mix = 0.0;
    only.clearcoat = 0.0;
    only.sheen_color = vec3<f32>(0.0);
    return only;
}

// And the half that carries the lobes: no albedo, and every lobe widened by as much as the
// shape of light widened the base one.
//
// The coat and the sheen are widened by the same amount rather than left alone, because it is
// the light's size that widens a highlight and the coat is under the same panel as the skin is.
// Skin's second lobe follows on its own: it is a fraction of the base roughness.
fn specular_lobes(surface: LayeredSurface, widened: f32) -> LayeredSurface {
    let by = widened - surface.roughness;
    var only = surface;
    only.albedo = vec3<f32>(0.0);
    only.metallic = 1.0;
    only.roughness = widened;
    only.clearcoat_roughness = clamp(surface.clearcoat_roughness + by, 0.0, 1.0);
    only.sheen_roughness = clamp(surface.sheen_roughness + by, 0.0, 1.0);
    return only;
}

// A point or spot light on a layered surface: the same geometry, shaded through every layer the
// material has rather than through the base slab alone.
//
// Without this a rect panel or a lamp would light skin with one specular lobe and no fuzz, and
// a clearcoat with no coat -- which is to say a portrait lit by a softbox would be shaded as
// though the extensions were not there at all.
fn layered_local_light_contribution(surface: LayeredSurface, light: LocalLight, position: vec3<f32>, v: vec3<f32>) -> vec3<f32> {
    let kind = light_kind(light);
    if kind >= LIGHT_RECT {
        return layered_area_light_contribution(surface, light, position, v);
    }
    let geometry = punctual_geometry(light, position, surface.normal, v, surface.roughness);
    if geometry.sphere {
        return layered_light_contribution(diffuse_slab(surface), v, geometry.l, light.color.rgb * geometry.attenuation)
            + layered_light_contribution(specular_lobes(surface, geometry.widened), v, geometry.l_spec, light.color.rgb * geometry.attenuation * geometry.spread);
    }
    return layered_light_contribution(surface, v, geometry.l, light.color.rgb * geometry.attenuation);
}

// The irradiance a rectangle of unit luminance puts on a surface: the solid angle it covers,
// weighted by the cosine, by Lambert's formula for a polygon.
//
// Exact for a Lambertian surface, which is what makes "a rect light's illuminance at its
// normal matches the analytic value" a thing a test can check rather than a thing to eyeball.
fn polygon_irradiance(n: vec3<f32>, corners: array<vec3<f32>, 4>) -> f32 {
    var sum = 0.0;
    for (var i = 0; i < 4; i++) {
        let a = corners[i];
        let b = corners[(i + 1) % 4];
        // The angle the edge subtends, about the axis perpendicular to it.
        let cos_theta = clamp(dot(a, b), -1.0, 1.0);
        let theta = acos(cos_theta);
        let axis = normalize(cross(a, b));
        sum += theta * dot(axis, n);
    }
    return max(sum * 0.5, 0.0);
}

// What a rectangle or a disc of light comes to at one surface point, with no BRDF in it.
//
// The same split as [`PunctualGeometry`] and for the same reason: a slab and a layered surface
// want one set of numbers out of the shape and differ only in what they shade with them.
struct AreaGeometry {
    // Whether the shape lights this point at all: out of range, behind a one-sided panel, or
    // turned away from it are all "no", and the caller returns black.
    lit: bool,
    radiance: vec3<f32>,
    // The cosine-weighted solid angle the shape covers, which already has the `n . l` in it.
    irradiance: f32,
    l_spec: vec3<f32>,
    widened: f32,
    spread: f32,
};

// A rectangle or a disc of light.
//
// The diffuse term is the exact cosine-weighted solid angle the shape covers -- a polygon for
// a rectangle, a closed form for a disc -- so the light a surface receives is the light the
// shape actually sends it. The specular term is the representative point: the closest point
// on the shape to the reflected ray, with the lobe widened by how much of it the shape covers.
// That is an approximation where a linearly transformed cosine would be exact, and it is the
// one part of this that is a stand-in rather than the real thing.
fn area_geometry(light: LocalLight, position: vec3<f32>, n: vec3<f32>, v: vec3<f32>, roughness: f32) -> AreaGeometry {
    var geometry: AreaGeometry;
    geometry.lit = false;
    let centre = light.position_range.xyz;
    let to_light = centre - position;
    let distance_squared = max(dot(to_light, to_light), 1e-4);
    let range = light.position_range.w;
    let ratio = distance_squared / (range * range);
    let window = clamp(1.0 - ratio * ratio, 0.0, 1.0);
    let falloff = window * window;
    if falloff <= 0.0 {
        return geometry;
    }
    let two_sided = light.axis_y.w < 0.0;
    let forward = light.direction.xyz;
    // A one-sided light shines out of its front face only.
    let facing = dot(-to_light, forward);
    if !two_sided && facing <= 0.0 {
        return geometry;
    }
    let half_x = abs(light.axis_x.w);
    let half_y = abs(light.axis_y.w);
    let ex = light.axis_x.xyz * half_x;
    let ey = light.axis_y.xyz * half_y;

    var irradiance = 0.0;
    var closest = centre;
    if light_kind(light) == LIGHT_RECT {
        let corners = array<vec3<f32>, 4>(
            normalize(centre - ex - ey - position),
            normalize(centre + ex - ey - position),
            normalize(centre + ex + ey - position),
            normalize(centre - ex + ey - position),
        );
        irradiance = polygon_irradiance(n, corners);
        // The representative point: the reflected ray where it meets the rectangle's plane,
        // clamped into it.
        let reflected = reflect(-v, n);
        let denom = dot(reflected, forward);
        var on_plane = centre;
        if abs(denom) > 1e-4 {
            let t = dot(centre - position, forward) / denom;
            if t > 0.0 {
                on_plane = position + reflected * t;
            }
        }
        let local = on_plane - centre;
        closest = centre
            + light.axis_x.xyz * clamp(dot(local, light.axis_x.xyz), -half_x, half_x)
            + light.axis_y.xyz * clamp(dot(local, light.axis_y.xyz), -half_y, half_y);
    } else {
        // A disc: the solid angle of a sphere cap, cosine weighted. Exact when the disc faces
        // the surface and close enough when it does not, which is the usual treatment.
        let radius = half_x;
        let distance = sqrt(distance_squared);
        let l = to_light / distance;
        let sin_sigma = clamp(radius / max(distance, radius + 1e-4), 0.0, 1.0);
        let solid_angle = 3.14159265 * sin_sigma * sin_sigma;
        let tilt = select(1.0, abs(dot(l, forward)), true);
        irradiance = solid_angle * max(dot(n, l), 0.0) * tilt;
        let reflected = reflect(-v, n);
        let centre_to_ray = dot(to_light, reflected) * reflected - to_light;
        closest = centre + centre_to_ray
            * clamp(radius * inverseSqrt(max(dot(centre_to_ray, centre_to_ray), 1e-8)), 0.0, 1.0);
    }
    if irradiance <= 0.0 && !two_sided {
        return geometry;
    }

    let radiance = light.color.rgb * falloff * local_shadow(light, position, n);

    // The representative point, with the lobe widened by the shape's own size.
    let to_closest = closest - position;
    let closest_distance = sqrt(max(dot(to_closest, to_closest), 1e-4));
    let l_spec = to_closest / closest_distance;
    let extent = max(half_x, half_y);
    let widened = clamp(roughness + extent / (2.0 * closest_distance), 0.0, 1.0);
    let normalization = roughness / max(widened, 1e-4);
    let spread = normalization * normalization;
    geometry.lit = true;
    geometry.radiance = radiance;
    geometry.irradiance = irradiance;
    geometry.l_spec = l_spec;
    geometry.widened = widened;
    geometry.spread = spread;
    return geometry;
}

// A rectangle or a disc of light on an ordinary surface.
fn area_light_contribution(light: LocalLight, position: vec3<f32>, n: vec3<f32>, v: vec3<f32>, albedo: vec3<f32>, metallic: f32, roughness: f32, f0: vec3<f32>) -> vec3<f32> {
    let geometry = area_geometry(light, position, n, v, roughness);
    if !geometry.lit {
        return vec3<f32>(0.0);
    }
    // Diffuse: the irradiance the shape sends, times the surface's albedo over pi. The `n . l`
    // is already inside the irradiance, so `light_contribution` is not the right tool and the
    // term is written out.
    let diffuse = albedo * (1.0 - metallic) * geometry.radiance * abs(geometry.irradiance) / 3.14159265;
    let specular = light_contribution(
        n,
        v,
        geometry.l_spec,
        geometry.radiance * abs(geometry.irradiance) * geometry.spread / 3.14159265,
        vec3<f32>(0.0),
        1.0,
        geometry.widened,
        f0,
    );
    return diffuse + specular;
}

// A rectangle or a disc of light on a layered surface.
//
// The diffuse half stays as it is above: the shape's own irradiance already carries the cosine,
// so it is written out rather than run through a BRDF that would apply one again. The specular
// half goes through every lobe the material has, at the widened roughness the shape's size asks
// for -- which is what gives skin under a softbox its broad second highlight and its fuzz, and
// a lacquered surface under the same panel its coat.
fn layered_area_light_contribution(surface: LayeredSurface, light: LocalLight, position: vec3<f32>, v: vec3<f32>) -> vec3<f32> {
    let geometry = area_geometry(light, position, surface.normal, v, surface.roughness);
    if !geometry.lit {
        return vec3<f32>(0.0);
    }
    let diffuse = surface.albedo * (1.0 - surface.metallic) * geometry.radiance * abs(geometry.irradiance) / 3.14159265;
    let specular = layered_light_contribution(
        specular_lobes(surface, geometry.widened),
        v,
        geometry.l_spec,
        geometry.radiance * abs(geometry.irradiance) * geometry.spread / 3.14159265,
    );
    return diffuse + specular;
}

// A world direction as the environment's cube maps and harmonics are laid out: turned by the
// sky's rotation (Phase 50), which `sky::cook` would have baked in had it been fixed.
fn env_dir(d: vec3<f32>) -> vec3<f32> {
    let a = frame.environment.z;
    let c = cos(a);
    let s = sin(a);
    return vec3<f32>(c * d.x + s * d.z, d.y, c * d.z - s * d.x);
}

// How much of an image sky lights a frame that has a computed one too (Phase 50d): 0 without
// an image, which leaves the computed sky to light it alone as it always did.
fn image_weight() -> f32 {
    if frame.environment.x <= 0.0 {
        return 0.0;
    }
    return frame.environment.w;
}

// The image sky's prefiltered radiance along a world direction at a mip, tinted and at its
// intensity: what a surface of that roughness reflects of it.
fn environment_specular_at(direction: vec3<f32>, mip: f32) -> vec3<f32> {
    return textureSampleLevel(environment_specular, environment_sampler, env_dir(direction), mip).rgb
        * frame.environment_tint.rgb * frame.environment.x;
}

// Irradiance / PI from the environment's spherical harmonics (sh_basis in environment.rs).
fn sh_irradiance(world_n: vec3<f32>) -> vec3<f32> {
    let n = env_dir(world_n);
    let s = frame.sh;
    return s[0].rgb * 0.282095
        + s[1].rgb * (0.488603 * n.y)
        + s[2].rgb * (0.488603 * n.z)
        + s[3].rgb * (0.488603 * n.x)
        + s[4].rgb * (1.092548 * n.x * n.y)
        + s[5].rgb * (1.092548 * n.y * n.z)
        + s[6].rgb * (0.315392 * (3.0 * n.z * n.z - 1.0))
        + s[7].rgb * (1.092548 * n.x * n.z)
        + s[8].rgb * (0.546274 * (n.x * n.x - n.y * n.y));
}

// Image-based lighting: diffuse from the irradiance, specular from the prefiltered sky with the
// split-sum approximation.
fn environment_light(frag_coord: vec4<f32>, position: vec3<f32>, n: vec3<f32>, v: vec3<f32>, albedo: vec3<f32>, metallic: f32, roughness: f32, f0: vec3<f32>) -> vec3<f32> {
    let n_dot_v = max(dot(n, v), 1e-4);
    let fresnel = f0 + (max(vec3<f32>(1.0 - roughness), f0) - f0) * pow(1.0 - n_dot_v, 5.0);
    var irradiance = max(sh_irradiance(n), vec3<f32>(0.0)) * frame.environment.x;
    if has_atmosphere() {
        // The sky, not a cube map baked from one: a procedural sky changes with the sun, and
        // spherical harmonics fitted at load time would be yesterday's light. An image under it
        // lights by its weight (Phase 50d).
        let air = sky_ambient(n);
        if image_weight() > 0.0 {
            irradiance = mix(air, irradiance, image_weight());
        } else {
            irradiance = air;
        }
    }
    let diffuse = irradiance * albedo * (vec3<f32>(1.0) - fresnel) * (1.0 - metallic);
    return diffuse + ambient_specular(frag_coord, position, n, v, roughness, f0);
}

fn luminance(c: vec3<f32>) -> f32 {
    return dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
}

// The specular the surroundings reflect, from the environment or, without one, the ambient
// hemisphere. Every ambient path uses this one.
fn ambient_specular(frag_coord: vec4<f32>, position: vec3<f32>, n: vec3<f32>, v: vec3<f32>, roughness: f32, f0: vec3<f32>) -> vec3<f32> {
    let n_dot_v = max(dot(n, v), 1e-4);
    var reflected: vec3<f32>;
    if has_atmosphere() {
        // A lat-long table is an environment map like any other: the mip stands in for the
        // width of the lobe, and the split-sum BRDF is the same.
        var prefiltered = sky_radiance_at(reflect(-v, n), roughness * frame.atmosphere.w);
        if image_weight() > 0.0 {
            let image = environment_specular_at(reflect(-v, n), roughness * frame.environment.y);
            prefiltered = mix(prefiltered, image, image_weight());
        }
        let brdf = textureSampleLevel(brdf_lut, environment_sampler, vec2<f32>(n_dot_v, roughness), 0.0).rg;
        reflected = prefiltered * (f0 * brdf.x + brdf.y);
    } else if frame.environment.x <= 0.0 {
        reflected = frame.ambient_color.rgb * f0 * 0.5;
    } else {
        let prefiltered = textureSampleLevel(environment_specular, environment_sampler, env_dir(reflect(-v, n)), roughness * frame.environment.y).rgb
            * frame.environment_tint.rgb;
        let brdf = textureSampleLevel(brdf_lut, environment_sampler, vec2<f32>(n_dot_v, roughness), 0.0).rg;
        reflected = prefiltered * (f0 * brdf.x + brdf.y) * frame.environment.x;
    }
    // A reflection probe stands in for the sky wherever one covers this point: indoors the
    // sky is the wrong answer, and a probe knows what the room looks like.
    let probed = probe_reflection(position, reflect(-v, n), roughness);
    if probed.a > 0.0 {
        let brdf = textureSampleLevel(brdf_lut, environment_sampler, vec2<f32>(n_dot_v, roughness), 0.0).rg;
        reflected = mix(reflected, probed.rgb * (f0 * brdf.x + brdf.y), probed.a);
    }
    // Specular occlusion from the ambient occlusion pass: a crease that hides most of the sky
    // hides most of its reflection too, and the more so the smoother the surface. Only the
    // fallback is dimmed -- a traced reflection has already seen whatever was in the way.
    let occluded = specular_occlusion(frag_coord, n, v, roughness);
    // The fallback chain, nearest answer first: what a ray of this frame actually found, then
    // what the screen can show, then the probes and the sky already folded into `reflected`.
    let traced = traced_reflection(reflected * occluded, frag_coord, n, v, roughness, f0);
    return screen_reflection(traced, frag_coord, n, v, roughness, f0);
}

// The traced reflections under a pixel: the radiance in rgb and how much of it was traced in
// a. The texture is at the traced resolution, so this is a bilinear filter -- done by hand,
// because the texels nothing was traced in (the sky, a surface past the cut) hold zero, and a
// filtered sample would blend that zero in and leave a dark fringe around every reflection.
// Those texels are skipped and the weights renormalised instead.
fn traced_radiance(frag_coord: vec4<f32>) -> vec4<f32> {
#ifdef RAY_QUERY
    let size = vec2<f32>(textureDimensions(traced_reflections, 0));
    let at = frag_coord.xy * frame.reflections.yz * size - vec2<f32>(0.5);
    let base = floor(at);
    let f = at - base;
    var colour = vec3<f32>(0.0);
    var weight = 0.0;
    for (var j = 0; j < 2; j++) {
        for (var i = 0; i < 2; i++) {
            let texel = vec2<i32>(base) + vec2<i32>(i, j);
            if any(texel < vec2<i32>(0)) || any(texel >= vec2<i32>(size)) {
                continue;
            }
            let sample = textureLoad(traced_reflections, texel, 0);
            if sample.a <= 0.0 {
                continue;
            }
            let w = mix(1.0 - f.x, f.x, f32(i)) * mix(1.0 - f.y, f.y, f32(j));
            colour += sample.rgb * w;
            weight += w;
        }
    }
    if weight <= 0.0 {
        return vec4<f32>(0.0);
    }
    return vec4<f32>(colour / weight, weight);
#else
    return vec4<f32>(0.0);
#endif
}

// What a ray-traced reflection found, over whatever the probes and the sky gave. The traced
// texture holds the radiance arriving in the surface's lobe, so it goes through the same
// split-sum BRDF the prefiltered environment does and *replaces* that term rather than adding
// to it. Where nothing was traced -- the pixel was sky, or too rough, or reflections are off
// -- this hands `environment` straight back and the screen-space trace gets its turn.
fn traced_reflection(environment: vec3<f32>, frag_coord: vec4<f32>, n: vec3<f32>, v: vec3<f32>, roughness: f32, f0: vec3<f32>) -> vec3<f32> {
#ifdef RAY_QUERY
    let cut = frame.reflections.x;
    if cut <= 0.0 || roughness >= cut {
        return environment;
    }
    let traced = traced_radiance(frag_coord);
    if traced.a <= 0.0 {
        return environment;
    }
    let n_dot_v = max(dot(n, v), 1e-4);
    let brdf = textureSampleLevel(brdf_lut, environment_sampler, vec2<f32>(n_dot_v, roughness), 0.0).rg;
    // Fades out over the last fifth of the range, so the change of method at the cut is not a
    // line across a floor.
    let fade = clamp((cut - roughness) / (0.2 * cut), 0.0, 1.0);
    return mix(environment, traced.rgb * (f0 * brdf.x + brdf.y), fade);
#else
    return environment;
#endif
}

// How much of the surroundings' specular a surface still sees, from the screen-space ambient
// occlusion. 1 where occlusion is off.
fn specular_occlusion(frag_coord: vec4<f32>, n: vec3<f32>, v: vec3<f32>, roughness: f32) -> f32 {
    if frame.screen.z <= 0.0 {
        return 1.0;
    }
    let ao = screen_occlusion(frag_coord);
    let n_dot_v = max(dot(n, v), 1e-4);
    let sharpness = max(roughness * roughness, 1e-3);
    return clamp(pow(n_dot_v + ao, sharpness) - 1.0 + ao, 0.0, 1.0);
}

// What a reflection probe shows a surface, and how much of it counts. The smallest box
// containing the point wins, so a probe inside another nests the way a level expects; the ray
// is intersected with that box before the cube map is read, or a mirror on a wall shows the
// room from the probe's position instead of its own.
fn probe_reflection(position: vec3<f32>, direction: vec3<f32>, roughness: f32) -> vec4<f32> {
#ifdef TIER_FULL
    var best = -1;
    var smallest = 1e30;
    for (var i = 0; i < MAX_REFLECTION_PROBES; i++) {
        let probe = reflection_probes.probes[i];
        // The slots in use come first, so the first empty one is the end of them.
        if probe.position.w < 0.5 {
            break;
        }
        let inside = probe.extents.xyz - abs(position - probe.position.xyz);
        if any(inside <= vec3<f32>(0.0)) {
            continue;
        }
        let size = probe.extents.x * probe.extents.y * probe.extents.z;
        if size < smallest {
            smallest = size;
            best = i;
        }
    }
    if best < 0 {
        return vec4<f32>(0.0);
    }
    let probe = reflection_probes.probes[best];
    // Where the ray leaves the box, seen from the probe: the parallax correction. Each axis is
    // the distance to the side the ray is heading for, over its speed along that axis, with
    // the sign taken out of both. Dividing the signed distance by the unsigned speed, as this
    // once did, makes the distance negative wherever the ray heads down an axis: the smallest
    // of the three then sent it backwards through the surface, and a wall came out in four
    // differently lit quadrants around the point that reflects straight back at the camera.
    let to_edge = (probe.extents.xyz - sign(direction) * (position - probe.position.xyz))
        / max(abs(direction), vec3<f32>(1e-4));
    let travel = min(to_edge.x, min(to_edge.y, to_edge.z));
    let corrected = position + direction * travel - probe.position.xyz;
    // Roughness picks the mip, as it does for the sky's cube map: the probe's mips are
    // prefiltered for roughness 0 to 1 in even steps (reflection_probe.wgsl), and the sampler
    // blends between the two nearest.
    let mip = clamp(roughness, 0.0, 1.0) * f32(textureNumLevels(reflection_cubes) - 1u);
    var probed = textureSampleLevel(reflection_cubes, environment_sampler, corrected, best, mip);
    // Filtering weighted the colour by the alpha beside it, a ray that met nothing having left
    // zero in both; the alpha is applied once, by whoever blends this in.
    probed = vec4<f32>(probed.rgb / max(probed.a, 1e-4), probed.a);
    // Fade out over the last stretch inside the box, so leaving one doesn't pop, and where the
    // probe's own rays met nothing (its alpha), so the sky shows through instead of a hole.
    let inside = probe.extents.xyz - abs(position - probe.position.xyz);
    let edge = min(inside.x, min(inside.y, inside.z));
    let fade = clamp(edge / max(probe.extents.w, 1e-3), 0.0, 1.0);
    return vec4<f32>(probed.rgb, probed.a * fade);
#else
    return vec4<f32>(0.0);
#endif
}

// What a smooth surface mirrors from the screen, over whatever the environment gave. The
// trace is a mirror ray, so a rough surface takes less of it and past the cut takes none:
// blurring it for rough surfaces is not something this does. Where the trace found nothing --
// off the screen, behind geometry, or pointing back at the camera -- its confidence is 0 and
// the environment's reflection is all that is left, which is the fallback the whole thing
// rests on.
fn screen_reflection(environment: vec3<f32>, frag_coord: vec4<f32>, n: vec3<f32>, v: vec3<f32>, roughness: f32, f0: vec3<f32>) -> vec3<f32> {
#ifdef TIER_FULL
    let cut = frame.screen.w;
    if cut <= 0.0 || roughness >= cut {
        return environment;
    }
    let traced = textureSampleLevel(
        reflections_texture,
        environment_sampler,
        frag_coord.xy * frame.screen.xy,
        0.0,
    );
    if traced.a <= 0.0 {
        return environment;
    }
    let n_dot_v = max(dot(n, v), 1e-4);
    let fresnel = f0 + (max(vec3<f32>(1.0 - roughness), f0) - f0) * pow(1.0 - n_dot_v, 5.0);
    let sharpness = 1.0 - roughness / cut;
    // The colour comes premultiplied by its confidence (ssr.wgsl), so that this filtered read
    // across the edge of a reflection does not mix in the black of a texel that found nothing.
    let colour = traced.rgb / max(traced.a, 1e-4);
    return mix(environment, colour * fresnel, traced.a * sharpness);
#else
    return environment;
#endif
}

// The light the sky sends a surface, or the hemisphere's without an environment.
fn ambient_sky(n: vec3<f32>) -> vec3<f32> {
    if frame.environment.x <= 0.0 {
        return frame.ambient_color.rgb * (0.6 + 0.4 * n.y);
    }
    return max(sh_irradiance(n), vec3<f32>(0.0)) * frame.environment.x;
}

// Blends the dynamic probes' light over whatever ambient light the other paths worked out,
// wherever the probes reach. Only the diffuse part is theirs: a probe says what arrives at a
// point, not what a mirror would show. Where they don't reach -- and on the Downlevel tier,
// which has none -- this hands `ambient` straight back, so a scene without them renders
// exactly as it did.
fn dynamic_ambient(ambient: vec3<f32>, frag_coord: vec4<f32>, position: vec3<f32>, n: vec3<f32>, v: vec3<f32>, albedo: vec3<f32>, metallic: f32, roughness: f32, f0: vec3<f32>) -> vec3<f32> {
#ifdef TIER_FULL
    let probes = ddgi_irradiance(position, n, v);
    if probes.a <= 0.0 {
        return ambient;
    }
    let n_dot_v = max(dot(n, v), 1e-4);
    let fresnel = f0 + (max(vec3<f32>(1.0 - roughness), f0) - f0) * pow(1.0 - n_dot_v, 5.0);
    let diffuse = probes.rgb * albedo * (vec3<f32>(1.0) - fresnel) * (1.0 - metallic);
    // The specular is dimmed where the probes see less light than the open sky, as the baked
    // volume's is.
    let sky = ambient_sky(n);
    let occluded = clamp(luminance(probes.rgb) / max(luminance(sky), 1e-4), 0.0, 1.0);
    return mix(ambient, diffuse + ambient_specular(frag_coord, position, n, v, roughness, f0) * occluded, probes.a);
#else
    return ambient;
#endif
}

// One corner probe of the fragment's cell: its irradiance / PI times its weight, and the weight.
// Trilinear weights are scaled down for probes behind the surface, probes farther away than the
// geometry around them (likely on the other side of it), and probes inside geometry.
fn probe_corner(base: vec3<i32>, offset: vec3<i32>, f: vec3<f32>, position: vec3<f32>, n: vec3<f32>) -> vec4<f32> {
    let cell = base + offset;
    let t = mix(vec3<f32>(1.0) - f, f, vec3<f32>(offset));
    let to_probe = frame.probe_min.xyz + vec3<f32>(cell) * frame.probe_cell.xyz - position;
    let distance = length(to_probe);
    let wrap = (dot(to_probe / max(distance, 1e-4), n) + 1.0) * 0.5;
    let z = cell.z * 4;
    let b0 = textureLoad(light_probes, vec3<i32>(cell.x, cell.y, z), 0);
    let b1 = textureLoad(light_probes, vec3<i32>(cell.x, cell.y, z + 1), 0);
    let b2 = textureLoad(light_probes, vec3<i32>(cell.x, cell.y, z + 2), 0);
    let b3 = textureLoad(light_probes, vec3<i32>(cell.x, cell.y, z + 3), 0);
    let visibility = clamp(b0.a * b0.a / max(distance * distance, 1e-8), 0.05, 1.0);
    let weight = t.x * t.y * t.z * (wrap * wrap + 0.2) * visibility * b1.a;
    let irradiance = b0.rgb * 0.282095 + (b1.rgb * n.y + b2.rgb * n.z + b3.rgb * n.x) * 0.488603;
    return vec4<f32>(max(irradiance, vec3<f32>(0.0)) * weight, weight);
}

// Irradiance / PI from the light probe volume (rgb), and how much it counts (a): 1 among the
// probes, fading to 0 half a cell outside them.
fn probe_light(position: vec3<f32>, n: vec3<f32>) -> vec4<f32> {
    let last = vec3<f32>(frame.probe_counts.xyz - vec3<u32>(1u));
    let grid = (position - frame.probe_min.xyz) / frame.probe_cell.xyz;
    let outside = max(max(-grid, grid - last), vec3<f32>(0.0));
    let coverage = clamp(1.0 - 2.0 * max(outside.x, max(outside.y, outside.z)), 0.0, 1.0);
    if coverage <= 0.0 {
        return vec4<f32>(0.0);
    }
    let clamped = clamp(grid, vec3<f32>(0.0), last);
    let base = min(vec3<i32>(floor(clamped)), vec3<i32>(frame.probe_counts.xyz) - vec3<i32>(2));
    let f = clamped - vec3<f32>(base);
    let sum = probe_corner(base, vec3<i32>(0, 0, 0), f, position, n)
        + probe_corner(base, vec3<i32>(1, 0, 0), f, position, n)
        + probe_corner(base, vec3<i32>(0, 1, 0), f, position, n)
        + probe_corner(base, vec3<i32>(1, 1, 0), f, position, n)
        + probe_corner(base, vec3<i32>(0, 0, 1), f, position, n)
        + probe_corner(base, vec3<i32>(1, 0, 1), f, position, n)
        + probe_corner(base, vec3<i32>(0, 1, 1), f, position, n)
        + probe_corner(base, vec3<i32>(1, 1, 1), f, position, n);
    if sum.a <= 1e-6 {
        return vec4<f32>(0.0);
    }
    return vec4<f32>(sum.rgb / sum.a, coverage);
}

// Ambient light with a probe volume: diffuse from the probes, blended into the environment's
// (or the hemisphere's) outside the volume; specular from the environment (or the hemisphere),
// dimmed where the probes see less light than the open sky.
fn probe_ambient(frag_coord: vec4<f32>, position: vec3<f32>, n: vec3<f32>, v: vec3<f32>, albedo: vec3<f32>, metallic: f32, roughness: f32, f0: vec3<f32>) -> vec3<f32> {
    let probes = probe_light(position, n);
    let n_dot_v = max(dot(n, v), 1e-4);
    let fresnel = f0 + (max(vec3<f32>(1.0 - roughness), f0) - f0) * pow(1.0 - n_dot_v, 5.0);
    let sky_irradiance = ambient_sky(n);
    let specular = ambient_specular(frag_coord, position, n, v, roughness, f0);
    let irradiance = mix(sky_irradiance, probes.rgb, probes.a);
    let occluded = clamp(luminance(probes.rgb) / max(luminance(sky_irradiance), 1e-4), 0.0, 1.0);
    let specular_occlusion = mix(1.0, occluded, probes.a);
    return irradiance * albedo * (vec3<f32>(1.0) - fresnel) * (1.0 - metallic) + specular * specular_occlusion;
}

// ----- toon shading ------------------------------------------------------------------------
//
// The painterly cel look (toon.rs, docs/adr/0053): the direct light cut into soft-edged bands,
// the side a light does not reach tinted rather than black, the sky's light left as it is, a
// rim at the silhouette and one hard highlight. Scene-wide, from the frame uniform; a scene
// without it has `frame.toon.x` at zero and never reaches any of this.

// Whether this frame is toon shaded.
fn toon_on() -> bool {
    return frame.toon.x > 0.5;
}

// How much of a light a surface shows after the bands, 0 to 1, from how much of it arrives:
// n.l times whatever shadowed it. The first edge sits just past the terminator, where a
// painter puts the core shadow; the others are spread evenly up to where the light is full.
fn toon_band(lit: f32) -> f32 {
    let steps = max(floor(frame.toon.x + 0.5), 2.0) - 1.0;
    // A little softness always, so an edge is a line a pixel wide rather than a stair.
    let half_width = max(frame.toon.y, 0.004) * 0.5;
    var level = 0.0;
    for (var i = 0.0; i < steps; i += 1.0) {
        let edge = 0.1 + i * 0.75 / steps;
        level += smoothstep(edge - half_width, edge + half_width, lit);
    }
    return level / steps;
}

// How many texels of its cascade a toon surface looks its main light's shadow up away from
// itself, along its normal: more than the physical shading's `CASCADE_LIFT`, because a band has
// a hard edge where a lobe would have hidden the map's last doubts under a falling n.l.
const TOON_SHADOW_LIFT: f32 = 3.5;

// Everything between the main light and a toon surface (`main_light_shadow`), with the
// cascades looked up `TOON_SHADOW_LIFT` texels out.
fn toon_main_light_shadow(
    clip_position: vec4<f32>,
    world_position: vec3<f32>,
    normal: vec3<f32>,
    n_dot_l: f32,
    depth: f32,
) -> vec3<f32> {
    let shadow = toon_shadow_factor(world_position, normal, n_dot_l, depth) * contact_shadow(clip_position);
    return vec3<f32>(shadow) * shadow_tint(world_position, depth);
}

// The cascades and the clouds for a toon surface (`shadow_factor`), for the terrain, which has
// no contact march or coloured casters to add.
fn toon_shadow_factor(world_position: vec3<f32>, normal: vec3<f32>, n_dot_l: f32, depth: f32) -> f32 {
    return lifted_cascade_factor(world_position, normal, n_dot_l, depth, TOON_SHADOW_LIFT)
        * cloud_shadow(world_position);
}

// How far the normal a surface is shaded with leans from the triangle it is drawn on: the
// distance between the two unit vectors, which is about the angle between them. A floor or a
// box's face leans nowhere; a smooth-shaded sphere leans by up to half the angle between two
// of its facets, and a low-poly one by more. Takes screen derivatives, so it is called where
// the control flow is uniform.
fn toon_facet_lean(world_position: vec3<f32>, geometry_normal: vec3<f32>) -> f32 {
    return toon_lean(cross(dpdx(world_position), dpdy(world_position)), geometry_normal);
}

// The same from `face`, the cross product of the position's screen derivatives, for a caller
// that took them already.
//
// A lean past 60 degrees is not a mesh's but the derivatives': virtual geometry is shaded in
// a full-screen pass, where the pixels of a 2x2 block can come from different triangles or
// objects, and across a silhouette their difference points anywhere. Nothing is known there,
// and a pixel is better believed like its neighbours than lit in a ring round the object.
fn toon_lean(face: vec3<f32>, geometry_normal: vec3<f32>) -> f32 {
    let length_squared = dot(face, face);
    if length_squared <= 1e-30 {
        return 0.0;
    }
    let unit = face * inverseSqrt(length_squared);
    let lean = length(select(-unit, unit, dot(unit, geometry_normal) >= 0.0) - geometry_normal);
    return select(lean, 0.0, lean > 1.0);
}

// How far a light's shadow at a toon surface is to be believed, 0 to 1.
//
// A shadow map sees triangles, and a smooth-shaded surface is drawn with a normal that turns
// across each of them. Near its terminator a facet can already face away from the light while
// the normal it is shaded with still faces it: the map then puts it in shadow -- rightly, for
// the facet -- and a banded light draws that shadow facet by facet along the core shadow, a
// stair a lobe fading with n.l would have hidden. The facet is certain to face the light once
// the geometry's n.l is past the lean between that normal and the facet, so the shadow is let
// go of below that and believed fully a little past it. What the terminator loses this way is
// in the darkest band anyway. A flat receiver -- a street under a low sun, a wall in raking
// light -- leans nowhere, and takes the shadows cast on it at any n.l the sun reaches.
fn toon_shadow_trust(geometry_normal: vec3<f32>, l: vec3<f32>, lean: f32) -> f32 {
    return smoothstep(lean, lean + 0.1, dot(geometry_normal, l));
}

// One light on a toon surface, in the units `light_contribution` returns (the caller's PI
// turns them into radiance).
//
// `radiance` is the light at the surface without its shadow, and `visibility` is the shadow,
// 0 to 1, as far as it is believed (`toon_shadow_trust`): the two are kept apart because the
// shadow is a step like the bands and the falloff is not. `l_spec` is where the highlight is
// taken from, which differs from `l` only for a bulb with a radius. `fill` scales the shadow
// floor: the sun and the other directional lights fill the side they miss with a tinted
// fraction of themselves, which is the painted shadow; a lamp does not, or it would glow
// through the wall it is behind.
//
// `lamp` says which highlight: the painted disc for the sun and the sky's other lights, and for
// a lamp the physical lobe of its bulb -- `lobe_roughness` widened by the bulb and `spread` the
// energy that widening costs (`punctual_geometry`). The disc is the size of the sun's
// highlight whatever lights it, about fifteen degrees across in reflection, and under a lamp a
// few metres up that is not a glint but a lit disc on the ground a metre wide: on a wet street
// at night, the brightest thing in the lamp's pool and nothing like the lamp. A bulb's own
// reflection is a small bright image that a rough surface spreads thin, which is the lobe.
fn toon_light(
    n: vec3<f32>,
    v: vec3<f32>,
    l: vec3<f32>,
    l_spec: vec3<f32>,
    radiance: vec3<f32>,
    visibility: f32,
    albedo: vec3<f32>,
    metallic: f32,
    roughness: f32,
    fill: f32,
    lamp: bool,
    lobe_roughness: f32,
    spread: f32,
) -> vec3<f32> {
    let n_dot_l = clamp(dot(n, l), 0.0, 1.0);
    // The shadow is a step of its own rather than banded with the n.l, and its filtered edge
    // is sharpened into a line as soft as the bands': the middle of the penumbra, four times
    // `softness` wide -- 0.3 to 0.7 at the default -- so a hard toon look has hard shadows.
    let half_step = clamp(frame.toon.y * 4.0, 0.016, 0.5);
    let shadowed = smoothstep(0.5 - half_step, 0.5 + half_step, clamp(visibility, 0.0, 1.0));
    let band = toon_band(n_dot_l) * shadowed;
    let shade = mix(frame.toon_shadow.rgb * (frame.toon.z * fill), vec3<f32>(1.0), band);
    // A metal has no diffuse to band, and in a painting it is its colour all the same: it
    // takes the bands at a little over half its albedo, and its reflections come on top.
    let diffuse = albedo * (1.0 - 0.4 * metallic) * shade / PI;
    if lamp {
        let f0 = mix(vec3<f32>(0.04), albedo, metallic);
        let lobe = light_contribution(n, v, l_spec, vec3<f32>(spread), vec3<f32>(0.0), 1.0, lobe_roughness, f0);
        return diffuse * radiance + lobe * shadowed * radiance;
    }
    // The highlight: a disc where the half vector is within the highlight's size of the
    // normal, a little larger on a rougher surface, and brighter the smoother the surface is --
    // squared, so that a painted plank has next to none and wet stone or metal has one.
    let h = normalize(l_spec + v);
    let size = frame.toon_rim.w * (1.0 + roughness);
    let reach = 0.5 * size * size;
    let n_dot_h = dot(n, h);
    let spot = smoothstep(1.0 - reach * 1.3, 1.0 - reach * 0.7, n_dot_h);
    let gloss = clamp(1.0 - roughness, 0.0, 1.0);
    let colour = mix(vec3<f32>(1.0), albedo, metallic);
    let highlight = colour * (spot * gloss * gloss * frame.toon_shadow.w * band / PI);
    return (diffuse + highlight) * radiance;
}

// Every light on a toon surface: the main light with `main_shadow` (what reaches it past the
// cascades, the clouds, the contact march and any coloured caster), the other directional
// lights, and the clustered lamps. Rects and discs keep their physical shading: a shape of
// light has no one direction to band. `geometry_normal` and its `lean` (`toon_facet_lean`)
// say how far each shadow is believed.
fn toon_direct(
    clip_position: vec4<f32>,
    position: vec3<f32>,
    n: vec3<f32>,
    v: vec3<f32>,
    albedo: vec3<f32>,
    metallic: f32,
    roughness: f32,
    main_shadow: vec3<f32>,
    geometry_normal: vec3<f32>,
    lean: f32,
) -> vec3<f32> {
    let l = normalize(-frame.light_direction.xyz);
    // A coloured shadow is banded by its strongest channel and keeps its colour. A full one has
    // no colour to keep, and the tinted fill on its unlit side is the sun's own.
    let visible = max(main_shadow.r, max(main_shadow.g, main_shadow.b));
    let tint = select(vec3<f32>(1.0), main_shadow / max(visible, 1e-4), visible > 0.01);
    let believed = mix(1.0, visible, toon_shadow_trust(geometry_normal, l, lean));
    var direct = toon_light(n, v, l, l, frame.light_color.rgb * tint, believed, albedo, metallic, roughness, 1.0, false, roughness, 1.0);
    for (var i = 0u; i < frame.light_counts.x; i++) {
        let d = normalize(-frame.extra_directions[i].xyz);
        direct += toon_light(n, v, d, d, frame.extra_colors[i].rgb, 1.0, albedo, metallic, roughness, 1.0, false, roughness, 1.0);
    }
    if frame.light_counts.y > 0u {
        let range = cluster_range(cluster_of(clip_position, position));
        for (var i = 0u; i < range.y; i++) {
            let light = local_light(cluster_light(range.x + i));
            if light_kind(light) >= LIGHT_RECT {
                let f0 = mix(vec3<f32>(0.04), albedo, metallic);
                direct += area_light_contribution(light, position, n, v, albedo, metallic, roughness, f0);
                continue;
            }
            let geometry = punctual_geometry(light, position, n, v, roughness);
            // The attenuation is the falloff -- the inverse square windowed to the range, and
            // the cone -- times the shadow. The falloff stays smooth; the shadow is taken back
            // out of it to be stepped like the bands.
            let to_light = light.position_range.xyz - position;
            let distance_squared = max(dot(to_light, to_light), 1e-4);
            let range = light.position_range.w;
            let ratio = distance_squared / (range * range);
            let window = clamp(1.0 - ratio * ratio, 0.0, 1.0);
            var falloff = window * window / distance_squared;
            if light_kind(light) == LIGHT_SPOT {
                let cone = clamp(dot(-geometry.l, light.direction.xyz) * light.spot.x + light.spot.y, 0.0, 1.0);
                falloff *= cone * cone;
            }
            if falloff <= 0.0 {
                continue;
            }
            let shadow = geometry.attenuation / falloff;
            direct += toon_light(
                n,
                v,
                geometry.l,
                geometry.l_spec,
                light.color.rgb * falloff,
                mix(1.0, shadow, toon_shadow_trust(geometry_normal, geometry.l, lean)),
                albedo,
                metallic,
                roughness,
                0.0,
                true,
                geometry.widened,
                geometry.spread,
            );
        }
    }
    return direct;
}

// The rim: a thin band of warm light along the silhouette, stronger on the side the main light
// is on and in the light than in shadow. `curvature` is how fast the geometry's normal turns
// across a pixel -- a flat floor seen edge on has a grazing view as much as a sphere's edge
// does, and only the sphere has a silhouette there.
fn toon_rim(
    n: vec3<f32>,
    v: vec3<f32>,
    curvature: f32,
    visibility: f32,
    albedo: vec3<f32>,
) -> vec3<f32> {
    if frame.toon.w <= 0.0 {
        return vec3<f32>(0.0);
    }
    let l = normalize(-frame.light_direction.xyz);
    let grazing = 1.0 - clamp(dot(n, v), 0.0, 1.0);
    let soft = max(frame.toon.y, 0.02);
    let edge = smoothstep(0.62 - soft, 0.62 + soft, grazing);
    let lit_side = mix(0.25, 1.0, smoothstep(-0.3, 0.5, dot(n, l)));
    let shaded = mix(0.4, 1.0, clamp(visibility, 0.0, 1.0));
    let curved = smoothstep(0.0015, 0.008, curvature);
    let colour = frame.toon_rim.rgb * mix(albedo, vec3<f32>(1.0), 0.5);
    return colour * frame.light_color.rgb * (frame.toon.w * edge * lit_side * shaded * curved);
}

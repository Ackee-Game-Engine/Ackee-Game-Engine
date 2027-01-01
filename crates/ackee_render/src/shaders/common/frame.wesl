// The frame bind group (group 0): the frame uniform, the clustered point and spot lights
// and how a fragment finds its cluster, the shadow maps, image-based lighting, light probes,
// screen-space ambient occlusion, reflections and the sky's table. Every shader that lights a
// surface reads it (common/lighting.wgsl).

@if(TIER_FULL) import package::common::probes::ProbeFrame;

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
    // The frame's mirror (planar.rs): xyz its plane's unit normal, w its offset, so a point
    // is on it where `dot(xyz, point) + w` is zero and in front of it where that is positive.
    planar_plane: vec4<f32>,
    // x: how much of the planar reflection a surface in the plane takes (0: no mirror this
    // frame), y: how far from the plane it still does, in metres, z: the roughness past which
    // it does not
    planar_params: vec4<f32>,
    // Places under the ground (shelters.rs), which the sky neither lights nor rains on. x: how
    // many of `shelters` there are, y: how much of the terrain the camera sees through
    shelter_info: vec4<f32>,
    // The box round them all.
    shelter_min: vec4<f32>,
    shelter_max: vec4<f32>,
    // Two vectors each. First xyz: a point of the tube's floor, w: its radius; then xyz: the
    // tube's other end, w: how much of the sky each end sees, as `sky_a * 256 + sky_b` of 255ths
    shelters: array<vec4<f32>, 64>,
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

// The lights, and after the first FULL_LIGHTS of them the decals (decal_at below).
@if(TIER_FULL)
@group(0) @binding(3) var<storage, read> local_lights: array<LocalLight>;
// Per cluster: where its lights start in cluster_indices, and how many lights, decals and fog
// volumes it lists. The decals' and the fog volumes' lists sit after every cluster's lights, at
// fixed strides, so they need no offsets of their own.
@if(TIER_FULL)
@group(0) @binding(4) var<storage, read> cluster_ranges: array<vec4<u32>>;
@if(TIER_FULL)
@group(0) @binding(5) var<storage, read> cluster_indices: array<u32>;

// The Full tier's list layout (clustered/mod.rs and clustered/gpu.rs): FULL_LIGHTS,
// CLUSTER_COUNT, FULL_LIGHTS_PER_CLUSTER, FULL_DECALS_PER_CLUSTER and
// FULL_FOG_VOLUMES_PER_CLUSTER there.
@if(TIER_FULL)
const DECAL_BASE: u32 = 4096u;
@if(TIER_FULL)
const CLUSTER_COUNT: u32 = CLUSTER_TILES_X * CLUSTER_TILES_Y * CLUSTER_SLICES;
@if(TIER_FULL)
const LIGHTS_PER_CLUSTER: u32 = 128u;
@if(TIER_FULL)
const DECALS_PER_CLUSTER: u32 = 64u;
@if(TIER_FULL)
const FOG_VOLUMES_PER_CLUSTER: u32 = 32u;
@if(TIER_FULL)
const DECAL_LISTS: u32 = CLUSTER_COUNT * LIGHTS_PER_CLUSTER;
@if(TIER_FULL)
const FOG_VOLUME_LISTS: u32 = DECAL_LISTS + CLUSTER_COUNT * DECALS_PER_CLUSTER;

@if(TIER_FULL)
fn local_light(i: u32) -> LocalLight {
    return local_lights[i];
}

@if(TIER_FULL)
fn cluster_range(cluster: u32) -> vec2<u32> {
    return cluster_ranges[cluster].xy;
}

@if(TIER_FULL)
fn cluster_light(i: u32) -> u32 {
    return cluster_indices[i];
}
// DOWNLEVEL_LIGHTS in clustered/mod.rs.
@if(!TIER_FULL)
struct LocalLights {
    lights: array<LocalLight, 170>,
};

@if(!TIER_FULL)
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
@if(!TIER_FULL)
@group(0) @binding(4) var cluster_indices: texture_2d<u32>;

@if(!TIER_FULL)
const CLUSTER_STRIDE: u32 = 32u;
@if(!TIER_FULL)
const CLUSTER_ROW: u32 = 4096u;

@if(!TIER_FULL)
fn local_light(i: u32) -> LocalLight {
    return local_lights.lights[i];
}

@if(!TIER_FULL)
fn cluster_slot(i: u32) -> u32 {
    return textureLoad(cluster_indices, vec2<i32>(i32(i % CLUSTER_ROW), i32(i / CLUSTER_ROW)), 0).r;
}

@if(!TIER_FULL)
fn cluster_range(cluster: u32) -> vec2<u32> {
    let base = cluster * CLUSTER_STRIDE;
    return vec2<u32>(base, cluster_slot(base) >> 16u);
}

@if(!TIER_FULL)
fn cluster_light(i: u32) -> u32 {
    return cluster_slot(i) & 0xffffu;
}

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

// The dynamic probes (ddgi.rs): where their cascades sit, the two atlases they keep and the
// texel a probe that says where it moved to and whether it counts. 1x1 placeholders when the
// probes are off, which read as no coverage.
@if(TIER_FULL)
@group(0) @binding(13) var<uniform> probe_frame: ProbeFrame;
// The irradiance atlas's lower rows carry where each probe moved to and whether it counts.
@if(TIER_FULL)
@group(0) @binding(14) var probe_irradiance_atlas: texture_2d<f32>;
@if(TIER_FULL)
@group(0) @binding(15) var probe_distance_atlas: texture_2d<f32>;
// The screen-space reflections traced before this pass (ssr.wgsl), at half resolution: the
// colour a mirror ray found and how much it is to be believed. 1x1 empty when they are off.
@if(TIER_FULL)
@group(0) @binding(16) var reflections_texture: texture_2d<f32>;

// The reflection probes (reflection_probes.rs): a box each, and a cube map each traced from
// the voxel clipmap. A probe with w = 0 in its position is not in use.
@if(TIER_FULL)
struct ReflectionProbeBox {
    // xyz: where the probe stands, w: 1 while it is in use
    position: vec4<f32>,
    // xyz: half the box it answers for, w: how far inside the edge it fades out
    extents: vec4<f32>,
};

// MAX_REFLECTION_PROBES in reflection_probes.rs. The slots in use are the first ones, with no
// gaps, so a walk over them stops at the first that is not.
@if(TIER_FULL)
const MAX_REFLECTION_PROBES: i32 = 32;

@if(TIER_FULL)
struct ReflectionProbeBoxes {
    probes: array<ReflectionProbeBox, MAX_REFLECTION_PROBES>,
};

@if(TIER_FULL)
@group(0) @binding(17) var<uniform> reflection_probes: ReflectionProbeBoxes;
@if(TIER_FULL)
@group(0) @binding(18) var reflection_cubes: texture_cube_array<f32>;
// The ray-traced reflections (ray_reflections.rs), denoised, at the traced resolution: the
// radiance arriving in the surface's GGX lobe, and how far the ray went (0 where none did).
// 1x1 empty in a frame that traced nothing, which reads as no confidence everywhere. Unlike
// the rest of this group the binding follows the capability, not the tier: a WebGPU-class GPU
// is promised sixteen sampled textures a stage and the terrain shader already uses them all.
@if(TIER_FULL && RAY_QUERY)
@group(0) @binding(19) var traced_reflections: texture_2d<f32>;

// The lit frame a transmissive surface shows through itself: the frame before this one, which
// is the same copy the screen-space reflections march. A forward pass cannot read the target
// it is writing, so refraction is a frame behind; with a still camera it is exact.
@if(TIER_FULL)
@group(0) @binding(20) var scene_colour: texture_2d<f32>;
// The photometric profiles a spot light can be shaped by: one layer each, vertical angle down
// the rows and horizontal across (ies.rs).
@if(TIER_FULL)
@group(0) @binding(21) var photometric_profiles: texture_2d_array<f32>;
// How much of the main light reaches each pixel after the screen-space contact march
// (contact_shadows.wgsl): 1 where nothing short of the shadow map's reach blocked it.
@if(TIER_FULL)
@group(0) @binding(22) var contact_shadow_mask: texture_2d<f32>;
// What a transparent caster left of the light, per cascade: white where nothing tinted it.
@if(TIER_FULL)
@group(0) @binding(23) var shadow_tint_maps: texture_2d_array<f32>;

// How much of the sky a point sees past the ground over it: 1 in the open, falling to 0 inside
// a tunnel away from its openings. The tube is the one `ackee_terrain::tunnel` builds: walls
// half a radius high under a round arch, on a floor between the two points.
fn sky_shelter(position: vec3<f32>) -> f32 {
    let count = u32(frame.shelter_info.x);
    if count == 0u || any(position < frame.shelter_min.xyz) || any(position > frame.shelter_max.xyz) {
        return 1.0;
    }
    var sky = 1.0;
    // How far past the end of its stretch the one counted is: on the outside of a bend a point
    // is past the end of both.
    var past = 1e9;
    for (var i = 0u; i < count; i++) {
        let a = frame.shelters[2u * i];
        let b = frame.shelters[2u * i + 1u];
        let along = b.xyz - a.xyz;
        let to = position - a.xyz;
        let reach = max(length(along.xz), 1e-3);
        let t_free = dot(to.xz, along.xz) / (reach * reach);
        let t = clamp(t_free, 0.0, 1.0);
        let off = to - along * t;
        // Half the shell's thickness over the lining, so the lining is inside, and the outside
        // is not, where the stretch cuts a bend's corner.
        let radius = a.w + 0.5 * clamp(a.w * 0.08, 0.2, 0.6);
        let across = dot(off.xz, off.xz);
        if across > radius * radius || off.y < -0.15 || off.y > a.w * 0.5 + sqrt(radius * radius - across) {
            continue;
        }
        let sky_a = floor(b.w / 256.0);
        let sky_b = b.w - sky_a * 256.0;
        let here = mix(sky_a, sky_b, t) / 255.0;
        let over = abs(t_free - t) * reach;
        if over < past - 0.01 {
            past = over;
            sky = here;
        } else if over < past + 0.01 {
            sky = min(sky, here);
        }
    }
    // Seen through the ground, the inside is lit as if the ground were not there.
    return mix(sky, 1.0, frame.shelter_info.y);
}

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

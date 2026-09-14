// Ackee forward shader: metallic-roughness PBR (Cook-Torrance GGX) with glTF texture maps, a
// main directional light with a PCF-filtered shadow map, up to three more directional lights,
// point and spot lights from the fragment's light cluster, indirect light from a baked light
// probe volume, image-based lighting from the environment (or a hemisphere ambient term without
// one) and emissive. Light values are in
// kilolux.
// Writes linear HDR color; post.wgsl adds bloom and tonemaps.
//
// Fragment entry points per material template: fs_main (lit and transparent), fs_unlit and
// fs_masked.

#include "common/object.wgsl"
#include "common/material.wgsl"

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
    // x: extra directional lights, y: local lights
    light_counts: vec4<u32>,
    // Directional lights after the main one: direction they travel, and color * intensity.
    extra_directions: array<vec4<f32>, 3>,
    extra_colors: array<vec4<f32>, 3>,
    // The environment's irradiance / PI as L2 spherical harmonics (rgb).
    sh: array<vec4<f32>, 9>,
    // x: sky intensity (0 without an environment), y: the specular cube map's last mip
    environment: vec4<f32>,
    // The light probe volume: first probe (w: 1 when there is a volume), distance between
    // probes, probes along each axis.
    probe_min: vec4<f32>,
    probe_cell: vec4<f32>,
    probe_counts: vec4<u32>,
    // x: 1 / width, y: 1 / height, z: 1 when screen-space ambient occlusion is on
    screen: vec4<f32>,
};

// A point or spot light.
struct LocalLight {
    // xyz: world position, w: range
    position_range: vec4<f32>,
    // rgb: color * candela / 1000, w: 1 for spot lights
    color: vec4<f32>,
    // xyz: where a spot light points
    direction: vec4<f32>,
    // x: angle scale, y: angle offset
    spot: vec4<f32>,
};

// The light clusters (see clustered/mod.rs): a 16 x 9 x 24 grid; each cluster's range is an
// offset and a count into the cluster light indices.
const CLUSTER_TILES_X: u32 = 16u;
const CLUSTER_TILES_Y: u32 = 9u;
const CLUSTER_SLICES: u32 = 24u;

#ifdef TIER_FULL
@group(0) @binding(3) var<storage, read> local_lights: array<LocalLight>;
@group(0) @binding(4) var<storage, read> cluster_ranges: array<vec2<u32>>;
@group(0) @binding(5) var<storage, read> cluster_indices: array<u32>;

fn local_light(i: u32) -> LocalLight {
    return local_lights[i];
}

fn cluster_range(cluster: u32) -> vec2<u32> {
    return cluster_ranges[cluster];
}

fn cluster_light(i: u32) -> u32 {
    return cluster_indices[i];
}
#else
// DOWNLEVEL_LIGHTS in clustered/mod.rs.
struct LocalLights {
    lights: array<LocalLight, 256>,
};

@group(0) @binding(3) var<uniform> local_lights: LocalLights;
// One texel per cluster (144 per row): offset and count.
@group(0) @binding(4) var cluster_ranges: texture_2d<u32>;
// Light indices, 4096 per row.
@group(0) @binding(5) var cluster_indices: texture_2d<u32>;

fn local_light(i: u32) -> LocalLight {
    return local_lights.lights[i];
}

fn cluster_range(cluster: u32) -> vec2<u32> {
    return textureLoad(cluster_ranges, vec2<i32>(i32(cluster % 144u), i32(cluster / 144u)), 0).rg;
}

fn cluster_light(i: u32) -> u32 {
    return textureLoad(cluster_indices, vec2<i32>(i32(i % 4096u), i32(i / 4096u)), 0).r;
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

@group(3) @binding(0) var<uniform> skin: Skin;

struct VertexIn {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    // xyz: tangent, w: bitangent sign
    @location(5) tangent: vec4<f32>,
    @location(6) uv1: vec2<f32>,
    @builtin(instance_index) instance: u32,
};

struct VertexOut {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) world_position: vec3<f32>,
    @location(1) world_normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) world_tangent: vec4<f32>,
    @location(4) uv1: vec2<f32>,
};

const PI: f32 = 3.14159265;

@vertex
fn vs_main(in: VertexIn) -> VertexOut {
    let object = objects[in.instance];
    let world = object.model * vec4<f32>(in.position, 1.0);
    var out: VertexOut;
    out.clip_position = frame.view_proj * world;
    out.world_position = world.xyz;
    out.world_normal = (object.normal_matrix * vec4<f32>(in.normal, 0.0)).xyz;
    out.uv = in.uv;
    out.world_tangent = vec4<f32>((object.model * vec4<f32>(in.tangent.xyz, 0.0)).xyz, in.tangent.w);
    out.uv1 = in.uv1;
    return out;
}

@vertex
fn vs_skinned(
    in: VertexIn,
    @location(3) joints: vec4<u32>,
    @location(4) weights: vec4<f32>,
) -> VertexOut {
    let object = objects[in.instance];
    let deform = skin_deform(joints, weights);
    let local = deform * vec4<f32>(in.position, 1.0);
    let world = object.model * local;
    var out: VertexOut;
    out.clip_position = frame.view_proj * world;
    out.world_position = world.xyz;
    out.world_normal = (object.normal_matrix * (deform * vec4<f32>(in.normal, 0.0))).xyz;
    out.uv = in.uv;
    let tangent = object.model * (deform * vec4<f32>(in.tangent.xyz, 0.0));
    out.world_tangent = vec4<f32>(tangent.xyz, in.tangent.w);
    out.uv1 = in.uv1;
    return out;
}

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

// 0 = fully shadowed, 1 = lit, in one cascade of the main light's shadow. The sample point moves
// out along the normal by a texel or so, and slope-scaled depth bias covers the rest.
fn cascade_shadow(cascade: u32, world_position: vec3<f32>, normal: vec3<f32>, n_dot_l: f32) -> f32 {
    let params = frame.cascade_params[cascade];
    let clip = frame.cascade_view_proj[cascade] * vec4<f32>(world_position + normal * params.y * 1.5, 1.0);
    let bias = params.y * (1.0 + 2.0 * (1.0 - n_dot_l)) / params.z;
    return pcf(shadow_map, cascade, clip, bias, frame.shadow_params.z);
}

// The main light's shadow at `depth` along the view: the cascade that depth falls in, blended
// into the next over the last tenth of it, fading out past the last one.
fn shadow_factor(world_position: vec3<f32>, normal: vec3<f32>, n_dot_l: f32, depth: f32) -> f32 {
    let count = u32(frame.shadow_params.y);
    if frame.shadow_params.x < 0.5 || count == 0u {
        return 1.0;
    }
    var cascade = count;
    for (var i = 0u; i < count; i++) {
        if depth < frame.cascade_params[i].x {
            cascade = i;
            break;
        }
    }
    if cascade == count {
        return 1.0;
    }
    var shadow = cascade_shadow(cascade, world_position, normal, n_dot_l);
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
            next = cascade_shadow(cascade + 1u, world_position, normal, n_dot_l);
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
    return pcf(local_shadow_maps, layer, clip, 0.0001, frame.shadow_params.w);
}

// Cook-Torrance GGX for one light: radiance arriving from direction `l`, times n.l.
fn light_contribution(n: vec3<f32>, v: vec3<f32>, l: vec3<f32>, radiance: vec3<f32>, albedo: vec3<f32>, metallic: f32, roughness: f32, f0: vec3<f32>) -> vec3<f32> {
    let h = normalize(l + v);
    let n_dot_l = max(dot(n, l), 0.0);
    let n_dot_v = max(dot(n, v), 1e-4);
    let n_dot_h = max(dot(n, h), 0.0);
    let fresnel = fresnel_schlick(max(dot(h, v), 0.0), f0);
    let specular = distribution_ggx(n_dot_h, roughness) * geometry_smith(n_dot_v, n_dot_l, roughness) * fresnel
        / max(4.0 * n_dot_v * n_dot_l, 1e-4);
    let diffuse = (vec3<f32>(1.0) - fresnel) * (1.0 - metallic) * albedo / PI;
    return (diffuse + specular) * radiance * n_dot_l;
}

// A point or spot light's contribution at `position`: inverse-square falloff windowed to its
// range, and for spot lights a smooth cone.
fn local_light_contribution(light: LocalLight, position: vec3<f32>, n: vec3<f32>, v: vec3<f32>, albedo: vec3<f32>, metallic: f32, roughness: f32, f0: vec3<f32>) -> vec3<f32> {
    let to_light = light.position_range.xyz - position;
    let distance_squared = max(dot(to_light, to_light), 1e-4);
    let l = to_light * inverseSqrt(distance_squared);
    let range = light.position_range.w;
    let ratio = distance_squared / (range * range);
    let window = clamp(1.0 - ratio * ratio, 0.0, 1.0);
    var attenuation = window * window / distance_squared * local_shadow(light, position, n);
    if light.color.w > 0.5 {
        let cone = clamp(dot(-l, light.direction.xyz) * light.spot.x + light.spot.y, 0.0, 1.0);
        attenuation *= cone * cone;
    }
    return light_contribution(n, v, l, light.color.rgb * attenuation, albedo, metallic, roughness, f0);
}

// Irradiance / PI from the environment's spherical harmonics (sh_basis in environment.rs).
fn sh_irradiance(n: vec3<f32>) -> vec3<f32> {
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
fn environment_light(n: vec3<f32>, v: vec3<f32>, albedo: vec3<f32>, metallic: f32, roughness: f32, f0: vec3<f32>) -> vec3<f32> {
    let n_dot_v = max(dot(n, v), 1e-4);
    let fresnel = f0 + (max(vec3<f32>(1.0 - roughness), f0) - f0) * pow(1.0 - n_dot_v, 5.0);
    let diffuse = max(sh_irradiance(n), vec3<f32>(0.0)) * albedo * (vec3<f32>(1.0) - fresnel) * (1.0 - metallic);
    let prefiltered = textureSampleLevel(environment_specular, environment_sampler, reflect(-v, n), roughness * frame.environment.y).rgb;
    let brdf = textureSampleLevel(brdf_lut, environment_sampler, vec2<f32>(n_dot_v, roughness), 0.0).rg;
    return (diffuse + prefiltered * (f0 * brdf.x + brdf.y)) * frame.environment.x;
}

fn luminance(c: vec3<f32>) -> f32 {
    return dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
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
fn probe_ambient(position: vec3<f32>, n: vec3<f32>, v: vec3<f32>, albedo: vec3<f32>, metallic: f32, roughness: f32, f0: vec3<f32>) -> vec3<f32> {
    let probes = probe_light(position, n);
    let n_dot_v = max(dot(n, v), 1e-4);
    let fresnel = f0 + (max(vec3<f32>(1.0 - roughness), f0) - f0) * pow(1.0 - n_dot_v, 5.0);
    var sky_irradiance: vec3<f32>;
    var specular: vec3<f32>;
    if frame.environment.x > 0.0 {
        sky_irradiance = max(sh_irradiance(n), vec3<f32>(0.0)) * frame.environment.x;
        let prefiltered = textureSampleLevel(environment_specular, environment_sampler, reflect(-v, n), roughness * frame.environment.y).rgb;
        let brdf = textureSampleLevel(brdf_lut, environment_sampler, vec2<f32>(n_dot_v, roughness), 0.0).rg;
        specular = prefiltered * (f0 * brdf.x + brdf.y) * frame.environment.x;
    } else {
        sky_irradiance = frame.ambient_color.rgb * (0.6 + 0.4 * n.y);
        specular = frame.ambient_color.rgb * f0 * 0.5;
    }
    let irradiance = mix(sky_irradiance, probes.rgb, probes.a);
    let occluded = clamp(luminance(probes.rgb) / max(luminance(sky_irradiance), 1e-4), 0.0, 1.0);
    let specular_occlusion = mix(1.0, occluded, probes.a);
    return irradiance * albedo * (vec3<f32>(1.0) - fresnel) * (1.0 - metallic) + specular * specular_occlusion;
}

// Lit shading. Back faces (of double-sided materials) shade with the normal flipped.
// `screen_ao` darkens ambient light (screen-space ambient occlusion; 1 for none).
fn shade_lit(in: VertexOut, front_facing: bool, screen_ao: f32) -> vec4<f32> {
    // Every map is sampled up front: implicit-derivative sampling can't sit in a branch.
    let albedo = material_albedo(in.uv, in.uv1);
    let normal_xy = textureSample(normal_texture, material_sampler, map_uv(MAP_NORMAL, in.uv, in.uv1)).xy * 2.0 - 1.0;
    let metallic_roughness = textureSample(metallic_roughness_texture, material_sampler, map_uv(MAP_METALLIC_ROUGHNESS, in.uv, in.uv1));
    let occlusion_map = textureSample(occlusion_texture, material_sampler, map_uv(MAP_OCCLUSION, in.uv, in.uv1)).r;
    let emissive_map = textureSample(emissive_texture, material_sampler, map_uv(MAP_EMISSIVE, in.uv, in.uv1)).rgb;

    let metallic = material.params.x * metallic_roughness.b;
    let roughness = max(material.params.y * metallic_roughness.g, 0.04);
    // Written so a white occlusion map gives exactly 1.
    let occlusion = (1.0 + (occlusion_map - 1.0) * material.params.w) * screen_ao;

    var n = normalize(select(-in.world_normal, in.world_normal, front_facing));
    if material.maps.x != 0u {
        // Gram-Schmidt the interpolated tangent against the normal, then leave tangent space.
        let t = normalize(in.world_tangent.xyz - n * dot(n, in.world_tangent.xyz));
        let b = cross(n, t) * in.world_tangent.w;
        // Z from the unit length, before scaling (glTF scales X and Y only).
        let normal_z = sqrt(max(1.0 - dot(normal_xy, normal_xy), 0.0));
        let scaled = vec3<f32>(normal_xy * material.params.z, normal_z);
        n = normalize(t * scaled.x + b * scaled.y + n * scaled.z);
    }
    let v = normalize(frame.camera_position.xyz - in.world_position);
    let l = normalize(-frame.light_direction.xyz);
    let n_dot_l = max(dot(n, l), 0.0);
    let view_depth = dot(in.world_position - frame.camera_position.xyz, frame.camera_forward.xyz);

    let f0 = mix(vec3<f32>(0.04), albedo.rgb, metallic);
    var direct = light_contribution(n, v, l, frame.light_color.rgb, albedo.rgb, metallic, roughness, f0)
        * shadow_factor(in.world_position, normalize(in.world_normal), n_dot_l, view_depth);
    for (var i = 0u; i < frame.light_counts.x; i++) {
        direct += light_contribution(n, v, normalize(-frame.extra_directions[i].xyz), frame.extra_colors[i].rgb, albedo.rgb, metallic, roughness, f0);
    }
    if frame.light_counts.y > 0u {
        let range = cluster_range(cluster_of(in.clip_position, in.world_position));
        for (var i = 0u; i < range.y; i++) {
            let light = local_light(cluster_light(range.x + i));
            direct += local_light_contribution(light, in.world_position, n, v, albedo.rgb, metallic, roughness, f0);
        }
    }

    // The environment's light, or without one a hemisphere ambient: brighter from above, dimmer
    // from below. Occlusion only darkens this.
    var ambient: vec3<f32>;
    if frame.probe_min.w > 0.0 {
        ambient = probe_ambient(in.world_position, n, v, albedo.rgb, metallic, roughness, f0) * occlusion;
    } else if frame.environment.x > 0.0 {
        ambient = environment_light(n, v, albedo.rgb, metallic, roughness, f0) * occlusion;
    } else {
        let sky = 0.6 + 0.4 * n.y;
        ambient = (frame.ambient_color.rgb * sky * albedo.rgb * (1.0 - 0.5 * metallic)
            + frame.ambient_color.rgb * f0 * 0.5) * occlusion;
    }

    let color = direct * PI + ambient + material.emissive.rgb * emissive_map;
    return vec4<f32>(color, albedo.a);
}

@fragment
fn fs_main(in: VertexOut, @builtin(front_facing) front_facing: bool) -> @location(0) vec4<f32> {
    return shade_lit(in, front_facing, screen_occlusion(in.clip_position));
}

// Transparent surfaces aren't in the depth pre-pass, so screen-space occlusion doesn't apply.
@fragment
fn fs_transparent(in: VertexOut, @builtin(front_facing) front_facing: bool) -> @location(0) vec4<f32> {
    return shade_lit(in, front_facing, 1.0);
}

// Cuts out texels below the alpha cutoff, after shading (so sampling stays in uniform
// control flow).
@fragment
fn fs_masked(in: VertexOut, @builtin(front_facing) front_facing: bool) -> @location(0) vec4<f32> {
    let color = shade_lit(in, front_facing, screen_occlusion(in.clip_position));
    if color.a < material.alpha.x {
        discard;
    }
    return color;
}

// Base color plus emissive, without lighting.
@fragment
fn fs_unlit(in: VertexOut) -> @location(0) vec4<f32> {
    let albedo = material_albedo(in.uv, in.uv1);
    let emissive_map = textureSample(emissive_texture, material_sampler, map_uv(MAP_EMISSIVE, in.uv, in.uv1)).rgb;
    return vec4<f32>(albedo.rgb + material.emissive.rgb * emissive_map, albedo.a);
}

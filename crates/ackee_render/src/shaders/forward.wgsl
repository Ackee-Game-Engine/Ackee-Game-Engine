// Ackee forward shader: metallic-roughness PBR (Cook-Torrance GGX) with glTF texture maps,
// one directional light with a PCF-filtered shadow map, a hemisphere ambient term and
// emissive. Writes linear HDR color; post.wgsl adds bloom and tonemaps.

#include "common/object.wgsl"

struct Frame {
    view_proj: mat4x4<f32>,
    camera_position: vec4<f32>,
    // xyz: direction the light travels (world space)
    light_direction: vec4<f32>,
    // rgb: color * intensity
    light_color: vec4<f32>,
    ambient_color: vec4<f32>,
    light_view_proj: mat4x4<f32>,
    // x: shadows enabled (0/1), y: depth bias, z: 1 / shadow map size
    shadow_params: vec4<f32>,
};

struct Material {
    base_color: vec4<f32>,
    // x: metallic, y: roughness, z: normal map scale, w: occlusion strength
    params: vec4<f32>,
    emissive: vec4<f32>,
    // x: 1 when there is a normal map. y: one bit per map sampled with the second UV set
    // (MAP_BASE_COLOR and so on).
    maps: vec4<u32>,
};

const MAP_BASE_COLOR: u32 = 1u;
const MAP_NORMAL: u32 = 2u;
const MAP_METALLIC_ROUGHNESS: u32 = 4u;
const MAP_OCCLUSION: u32 = 8u;
const MAP_EMISSIVE: u32 = 16u;

@group(0) @binding(0) var<uniform> frame: Frame;
@group(0) @binding(1) var shadow_map: texture_depth_2d;
@group(0) @binding(2) var shadow_sampler: sampler_comparison;

@group(1) @binding(0) var<uniform> material: Material;
@group(1) @binding(1) var base_color_texture: texture_2d<f32>;
@group(1) @binding(2) var material_sampler: sampler;
// Linear: tangent-space normal (glTF: +Y along the bitangent). Only X and Y are read, so
// two-channel (BC5) normal maps work.
@group(1) @binding(3) var normal_texture: texture_2d<f32>;
// Linear: roughness in G, metallic in B.
@group(1) @binding(4) var metallic_roughness_texture: texture_2d<f32>;
// Linear: ambient occlusion in R.
@group(1) @binding(5) var occlusion_texture: texture_2d<f32>;
@group(1) @binding(6) var emissive_texture: texture_2d<f32>;

@group(2) @binding(0) var<uniform> object: Object;

@group(3) @binding(0) var<uniform> skin: Skin;

struct VertexIn {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    // xyz: tangent, w: bitangent sign
    @location(5) tangent: vec4<f32>,
    @location(6) uv1: vec2<f32>,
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

// 0 = fully shadowed, 1 = lit. 3x3 PCF on the directional light's shadow map.
fn shadow_factor(world_position: vec3<f32>, n_dot_l: f32) -> f32 {
    if frame.shadow_params.x < 0.5 {
        return 1.0;
    }
    let clip = frame.light_view_proj * vec4<f32>(world_position, 1.0);
    let ndc = clip.xyz / clip.w;
    let uv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
    if uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0 || ndc.z > 1.0 {
        return 1.0;
    }
    // Slope-scaled bias: surfaces nearly parallel to the light need more.
    let bias = frame.shadow_params.y * (1.0 + 2.0 * (1.0 - n_dot_l));
    let depth = ndc.z - bias;
    let texel = frame.shadow_params.z;
    var lit = 0.0;
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            lit += textureSampleCompareLevel(shadow_map, shadow_sampler, uv + vec2<f32>(f32(x), f32(y)) * texel, depth);
        }
    }
    return lit / 9.0;
}

// The UV set a map is sampled with.
fn map_uv(map: u32, uv: vec2<f32>, uv1: vec2<f32>) -> vec2<f32> {
    return select(uv, uv1, (material.maps.y & map) != 0u);
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    // Every map is sampled up front: implicit-derivative sampling can't sit in a branch.
    let albedo = textureSample(base_color_texture, material_sampler, map_uv(MAP_BASE_COLOR, in.uv, in.uv1)) * material.base_color;
    let normal_xy = textureSample(normal_texture, material_sampler, map_uv(MAP_NORMAL, in.uv, in.uv1)).xy * 2.0 - 1.0;
    let metallic_roughness = textureSample(metallic_roughness_texture, material_sampler, map_uv(MAP_METALLIC_ROUGHNESS, in.uv, in.uv1));
    let occlusion_map = textureSample(occlusion_texture, material_sampler, map_uv(MAP_OCCLUSION, in.uv, in.uv1)).r;
    let emissive_map = textureSample(emissive_texture, material_sampler, map_uv(MAP_EMISSIVE, in.uv, in.uv1)).rgb;

    let metallic = material.params.x * metallic_roughness.b;
    let roughness = max(material.params.y * metallic_roughness.g, 0.04);
    // Written so a white occlusion map gives exactly 1.
    let occlusion = 1.0 + (occlusion_map - 1.0) * material.params.w;

    var n = normalize(in.world_normal);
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
    let h = normalize(l + v);
    let n_dot_l = max(dot(n, l), 0.0);
    let n_dot_v = max(dot(n, v), 1e-4);
    let n_dot_h = max(dot(n, h), 0.0);

    let f0 = mix(vec3<f32>(0.04), albedo.rgb, metallic);
    let fresnel = fresnel_schlick(max(dot(h, v), 0.0), f0);
    let specular = distribution_ggx(n_dot_h, roughness) * geometry_smith(n_dot_v, n_dot_l, roughness) * fresnel
        / max(4.0 * n_dot_v * n_dot_l, 1e-4);
    let diffuse = (vec3<f32>(1.0) - fresnel) * (1.0 - metallic) * albedo.rgb / PI;
    let direct = (diffuse + specular) * frame.light_color.rgb * n_dot_l * shadow_factor(in.world_position, n_dot_l);

    // Hemisphere ambient: brighter from above, dimmer from below. Occlusion only darkens this.
    let sky = 0.6 + 0.4 * n.y;
    let ambient = (frame.ambient_color.rgb * sky * albedo.rgb * (1.0 - 0.5 * metallic)
        + frame.ambient_color.rgb * f0 * 0.5) * occlusion;

    let color = direct * PI + ambient + material.emissive.rgb * emissive_map;
    return vec4<f32>(color, albedo.a);
}

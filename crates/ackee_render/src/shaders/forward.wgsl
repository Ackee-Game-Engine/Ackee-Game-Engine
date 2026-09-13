// Ackee forward shader: metallic-roughness PBR (Cook-Torrance GGX), one directional
// light with a PCF-filtered shadow map, a hemisphere ambient term and emissive.
// Writes linear HDR color; post.wgsl adds bloom and tonemaps.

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

struct Object {
    model: mat4x4<f32>,
    // Inverse-transpose of the model matrix (upper 3x3 used).
    normal_matrix: mat4x4<f32>,
};

struct Material {
    base_color: vec4<f32>,
    // x: metallic, y: roughness
    params: vec4<f32>,
    emissive: vec4<f32>,
};

@group(0) @binding(0) var<uniform> frame: Frame;
@group(0) @binding(1) var shadow_map: texture_depth_2d;
@group(0) @binding(2) var shadow_sampler: sampler_comparison;

@group(1) @binding(0) var<uniform> material: Material;
@group(1) @binding(1) var base_color_texture: texture_2d<f32>;
@group(1) @binding(2) var base_color_sampler: sampler;

@group(2) @binding(0) var<uniform> object: Object;

// Skinned meshes only: model-space joint matrices.
struct Skin {
    joints: array<mat4x4<f32>, 64>,
};
@group(3) @binding(0) var<uniform> skin: Skin;

struct VertexIn {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
};

struct VertexOut {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) world_position: vec3<f32>,
    @location(1) world_normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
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
    return out;
}

@vertex
fn vs_skinned(
    in: VertexIn,
    @location(3) joints: vec4<u32>,
    @location(4) weights: vec4<f32>,
) -> VertexOut {
    let deform = skin.joints[joints.x] * weights.x + skin.joints[joints.y] * weights.y
        + skin.joints[joints.z] * weights.z + skin.joints[joints.w] * weights.w;
    let local = deform * vec4<f32>(in.position, 1.0);
    let world = object.model * local;
    var out: VertexOut;
    out.clip_position = frame.view_proj * world;
    out.world_position = world.xyz;
    out.world_normal = (object.normal_matrix * (deform * vec4<f32>(in.normal, 0.0))).xyz;
    out.uv = in.uv;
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

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let albedo = textureSample(base_color_texture, base_color_sampler, in.uv) * material.base_color;
    let metallic = material.params.x;
    let roughness = material.params.y;

    let n = normalize(in.world_normal);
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

    // Hemisphere ambient: brighter from above, dimmer from below.
    let sky = 0.6 + 0.4 * n.y;
    let ambient = frame.ambient_color.rgb * sky * albedo.rgb * (1.0 - 0.5 * metallic)
        + frame.ambient_color.rgb * f0 * 0.5;

    let color = direct * PI + ambient + material.emissive.rgb;
    return vec4<f32>(color, albedo.a);
}

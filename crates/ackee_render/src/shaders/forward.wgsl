// Ackee forward shader: metallic-roughness PBR (Cook-Torrance GGX) with glTF texture maps, a
// main directional light with a PCF-filtered shadow map, up to three more directional lights,
// point and spot lights from the fragment's light cluster, indirect light from a baked light
// probe volume, image-based lighting from the environment (or a hemisphere ambient term without
// one) and emissive. Light values are in kilolux.
// Writes linear HDR color; post.wgsl adds bloom and tonemaps.
//
// Fragment entry points per material template: fs_main (lit and transparent), fs_unlit and
// fs_masked.

#include "common/object.wgsl"
#include "common/material.wgsl"
#include "common/lighting.wgsl"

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

// Debug views (DebugView in renderer.rs): what a surface is made of or how the renderer handles
// it, instead of its lit color.
fn debug_color(in: VertexOut, albedo: vec3<f32>, n: vec3<f32>) -> vec3<f32> {
    switch frame.debug.x {
        case 2u: {
            return n * 0.5 + 0.5;
        }
        case 3u: {
            // Point and spot lights in the fragment's cluster: blue for none, through green, to
            // red at 16, white beyond.
            var lights = 0.0;
            if frame.light_counts.y > 0u {
                lights = f32(cluster_range(cluster_of(in.clip_position, in.world_position)).y);
            }
            let t = lights / 16.0;
            if t > 1.0 {
                return vec3<f32>(1.0);
            }
            let cold = vec3<f32>(0.0, 0.05, 0.3);
            let warm = mix(vec3<f32>(0.0, 0.8, 0.1), vec3<f32>(1.0, 0.1, 0.0), max(t * 2.0 - 1.0, 0.0));
            return mix(cold, warm, min(t * 2.0, 1.0));
        }
        case 4u: {
            // The main light's cascade, over the surface's brightness: red, green, blue, yellow,
            // grey past the last.
            let depth = dot(in.world_position - frame.camera_position.xyz, frame.camera_forward.xyz);
            var tints = array<vec3<f32>, 5>(
                vec3<f32>(1.0, 0.25, 0.25), vec3<f32>(0.25, 1.0, 0.25), vec3<f32>(0.3, 0.45, 1.0),
                vec3<f32>(1.0, 0.9, 0.2), vec3<f32>(0.5, 0.5, 0.5),
            );
            let cascade = min(cascade_index(depth), 4u);
            let shade = 0.35 + 0.65 * luminance(albedo);
            return tints[cascade] * shade;
        }
        default: {
            return albedo;
        }
    }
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
    if frame.debug.x != 0u {
        return vec4<f32>(debug_color(in, albedo.rgb, n), albedo.a);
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
    if frame.debug.x != 0u {
        return vec4<f32>(debug_color(in, albedo.rgb, normalize(in.world_normal)), albedo.a);
    }
    return vec4<f32>(albedo.rgb + material.emissive.rgb * emissive_map, albedo.a);
}

// The overdraw debug view: every fragment of every surface adds the same small amount, with
// depth testing off, so bright areas are drawn many times over.
@fragment
fn fs_overdraw(in: VertexOut) -> @location(0) vec4<f32> {
    return vec4<f32>(0.1, 0.05, 0.02, 1.0);
}

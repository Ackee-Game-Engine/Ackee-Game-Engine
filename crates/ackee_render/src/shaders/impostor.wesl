// Impostor forward shader (impostor.rs): a billboard per instance showing the three baked views
// nearest the camera's, lit like ground is (terrain.wgsl) with the baked normal, at the depth
// the baked surface is, fading in where its mesh fades out.

import package::common::lighting::{
    PI, aerial_haze, ambient_specular, dynamic_ambient, environment_light, fog_at, has_atmosphere,
    light_contribution, local_light_contribution, probe_ambient, shadow_factor
};
import package::common::depth::unpack_depth;
import package::common::foliage::{foliage, foliage_keeps, leaf_light};
import package::common::impostor;
import package::common::impostor_draw::{
    ImpostorInstance, ImpostorOut, ImpostorSurface, impostor, impostor_cut, impostor_surface,
    impostor_nearest, impostor_vertex
};
import package::common::frame::{
    cluster_light, cluster_of, cluster_range, frame, local_light, screen_occlusion
};

@if(TIER_FULL) import package::common::thermal::{THERMAL_VIEW, thermal_surface};

@vertex
fn vs_impostor(@builtin(vertex_index) index: u32, instance: ImpostorInstance) -> ImpostorOut {
    return impostor_vertex(index, instance, frame.view_proj);
}

@vertex
fn vs_impostor_nearest(@builtin(vertex_index) index: u32, instance: ImpostorInstance) -> ImpostorOut {
    var out = impostor_vertex(index, instance, frame.view_proj);
    out.clip_position = impostor_nearest(out);
    return out;
}

struct ImpostorTargets {
    @location(0) color: vec4<f32>,
    @builtin(frag_depth) depth: f32,
};

fn shade_impostor(in: ImpostorOut, surface: ImpostorSurface) -> vec3<f32> {
    let position = surface.position;
    let n = surface.normal;
    let albedo = surface.albedo;
    switch frame.debug.x {
        case 0u: {}
        case 2u: {
            return n * 0.5 + 0.5;
        }
        @if(TIER_FULL)
        case THERMAL_VIEW: {
            return thermal_surface(in.clip_position, position, n, albedo, 0.0, 0.0, 1.0);
        }
        default: {
            return albedo;
        }
    }
    let v = normalize(frame.camera_position.xyz - position);
    let l = normalize(-frame.light_direction.xyz);
    let roughness = clamp(impostor.info.w, 0.04, 1.0);
    let metallic = 0.0;
    // A crown is leaves at every angle, not one surface: it mirrors the sky and a low sun far less
    // than its average normal would.
    let f0 = vec3<f32>(0.04 * (1.0 - 0.9 * clamp(foliage.leaf.x * 6.0, 0.0, 1.0)));
    let n_dot_l = max(dot(n, l), 0.0);
    let view_depth = dot(position - frame.camera_position.xyz, frame.camera_forward.xyz);
    let sun = shadow_factor(position, n, n_dot_l, view_depth);
    var direct = light_contribution(n, v, l, frame.light_color.rgb, albedo, metallic, roughness, f0)
        * sun;
    // The sun through its leaves, as through its meshes' (common/forward_shading.wgsl).
    if foliage.leaf.x > 0.0 {
        direct += leaf_light(n, v, l, frame.light_color.rgb, albedo, foliage.leaf.x * 0.7) * sun;
    }
    for (var i = 0u; i < frame.light_counts.x; i++) {
        direct += light_contribution(n, v, normalize(-frame.extra_directions[i].xyz), frame.extra_colors[i].rgb, albedo, metallic, roughness, f0);
    }
    if frame.light_counts.y > 0u {
        let range = cluster_range(cluster_of(in.clip_position, position));
        for (var i = 0u; i < range.y; i++) {
            let light = local_light(cluster_light(range.x + i));
            direct += local_light_contribution(light, position, n, v, albedo, metallic, roughness, f0);
        }
    }
    var ambient: vec3<f32>;
    if frame.probe_min.w > 0.0 {
        ambient = probe_ambient(in.clip_position, position, n, v, albedo, metallic, roughness, f0);
    } else if frame.environment.x > 0.0 || has_atmosphere() {
        ambient = environment_light(in.clip_position, position, n, v, albedo, metallic, roughness, f0);
    } else {
        let sky = 0.6 + 0.4 * n.y;
        ambient = frame.ambient_color.rgb * sky * albedo
            + ambient_specular(in.clip_position, position, n, v, roughness, f0);
    }
    ambient = dynamic_ambient(ambient, in.clip_position, position, n, v, albedo, metallic, roughness, f0)
        * screen_occlusion(in.clip_position);
    var colour = direct * PI + ambient;
    let haze = aerial_haze(in.clip_position, view_depth);
    colour = colour * haze.a + haze.rgb;
    let fog = fog_at(in.clip_position, position, view_depth);
    return colour * fog.a + fog.rgb;
}

// The depth the pre-pass found at each pixel, for `fs_impostor_reuse`.
@group(3) @binding(0) var pre_pass_depth: texture_2d<f32>;

// Over the pre-pass's depth (`Renderer::set_depth_reuse`). An impostor says its own depth, so the
// GPU tests it only once the shader has run, and in a wood seen from outside every tree behind
// the first was lit in full and then thrown away. The same test, before the light: what it
// drops here the depth buffer would have dropped, since the two hold one value.
@fragment
fn fs_impostor_reuse(in: ImpostorOut) -> ImpostorTargets {
    return impostor_over_depth(in);
}

// The same, where the GPU also drops what is hidden whole before the shader runs: from the quads
// of `vs_impostor_nearest`.
@if(CONSERVATIVE_DEPTH)
@fragment @early_depth_test(greater_equal)
fn fs_impostor_reuse_early(in: ImpostorOut) -> ImpostorTargets {
    return impostor_over_depth(in);
}

fn impostor_over_depth(in: ImpostorOut) -> ImpostorTargets {
    let surface = impostor_surface(in);
    if surface.coverage < impostor_cut() || !foliage_keeps(in.clip_position.xy, in.weights.w) {
        discard;
    }
    let nearest = unpack_depth(textureLoad(pre_pass_depth, vec2<i32>(in.clip_position.xy), 0));
    if surface.depth > nearest {
        discard;
    }
    var out: ImpostorTargets;
    out.color = vec4<f32>(shade_impostor(in, surface), 1.0);
    out.depth = surface.depth;
    return out;
}

@fragment
fn fs_impostor(in: ImpostorOut) -> ImpostorTargets {
    let surface = impostor_surface(in);
    if surface.coverage < impostor_cut() || !foliage_keeps(in.clip_position.xy, in.weights.w) {
        discard;
    }
    var out: ImpostorTargets;
    out.color = vec4<f32>(shade_impostor(in, surface), 1.0);
    out.depth = surface.depth;
    return out;
}

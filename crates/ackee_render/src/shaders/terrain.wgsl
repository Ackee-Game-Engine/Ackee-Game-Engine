// Terrain forward shader: CDLOD geometry (common/terrain.wgsl) shaded like a lit material
// from the frame's lights, with the albedo and roughness blended from the splat layers.

#include "common/lighting.wgsl"
#include "common/terrain.wgsl"

struct TerrainOut {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) world_position: vec3<f32>,
    @location(1) cell: vec2<f32>,
    @location(2) @interpolate(flat) slot: u32,
};

@vertex
fn vs_terrain(v: TerrainVertex) -> TerrainOut {
    let point = terrain_point(v);
    var out: TerrainOut;
    out.clip_position = frame.view_proj * vec4<f32>(point.world, 1.0);
    out.world_position = point.world;
    out.cell = point.cell;
    out.slot = point.slot;
    return out;
}

// Albedo (rgb) and roughness (a) from the layer weights under a position.
fn terrain_surface(slot: u32, cell: vec2<f32>) -> vec4<f32> {
    let uv = (cell + 0.5) / f32(TERRAIN_SAMPLES);
    let first = textureSampleLevel(terrain_splat, terrain_sampler, uv, i32(slot * 2u), 0.0);
    let second = textureSampleLevel(terrain_splat, terrain_sampler, uv, i32(slot * 2u + 1u), 0.0);
    let weights = array<f32, 8>(first.r, first.g, first.b, first.a, second.r, second.g, second.b, second.a);
    var surface = vec4<f32>(0.0);
    var total = 0.0;
    let layers = u32(terrain.params.w);
    for (var i = 0u; i < layers; i++) {
        surface += terrain.layers[i] * weights[i];
        total += weights[i];
    }
    if total <= 0.0 {
        return terrain.layers[0];
    }
    return surface / total;
}

@fragment
fn fs_terrain(in: TerrainOut) -> @location(0) vec4<f32> {
    if terrain_hole(in.slot, in.cell) {
        discard;
    }
    let surface = terrain_surface(in.slot, in.cell);
    let albedo = surface.rgb;
    let roughness = max(surface.a, 0.04);
    let n = terrain_normal(in.slot, in.cell);
    switch frame.debug.x {
        case 0u: {}
        case 2u: {
            return vec4<f32>(n * 0.5 + 0.5, 1.0);
        }
        default: {
            return vec4<f32>(albedo, 1.0);
        }
    }
    let metallic = 0.0;
    let occlusion = screen_occlusion(in.clip_position);
    let v = normalize(frame.camera_position.xyz - in.world_position);
    let l = normalize(-frame.light_direction.xyz);
    let n_dot_l = max(dot(n, l), 0.0);
    let view_depth = dot(in.world_position - frame.camera_position.xyz, frame.camera_forward.xyz);
    let f0 = vec3<f32>(0.04);
    var direct = light_contribution(n, v, l, frame.light_color.rgb, albedo, metallic, roughness, f0)
        * shadow_factor(in.world_position, n, n_dot_l, view_depth);
    for (var i = 0u; i < frame.light_counts.x; i++) {
        direct += light_contribution(n, v, normalize(-frame.extra_directions[i].xyz), frame.extra_colors[i].rgb, albedo, metallic, roughness, f0);
    }
    if frame.light_counts.y > 0u {
        let range = cluster_range(cluster_of(in.clip_position, in.world_position));
        for (var i = 0u; i < range.y; i++) {
            let light = local_light(cluster_light(range.x + i));
            direct += local_light_contribution(light, in.world_position, n, v, albedo, metallic, roughness, f0);
        }
    }
    var ambient: vec3<f32>;
    if frame.probe_min.w > 0.0 {
        ambient = probe_ambient(in.world_position, n, v, albedo, metallic, roughness, f0) * occlusion;
    } else if frame.environment.x > 0.0 {
        ambient = environment_light(n, v, albedo, metallic, roughness, f0) * occlusion;
    } else {
        let sky = 0.6 + 0.4 * n.y;
        ambient = (frame.ambient_color.rgb * sky * albedo + frame.ambient_color.rgb * f0 * 0.5) * occlusion;
    }
    return vec4<f32>(direct * PI + ambient, 1.0);
}

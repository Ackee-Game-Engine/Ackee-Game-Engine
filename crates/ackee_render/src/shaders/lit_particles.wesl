// Particles shaded by the scene's lights (`lit` emitters): the billboard is treated as a
// sphere, so its normal turns from the camera at the edges, and it takes the main light with
// its shadow, the other directional lights, the point and spot lights of its cluster, and the
// ambient light of the environment or the light probes.

import package::common::lighting::{
    PI, dynamic_ambient, environment_light, fog_at, light_contribution, local_light_contribution,
    probe_ambient, shadow_factor
};
import package::common::particle_look::{
    View, billboard_corner, flipbook_uvs, soft_fade, thermal_particle
};
import package::common::frame::{cluster_light, cluster_of, cluster_range, frame, local_light};

@group(1) @binding(0) var color_texture: texture_2d<f32>;
@group(1) @binding(1) var color_sampler: sampler;
@group(2) @binding(0) var<uniform> view: View;
@group(2) @binding(1) var scene_depth: texture_2d<f32>;

struct VertexOut {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) world_position: vec3<f32>,
    // Where on the billboard this pixel is, from -1 to 1.
    @location(3) corner: vec2<f32>,
    // x: flipbook frame, yz: sheet, w: soft fade metres
    @location(4) look: vec4<f32>,
};

@vertex
fn vs_lit_particle(
    @builtin(vertex_index) corner_index: u32,
    @location(0) center: vec3<f32>,
    @location(1) size: f32,
    @location(2) color: vec4<f32>,
    // radians (Phase 41a); 0 leaves the corner exactly where it was
    @location(3) rotation: f32,
    @location(4) frame: f32,
    @location(5) sheet: vec2<f32>,
    @location(6) soft: f32,
    // metres behind the particle its billboard stretches, in the world (Phase 41d)
    @location(7) stretch: vec3<f32>,
) -> VertexOut {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(-1.0, -1.0), vec2<f32>(1.0, -1.0), vec2<f32>(1.0, 1.0),
        vec2<f32>(-1.0, -1.0), vec2<f32>(1.0, 1.0), vec2<f32>(-1.0, 1.0),
    );
    let corner = corners[corner_index];
    let world = billboard_corner(
        center, size, rotation, stretch, corner, view.right.xyz, view.up.xyz,
    );
    var out: VertexOut;
    out.clip_position = view.view_proj * vec4<f32>(world, 1.0);
    out.uv = vec2<f32>(corner.x * 0.5 + 0.5, 0.5 - corner.y * 0.5);
    out.color = color;
    out.world_position = world;
    out.corner = corner;
    out.look = vec4<f32>(frame, sheet, soft);
    return out;
}

@fragment
fn fs_lit_particle(in: VertexOut) -> @location(0) vec4<f32> {
    let cells = flipbook_uvs(in.uv, in.look.x, in.look.yz);
    let first = textureSample(color_texture, color_sampler, cells.first);
    let next = textureSample(color_texture, color_sampler, cells.next);
    let body = first + (next - first) * cells.blend;
    if view.right.w > 0.5 {
        // How warm it is, with no light on it.
        var seen = thermal_particle(body, in.color);
        seen.a *= soft_fade(scene_depth, in.clip_position, in.look.w);
        return seen;
    }
    var texel = body * in.color;
    texel.a *= soft_fade(scene_depth, in.clip_position, in.look.w);
    if texel.a <= 0.001 {
        discard;
    }
    let position = in.world_position;
    let v = normalize(frame.camera_position.xyz - position);
    // The billboard shades like a sphere: the normal leans out toward the edges.
    let lean = clamp(dot(in.corner, in.corner), 0.0, 1.0);
    let n = normalize(
        view.right.xyz * in.corner.x + view.up.xyz * in.corner.y + v * sqrt(1.0 - lean)
    );
    let albedo = texel.rgb;
    let f0 = vec3<f32>(0.04);
    let l = normalize(-frame.light_direction.xyz);
    // Smoke and dust are not a hard ball: light goes into a puff on its sunny side and comes out
    // all round it, so the side away from the sun is a soft grey, not black, and a cloud of
    // them reads as one mass. The sun shades a normal bent toward it, and the ambient comes
    // from a normal bent toward the sky, as a puff takes most of its fill from above.
    let n_sun = normalize(n + l * 0.85);
    let n_sky = normalize(n + vec3<f32>(0.0, 1.2, 0.0));
    let n_dot_l = max(dot(n_sun, l), 0.0);
    let view_depth = dot(position - frame.camera_position.xyz, frame.camera_forward.xyz);
    var direct = light_contribution(n_sun, v, l, frame.light_color.rgb, albedo, 0.0, 1.0, f0)
        * shadow_factor(position, n_sun, n_dot_l, view_depth);
    for (var i = 0u; i < frame.light_counts.x; i++) {
        direct += light_contribution(n, v, normalize(-frame.extra_directions[i].xyz), frame.extra_colors[i].rgb, albedo, 0.0, 1.0, f0);
    }
    if frame.light_counts.y > 0u {
        let range = cluster_range(cluster_of(in.clip_position, position));
        for (var i = 0u; i < range.y; i++) {
            let light = local_light(cluster_light(range.x + i));
            direct += local_light_contribution(light, position, n, v, albedo, 0.0, 1.0, f0);
        }
    }
    var ambient: vec3<f32>;
    if frame.probe_min.w > 0.0 {
        ambient = probe_ambient(in.clip_position, position, n_sky, v, albedo, 0.0, 1.0, f0);
    } else if frame.environment.x > 0.0 {
        ambient = environment_light(in.clip_position, position, n_sky, v, albedo, 0.0, 1.0, f0);
    } else {
        ambient = frame.ambient_color.rgb * (0.6 + 0.4 * n_sky.y) * albedo;
    }
    ambient = dynamic_ambient(ambient, in.clip_position, position, n_sky, v, albedo, 0.0, 1.0, f0);
    // Fog in front of a particle as much as in front of a wall: a spark in smoke is dimmer
    // than a spark in clear air, and the smoke between glows.
    var colour = direct * PI + ambient;
    let fog = fog_at(in.clip_position, position, view_depth);
    colour = colour * fog.a + fog.rgb;
    return vec4<f32>(colour, texel.a);
}

// Sprites and particles: textured, tinted quads drawn after the lit scene into the HDR
// target. Sprites arrive as world-space vertices; particles are camera-facing billboards
// built from per-instance data.

#include "common/particle_look.wgsl"
#include "common/ribbon.wgsl"

@group(0) @binding(0) var<uniform> view: View;
@group(0) @binding(1) var scene_depth: texture_2d<f32>;
@group(1) @binding(0) var color_texture: texture_2d<f32>;
@group(1) @binding(1) var color_sampler: sampler;

struct VertexOut {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    // x: flipbook frame, yz: sheet, w: soft fade metres (all 0 for a sprite)
    @location(2) look: vec4<f32>,
};

@vertex
fn vs_sprite(
    @location(0) position: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) color: vec4<f32>,
) -> VertexOut {
    var out: VertexOut;
    out.clip_position = view.view_proj * vec4<f32>(position, 1.0);
    out.uv = uv;
    out.color = color;
    out.look = vec4<f32>(0.0);
    return out;
}

@vertex
fn vs_particle(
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
    out.look = vec4<f32>(frame, sheet, soft);
    return out;
}

// A segment of a trail (Phase 41e): a quad between two of its points, each end widened across
// the trail toward the eye by the ribbon expansion hair uses, at its own width. Neighbouring
// segments share an end's position, width and tangent, so the ribbon has no seams.
@vertex
fn vs_trail(
    @builtin(vertex_index) corner_index: u32,
    @location(0) head_position: vec3<f32>,
    @location(1) head_width: f32,
    @location(2) head_tangent: vec3<f32>,
    @location(3) head_along: f32,
    @location(4) head_color: vec4<f32>,
    @location(5) tail_position: vec3<f32>,
    @location(6) tail_width: f32,
    @location(7) tail_tangent: vec3<f32>,
    @location(8) tail_along: f32,
    @location(9) tail_color: vec4<f32>,
) -> VertexOut {
    // x: 0 the head end, 1 the tail end; y: the side
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, -1.0), vec2<f32>(1.0, -1.0), vec2<f32>(1.0, 1.0),
        vec2<f32>(0.0, -1.0), vec2<f32>(1.0, 1.0), vec2<f32>(0.0, 1.0),
    );
    let corner = corners[corner_index];
    let tail = corner.x > 0.5;
    let position = select(head_position, tail_position, tail);
    let width = select(head_width, tail_width, tail);
    let tangent = select(head_tangent, tail_tangent, tail);
    // Toward the eye, or straight back along the view for an orthographic camera.
    var towards_eye = normalize(cross(view.right.xyz, view.up.xyz));
    if view.depth.z < 0.5 {
        towards_eye = normalize(view.eye.xyz - position);
    }
    let across = ribbon_across(tangent, towards_eye);
    let world = position + across * (corner.y * width * 0.5);
    var out: VertexOut;
    out.clip_position = view.view_proj * vec4<f32>(world, 1.0);
    out.uv = vec2<f32>(select(head_along, tail_along, tail), 0.5 - corner.y * 0.5);
    out.color = select(head_color, tail_color, tail);
    out.look = vec4<f32>(0.0);
    return out;
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    // Both frames are always sampled, so the samples stay in uniform control flow; without a
    // flipbook both are the plain texel and the crossfade adds nothing.
    let cells = flipbook_uvs(in.uv, in.look.x, in.look.yz);
    let first = textureSample(color_texture, color_sampler, cells.first);
    let next = textureSample(color_texture, color_sampler, cells.next);
    var color = (first + (next - first) * cells.blend) * in.color;
    color.a *= soft_fade(scene_depth, in.clip_position, in.look.w);
    if color.a <= 0.001 {
        discard;
    }
    return color;
}

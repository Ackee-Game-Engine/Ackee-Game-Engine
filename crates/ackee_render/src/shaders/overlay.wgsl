// Sprites and particles: textured, tinted quads drawn after the lit scene into the HDR
// target. Sprites arrive as world-space vertices; particles are camera-facing billboards
// built from per-instance data.

struct View {
    view_proj: mat4x4<f32>,
    // xyz: camera right and up in world space (for billboards)
    right: vec4<f32>,
    up: vec4<f32>,
};

@group(0) @binding(0) var<uniform> view: View;
@group(1) @binding(0) var color_texture: texture_2d<f32>;
@group(1) @binding(1) var color_sampler: sampler;

struct VertexOut {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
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
) -> VertexOut {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(-1.0, -1.0), vec2<f32>(1.0, -1.0), vec2<f32>(1.0, 1.0),
        vec2<f32>(-1.0, -1.0), vec2<f32>(1.0, 1.0), vec2<f32>(-1.0, 1.0),
    );
    let corner = corners[corner_index];
    let c = cos(rotation);
    let s = sin(rotation);
    let turned = vec2<f32>(corner.x * c - corner.y * s, corner.x * s + corner.y * c);
    let world = center + (view.right.xyz * turned.x + view.up.xyz * turned.y) * (size * 0.5);
    var out: VertexOut;
    out.clip_position = view.view_proj * vec4<f32>(world, 1.0);
    out.uv = vec2<f32>(corner.x * 0.5 + 0.5, 0.5 - corner.y * 0.5);
    out.color = color;
    return out;
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let color = textureSample(color_texture, color_sampler, in.uv) * in.color;
    if color.a <= 0.001 {
        discard;
    }
    return color;
}

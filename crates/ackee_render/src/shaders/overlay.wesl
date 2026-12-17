// Sprites and particles: textured, tinted quads drawn after the lit scene into the HDR
// target. Sprites arrive as world-space vertices; particles are camera-facing billboards
// built from per-instance data.

import package::common::particle_look::{
    View, billboard_corner, flipbook_uvs, soft_fade, thermal_particle
};
import package::common::ribbon::ribbon_across;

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
    let texel = first + (next - first) * cells.blend;
    var color = texel * in.color;
    if view.right.w > 0.5 {
        color = thermal_particle(texel, in.color);
    }
    color.a *= soft_fade(scene_depth, in.clip_position, in.look.w);
    if color.a <= 0.001 {
        discard;
    }
    return color;
}

// ----- 2D lights per pixel (Phase 58c) -----------------------------------------------------
//
// A scene with 2D lights draws its sprites with these instead of `vs_sprite` and `fs_main`.
// Each light falls off smoothly to its radius; a light that casts shadows has a mask in a
// layer of `light_masks` -- its visibility polygon drawn white, centred on the light and its
// radius across -- sampled in a disc that widens with distance, so shadow edges are soft. A
// sprite with a normal map (its axes in the world are non-zero) is shaded by how its normals
// face each light, raised `height` above the plane.

struct Light2dGpu {
    // x, y: where it is; z: its radius; w: its intensity
    origin: vec4<f32>,
    // rgb: its colour; w: its height above the plane
    color: vec4<f32>,
    // x: its mask's layer, or -1 without shadows; y: the soft edge's width at its radius
    shadow: vec4<f32>,
};

struct Lights2d {
    // rgb: the ambient; w: how many lights
    ambient: vec4<f32>,
    lights: array<Light2dGpu, 16>,
};

@group(1) @binding(2) var normal_texture: texture_2d<f32>;
@group(2) @binding(0) var<uniform> lights_2d: Lights2d;
@group(2) @binding(1) var light_masks: texture_2d_array<f32>;
@group(2) @binding(2) var mask_sampler: sampler;

struct LitSpriteOut {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) world: vec2<f32>,
    // xy: the sprite's x axis in the world, zw: its y axis (both zero without a normal map)
    @location(3) axes: vec4<f32>,
};

@vertex
fn vs_sprite_lit(
    @location(0) position: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) color: vec4<f32>,
    @location(3) axes: vec4<f32>,
) -> LitSpriteOut {
    var out: LitSpriteOut;
    out.clip_position = view.view_proj * vec4<f32>(position, 1.0);
    out.uv = uv;
    out.color = color;
    out.world = position.xy;
    out.axes = axes;
    return out;
}

// How much of a light reaches a point `offset` from it past the occluders: its mask, sampled
// over a disc as wide as the soft edge is there (none at the light, the whole width at its
// radius).
fn light_reach(light: Light2dGpu, offset: vec2<f32>, distance: f32) -> f32 {
    let layer = i32(light.shadow.x);
    if layer < 0 {
        return 1.0;
    }
    let radius = light.origin.z;
    let at = vec2<f32>(0.5 + offset.x / (2.0 * radius), 0.5 - offset.y / (2.0 * radius));
    let spread = light.shadow.y * (distance / radius) / (2.0 * radius);
    var sum = textureSampleLevel(light_masks, mask_sampler, at, layer, 0.0).r;
    for (var i = 0; i < 8; i++) {
        let angle = f32(i) * 0.78539816;
        let ring = vec2<f32>(cos(angle), sin(angle));
        sum += textureSampleLevel(light_masks, mask_sampler, at + ring * spread, layer, 0.0).r;
        sum += textureSampleLevel(
            light_masks, mask_sampler, at + ring.yx * vec2<f32>(-0.5, 0.5) * spread, layer, 0.0,
        ).r;
    }
    return sum / 17.0;
}

@fragment
fn fs_sprite_lit(in: LitSpriteOut) -> @location(0) vec4<f32> {
    let base = textureSample(color_texture, color_sampler, in.uv) * in.color;
    // Sampled for every sprite so the sample stays in uniform control flow; a sprite without
    // a normal map binds a flat one and has no axes.
    let texel = textureSample(normal_texture, color_sampler, in.uv).xyz * 2.0 - 1.0;
    let mapped = dot(in.axes, in.axes) > 0.0;
    let normal = normalize(
        texel.x * vec3<f32>(in.axes.xy, 0.0) + texel.y * vec3<f32>(in.axes.zw, 0.0)
            + vec3<f32>(0.0, 0.0, max(texel.z, 0.0)),
    );
    var light = lights_2d.ambient.rgb;
    let count = u32(lights_2d.ambient.w);
    for (var i = 0u; i < count; i++) {
        let l = lights_2d.lights[i];
        let offset = in.world - l.origin.xy;
        let distance = length(offset);
        let radius = l.origin.z;
        if distance >= radius {
            continue;
        }
        let fall = 1.0 - distance / radius;
        var facing = 1.0;
        if mapped {
            facing = max(dot(normal, normalize(vec3<f32>(-offset, l.color.w))), 0.0);
        }
        light += l.color.rgb * (fall * fall * l.origin.w * facing * light_reach(l, offset, distance));
    }
    let color = vec4<f32>(base.rgb * light, base.a);
    if color.a <= 0.001 {
        discard;
    }
    return color;
}

// A light's mask: its visibility polygon, drawn white into its layer.
@vertex
fn vs_light_mask(@location(0) position: vec2<f32>) -> @builtin(position) vec4<f32> {
    return vec4<f32>(position, 0.0, 1.0);
}

@fragment
fn fs_light_mask() -> @location(0) vec4<f32> {
    return vec4<f32>(1.0);
}

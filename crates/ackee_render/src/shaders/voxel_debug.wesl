// voxel_debug: the Voxels debug view. Marches a ray per pixel through the clipmap and draws
// the light leaving the first voxel it meets, tinted by the cascade it came from (red, green,
// then blue), so the cascades, what they hold and the light in them are all visible at once.
// The tint multiplies, so what is dark in the scene is dark here too.

import package::common::voxel::{
    VOXEL_CASCADES, VOXEL_RESOLUTION, VoxelFrame, voxel_cascade_at, voxel_trace
};

@group(0) @binding(0) var<uniform> frame: VoxelFrame;
@group(0) @binding(1) var albedo_texture: texture_3d<f32>;
@group(0) @binding(2) var radiance_texture: texture_3d<f32>;

// Steps per ray at most. The finest cascade takes 128 of them to cross, the next 96 more.
const MAX_STEPS: i32 = 512;

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) ndc: vec2<f32>,
};

@vertex
fn vs_fullscreen(@builtin(vertex_index) index: u32) -> VertexOutput {
    let ndc = vec2<f32>(f32((index << 1u) & 2u) * 2.0 - 1.0, f32(index & 2u) * 2.0 - 1.0);
    var out: VertexOutput;
    out.position = vec4<f32>(ndc, 0.0, 1.0);
    out.ndc = ndc;
    return out;
}

fn cascade_tint(cascade: i32) -> vec3<f32> {
    if cascade == 0 {
        return vec3<f32>(1.0, 0.3, 0.3);
    }
    if cascade == 1 {
        return vec3<f32>(0.3, 1.0, 0.3);
    }
    return vec3<f32>(0.3, 0.5, 1.0);
}

@fragment
fn fs_voxels(in: VertexOutput) -> @location(0) vec4<f32> {
    let near = frame.inverse_view_proj * vec4<f32>(in.ndc, 0.0, 1.0);
    let far = frame.inverse_view_proj * vec4<f32>(in.ndc, 1.0, 1.0);
    let start = near.xyz / near.w;
    let direction = normalize(far.xyz / far.w - start);
    // The coarsest cascade's diagonal is as far as a ray can travel inside the clipmap.
    let range = f32(VOXEL_RESOLUTION) * frame.cascades[VOXEL_CASCADES - 1u].w * 1.74;
    let hit = voxel_trace(
        frame,
        albedo_texture,
        radiance_texture,
        start,
        direction,
        range,
        MAX_STEPS,
    );
    if !hit.hit {
        return vec4<f32>(0.0, 0.0, 0.0, 1.0);
    }
    // The tint multiplies the light rather than being mixed into it, so that an unlit part of
    // the scene stays dark instead of glowing in its cascade's colour.
    let cascade = voxel_cascade_at(frame, start + direction * hit.distance);
    return vec4<f32>(hit.radiance * mix(vec3<f32>(1.0), cascade_tint(cascade), 0.25), 1.0);
}

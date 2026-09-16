// voxel_debug: the Voxels debug view. Marches a ray per pixel through the clipmap and draws
// the first voxel it meets, lit by the main light and tinted by the cascade it came from
// (red, green, then blue), so the cascades and what they hold are both visible.

#include "common/voxel.wgsl"

@group(0) @binding(0) var<uniform> frame: VoxelFrame;
@group(0) @binding(1) var albedo_texture: texture_3d<f32>;
@group(0) @binding(2) var normal_texture: texture_3d<f32>;
@group(0) @binding(3) var emissive_texture: texture_3d<f32>;

// Steps per ray at most, which the finest cascade's step size sets the reach of.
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

// The finest cascade `position` falls in, or -1 outside all of them.
fn cascade_at(position: vec3<f32>) -> i32 {
    for (var cascade = 0u; cascade < VOXEL_CASCADES; cascade++) {
        let coord = (position - frame.cascades[cascade].xyz) / frame.cascades[cascade].w;
        if all(coord >= vec3<f32>(0.0)) && all(coord < vec3<f32>(f32(VOXEL_RESOLUTION))) {
            return i32(cascade);
        }
    }
    return -1;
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
    var travelled = 0.0;
    for (var step = 0; step < MAX_STEPS; step++) {
        let position = start + direction * travelled;
        let cascade = cascade_at(position);
        if cascade < 0 {
            break;
        }
        let size = frame.cascades[cascade].w;
        let coord = vec3<u32>((position - frame.cascades[cascade].xyz) / size);
        let texel = vec3<i32>(voxel_texel(u32(cascade), coord));
        let albedo = textureLoad(albedo_texture, texel, 0);
        if albedo.a > 0.5 {
            let normal = textureLoad(normal_texture, texel, 0).xyz;
            let facing = 0.35 + 0.65 * max(dot(normal, -frame.sun.xyz), 0.0);
            let emissive = textureLoad(emissive_texture, texel, 0).rgb;
            let lit = albedo.rgb * facing + emissive;
            return vec4<f32>(mix(lit, cascade_tint(cascade), 0.12), 1.0);
        }
        travelled += size * 0.5;
    }
    return vec4<f32>(0.0, 0.0, 0.0, 1.0);
}

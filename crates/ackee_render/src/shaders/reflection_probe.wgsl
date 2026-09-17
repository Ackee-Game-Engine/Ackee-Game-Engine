// reflection_probe: fills a reflection probe's cube map by marching the voxel clipmap, and
// filters the result down its mip chain.
//
// The usual way to fill a reflection probe is to render the scene six times from where it
// stands. The clipmap already holds the scene around the camera with the light in it, and
// `voxel_trace` marches it, so a face is 32 x 32 rays instead of a pass of the forward
// renderer — and the probe follows the scene as it changes, which is what this phase is for.

#include "common/voxel.wgsl"

struct ProbeFace {
    // xyz: where the probe stands, w: the probe's layer in the cube array
    probe: vec4<f32>,
    // x: the face (+X, -X, +Y, -Y, +Z, -Z), y: texels across a face, z: how far a ray may
    // travel in meters
    face: vec4<u32>,
    reach: vec4<f32>,
};

@group(0) @binding(0) var<uniform> voxel_frame: VoxelFrame;
@group(0) @binding(1) var voxel_albedo: texture_3d<f32>;
@group(0) @binding(2) var voxel_radiance: texture_3d<f32>;
@group(0) @binding(3) var<uniform> face: ProbeFace;
@group(0) @binding(4) var cube: texture_storage_2d_array<rgba16float, write>;

// The direction a texel of a cube face looks along. The faces are laid out as wgpu's cube
// textures are: +X, -X, +Y, -Y, +Z, -Z.
fn face_direction(side: u32, uv: vec2<f32>) -> vec3<f32> {
    let a = uv * 2.0 - vec2<f32>(1.0);
    switch side {
        case 0u: { return normalize(vec3<f32>(1.0, -a.y, -a.x)); }
        case 1u: { return normalize(vec3<f32>(-1.0, -a.y, a.x)); }
        case 2u: { return normalize(vec3<f32>(a.x, 1.0, a.y)); }
        case 3u: { return normalize(vec3<f32>(a.x, -1.0, -a.y)); }
        case 4u: { return normalize(vec3<f32>(a.x, -a.y, 1.0)); }
        default: { return normalize(vec3<f32>(-a.x, -a.y, -1.0)); }
    }
}

@compute @workgroup_size(8, 8)
fn cs_face(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = face.face.y;
    if id.x >= size || id.y >= size {
        return;
    }
    let side = face.face.x;
    let uv = (vec2<f32>(id.xy) + vec2<f32>(0.5)) / f32(size);
    let direction = face_direction(side, uv);
    let origin = face.probe.xyz;
    let hit = voxel_trace(
        voxel_frame,
        voxel_albedo,
        voxel_radiance,
        origin + direction * voxel_frame.cascades[0].w,
        direction,
        face.reach.x,
        512,
    );
    // A ray that met nothing leaves the probe transparent there, and the shading falls back to
    // the sky for that direction instead of showing a hole.
    var colour = vec4<f32>(0.0);
    if hit.hit {
        colour = vec4<f32>(hit.radiance, 1.0);
    }
    let layer = u32(face.probe.w) * 6u + side;
    textureStore(cube, vec2<i32>(id.xy), i32(layer), colour);
}

@group(0) @binding(5) var previous_mip: texture_2d_array<f32>;

// A mip of a probe's cube, from a box filter of the one above it. This is not the GGX
// prefilter the sky's cube map gets on the CPU; at a voxel's resolution, behind a
// screen-space trace, the difference is not what anyone will notice.
@compute @workgroup_size(8, 8)
fn cs_mip(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = face.face.y;
    if id.x >= size || id.y >= size {
        return;
    }
    let layer = i32(u32(face.probe.w) * 6u + face.face.x);
    let at = vec2<i32>(id.xy) * 2;
    let sum = textureLoad(previous_mip, at, layer, 0)
        + textureLoad(previous_mip, at + vec2<i32>(1, 0), layer, 0)
        + textureLoad(previous_mip, at + vec2<i32>(0, 1), layer, 0)
        + textureLoad(previous_mip, at + vec2<i32>(1, 1), layer, 0);
    textureStore(cube, vec2<i32>(id.xy), layer, sum * 0.25);
}

// The voxel clipmap (voxel.rs): the scene around the camera as cascades of voxels, which the
// dynamic global illumination passes trace. Shared by the clear, voxelize, resolve and debug
// shaders: the frame uniform, the packing the atomic buffers use, and where a voxel lives.

// Voxels along each axis of a cascade, and the cascades. Must match voxel.rs.
const VOXEL_RESOLUTION: u32 = 64u;
const VOXEL_CASCADES: u32 = 3u;
const VOXELS_PER_CASCADE: u32 = 262144u;

struct VoxelFrame {
    // The camera's inverse view-projection, for the debug view's rays.
    inverse_view_proj: mat4x4<f32>,
    // xyz: camera position
    camera: vec4<f32>,
    // xyz: the direction the main light travels
    sun: vec4<f32>,
    // Per cascade: xyz the world position of its minimum corner, w its voxel size in meters.
    cascades: array<vec4<f32>, 3>,
};

// Albedo, normals and emissive light share one buffer, a channel after the other, because a
// compute stage may bind only four storage buffers.
const VOXEL_ALBEDO: u32 = 0u;
const VOXEL_NORMAL: u32 = 1u;
const VOXEL_EMISSIVE: u32 = 2u;

// Where a channel's voxel sits in the buffer.
fn voxel_channel(channel: u32, voxel: u32) -> u32 {
    return channel * VOXELS_PER_CASCADE * VOXEL_CASCADES + voxel;
}

// Where a voxel of a cascade sits in a channel (x fastest, then y, then z).
fn voxel_index(cascade: u32, coord: vec3<u32>) -> u32 {
    return cascade * VOXELS_PER_CASCADE
        + coord.x
        + coord.y * VOXEL_RESOLUTION
        + coord.z * VOXEL_RESOLUTION * VOXEL_RESOLUTION;
}

// Where a cascade's voxel sits in the resolved 3D textures, which stack the cascades along Z.
fn voxel_texel(cascade: u32, coord: vec3<u32>) -> vec3<u32> {
    return vec3<u32>(coord.x, coord.y, coord.z + cascade * VOXEL_RESOLUTION);
}

// Albedo and normals pack into a u32 with an all-ones fourth channel, so an occupied voxel is
// never 0 and `atomicMax` always keeps one of the surfaces that wrote it — the same one every
// run, whatever order the threads arrive in.
fn pack_voxel_albedo(albedo: vec3<f32>) -> u32 {
    return pack4x8unorm(vec4<f32>(clamp(albedo, vec3<f32>(0.0), vec3<f32>(1.0)), 1.0));
}

fn unpack_voxel_albedo(packed: u32) -> vec4<f32> {
    return unpack4x8unorm(packed);
}

fn pack_voxel_normal(normal: vec3<f32>) -> u32 {
    return pack4x8snorm(vec4<f32>(clamp(normal, vec3<f32>(-1.0), vec3<f32>(1.0)), 1.0));
}

fn unpack_voxel_normal(packed: u32) -> vec3<f32> {
    return unpack4x8snorm(packed).xyz;
}

// Emissive light is RGBE: a byte per channel and a shared exponent in the top byte, so
// `atomicMax` keeps the brightest surface and the range reaches well past 1.
fn pack_voxel_emissive(emissive: vec3<f32>) -> u32 {
    let peak = max(emissive.r, max(emissive.g, emissive.b));
    if peak < 1e-5 {
        return 0u;
    }
    let exponent = clamp(ceil(log2(peak)) + 128.0, 1.0, 255.0);
    let scale = exp2(exponent - 136.0);
    let mantissa = clamp(round(emissive / scale), vec3<f32>(0.0), vec3<f32>(255.0));
    return (u32(exponent) << 24u)
        | (u32(mantissa.b) << 16u)
        | (u32(mantissa.g) << 8u)
        | u32(mantissa.r);
}

fn unpack_voxel_emissive(packed: u32) -> vec3<f32> {
    if packed == 0u {
        return vec3<f32>(0.0);
    }
    let scale = exp2(f32(packed >> 24u) - 136.0);
    let mantissa = vec3<f32>(
        f32(packed & 0xFFu),
        f32((packed >> 8u) & 0xFFu),
        f32((packed >> 16u) & 0xFFu),
    );
    return mantissa * scale;
}

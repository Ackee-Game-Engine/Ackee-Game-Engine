// reflection_probe: fills a reflection probe's cube map by marching the voxel clipmap, and
// prefilters the result for every roughness a surface may read it at.
//
// The usual way to fill a reflection probe is to render the scene six times from where it
// stands. The clipmap already holds the scene around the camera with the light in it, and
// `voxel_trace` marches it, so a face is 64 x 64 rays instead of a pass of the forward
// renderer — and the probe follows the scene as it changes, which is what this phase is for.
//
// There are two cubes. The rays land in the traced one, which is box filtered down its mips
// and never shaded from; `cs_filter` then gathers a GGX lobe out of it for each texel of the
// cube the shading reads, one roughness a mip.

import package::common::voxel::{VoxelFrame, voxel_trace};

struct ProbeFace {
    // xyz: where the probe stands, w: the probe's layer in the cube array
    probe: vec4<f32>,
    // x: the face (+X, -X, +Y, -Y, +Z, -Z), y: texels across a face of the mip being written,
    // z: texels across a face of mip 0, w: GGX samples a texel (the filter only)
    face: vec4<u32>,
    // x: how far a ray may travel in meters (the trace), y: the roughness being filtered for,
    // z: the traced cube's last mip (the filter)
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

// A mip of the traced cube, from a box filter of the one above it, a face at a time. Nothing
// is shaded from these: they are what `cs_filter` reads, so that a sample standing for a wide
// stretch of the lobe reads a texel as wide, and a small bright panel is spread over the lobe
// instead of being hit or missed.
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

@group(0) @binding(6) var traced: texture_cube_array<f32>;
@group(0) @binding(7) var traced_sampler: sampler;
@group(0) @binding(8) var filtered: texture_storage_2d_array<rgba16float, write>;

const PI: f32 = 3.14159265;

fn hammersley(i: u32, n: u32) -> vec2<f32> {
    return vec2<f32>(f32(i) / f32(n), f32(reverseBits(i)) * (1.0 / 4294967296.0));
}

// A GGX half vector around `n` for a sample point, as the sky's prefilter draws them
// (ackee_asset/src/environment.rs).
fn importance_sample_ggx(xi: vec2<f32>, n: vec3<f32>, a: f32) -> vec3<f32> {
    let phi = 2.0 * PI * xi.x;
    let cos_theta = sqrt((1.0 - xi.y) / (1.0 + (a * a - 1.0) * xi.y));
    let sin_theta = sqrt(max(1.0 - cos_theta * cos_theta, 0.0));
    var up = vec3<f32>(0.0, 0.0, 1.0);
    if abs(n.z) >= 0.999 {
        up = vec3<f32>(1.0, 0.0, 0.0);
    }
    let tangent = normalize(cross(up, n));
    let bitangent = cross(n, tangent);
    return normalize(tangent * (sin_theta * cos(phi)) + bitangent * (sin_theta * sin(phi)) + n * cos_theta);
}

// A mip of the cube the shading reads: the traced cube seen through the GGX lobe of this
// mip's roughness, with N = V = R as the split-sum approximation assumes. The lobe is gathered
// by direction out of the whole cube, not out of the face being written, so it carries across
// a face's edge as if the edge were not there -- a box filter of each face on its own leaves a
// rough wall reading four-texel faces that disagree along every edge, which a room with a few
// bright panels in it shows as hard blocks of light. All six faces in one dispatch, down z.
@compute @workgroup_size(8, 8, 1)
fn cs_filter(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = face.face.y;
    if id.x >= size || id.y >= size || id.z >= 6u {
        return;
    }
    let probe = u32(face.probe.w);
    let layer = i32(probe * 6u + id.z);
    let uv = (vec2<f32>(id.xy) + vec2<f32>(0.5)) / f32(size);
    let n = face_direction(id.z, uv);
    let roughness = face.reach.y;
    let samples = face.face.w;
    if roughness <= 0.0 || samples <= 1u {
        // A mirror: the traced texel itself.
        textureStore(filtered, vec2<i32>(id.xy), layer, textureSampleLevel(traced, traced_sampler, n, probe, 0.0));
        return;
    }
    let a = roughness * roughness;
    let texel_solid_angle = 4.0 * PI / (6.0 * f32(face.face.z * face.face.z));
    // Colour and alpha are summed together: a ray that met nothing left zero in both, so the
    // colour is already weighted by its alpha and stays so.
    var sum = vec4<f32>(0.0);
    var weight = 0.0;
    for (var i = 0u; i < samples; i++) {
        let h = importance_sample_ggx(hammersley(i, samples), n, a);
        let n_dot_h = dot(n, h);
        let l = h * (2.0 * n_dot_h) - n;
        let n_dot_l = dot(n, l);
        if n_dot_l <= 0.0 {
            continue;
        }
        // The mip whose texels are as wide as the part of the lobe this sample stands for.
        let d = n_dot_h * n_dot_h * (a * a - 1.0) + 1.0;
        let pdf = a * a / (PI * d * d) * 0.25;
        let sample_solid_angle = 1.0 / (f32(samples) * pdf + 1e-4);
        let lod = clamp(0.5 * log2(sample_solid_angle / texel_solid_angle) + 1.0, 0.0, face.reach.z);
        sum += textureSampleLevel(traced, traced_sampler, l, probe, lod) * n_dot_l;
        weight += n_dot_l;
    }
    if weight <= 0.0 {
        sum = textureSampleLevel(traced, traced_sampler, n, probe, 0.0);
        weight = 1.0;
    }
    textureStore(filtered, vec2<i32>(id.xy), layer, sum / weight);
}

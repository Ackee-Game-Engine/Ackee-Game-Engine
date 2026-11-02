// probe_debug: the Probes debug view. Draws every probe as a small ball shaded with the light
// it holds, over a dim view of the voxels it traced, so where the probes ended up, what they
// see and which of them gave up are all visible at once.

import package::common::voxel::{VOXEL_CASCADES, VOXEL_RESOLUTION, VoxelFrame, voxel_trace};
import package::common::probes::{
    PROBE_COUNTS, PROBE_IRRADIANCE_SIZE, ProbeFrame, octahedral_uv, probe_state_texel, probe_tile
};

@group(0) @binding(0) var<uniform> voxel_frame: VoxelFrame;
@group(0) @binding(1) var voxel_albedo: texture_3d<f32>;
@group(0) @binding(2) var voxel_radiance: texture_3d<f32>;
@group(0) @binding(3) var<uniform> probes: ProbeFrame;
// The irradiance atlas, whose lower rows carry where each probe moved to and whether it counts.
@group(0) @binding(4) var irradiance: texture_2d<f32>;

// A probe's ball, as a share of the spacing.
const PROBE_RADIUS: f32 = 0.12;
// Steps per ray, and how far one goes as a share of the spacing.
const MAX_STEPS: i32 = 512;
const STEP: f32 = 0.1;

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

// The light a probe holds in one direction, from the texel that direction lands on.
fn probe_light(cascade: u32, probe: vec3<u32>, direction: vec3<f32>) -> vec3<f32> {
    let uv = octahedral_uv(direction) * f32(PROBE_IRRADIANCE_SIZE);
    let texel = min(vec2<u32>(uv), vec2<u32>(PROBE_IRRADIANCE_SIZE - 1u));
    let at = probe_tile(cascade, probe, PROBE_IRRADIANCE_SIZE) + texel;
    return textureLoad(irradiance, vec2<i32>(at), 0).rgb;
}

@fragment
fn fs_probes(in: VertexOutput) -> @location(0) vec4<f32> {
    let near = voxel_frame.inverse_view_proj * vec4<f32>(in.ndc, 0.0, 1.0);
    let far = voxel_frame.inverse_view_proj * vec4<f32>(in.ndc, 1.0, 1.0);
    let start = near.xyz / near.w;
    let direction = normalize(far.xyz / far.w - start);
    let placement = probes.cascades[0];
    let spacing = placement.w;
    let radius = spacing * PROBE_RADIUS;
    let counts = vec3<f32>(PROBE_COUNTS) - vec3<f32>(1.0);
    var travelled = 0.0;
    for (var step = 0; step < MAX_STEPS; step++) {
        let position = start + direction * travelled;
        // The probe whose cell this point is in, and where its classification moved it to.
        let grid = clamp(round((position - placement.xyz) / spacing), vec3<f32>(0.0), counts);
        let probe = vec3<u32>(grid);
        let at = vec2<i32>(probe_state_texel(0u, probe));
        let moved = textureLoad(irradiance, at, 0);
        let centre = placement.xyz + grid * spacing + moved.xyz;
        // The probe the camera is standing in would otherwise fill the screen.
        let to_camera = centre - voxel_frame.camera.xyz;
        let to_centre = position - centre;
        if dot(to_camera, to_camera) > spacing * spacing * 0.25
            && dot(to_centre, to_centre) < radius * radius {
            if moved.w < 0.5 {
                // A probe that sees nothing but the inside of the world.
                return vec4<f32>(0.03, 0.03, 0.03, 1.0);
            }
            return vec4<f32>(probe_light(0u, probe, normalize(to_centre)), 1.0);
        }
        travelled += spacing * STEP;
    }
    // Nothing hit: the voxels the probes traced, dimmed, for somewhere to stand them against.
    let hit = voxel_trace(
        voxel_frame,
        voxel_albedo,
        voxel_radiance,
        start,
        direction,
        f32(VOXEL_RESOLUTION) * voxel_frame.cascades[VOXEL_CASCADES - 1u].w,
        MAX_STEPS,
    );
    return vec4<f32>(hit.radiance * 0.25, 1.0);
}

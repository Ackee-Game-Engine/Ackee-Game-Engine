// The skybox: a fullscreen triangle at the far plane, sampling the environment cube map along
// each pixel's view direction.

struct Sky {
    inverse_view_proj: mat4x4<f32>,
    // xyz: camera position, w: intensity
    camera: vec4<f32>,
    // xy: one over the frame's width and height, z: 1 when there is fog to look through,
    // w: the sky's rotation around +Y in radians (Phase 50)
    fog: vec4<f32>,
};

@group(0) @binding(0) var<uniform> sky: Sky;
@group(0) @binding(1) var sky_texture: texture_cube<f32>;
@group(0) @binding(2) var sky_sampler: sampler;
// The volumetric fog, integrated along the view (fog.wgsl). The sky is at infinity, so it is
// read at the far end of the froxels -- everything the air between here and there did.
@group(0) @binding(3) var fog_volume: texture_3d<f32>;

struct SkyOut {
    @builtin(position) position: vec4<f32>,
    @location(0) ndc: vec2<f32>,
};

@vertex
fn vs_sky(@builtin(vertex_index) index: u32) -> SkyOut {
    let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    let ndc = uv * 2.0 - 1.0;
    var out: SkyOut;
    // Depth 1: behind everything drawn before it.
    out.position = vec4<f32>(ndc.x, -ndc.y, 1.0, 1.0);
    out.ndc = vec2<f32>(ndc.x, -ndc.y);
    return out;
}

@fragment
fn fs_sky(in: SkyOut) -> @location(0) vec4<f32> {
    let far = sky.inverse_view_proj * vec4<f32>(in.ndc, 1.0, 1.0);
    let direction = normalize(far.xyz / far.w - sky.camera.xyz);
    let c = cos(sky.fog.w);
    let s = sin(sky.fog.w);
    let turned = vec3<f32>(c * direction.x + s * direction.z, direction.y, c * direction.z - s * direction.x);
    let radiance = textureSampleLevel(sky_texture, sky_sampler, turned, 0.0).rgb;
    var colour = radiance * sky.camera.w;
    if sky.fog.z > 0.0 {
        let uv = in.position.xy * sky.fog.xy;
        let fog = textureSampleLevel(fog_volume, sky_sampler, vec3<f32>(uv, 1.0), 0.0);
        colour = colour * fog.a + fog.rgb;
    }
    return vec4<f32>(colour, 1.0);
}

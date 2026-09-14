// The skybox: a fullscreen triangle at the far plane, sampling the environment cube map along
// each pixel's view direction.

struct Sky {
    inverse_view_proj: mat4x4<f32>,
    // xyz: camera position, w: intensity
    camera: vec4<f32>,
};

@group(0) @binding(0) var<uniform> sky: Sky;
@group(0) @binding(1) var sky_texture: texture_cube<f32>;
@group(0) @binding(2) var sky_sampler: sampler;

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
    let radiance = textureSampleLevel(sky_texture, sky_sampler, direction, 0.0).rgb;
    return vec4<f32>(radiance * sky.camera.w, 1.0);
}

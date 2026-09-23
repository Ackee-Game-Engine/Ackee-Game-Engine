// Frame generation's copy into an output WebGPU cannot write from a compute shader (Bgra8Unorm,
// Rgb10a2Unorm, the sRGB formats): a full-screen triangle that loads the generated frame texel
// for texel. Ackee's own code, not ported.

@group(0) @binding(0) var source: texture_2d<f32>;

@vertex
fn vs_fullscreen(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    return vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
}

@fragment
fn fs_blit(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    return textureLoad(source, vec2<i32>(position.xy), 0);
}

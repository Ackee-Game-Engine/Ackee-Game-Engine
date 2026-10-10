// The mips of an impostor's atlas (impostor.rs).
//
// One mip from the level above: the average of each 2 × 2 block, which for
// premultiplied texels is the right filter.
@group(0) @binding(0) var mip_source: texture_2d<f32>;

@vertex
fn vs_mip(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    return vec4<f32>(uv * 2.0 - vec2<f32>(1.0), 0.0, 1.0);
}

@fragment
fn fs_mip(@builtin(position) pixel: vec4<f32>) -> @location(0) vec4<f32> {
    let at = vec2<i32>(pixel.xy) * 2;
    return (textureLoad(mip_source, at, 0)
        + textureLoad(mip_source, at + vec2<i32>(1, 0), 0)
        + textureLoad(mip_source, at + vec2<i32>(0, 1), 0)
        + textureLoad(mip_source, at + vec2<i32>(1, 1), 0)) * 0.25;
}

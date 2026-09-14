// The pre-pass depth as a color (screen_space.rs): the depth buffer's value in R32Float, or,
// where the GPU can't render to 32-bit float textures (DEPTH_PACKED), as a 24-bit integer
// spread over the RGB channels of an Rgba8Unorm texture. 1 (nothing drawn) survives both
// exactly.

fn pack_depth(depth: f32) -> vec4<f32> {
#ifdef DEPTH_PACKED
    let bits = u32(clamp(depth, 0.0, 1.0) * 16777215.0 + 0.5);
    let bytes = vec3<u32>(bits >> 16u, (bits >> 8u) & 255u, bits & 255u);
    return vec4<f32>(vec3<f32>(bytes) / 255.0, 1.0);
#else
    return vec4<f32>(depth, 0.0, 0.0, 1.0);
#endif
}

fn unpack_depth(texel: vec4<f32>) -> f32 {
#ifdef DEPTH_PACKED
    let bytes = vec3<u32>(round(texel.rgb * 255.0));
    return f32((bytes.r << 16u) | (bytes.g << 8u) | bytes.b) / 16777215.0;
#else
    return texel.r;
#endif
}

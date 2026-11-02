// Frame generation's presentation (Phase 22g): the real frame put together from the HUD-less
// frame and the UI layer, into the texture acquired from the window.
//
// The UI layer holds premultiplied colour and coverage: the UI pipeline's alpha blending onto a
// transparent target accumulates `C = s * a + C * (1 - a)` and `A = a + A * (1 - a)`, so
// `C + (1 - A) * frame` is what drawing the same UI straight onto the frame gives, with the
// alpha channel following the same rule. Both textures are read texel for texel, in the value
// space the formats give (linear for an sRGB format), and the target encodes the result as
// the frame's own pass would have.

@group(0) @binding(0) var colour: texture_2d<f32>;
@group(0) @binding(1) var ui: texture_2d<f32>;

@vertex
fn vs_fullscreen(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    // One triangle that covers the target.
    let corner = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    return vec4<f32>(corner * 2.0 - 1.0, 0.0, 1.0);
}

@fragment
fn fs_composite(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let texel = vec2<i32>(position.xy);
    let frame = textureLoad(colour, texel, 0);
    let layer = textureLoad(ui, texel, 0);
    return layer + (1.0 - layer.a) * frame;
}

// A real frame put together earlier and held (Phase 23: the render thread's presenter shows it
// while the next frame is drawn), copied texel for texel into the window's texture.
@fragment
fn fs_copy(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    return textureLoad(colour, vec2<i32>(position.xy), 0);
}

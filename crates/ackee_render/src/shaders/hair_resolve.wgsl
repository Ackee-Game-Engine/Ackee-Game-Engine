// Resolving weighted, blended order-independent transparency over the opaque frame.
//
// McGuire and Bavoil, "Weighted Blended Order-Independent Transparency" (JCGT 2013): the
// strand pass added premultiplied colour weighted by depth into one target and multiplied a
// second target down by one minus alpha. The average colour is the accumulation divided by its
// own weighted alpha, and the second target says how much of the frame behind the hair is left.
// Nothing was sorted and nothing had to be: a hundred thousand fibres have no order worth
// finding.
//
// It runs before the temporal filter, so hair is part of the image the filter is averaging
// rather than something painted on afterwards, and before the lens, so hair goes out of focus
// with everything else at its depth.

@group(0) @binding(0) var hair_accumulation: texture_2d<f32>;
@group(0) @binding(1) var hair_revealage: texture_2d<f32>;

@vertex
fn vs_resolve(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    // One triangle over the whole target.
    let x = f32(i32(index) / 2) * 4.0 - 1.0;
    let y = f32(i32(index) & 1) * 4.0 - 1.0;
    return vec4<f32>(x, y, 0.0, 1.0);
}

@fragment
fn fs_resolve(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let at = vec2<i32>(position.xy);
    let accumulated = textureLoad(hair_accumulation, at, 0);
    let revealage = clamp(textureLoad(hair_revealage, at, 0).r, 0.0, 1.0);
    // Nothing covered this pixel: leave the frame exactly as it was, which is what keeps a
    // scene with hair in one corner byte-identical everywhere else.
    if revealage >= 1.0 {
        discard;
    }
    let colour = accumulated.rgb / max(accumulated.a, 1e-5);
    // The alpha carries the revealage to the blend state, which mixes by it.
    return vec4<f32>(colour, revealage);
}

// The appearance override (appearance.rs, ADR 0070): a tint and a dithered opacity on a draw.
// Pure functions of what a vertex stage hands the fragment stage, shared by every pass that
// draws an overridden surface. Zero is "no override" in both of the values they take, so a
// stage that never sets them (a zero-initialised output) draws exactly what it drew before.

// The 4x4 ordered dither every fading draw uses, 0 to 1 by cell.
fn ordered_dither(pixel: vec2<f32>) -> f32 {
    let x = u32(pixel.x) & 3u;
    let y = u32(pixel.y) & 3u;
    var bayer = array<f32, 16>(
        0.0, 8.0, 2.0, 10.0,
        12.0, 4.0, 14.0, 6.0,
        3.0, 11.0, 1.0, 9.0,
        15.0, 7.0, 13.0, 5.0,
    );
    return (bayer[y * 4u + x] + 0.5) / 16.0;
}

// Whether a fading draw keeps a pixel whose dither cell is `bayer`.
//
// `coverage` is the override's: x one minus the opacity, y the dither's offset. `phase` is
// the frame's: a temporal filter's frames step through 0 to 15, which turns the pattern so the
// filter resolves the kept cells into a see-through surface; it is 0 without one, a screen
// door that holds still. The opacity is tested first, and the level-of-detail crossfade
// (`fade`, common/object.wgsl) within the cells it kept, so the two levels of a crossover still
// share the pixels exactly between them. Without an override this is the crossfade's own test,
// untouched.
fn coverage_keeps(bayer: f32, fade: f32, coverage: vec2<f32>, phase: f32) -> bool {
    var threshold = bayer;
    if coverage.x > 0.0 {
        let opacity = 1.0 - coverage.x;
        let turned = fract(bayer + (coverage.y + phase) / 16.0);
        if turned >= opacity {
            return false;
        }
        threshold = turned / opacity;
    }
    if fade >= 1.0 {
        return true;
    }
    // A positive fade keeps the cells below it; a negative one keeps the cells the matching
    // positive fade left, so the two levels of a crossover interleave exactly.
    if fade > 0.0 {
        return threshold < fade;
    }
    return threshold >= 1.0 + fade;
}

// A base colour under an override's tint: `appearance` is rgb one minus the tint and w how
// much of the colour the tint colour replaces. Multiplied by the tint, then that share of it
// replaced by the tint colour; zero is the colour untouched.
fn apply_appearance(colour: vec3<f32>, appearance: vec4<f32>) -> vec3<f32> {
    if all(appearance == vec4<f32>(0.0)) {
        return colour;
    }
    let tint = vec3<f32>(1.0) - appearance.rgb;
    return mix(colour * tint, tint, appearance.w);
}

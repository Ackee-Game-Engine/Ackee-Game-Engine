// A unit vector in two numbers, by the octahedral mapping: fold the sphere onto an octahedron,
// unfold that onto the square. Every direction lands somewhere, the error is even across the
// sphere, and eight bits a channel is about a third of a degree -- fine for a reflection's
// normal, which is what the pre-pass writes it for (screen_space.rs).
//
// The probes use their own octahedral mapping in `common/probes.wgsl` for a different purpose
// (a texel of a probe's map *is* a direction); these two are the same idea with different
// conventions, and neither reads the other's texels.

fn octahedral_encode(direction: vec3<f32>) -> vec2<f32> {
    let n = direction / max(abs(direction.x) + abs(direction.y) + abs(direction.z), 1e-8);
    var folded = n.xy;
    if n.z < 0.0 {
        // The lower hemisphere folds outward into the square's corners.
        folded = (vec2<f32>(1.0) - abs(n.yx)) * select(vec2<f32>(-1.0), vec2<f32>(1.0), n.xy >= vec2<f32>(0.0));
    }
    // Into 0..1, which is what an Rgba8Unorm target stores.
    return folded * 0.5 + vec2<f32>(0.5);
}

fn octahedral_decode(encoded: vec2<f32>) -> vec3<f32> {
    let f = encoded * 2.0 - vec2<f32>(1.0);
    var n = vec3<f32>(f, 1.0 - abs(f.x) - abs(f.y));
    let fold = max(-n.z, 0.0);
    n = vec3<f32>(n.xy + select(vec2<f32>(fold), vec2<f32>(-fold), n.xy >= vec2<f32>(0.0)), n.z);
    return normalize(n);
}

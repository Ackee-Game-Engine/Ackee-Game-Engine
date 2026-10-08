// The camera-facing ribbon a centre line is widened into: hair's strands and cards, and
// particle and entity trails (Phase 41e).

// Two unit vectors across `along`, continuous as `along` turns (Duff et al., JCGT 2017).
fn ribbon_basis(along: vec3<f32>) -> mat2x3<f32> {
    let s = select(-1.0, 1.0, along.z >= 0.0);
    let a = -1.0 / (s + along.z);
    let b = along.x * along.y * a;
    return mat2x3<f32>(
        vec3<f32>(1.0 + s * along.x * along.x * a, s * b, -s * along.x),
        vec3<f32>(b, s + along.y * along.y * a, -along.y),
    );
}

// Which way a ribbon running along `tangent` is widened, seen from `towards_eye`: across both.
// A line pointing straight at the eye has no across; any perpendicular will do, and it is a
// line one pixel long either way.
fn ribbon_across(tangent: vec3<f32>, towards_eye: vec3<f32>) -> vec3<f32> {
    let across = cross(tangent, towards_eye);
    let span = length(across);
    if span < 1e-5 {
        return ribbon_basis(tangent)[0];
    }
    return across / span;
}

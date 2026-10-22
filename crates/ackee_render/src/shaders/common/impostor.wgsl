// Octahedral impostors (impostor.rs), shared by the impostor forward, motion and bake shaders:
// the atlas, the directions its frames were baked from, which three frames a view falls
// between, and where a billboard's corner lands in each of them.
//
// The atlas is `frames` × `frames` views of a mesh, each from a direction on the octahedron
// (or, for a hemisphere, the upper half of it folded to fill the square): frame (i, j) looks
// from `impostor_decode((i, j) / (frames - 1))` towards the sphere's centre. Every view is
// orthographic over the sphere the mesh was baked in, with its right level (at right angles to
// the view and to +Y) and its up at right angles to both.
//
// Colour and coverage are stored premultiplied, so bilinear filtering and the mips never bleed
// the empty background into an edge: dividing by the blended coverage gives the colour back.
// The second texture holds the mesh-space normal (rgb, 0..1) and how far towards the viewer the
// surface is (a: 0 at the sphere's back, 1 at its front), premultiplied in the same way.

struct Impostor {
    // x: frames along a side, y: 1 for a hemisphere, z: the baked sphere's radius, w: the
    // roughness the surface is lit with
    info: vec4<f32>,
    // xyz: the baked sphere's centre in the mesh's space
    center: vec4<f32>,
};

// A direction to the square, both 0..1: the whole octahedron unfolded, or for a hemisphere its
// upper half rotated a quarter turn to fill the square.
fn impostor_encode(direction: vec3<f32>, hemisphere: bool) -> vec2<f32> {
    if hemisphere {
        let up = vec3<f32>(direction.x, max(direction.y, 0.0), direction.z);
        let n = up / max(abs(up.x) + abs(up.y) + abs(up.z), 1e-8);
        return vec2<f32>(n.x + n.z, n.z - n.x) * 0.5 + vec2<f32>(0.5);
    }
    let n = direction / max(abs(direction.x) + abs(direction.y) + abs(direction.z), 1e-8);
    var p = n.xz;
    if n.y < 0.0 {
        p = (vec2<f32>(1.0) - abs(n.zx)) * select(vec2<f32>(-1.0), vec2<f32>(1.0), n.xz >= vec2<f32>(0.0));
    }
    return p * 0.5 + vec2<f32>(0.5);
}

fn impostor_decode(uv: vec2<f32>, hemisphere: bool) -> vec3<f32> {
    let f = uv * 2.0 - vec2<f32>(1.0);
    if hemisphere {
        let x = (f.x - f.y) * 0.5;
        let z = (f.x + f.y) * 0.5;
        return normalize(vec3<f32>(x, max(1.0 - abs(x) - abs(z), 0.0), z));
    }
    var n = vec3<f32>(f.x, 1.0 - abs(f.x) - abs(f.y), f.y);
    if n.y < 0.0 {
        let folded = (vec2<f32>(1.0) - abs(n.zx)) * select(vec2<f32>(-1.0), vec2<f32>(1.0), n.xz >= vec2<f32>(0.0));
        n = vec3<f32>(folded.x, n.y, folded.y);
    }
    return normalize(n);
}

// A view's level right and its up, for a view from `direction` (from the centre towards the
// viewer).
fn impostor_right(direction: vec3<f32>) -> vec3<f32> {
    let r = cross(vec3<f32>(0.0, 1.0, 0.0), direction);
    if dot(r, r) < 1e-8 {
        return vec3<f32>(1.0, 0.0, 0.0);
    }
    return normalize(r);
}

fn impostor_up(direction: vec3<f32>, right: vec3<f32>) -> vec3<f32> {
    return cross(direction, right);
}

// The three frames a view direction (in the mesh's space) falls between, and their weights.
struct ImpostorFrames {
    // xy, zw: two frames' cells; the third is in `third`
    cells: vec4<f32>,
    third: vec2<f32>,
    weights: vec3<f32>,
};

fn impostor_frames(direction: vec3<f32>, frames: f32, hemisphere: bool) -> ImpostorFrames {
    let grid = impostor_encode(direction, hemisphere) * (frames - 1.0);
    let base = clamp(floor(grid), vec2<f32>(0.0), vec2<f32>(frames - 2.0));
    let f = clamp(grid - base, vec2<f32>(0.0), vec2<f32>(1.0));
    var out: ImpostorFrames;
    if f.x + f.y < 1.0 {
        out.cells = vec4<f32>(base, base + vec2<f32>(1.0, 0.0));
        out.third = base + vec2<f32>(0.0, 1.0);
        out.weights = vec3<f32>(1.0 - f.x - f.y, f.x, f.y);
    } else {
        out.cells = vec4<f32>(base + vec2<f32>(1.0, 1.0), base + vec2<f32>(1.0, 0.0));
        out.third = base + vec2<f32>(0.0, 1.0);
        out.weights = vec3<f32>(f.x + f.y - 1.0, 1.0 - f.y, 1.0 - f.x);
    }
    return out;
}

// Where a point (in the mesh's space, from the baked centre) lands in frame `cell`'s view, as
// a UV of the whole atlas.
fn impostor_frame_uv(local: vec3<f32>, cell: vec2<f32>, frames: f32, radius: f32, hemisphere: bool) -> vec2<f32> {
    let direction = impostor_decode(cell / max(frames - 1.0, 1.0), hemisphere);
    let right = impostor_right(direction);
    let up = impostor_up(direction, right);
    let x = dot(local, right) / radius;
    let y = dot(local, up) / radius;
    return (cell + vec2<f32>(0.5 + 0.5 * x, 0.5 - 0.5 * y)) / frames;
}

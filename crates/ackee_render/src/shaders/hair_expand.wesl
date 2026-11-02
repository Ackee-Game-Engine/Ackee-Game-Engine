// Growing a groom into the points a frame draws ribbons over.
//
// A file holds guide strands; a head holds guides and every child grown around them. The
// children are not stored as curves -- they are stored as offsets from their guide, generated
// once at upload from a hash of the indices -- so this pass is where a groom becomes geometry:
// a guide point, plus its child's offset turned by the root, plus the direction and width the
// ribbon needs, written once a frame for every view that draws it.
//
// It also writes where each point was last frame, because that is the only place a strand's
// motion is written down: a simulated guide's previous position is not a matrix multiply away.

struct HairExpand {
    root: mat4x4<f32>,
    previous_root: mat4x4<f32>,
    // strands, guides, whether the guide buffers hold live positions, how much widths scale by.
    counts: vec4<f32>,
    // the root width and the tip width in metres, this groom's seed in 0..1, and one spare.
    widths: vec4<f32>,
};

struct HairStrand {
    guide: u32,
    seed: u32,
    width: f32,
    pad: f32,
};

struct HairPoint {
    position: vec3<f32>,
    width: f32,
    tangent: vec3<f32>,
    seed: f32,
    previous: vec3<f32>,
    along: f32,
};

@group(0) @binding(0) var<uniform> expand: HairExpand;
// The groom as it was groomed, in the root's space.
@group(0) @binding(1) var<storage, read> rest: array<vec4<f32>>;
@group(0) @binding(2) var<storage, read> offsets: array<vec4<f32>>;
@group(0) @binding(3) var<storage, read> strands: array<HairStrand>;
// Where the guides are now and where they were, in world space, when something is moving them.
@group(0) @binding(4) var<storage, read> live: array<vec4<f32>>;
@group(0) @binding(5) var<storage, read> live_previous: array<vec4<f32>>;
@group(0) @binding(6) var<storage, read_write> points: array<HairPoint>;

const HAIR_POINTS: u32 = 8u;
const HAIR_SEGMENTS: f32 = 7.0;

// Where one point of one strand is, this frame and last.
fn hair_at(strand: u32, guide: u32, k: u32) -> mat2x3<f32> {
    let slot = guide * HAIR_POINTS + k;
    let offset = offsets[strand * HAIR_POINTS + k].xyz;
    var centre: vec3<f32>;
    var before: vec3<f32>;
    if expand.counts.z >= 0.5 {
        centre = live[slot].xyz;
        before = live_previous[slot].xyz;
    } else {
        // Nothing is moving this groom, so the root transform is the whole of its motion and
        // the guides never have to be written to a buffer at all.
        let groomed = rest[slot].xyz;
        centre = (expand.root * vec4<f32>(groomed, 1.0)).xyz;
        before = (expand.previous_root * vec4<f32>(groomed, 1.0)).xyz;
    }
    // The offset turns with the root even where the guide does not, so a clump stays a clump
    // around a head that has turned.
    return mat2x3<f32>(
        centre + (expand.root * vec4<f32>(offset, 0.0)).xyz,
        before + (expand.previous_root * vec4<f32>(offset, 0.0)).xyz,
    );
}

@compute @workgroup_size(64)
fn cs_expand(@builtin(global_invocation_id) id: vec3<u32>) {
    let total = u32(expand.counts.x) * HAIR_POINTS;
    if id.x >= total {
        return;
    }
    let strand = id.x / HAIR_POINTS;
    let k = id.x % HAIR_POINTS;
    let record = strands[strand];
    let here = hair_at(strand, record.guide, k);
    // The direction the strand runs at this point: the segment either side, averaged, which
    // is the same tangent the card mesh was built with.
    let before = hair_at(strand, record.guide, max(k, 1u) - 1u)[0];
    let after = hair_at(strand, record.guide, min(k + 1u, HAIR_POINTS - 1u))[0];
    var tangent = after - before;
    let length_along = length(tangent);
    if length_along < 1e-9 {
        tangent = vec3<f32>(0.0, 1.0, 0.0);
    } else {
        tangent = tangent / length_along;
    }
    let along = f32(k) / HAIR_SEGMENTS;
    var point: HairPoint;
    point.position = here[0];
    point.previous = here[1];
    point.tangent = tangent;
    point.along = along;
    // The strand's own seed turned past the groom's, so the same groom on thirty heads does not
    // give all thirty the same strand for strand. A groom seed of zero leaves it untouched: the
    // strand seed is already under one, so the wrap takes nothing off it.
    point.seed = fract(f32(record.seed & 0xffffu) / 65536.0 + expand.widths.z);
    point.width = max(
        mix(expand.widths.x, expand.widths.y, along) * record.width * expand.counts.w,
        1e-6,
    );
    points[id.x] = point;
}

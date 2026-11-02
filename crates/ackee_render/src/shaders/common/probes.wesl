// The dynamic probe grid (ddgi.rs): its shape, the octahedral mapping its atlases use, and
// where a probe's texels live. Shared by the ray, blend and debug passes, and by the shading
// that reads the atlases.

// Probes along each axis of a cascade, and the cascades. Must match ddgi.rs.
const PROBE_COUNTS: vec3<u32> = vec3<u32>(16u, 8u, 16u);
const PROBE_CASCADES: u32 = 2u;
const PROBES_PER_CASCADE: u32 = 2048u;
// Texels per probe in each atlas, before the one-texel border.
const PROBE_IRRADIANCE_SIZE: u32 = 8u;
const PROBE_DISTANCE_SIZE: u32 = 16u;
// Rays a probe traces when it updates, and the fraction of probes that update each frame.
const PROBE_RAYS: u32 = 128u;
const PROBE_UPDATE_FRACTION: u32 = 8u;
// How much of the old value a probe keeps when it updates.
const PROBE_HYSTERESIS: f32 = 0.97;
// How sharply the distance moments follow the ray nearest a texel's direction.
const PROBE_DISTANCE_SHARPNESS: f32 = 50.0;

struct ProbeFrame {
    // Per cascade: xyz the world position of probe (0, 0, 0), w the spacing in meters.
    cascades: array<vec4<f32>, 2>,
    // x: the frame counter (which probes update, and how the rays are rotated)
    params: vec4<u32>,
};

// A direction from a point on the octahedral map, in [0, 1] across a probe's tile.
fn octahedral_direction(uv: vec2<f32>) -> vec3<f32> {
    let p = uv * 2.0 - vec2<f32>(1.0);
    var direction = vec3<f32>(p.x, p.y, 1.0 - abs(p.x) - abs(p.y));
    if direction.z < 0.0 {
        direction = vec3<f32>(
            (1.0 - abs(direction.y)) * select(-1.0, 1.0, direction.x >= 0.0),
            (1.0 - abs(direction.x)) * select(-1.0, 1.0, direction.y >= 0.0),
            direction.z,
        );
    }
    return normalize(direction);
}

// The point on the octahedral map a direction lands on, in [0, 1].
fn octahedral_uv(direction: vec3<f32>) -> vec2<f32> {
    let n = direction / (abs(direction.x) + abs(direction.y) + abs(direction.z));
    var uv = n.xy;
    if n.z < 0.0 {
        uv = vec2<f32>(
            (1.0 - abs(n.y)) * select(-1.0, 1.0, n.x >= 0.0),
            (1.0 - abs(n.x)) * select(-1.0, 1.0, n.y >= 0.0),
        );
    }
    return uv * 0.5 + vec2<f32>(0.5);
}

// Where a probe's tile starts in an atlas of `size` texels a probe (before the border). Probes
// lie x + y * counts.x across and z down, with the cascades stacked below one another.
fn probe_tile(cascade: u32, probe: vec3<u32>, size: u32) -> vec2<u32> {
    let bordered = size + 2u;
    let across = probe.x + probe.y * PROBE_COUNTS.x;
    let down = probe.z + cascade * PROBE_COUNTS.z;
    return vec2<u32>(across, down) * bordered + vec2<u32>(1u);
}

// Where a probe's state sits: a texel a probe in a strip of rows under the irradiance atlas's
// tiles, so the two cost one texture binding instead of two.
fn probe_state_texel(cascade: u32, probe: vec3<u32>) -> vec2<u32> {
    return vec2<u32>(
        probe.x + probe.y * PROBE_COUNTS.x,
        PROBE_COUNTS.z * PROBE_CASCADES * (PROBE_IRRADIANCE_SIZE + 2u)
            + probe.z
            + cascade * PROBE_COUNTS.z,
    );
}

// The probe a flat index names.
fn probe_at(index: u32) -> vec3<u32> {
    return vec3<u32>(
        index % PROBE_COUNTS.x,
        (index / PROBE_COUNTS.x) % PROBE_COUNTS.y,
        index / (PROBE_COUNTS.x * PROBE_COUNTS.y),
    );
}

// Where a probe sits, before relocation.
fn probe_position(frame: ProbeFrame, cascade: u32, probe: vec3<u32>) -> vec3<f32> {
    return frame.cascades[cascade].xyz + vec3<f32>(probe) * frame.cascades[cascade].w;
}

// The `index`-th of `count` directions spread evenly over the sphere (a spherical Fibonacci
// set), turned by `rotation`. The rotation comes from the frame counter, so the set is
// different every frame and the same on every run.
fn probe_ray_direction(index: u32, count: u32, rotation: mat3x3<f32>) -> vec3<f32> {
    const GOLDEN: f32 = 2.399963229728653; // pi * (3 - sqrt(5))
    let z = 1.0 - (2.0 * f32(index) + 1.0) / f32(count);
    let radius = sqrt(max(1.0 - z * z, 0.0));
    let angle = GOLDEN * f32(index);
    return rotation * vec3<f32>(cos(angle) * radius, sin(angle) * radius, z);
}

// A rotation from the frame counter: three hashed angles, so successive frames sample
// different directions and two runs of a frame sample the same ones. Nothing here depends on
// what came before, which is what keeps a replayed frame identical.
fn probe_ray_rotation(frame_index: u32) -> mat3x3<f32> {
    let hashed = vec3<u32>(
        frame_index * 747796405u + 2891336453u,
        frame_index * 2654435761u + 1013904223u,
        frame_index * 1274126177u + 2246822519u,
    );
    let angles = vec3<f32>(hashed >> vec3<u32>(8u)) / f32(1u << 24u) * 6.2831853;
    let c = cos(angles);
    let s = sin(angles);
    let x = mat3x3<f32>(1.0, 0.0, 0.0, 0.0, c.x, s.x, 0.0, -s.x, c.x);
    let y = mat3x3<f32>(c.y, 0.0, -s.y, 0.0, 1.0, 0.0, s.y, 0.0, c.y);
    let z = mat3x3<f32>(c.z, s.z, 0.0, -s.z, c.z, 0.0, 0.0, 0.0, 1.0);
    return x * y * z;
}

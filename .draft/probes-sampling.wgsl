// Draft for 13f: appended to crates/ackee_render/src/shaders/common/probes.wgsl, and read by
// common/lighting.wgsl under #ifdef TIER_FULL. The bindings live in the frame bind group, so
// the file names them the way lighting.wgsl names its own.
//
//   @group(0) @binding(13) var<uniform> probe_frame: ProbeFrame;
//   @group(0) @binding(14) var probe_irradiance_atlas: texture_2d<f32>;
//   @group(0) @binding(15) var probe_distance_atlas: texture_2d<f32>;
//   @group(0) @binding(16) var probe_state: texture_2d<f32>;
// and the environment sampler (binding 10) does the filtering.

// Weights below this are squared, so a probe that barely counts doesn't tint the result.
const PROBE_CRUSH: f32 = 0.2;

// Where in an atlas a probe's direction lands, in texture coordinates, through the tile's
// border, so a bilinear sample wraps the octahedral map instead of reaching into the next
// probe's tile.
fn probe_atlas_uv(cascade: u32, probe: vec3<u32>, direction: vec3<f32>, size: u32, atlas: vec2<f32>) -> vec2<f32> {
    let texel = octahedral_uv(direction) * f32(size);
    let start = vec2<f32>(probe_tile(cascade, probe, size));
    return (start + clamp(texel, vec2<f32>(0.0), vec2<f32>(f32(size)))) / atlas;
}

// The indirect light arriving at a surface, and how much of it the probes actually cover
// (0 outside the grids, which is what the fallback chain blends against).
fn ddgi_irradiance(position: vec3<f32>, n: vec3<f32>, v: vec3<f32>) -> vec4<f32> {
    // The finest cascade that holds the biased point.
    var cascade = PROBE_CASCADES;
    var grid = vec3<f32>(0.0);
    var biased = position;
    for (var c = 0u; c < PROBE_CASCADES; c++) {
        let spacing = probe_frame.cascades[c].w;
        // Off the surface, and a little toward the eye: a surface reads the probe it lies
        // against otherwise, and shadows itself.
        let point = position + n * (0.2 * spacing) + v * (0.6 * spacing);
        let at = (point - probe_frame.cascades[c].xyz) / spacing;
        if all(at >= vec3<f32>(0.0)) && all(at <= vec3<f32>(PROBE_COUNTS) - vec3<f32>(1.0)) {
            cascade = c;
            grid = at;
            biased = point;
            break;
        }
    }
    if cascade == PROBE_CASCADES {
        return vec4<f32>(0.0);
    }
    let spacing = probe_frame.cascades[cascade].w;
    let base = vec3<u32>(floor(grid));
    let f = grid - floor(grid);
    let irradiance_atlas = vec2<f32>(textureDimensions(probe_irradiance_atlas));
    let distance_atlas = vec2<f32>(textureDimensions(probe_distance_atlas));
    var total = vec3<f32>(0.0);
    var weights = 0.0;
    for (var corner = 0u; corner < 8u; corner++) {
        let offset = vec3<u32>(corner & 1u, (corner >> 1u) & 1u, (corner >> 2u) & 1u);
        let probe = min(base + offset, vec3<u32>(PROBE_COUNTS) - vec3<u32>(1u));
        let state = textureLoad(probe_state, vec2<i32>(probe_state_texel(cascade, probe)), 0);
        if state.w < 0.5 {
            continue;
        }
        let centre = probe_frame.cascades[cascade].xyz + vec3<f32>(probe) * spacing + state.xyz;
        let to_probe = centre - biased;
        let distance = length(to_probe);
        let direction = to_probe / max(distance, 1e-4);
        // Trilinear, and a wrap-around cosine so probes behind the surface count for little.
        let trilinear = mix(vec3<f32>(1.0) - f, f, vec3<f32>(offset));
        var weight = trilinear.x * trilinear.y * trilinear.z;
        let wrap = (dot(direction, n) + 1.0) * 0.5;
        weight *= wrap * wrap + 0.2;
        // Chebyshev: how likely it is that this probe is on the same side of the wall.
        let moments = textureSampleLevel(
            probe_distance_atlas,
            environment_sampler,
            probe_atlas_uv(cascade, probe, -direction, PROBE_DISTANCE_SIZE, distance_atlas),
            0.0,
        ).rg;
        if distance > moments.x {
            let variance = abs(moments.x * moments.x - moments.y);
            let over = distance - moments.x;
            let chebyshev = variance / (variance + over * over);
            weight *= max(chebyshev * chebyshev * chebyshev, 0.0);
        }
        if weight < PROBE_CRUSH {
            weight *= weight * weight / (PROBE_CRUSH * PROBE_CRUSH);
        }
        let light = textureSampleLevel(
            probe_irradiance_atlas,
            environment_sampler,
            probe_atlas_uv(cascade, probe, n, PROBE_IRRADIANCE_SIZE, irradiance_atlas),
            0.0,
        ).rgb;
        total += light * weight;
        weights += weight;
    }
    if weights <= 1e-6 {
        return vec4<f32>(0.0);
    }
    // Coverage fades out over the outermost cell of the coarsest cascade, so walking out of
    // the grid doesn't pop.
    let last = vec3<f32>(PROBE_COUNTS) - vec3<f32>(1.0);
    let edge = min(min(grid.x, last.x - grid.x), min(min(grid.y, last.y - grid.y), min(grid.z, last.z - grid.z)));
    let coverage = select(1.0, clamp(edge, 0.0, 1.0), cascade == PROBE_CASCADES - 1u);
    return vec4<f32>(total / weights, coverage);
}

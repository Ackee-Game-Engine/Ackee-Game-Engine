// Reading the dynamic probes while shading (ddgi.rs). Included by common/lighting.wgsl after
// it declares the bindings, since they live in the frame bind group, and only on the Full
// tier: the Downlevel tier has no probes to read.

// Weights below this are crushed, so a probe that barely counts doesn't tint the result.
const PROBE_CRUSH: f32 = 0.2;

// Where a probe's direction lands in an atlas, in texture coordinates, through the tile's
// border — which is what the border is for: a bilinear sample near an edge wraps the
// octahedral map instead of reaching into the next probe's tile.
fn probe_atlas_uv(
    cascade: u32,
    probe: vec3<u32>,
    direction: vec3<f32>,
    size: u32,
    atlas: vec2<f32>,
) -> vec2<f32> {
    let texel = octahedral_uv(direction) * f32(size);
    let start = vec2<f32>(probe_tile(cascade, probe, size));
    return (start + clamp(texel, vec2<f32>(0.0), vec2<f32>(f32(size)))) / atlas;
}

// The indirect light arriving at a surface from the probes (rgb), and how much of it they
// cover (a): 0 outside the grids, which is what the ambient paths fall back through.
fn ddgi_irradiance(position: vec3<f32>, n: vec3<f32>, v: vec3<f32>) -> vec4<f32> {
    if probe_frame.params.y == 0u {
        return vec4<f32>(0.0);
    }
    // The finest cascade that holds the sample point. It sits off the surface and a little
    // toward the eye: a surface reads the probe it is lying against otherwise, and shadows
    // itself.
    var cascade = PROBE_CASCADES;
    var grid = vec3<f32>(0.0);
    var biased = position;
    let last = vec3<f32>(PROBE_COUNTS) - vec3<f32>(1.0);
    for (var c = 0u; c < PROBE_CASCADES; c++) {
        let spacing = probe_frame.cascades[c].w;
        let point = position + n * (0.2 * spacing) + v * (0.6 * spacing);
        let at = (point - probe_frame.cascades[c].xyz) / spacing;
        if all(at >= vec3<f32>(0.0)) && all(at <= last) {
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
        let placed = textureLoad(
            probe_irradiance_atlas,
            vec2<i32>(probe_state_texel(cascade, probe)),
            0,
        );
        // A probe inside geometry has nothing to say.
        if placed.w < 0.5 {
            continue;
        }
        let centre = probe_frame.cascades[cascade].xyz + vec3<f32>(probe) * spacing + placed.xyz;
        let to_probe = centre - biased;
        let distance = length(to_probe);
        let direction = to_probe / max(distance, 1e-4);
        // Trilinear by the cell, and a wrap-around cosine so probes behind the surface count
        // for little without cutting off sharply.
        let trilinear = mix(vec3<f32>(1.0) - f, f, vec3<f32>(offset));
        var weight = trilinear.x * trilinear.y * trilinear.z;
        let wrap = (dot(direction, n) + 1.0) * 0.5;
        weight *= wrap * wrap + 0.2;
        // Chebyshev: how likely it is that this probe is on the same side of the wall. This is
        // what the distance moments are for, and what keeps a lit room out of the dark one.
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
            weight *= chebyshev * chebyshev * chebyshev;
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
    // Coverage fades over the outermost cell of the coarsest cascade, so walking out of the
    // grid doesn't pop.
    let edge = min(
        min(grid.x, last.x - grid.x),
        min(min(grid.y, last.y - grid.y), min(grid.z, last.z - grid.z)),
    );
    var coverage = 1.0;
    if cascade == PROBE_CASCADES - 1u {
        coverage = clamp(edge, 0.0, 1.0);
    }
    return vec4<f32>(max(total / weights, vec3<f32>(0.0)), coverage);
}

// probe_blend: turns a probe's rays into the two octahedral maps it is stored as.
//
// A workgroup is one updating probe and a thread one texel of its tile. The texel stands for a
// direction, and it sums every ray weighted by the cosine between them: irradiance for the 8x8
// map, the mean distance and its square for the 16x16 one (weighted far more sharply, so the
// moments follow the rays nearest the texel's direction). Each result blends into the value
// already in the atlas, so a probe converges over the frames it updates in.
//
// The tiles carry a one-texel border repeating the opposite edge, which is what makes hardware
// bilinear sampling wrap an octahedral map correctly. The threads write it from the interior
// they just computed, so it costs no pass of its own.

import package::common::probes::{
    PROBES_PER_CASCADE, PROBE_DISTANCE_SHARPNESS, PROBE_DISTANCE_SIZE, PROBE_HYSTERESIS,
    PROBE_IRRADIANCE_SIZE, PROBE_RAYS, PROBE_UPDATE_FRACTION, ProbeFrame, octahedral_direction,
    probe_at, probe_ray_direction, probe_ray_rotation, probe_tile
};

@group(0) @binding(0) var<uniform> probes: ProbeFrame;
@group(0) @binding(1) var rays: texture_2d<f32>;
@group(0) @binding(2) var history: texture_2d<f32>;
// Both atlases are Rgba16Float, so one layout serves both entry points. The distance map
// only fills two channels; the two it wastes are 2.6 MB, against a second layout, a second
// pipeline layout and two ways for them to drift apart.
@group(0) @binding(3) var atlas: texture_storage_2d<rgba16float, write>;

// The interior texels this workgroup computed, read again to write the border.
var<workgroup> tile: array<vec4<f32>, 256>;

// Where a border texel takes its value from: the octahedral map's opposite edge.
fn border_source(at: vec2<i32>, size: i32) -> vec2<i32> {
    let last = size - 1;
    let corner = (at.x < 0 || at.x > last) && (at.y < 0 || at.y > last);
    if corner {
        // A corner wraps to the opposite corner.
        return vec2<i32>(select(0, last, at.x < 0), select(0, last, at.y < 0));
    }
    if at.x < 0 || at.x > last {
        return vec2<i32>(clamp(at.x, 0, last), last - at.y);
    }
    return vec2<i32>(last - at.x, clamp(at.y, 0, last));
}

// One texel of a probe's map: `size` is the tile's side, `moments` picks distance over
// irradiance, and the workgroup's tile array carries the result to the border threads.
fn blend_texel(row: u32, texel: vec2<u32>, size: u32, moments: bool) -> vec4<f32> {
    let uv = (vec2<f32>(texel) + vec2<f32>(0.5)) / f32(size);
    let direction = octahedral_direction(uv);
    var total = vec3<f32>(0.0);
    var weight = 0.0;
    let rotation = probe_ray_rotation(probes.params.x);
    for (var ray = 0u; ray < PROBE_RAYS; ray++) {
        let sample = textureLoad(rays, vec2<i32>(i32(ray), i32(row)), 0);
        let ray_direction = probe_ray_direction(ray, PROBE_RAYS, rotation);
        var cosine = max(dot(direction, ray_direction), 0.0);
        // A ray that met the back of a surface says nothing about the light here.
        let distance = abs(sample.a);
        if moments {
            cosine = pow(cosine, PROBE_DISTANCE_SHARPNESS);
            if cosine > 1e-6 {
                total += vec3<f32>(distance, distance * distance, 0.0) * cosine;
                weight += cosine;
            }
        } else if sample.a >= 0.0 && cosine > 0.0 {
            total += sample.rgb * cosine;
            weight += cosine;
        }
    }
    if weight > 1e-6 {
        total /= weight;
    }
    return vec4<f32>(total, 1.0);
}

@compute @workgroup_size(8, 8)
fn cs_irradiance(
    @builtin(workgroup_id) group: vec3<u32>,
    @builtin(local_invocation_id) local: vec3<u32>,
) {
    let size = PROBE_IRRADIANCE_SIZE;
    let flat = group.x * PROBE_UPDATE_FRACTION + probes.params.x % PROBE_UPDATE_FRACTION;
    let start = vec2<i32>(probe_tile(
        flat / PROBES_PER_CASCADE,
        probe_at(flat % PROBES_PER_CASCADE),
        size,
    ));
    let blended = blend_texel(group.x, local.xy, size, false);
    let at = start + vec2<i32>(local.xy);
    let previous = textureLoad(history, at, 0);
    let value = mix(blended, previous, PROBE_HYSTERESIS * previous.a);
    textureStore(atlas, at, value);
    tile[local.y * size + local.x] = value;
    workgroupBarrier();
    // The first threads of the workgroup fill the tile's border from the interior.
    let border = (size + 2u) * (size + 2u) - size * size;
    let index = local.y * size + local.x;
    if index < border {
        let edge = border_texel(index, size);
        let source = border_source(edge, i32(size));
        textureStore(atlas, start + edge, tile[u32(source.y) * size + u32(source.x)]);
    }
}

@compute @workgroup_size(16, 16)
fn cs_distance(
    @builtin(workgroup_id) group: vec3<u32>,
    @builtin(local_invocation_id) local: vec3<u32>,
) {
    let size = PROBE_DISTANCE_SIZE;
    let flat = group.x * PROBE_UPDATE_FRACTION + probes.params.x % PROBE_UPDATE_FRACTION;
    let start = vec2<i32>(probe_tile(
        flat / PROBES_PER_CASCADE,
        probe_at(flat % PROBES_PER_CASCADE),
        size,
    ));
    let blended = blend_texel(group.x, local.xy, size, true);
    let at = start + vec2<i32>(local.xy);
    let previous = textureLoad(history, at, 0);
    let value = mix(blended, previous, PROBE_HYSTERESIS * previous.a);
    textureStore(atlas, at, value);
    tile[local.y * size + local.x] = value;
    workgroupBarrier();
    let border = (size + 2u) * (size + 2u) - size * size;
    let index = local.y * size + local.x;
    if index < border {
        let edge = border_texel(index, size);
        let source = border_source(edge, i32(size));
        textureStore(atlas, start + edge, tile[u32(source.y) * size + u32(source.x)]);
    }
}

// The `index`-th texel of a tile's border, as an offset from the tile's first interior texel
// (so -1 or `size` on one axis at least): the top row, the bottom row, then the two sides.
fn border_texel(index: u32, size: u32) -> vec2<i32> {
    let across = size + 2u;
    if index < across {
        return vec2<i32>(i32(index) - 1, -1);
    }
    if index < across * 2u {
        return vec2<i32>(i32(index - across) - 1, i32(size));
    }
    let side = index - across * 2u;
    let row = side / 2u;
    return vec2<i32>(select(i32(size), -1, side % 2u == 0u), i32(row));
}

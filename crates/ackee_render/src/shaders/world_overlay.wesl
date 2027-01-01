// Data overlays (world_overlay.rs): the colour of a game's value for the cell of ground a pixel's
// surface stands over, laid on the lit scene. Where that is comes from the pre-pass's depth.

import package::common::depth::unpack_depth;

struct OverlayParams {
    inverse_view_projection: mat4x4<f32>,
    // xy: the grid's corner, z: a cell's side, w: the opacity
    grid: vec4<f32>,
    // x: the lowest height tinted, y: the highest, z: 1 when values are blended between cells,
    // w: 1 when the exposure is metered
    range: vec4<f32>,
    // x: the exposure where it is not metered, yz: the frame's size in pixels
    frame: vec4<f32>,
    // The scale, before the exposure.
    colors: array<vec4<f32>, 64>,
};

@group(0) @binding(0) var<uniform> overlay: OverlayParams;
// The pre-pass depth (common/depth.wesl).
@group(0) @binding(1) var overlay_depth: texture_2d<f32>;
// A cell a texel: where its value is on the scale, negative for none.
@group(0) @binding(2) var overlay_values: texture_2d<f32>;
// 1 x 1: red is log2 of the metered exposure (exposure.rs).
@group(0) @binding(3) var overlay_exposure: texture_2d<f32>;

@vertex
fn vs_overlay(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    return vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.0, 1.0);
}

fn value_at(cell: vec2<i32>) -> f32 {
    let last = vec2<i32>(textureDimensions(overlay_values)) - vec2<i32>(1);
    return textureLoad(overlay_values, clamp(cell, vec2<i32>(0), last), 0).r;
}

// The value at a place on the grid, in cells; negative where there is none.
fn blended(at: vec2<f32>) -> f32 {
    let p = at - 0.5;
    let base = vec2<i32>(floor(p));
    let f = fract(p);
    var sum = 0.0;
    var weight = 0.0;
    for (var i = 0; i < 4; i++) {
        let corner = vec2<i32>(i & 1, i >> 1u);
        let value = value_at(base + corner);
        let share = mix(1.0 - f.x, f.x, f32(corner.x)) * mix(1.0 - f.y, f.y, f32(corner.y));
        // A cell with no value neither adds to its neighbours nor takes from them.
        if value >= 0.0 {
            sum += value * share;
            weight += share;
        }
    }
    return select(-1.0, sum / max(weight, 1e-6), weight > 0.5);
}

@fragment
fn fs_overlay(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let depth = unpack_depth(textureLoad(overlay_depth, vec2<i32>(position.xy), 0));
    if depth >= 1.0 {
        discard;
    }
    let uv = position.xy / overlay.frame.yz;
    let clip = vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, depth, 1.0);
    let found = overlay.inverse_view_projection * clip;
    let world = found.xyz / found.w;
    let at = (world.xz - overlay.grid.xy) / overlay.grid.z;
    let size = vec2<f32>(textureDimensions(overlay_values));
    if any(at < vec2<f32>(0.0)) || any(at >= size)
        || world.y < overlay.range.x || world.y > overlay.range.y {
        discard;
    }
    var value = value_at(vec2<i32>(floor(at)));
    if overlay.range.z > 0.5 {
        value = blended(at);
    }
    if value < 0.0 {
        discard;
    }
    let along = value * 63.0;
    let low = u32(along);
    let colour = mix(overlay.colors[low], overlay.colors[min(low + 1u, 63u)], fract(along));
    var exposure = overlay.frame.x;
    if overlay.range.w > 0.5 {
        exposure = exp2(textureLoad(overlay_exposure, vec2<i32>(0, 0), 0).r);
    }
    return vec4<f32>(colour.rgb / max(exposure, 1e-6), colour.a * overlay.grid.w);
}

// Erosion on the GPU (gpu.rs, Phase 51b): the CPU's thermal and hydraulic passes (erosion.rs),
// one dispatch for each of their per-cell steps, every cell from the last step's buffers, so
// the order cells run in changes nothing. Held to the CPU within a tolerance.

struct Params {
    size: vec2<u32>,
    step: u32,
    pad: u32,
    // Thermal: x the talus. Hydraulic: x rain, y evaporation, z capacity, w dissolve.
    a: vec4<f32>,
    // Hydraulic: x deposit, y the time step, z spacing, w the height range.
    b: vec4<f32>,
};

@group(0) @binding(0) var<uniform> p: Params;
// Thermal: ground, sends (moving, then excess ×4, then total), next ground.
// Hydraulic: ground, water, sediment, flux (×4), next flux (×4), next water, speed, scratch.
@group(0) @binding(1) var<storage, read_write> b1: array<f32>;
@group(0) @binding(2) var<storage, read_write> b2: array<f32>;
@group(0) @binding(3) var<storage, read_write> b3: array<f32>;
@group(0) @binding(4) var<storage, read_write> b4: array<f32>;
@group(0) @binding(5) var<storage, read_write> b5: array<f32>;
@group(0) @binding(6) var<storage, read_write> b6: array<f32>;
@group(0) @binding(7) var<storage, read_write> b7: array<f32>;
@group(0) @binding(8) var<storage, read_write> b8: array<f32>;

const GRAVITY: f32 = 9.81;

// The neighbour of cell (x, z) in direction k (left, right, up, down), or -1 off the field.
fn neighbour(x: u32, z: u32, k: u32) -> i32 {
    let w = p.size.x;
    let h = p.size.y;
    switch k {
        case 0u: {
            if x > 0u { return i32(z * w + x - 1u); }
        }
        case 1u: {
            if x + 1u < w { return i32(z * w + x + 1u); }
        }
        case 2u: {
            if z > 0u { return i32((z - 1u) * w + x); }
        }
        default: {
            if z + 1u < h { return i32((z + 1u) * w + x); }
        }
    }
    return -1;
}

fn cell(id: vec3<u32>) -> i32 {
    if id.x >= p.size.x || id.y >= p.size.y {
        return -1;
    }
    return i32(id.y * p.size.x + id.x);
}

// ----- Thermal ---------------------------------------------------------------------------------

@compute @workgroup_size(8, 8)
fn thermal_sends(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = cell(id);
    if i < 0 {
        return;
    }
    let here = b1[i];
    var excess = array<f32, 4>(0.0, 0.0, 0.0, 0.0);
    var total = 0.0;
    var steepest = 0.0;
    for (var k = 0u; k < 4u; k++) {
        let j = neighbour(id.x, id.y, k);
        if j >= 0 {
            let drop = here - b1[j];
            if drop > p.a.x {
                excess[k] = drop - p.a.x;
                total += excess[k];
                steepest = max(steepest, drop - p.a.x);
            }
        }
    }
    let base = u32(i) * 6u;
    b2[base] = select(0.0, steepest * 0.5, total > 0.0);
    for (var k = 0u; k < 4u; k++) {
        b2[base + 1u + k] = excess[k];
    }
    b2[base + 5u] = total;
}

@compute @workgroup_size(8, 8)
fn thermal_gather(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = cell(id);
    if i < 0 {
        return;
    }
    var value = b1[i] - b2[u32(i) * 6u];
    for (var k = 0u; k < 4u; k++) {
        let j = neighbour(id.x, id.y, k);
        if j >= 0 {
            let base = u32(j) * 6u;
            let excess = b2[base + 1u + (k ^ 1u)];
            if excess > 0.0 {
                value += b2[base] * excess / b2[base + 5u];
            }
        }
    }
    b3[i] = value;
}

// ----- Hydraulic -------------------------------------------------------------------------------
// b1 ground (metres), b2 water, b3 sediment, b4 flux, b5 next flux, b6 next water, b7 speed,
// b8 scratch (leaving: carried and outflow, two a cell; then the moved sediment).

// The pass's start: the heights into metres (the other buffers start at zero, as made).
@compute @workgroup_size(8, 8)
fn hydraulic_start(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = cell(id);
    if i < 0 {
        return;
    }
    b1[i] = b1[i] * p.b.w;
}

@compute @workgroup_size(8, 8)
fn hydraulic_rain(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = cell(id);
    if i < 0 {
        return;
    }
    b2[i] += p.a.x * p.b.y;
}

@compute @workgroup_size(8, 8)
fn hydraulic_flux(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = cell(id);
    if i < 0 {
        return;
    }
    let dt = p.b.y;
    let spacing = p.b.z;
    let area = spacing * spacing;
    let surface = b1[i] + b2[i];
    var out = array<f32, 4>(0.0, 0.0, 0.0, 0.0);
    var total = 0.0;
    for (var k = 0u; k < 4u; k++) {
        let j = neighbour(id.x, id.y, k);
        if j >= 0 {
            let drop = surface - (b1[j] + b2[j]);
            out[k] = max(b4[u32(i) * 4u + k] + dt * GRAVITY * drop / spacing, 0.0);
        }
        total += out[k];
    }
    total *= dt;
    var scale = 1.0;
    if total > b2[i] * area / spacing && total > 0.0 {
        scale = min(b2[i] * area / spacing / total, 1.0);
    }
    for (var k = 0u; k < 4u; k++) {
        b5[u32(i) * 4u + k] = out[k] * scale;
    }
}

@compute @workgroup_size(8, 8)
fn hydraulic_water(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = cell(id);
    if i < 0 {
        return;
    }
    // b5 holds this step's flux now (swapped by the dispatch's bindings).
    let dt = p.b.y;
    let spacing = p.b.z;
    let area = spacing * spacing;
    var incoming = 0.0;
    for (var k = 0u; k < 4u; k++) {
        let j = neighbour(id.x, id.y, k);
        if j >= 0 {
            incoming += b5[u32(j) * 4u + (k ^ 1u)];
        }
    }
    let base = u32(i) * 4u;
    let outgoing = b5[base] + b5[base + 1u] + b5[base + 2u] + b5[base + 3u];
    b6[i] = max(b2[i] + dt * (incoming - outgoing) * spacing / area, 0.0);
}

@compute @workgroup_size(8, 8)
fn hydraulic_speed(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = cell(id);
    if i < 0 {
        return;
    }
    let spacing = p.b.z;
    let base = u32(i) * 4u;
    let l = neighbour(id.x, id.y, 0u);
    let r = neighbour(id.x, id.y, 1u);
    let u = neighbour(id.x, id.y, 2u);
    let d = neighbour(id.x, id.y, 3u);
    var from_left = 0.0;
    if l >= 0 { from_left = b5[u32(l) * 4u + 1u]; }
    var from_right = 0.0;
    if r >= 0 { from_right = b5[u32(r) * 4u]; }
    var from_up = 0.0;
    if u >= 0 { from_up = b5[u32(u) * 4u + 3u]; }
    var from_down = 0.0;
    if d >= 0 { from_down = b5[u32(d) * 4u + 2u]; }
    let flow_x = (from_left - b5[base] + b5[base + 1u] - from_right) * 0.5;
    let flow_z = (from_up - b5[base + 2u] + b5[base + 3u] - from_down) * 0.5;
    let depth = max((b2[i] + b6[i]) * 0.5, 1e-4);
    b7[i] = sqrt(flow_x * flow_x + flow_z * flow_z) / (spacing * depth);
}

// Erosion and deposition: ground and sediment for the next step into b8 (two a cell), read
// back by `hydraulic_settle`.
@compute @workgroup_size(8, 8)
fn hydraulic_erode(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = cell(id);
    if i < 0 {
        return;
    }
    let w = p.size.x;
    let h = p.size.y;
    let x = id.x;
    let z = id.y;
    let spacing = p.b.z;
    let dt = p.b.y;
    let left = b1[z * w + select(x - 1u, 0u, x == 0u)];
    let right = b1[z * w + min(x + 1u, w - 1u)];
    let up = b1[select(z - 1u, 0u, z == 0u) * w + x];
    let down = b1[min(z + 1u, h - 1u) * w + x];
    let gx = (right - left) / (2.0 * spacing);
    let gz = (down - up) / (2.0 * spacing);
    let slope = sqrt(gx * gx + gz * gz) / sqrt(1.0 + gx * gx + gz * gz);
    let capacity = p.a.z * max(slope, 0.05) * b7[i];
    var ground = b1[i];
    var sediment = b3[i];
    if capacity > sediment {
        let taken = p.a.w * (capacity - sediment) * dt;
        ground -= taken;
        sediment += taken;
    } else {
        let laid = p.b.x * (sediment - capacity) * dt;
        ground += laid;
        sediment -= laid;
    }
    b8[u32(i) * 2u] = ground;
    b8[u32(i) * 2u + 1u] = sediment;
}

@compute @workgroup_size(8, 8)
fn hydraulic_settle(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = cell(id);
    if i < 0 {
        return;
    }
    b1[i] = b8[u32(i) * 2u];
    b3[i] = b8[u32(i) * 2u + 1u];
}

// What each cell's water carries away (b8: carried, outflow).
@compute @workgroup_size(8, 8)
fn hydraulic_leaving(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = cell(id);
    if i < 0 {
        return;
    }
    let dt = p.b.y;
    let spacing = p.b.z;
    let area = spacing * spacing;
    let base = u32(i) * 4u;
    let out = b5[base] + b5[base + 1u] + b5[base + 2u] + b5[base + 3u];
    var share = 0.0;
    if b6[i] > 1e-6 {
        share = clamp(out * dt / (b6[i] * area / spacing), 0.0, 1.0);
    }
    b8[u32(i) * 2u] = b3[i] * share;
    b8[u32(i) * 2u + 1u] = out;
}

// The sediment each cell keeps and gathers, into b7 (the speed is done with).
@compute @workgroup_size(8, 8)
fn hydraulic_transport(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = cell(id);
    if i < 0 {
        return;
    }
    let carried = b8[u32(i) * 2u];
    let out = b8[u32(i) * 2u + 1u];
    var kept = b3[i];
    if out > 0.0 {
        kept = b3[i] - carried;
    }
    for (var k = 0u; k < 4u; k++) {
        let j = neighbour(id.x, id.y, k);
        if j >= 0 {
            let theirs = b8[u32(j) * 2u];
            let their_out = b8[u32(j) * 2u + 1u];
            if their_out > 0.0 {
                kept += theirs * b5[u32(j) * 4u + (k ^ 1u)] / their_out;
            }
        }
    }
    b7[i] = kept;
}

// The step's end: the moved sediment and the new water, evaporating, become the state.
@compute @workgroup_size(8, 8)
fn hydraulic_finish(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = cell(id);
    if i < 0 {
        return;
    }
    b3[i] = b7[i];
    b2[i] = b6[i] * (1.0 - p.a.y);
    for (var k = 0u; k < 4u; k++) {
        b4[u32(i) * 4u + k] = b5[u32(i) * 4u + k];
    }
}

// The pass's end: what is in suspension settles, and back to normalized heights.
@compute @workgroup_size(8, 8)
fn hydraulic_done(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = cell(id);
    if i < 0 {
        return;
    }
    b1[i] = (b1[i] + b3[i]) / p.b.w;
}

// Neighbour queries (Phase 76c, ackee_fx::grid): the particles within a radius of each particle,
// through a uniform grid of cells one radius wide built on the GPU -- a count per cell, a prefix
// sum, a scatter -- and a walk of the 27 cells round each particle. What the query returns is
// each particle's neighbour count and an SPH-style density, sum of (r^2 - d^2)^3 over them.

struct Params {
    // particle count, cell count, then the grid's cells along x and y
    counts: vec4<u32>,
    // cells along z, then padding
    more: vec4<u32>,
    // the grid's origin (xyz) and the radius (w)
    origin_radius: vec4<f32>,
};

@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var<storage, read_write> positions: array<vec4<f32>>;
@group(0) @binding(2) var<storage, read_write> cell_counts: array<atomic<u32>>;
@group(0) @binding(3) var<storage, read_write> cell_start: array<u32>;
@group(0) @binding(4) var<storage, read_write> cursor: array<atomic<u32>>;
@group(0) @binding(5) var<storage, read_write> sorted: array<u32>;
// x: neighbour count, y: density's bits
@group(0) @binding(6) var<storage, read_write> results: array<vec2<u32>>;

fn cell_coords(p: vec3<f32>) -> vec3<i32> {
    let n = vec3<i32>(i32(params.counts.z), i32(params.counts.w), i32(params.more.x));
    let c = vec3<i32>(floor((p - params.origin_radius.xyz) / params.origin_radius.w));
    return clamp(c, vec3<i32>(0), n - vec3<i32>(1));
}

fn cell_index(c: vec3<i32>) -> u32 {
    return u32(c.x) + params.counts.z * (u32(c.y) + params.counts.w * u32(c.z));
}

@compute @workgroup_size(64)
fn count_cells(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = id.x;
    if i >= params.counts.x {
        return;
    }
    atomicAdd(&cell_counts[cell_index(cell_coords(positions[i].xyz))], 1u);
}

// One invocation: where each cell's particles start, and the scatter's cursors.
@compute @workgroup_size(1)
fn prefix(@builtin(global_invocation_id) id: vec3<u32>) {
    var sum = 0u;
    for (var c = 0u; c < params.counts.y; c = c + 1u) {
        cell_start[c] = sum;
        atomicStore(&cursor[c], sum);
        sum = sum + atomicLoad(&cell_counts[c]);
    }
}

@compute @workgroup_size(64)
fn scatter(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = id.x;
    if i >= params.counts.x {
        return;
    }
    let slot = atomicAdd(&cursor[cell_index(cell_coords(positions[i].xyz))], 1u);
    sorted[slot] = i;
}

@compute @workgroup_size(64)
fn query(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = id.x;
    if i >= params.counts.x {
        return;
    }
    let p = positions[i].xyz;
    let r2 = params.origin_radius.w * params.origin_radius.w;
    let n = vec3<i32>(i32(params.counts.z), i32(params.counts.w), i32(params.more.x));
    let home = cell_coords(p);
    var count = 0u;
    var density = 0.0;
    for (var dz = -1; dz <= 1; dz = dz + 1) {
        for (var dy = -1; dy <= 1; dy = dy + 1) {
            for (var dx = -1; dx <= 1; dx = dx + 1) {
                let c = home + vec3<i32>(dx, dy, dz);
                if any(c < vec3<i32>(0)) || any(c >= n) {
                    continue;
                }
                let cell = cell_index(c);
                let start = cell_start[cell];
                let end = start + atomicLoad(&cell_counts[cell]);
                for (var k = start; k < end; k = k + 1u) {
                    let j = sorted[k];
                    if j == i {
                        continue;
                    }
                    let d = positions[j].xyz - p;
                    let d2 = d.x * d.x + d.y * d.y + d.z * d.z;
                    if d2 < r2 {
                        count = count + 1u;
                        let w = r2 - d2;
                        density = density + w * w * w;
                    }
                }
            }
        }
    }
    results[i] = vec2<u32>(count, bitcast<u32>(density));
}

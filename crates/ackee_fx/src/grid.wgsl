// Smoke on a grid (Phase 76c, ackee_fx::grid): one module, one kernel per stage of a step, all
// over the grid's cells in workgroups of 64. `grid.rs` runs the same steps on the CPU in the same
// order, with the same arithmetic written the same way, and the tests hold the two together.
//
// Cells are cell-centred: velocity (xyz) per cell in `velocity_a`/`velocity_b`, density and
// temperature (xy) in `scalars_a`/`scalars_b`, pressure ping-ponged in `pressure_a`/`pressure_b`.
// A 2D grid is one cell deep; the z neighbours of a cell are then the cell itself.

struct Params {
    // x, y, z cells, then the cell count
    cells: vec4<u32>,
    // dt, cell size, buoyancy, dissipation
    step: vec4<f32>,
    // the source's centre in cells (xyz) and its radius in cells (w)
    source: vec4<f32>,
    // density and heat added a second inside the source
    rates: vec4<f32>,
};

@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var<storage, read_write> velocity_a: array<vec4<f32>>;
@group(0) @binding(2) var<storage, read_write> velocity_b: array<vec4<f32>>;
@group(0) @binding(3) var<storage, read_write> scalars_a: array<vec4<f32>>;
@group(0) @binding(4) var<storage, read_write> scalars_b: array<vec4<f32>>;
@group(0) @binding(5) var<storage, read_write> pressure_a: array<f32>;
@group(0) @binding(6) var<storage, read_write> pressure_b: array<f32>;
@group(0) @binding(7) var<storage, read_write> divergence: array<f32>;

fn cell_of(i: u32) -> vec3<i32> {
    let nx = params.cells.x;
    let ny = params.cells.y;
    return vec3<i32>(i32(i % nx), i32((i / nx) % ny), i32(i / (nx * ny)));
}

fn index_of(c: vec3<i32>) -> u32 {
    return u32(c.x) + params.cells.x * (u32(c.y) + params.cells.y * u32(c.z));
}

fn inside(c: vec3<i32>) -> bool {
    let n = vec3<i32>(params.cells.xyz);
    return c.x >= 0 && c.y >= 0 && c.z >= 0 && c.x < n.x && c.y < n.y && c.z < n.z;
}

// A neighbour's index, or the cell's own where the neighbour is outside (the pressure's walls).
fn clamped(c: vec3<i32>, own: u32) -> u32 {
    if inside(c) {
        return index_of(c);
    }
    return own;
}

// A neighbour's velocity, zero outside (the walls are solid).
fn velocity_at(c: vec3<i32>) -> vec3<f32> {
    if inside(c) {
        return velocity_b[index_of(c)].xyz;
    }
    return vec3<f32>(0.0, 0.0, 0.0);
}

// Trilinear interpolation of a field at a point in cells, clamped to the grid's centres.
fn sample_velocity(p: vec3<f32>) -> vec3<f32> {
    let n = vec3<f32>(params.cells.xyz);
    let q = clamp(p, vec3<f32>(0.0), n - vec3<f32>(1.0));
    let base = vec3<i32>(floor(q));
    let top = min(base + vec3<i32>(1), vec3<i32>(params.cells.xyz) - vec3<i32>(1));
    let f = q - floor(q);
    let c000 = velocity_a[index_of(vec3<i32>(base.x, base.y, base.z))].xyz;
    let c100 = velocity_a[index_of(vec3<i32>(top.x, base.y, base.z))].xyz;
    let c010 = velocity_a[index_of(vec3<i32>(base.x, top.y, base.z))].xyz;
    let c110 = velocity_a[index_of(vec3<i32>(top.x, top.y, base.z))].xyz;
    let c001 = velocity_a[index_of(vec3<i32>(base.x, base.y, top.z))].xyz;
    let c101 = velocity_a[index_of(vec3<i32>(top.x, base.y, top.z))].xyz;
    let c011 = velocity_a[index_of(vec3<i32>(base.x, top.y, top.z))].xyz;
    let c111 = velocity_a[index_of(vec3<i32>(top.x, top.y, top.z))].xyz;
    let x00 = c000 + (c100 - c000) * f.x;
    let x10 = c010 + (c110 - c010) * f.x;
    let x01 = c001 + (c101 - c001) * f.x;
    let x11 = c011 + (c111 - c011) * f.x;
    let y0 = x00 + (x10 - x00) * f.y;
    let y1 = x01 + (x11 - x01) * f.y;
    return y0 + (y1 - y0) * f.z;
}

fn sample_scalars(p: vec3<f32>) -> vec2<f32> {
    let n = vec3<f32>(params.cells.xyz);
    let q = clamp(p, vec3<f32>(0.0), n - vec3<f32>(1.0));
    let base = vec3<i32>(floor(q));
    let top = min(base + vec3<i32>(1), vec3<i32>(params.cells.xyz) - vec3<i32>(1));
    let f = q - floor(q);
    let c000 = scalars_a[index_of(vec3<i32>(base.x, base.y, base.z))].xy;
    let c100 = scalars_a[index_of(vec3<i32>(top.x, base.y, base.z))].xy;
    let c010 = scalars_a[index_of(vec3<i32>(base.x, top.y, base.z))].xy;
    let c110 = scalars_a[index_of(vec3<i32>(top.x, top.y, base.z))].xy;
    let c001 = scalars_a[index_of(vec3<i32>(base.x, base.y, top.z))].xy;
    let c101 = scalars_a[index_of(vec3<i32>(top.x, base.y, top.z))].xy;
    let c011 = scalars_a[index_of(vec3<i32>(base.x, top.y, top.z))].xy;
    let c111 = scalars_a[index_of(vec3<i32>(top.x, top.y, top.z))].xy;
    let x00 = c000 + (c100 - c000) * f.x;
    let x10 = c010 + (c110 - c010) * f.x;
    let x01 = c001 + (c101 - c001) * f.x;
    let x11 = c011 + (c111 - c011) * f.x;
    let y0 = x00 + (x10 - x00) * f.y;
    let y1 = x01 + (x11 - x01) * f.y;
    return y0 + (y1 - y0) * f.z;
}

// The source adds density and heat; heat lifts the smoke.
@compute @workgroup_size(64)
fn forces(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = id.x;
    if i >= params.cells.w {
        return;
    }
    let dt = params.step.x;
    let c = vec3<f32>(cell_of(i));
    let d = c - params.source.xyz;
    var s = scalars_a[i];
    if dot(d, d) <= params.source.w * params.source.w {
        s.x = s.x + params.rates.x * dt;
        s.y = s.y + params.rates.y * dt;
    }
    scalars_a[i] = s;
    var v = velocity_a[i];
    v.y = v.y + params.step.z * s.y * dt;
    velocity_a[i] = v;
}

// Semi-Lagrangian advection: each cell takes what was where its velocity came from.
@compute @workgroup_size(64)
fn advect(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = id.x;
    if i >= params.cells.w {
        return;
    }
    let dt = params.step.x;
    let h = params.step.y;
    let c = vec3<f32>(cell_of(i));
    let back = c - velocity_a[i].xyz * (dt / h);
    velocity_b[i] = vec4<f32>(sample_velocity(back), 0.0);
    let keep = 1.0 / (1.0 + dt * params.step.w);
    scalars_b[i] = vec4<f32>(sample_scalars(back) * keep, 0.0, 0.0);
}

@compute @workgroup_size(64)
fn divergence_of(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = id.x;
    if i >= params.cells.w {
        return;
    }
    let h = params.step.y;
    let c = cell_of(i);
    let dx = velocity_at(c + vec3<i32>(1, 0, 0)).x - velocity_at(c - vec3<i32>(1, 0, 0)).x;
    let dy = velocity_at(c + vec3<i32>(0, 1, 0)).y - velocity_at(c - vec3<i32>(0, 1, 0)).y;
    let dz = velocity_at(c + vec3<i32>(0, 0, 1)).z - velocity_at(c - vec3<i32>(0, 0, 1)).z;
    divergence[i] = (dx + dy + dz) / (2.0 * h);
    pressure_a[i] = 0.0;
}

// One Jacobi iteration for the pressure, from `pressure_a` into `pressure_b`.
@compute @workgroup_size(64)
fn jacobi(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = id.x;
    if i >= params.cells.w {
        return;
    }
    let h = params.step.y;
    let c = cell_of(i);
    let sum = pressure_a[clamped(c - vec3<i32>(1, 0, 0), i)]
        + pressure_a[clamped(c + vec3<i32>(1, 0, 0), i)]
        + pressure_a[clamped(c - vec3<i32>(0, 1, 0), i)]
        + pressure_a[clamped(c + vec3<i32>(0, 1, 0), i)]
        + pressure_a[clamped(c - vec3<i32>(0, 0, 1), i)]
        + pressure_a[clamped(c + vec3<i32>(0, 0, 1), i)];
    pressure_b[i] = (sum - divergence[i] * h * h) / 6.0;
}

// `pressure_b` back into `pressure_a`, so every iteration reads `a` and writes `b`.
@compute @workgroup_size(64)
fn swap_pressure(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = id.x;
    if i >= params.cells.w {
        return;
    }
    pressure_a[i] = pressure_b[i];
}

// The velocity made free of divergence, and the advected fields made current.
@compute @workgroup_size(64)
fn project(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = id.x;
    if i >= params.cells.w {
        return;
    }
    let h = params.step.y;
    let c = cell_of(i);
    let gx = pressure_a[clamped(c + vec3<i32>(1, 0, 0), i)] - pressure_a[clamped(c - vec3<i32>(1, 0, 0), i)];
    let gy = pressure_a[clamped(c + vec3<i32>(0, 1, 0), i)] - pressure_a[clamped(c - vec3<i32>(0, 1, 0), i)];
    let gz = pressure_a[clamped(c + vec3<i32>(0, 0, 1), i)] - pressure_a[clamped(c - vec3<i32>(0, 0, 1), i)];
    let v = velocity_b[i].xyz - vec3<f32>(gx, gy, gz) / (2.0 * h);
    velocity_a[i] = vec4<f32>(v, 0.0);
    scalars_a[i] = scalars_b[i];
}

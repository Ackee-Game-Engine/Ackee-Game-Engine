//! The navmesh bake's rasterization and filters on the GPU (Phase 57e), held to the CPU's to
//! the byte.
//!
//! Each walking agent's tiles are rasterized by one GPU job (cut into batches that fit the
//! device): one invocation per triangle of a tile's list clips it to the tile's columns, as
//! [`Heightfield::rasterize_triangle`] does, and writes the span each column gets into slots
//! laid out row by row, so the spans come back in exactly the order the CPU would add them.
//! The CPU then adds them to the tile's heightfield in that order -- merging is the same
//! arithmetic on integers. The merged heightfields go back to the GPU for the three filters
//! ([`filter_heightfields_gpu`]: low obstacles, ledges, low ceilings), one invocation a column
//! in integers, and the CPU finishes each tile (regions, contours, polygons, detail) as it
//! always does.
//!
//! Spans are integers, and the bake is hashed and committed, so the GPU's spans must be the
//! CPU's exactly, or the path is not used: the kernel does its float arithmetic with
//! `ackee_gpu_jobs::SOFT_F32`, which gives the CPU's bits for every operation, rather than the
//! GPU's own floats (which fuse multiplies and adds, and divide to 2.5 ulp). A triangle the
//! kernel cannot hold (a clipped polygon of more than 16 points, or a span outside the slots
//! the CPU allowed it) marks its tile, and that tile is rasterized on the CPU instead.

use ackee_gpu_jobs::{
    Binding, Equivalence, GpuJobs, KERNEL_PRELUDE, Ran, SOFT_F32, Task, ToolDevice,
};
use glam::Vec3;

use crate::bake::{AgentNav, NavData};
use crate::config::{AgentType, BakeSettings, NavInput, det_cos_degrees, input_hash};
use crate::fly::FlyGrid;
use crate::heightfield::Heightfield;
use crate::navmesh::NavMesh;
use crate::tile::{
    AgentCells, NavTile, finish_filtered_tile, rasterize_tile, tile_bounds, tile_counts,
    tile_triangles, triangle_area,
};

/// The most slots (eight bytes each) one GPU batch writes: a quarter of a gigabyte.
const MAX_BATCH_SLOTS: u64 = 32 << 20;

/// The most triangles one GPU batch rasterizes.
const MAX_BATCH_ITEMS: usize = 1 << 21;

const RASTER_WGSL: &str = r#"
struct Params { cs: u32, ch: u32, inv_cs: u32, eps: u32 }
// Per tile: its box (min, then max, as float bits) and its columns a side.
struct Job { bmin: vec3<u32>, width: i32, bmax: vec3<u32>, pad: u32 }
// Per triangle: its corners as float bits, its tile, the rows it covers, the slots it writes
// and its area.
struct Item {
    v0: vec3<u32>, job: u32,
    v1: vec3<u32>, z0: i32,
    v2: vec3<u32>, rows: u32,
    xs0: i32, xslots: u32, slot_base: u32, area: u32,
}
struct Poly { n: u32, p: array<vec3<u32>, 8> }

@group(0) @binding(1) var<uniform> params: Params;
@group(0) @binding(2) var<storage, read> jobs: array<Job>;
@group(0) @binding(3) var<storage, read> items: array<Item>;
@group(0) @binding(4) var<storage, read_write> slots: array<vec2<u32>>;
@group(0) @binding(5) var<storage, read_write> status: array<u32>;

const ZERO: u32 = 0u;

fn push(poly: ptr<function, Poly>, v: vec3<u32>) -> bool {
    if ((*poly).n >= 8u) { return false; }
    (*poly).p[(*poly).n] = v;
    (*poly).n = (*poly).n + 1u;
    return true;
}

// `heightfield::split`: the part of a convex polygon at or below `at` on `axis`, and the part
// at or above it; points on the plane go to both. Each point's distance from the plane is
// computed once, as the CPU's `at - p[axis]` is the same value for an edge's two ends.
fn split(poly: ptr<function, Poly>, axis: u32, at: u32, below: ptr<function, Poly>,
         above: ptr<function, Poly>) -> bool {
    (*below).n = 0u;
    (*above).n = 0u;
    let n = (*poly).n;
    var ok = true;
    var a = (*poly).p[n - 1u];
    var da = sf_sub(at, a[axis]);
    for (var i = 0u; i < n; i++) {
        let b = (*poly).p[i];
        let db = sf_sub(at, b[axis]);
        let a_below = sf_gt(da, ZERO);
        let a_above = sf_lt(da, ZERO);
        let b_below = sf_gt(db, ZERO);
        let b_above = sf_lt(db, ZERO);
        if ((a_below && b_above) || (a_above && b_below)) {
            let s = sf_div(da, sf_sub(da, db));
            let p = sv_add(a, sv_scale(sv_sub(b, a), s));
            ok = ok && push(below, p) && push(above, p);
        }
        // `db >= 0.0` and `db <= 0.0`, as the CPU asks (a NaN is neither).
        if (sf_ge(db, ZERO)) { ok = ok && push(below, b); }
        if (sf_le(db, ZERO)) { ok = ok && push(above, b); }
        a = b;
        da = db;
    }
    return ok;
}

// The span a cell of a row gets, written to its slot: `false` where the kernel cannot hold
// it.
fn emit(item: Item, job: Job, by: u32, cell: ptr<function, Poly>, x: i32, z: i32) -> bool {
    var smin = (*cell).p[0].y;
    var smax = (*cell).p[0].y;
    for (var k = 1u; k < (*cell).n; k++) {
        smin = sf_min_num(smin, (*cell).p[k].y);
        smax = sf_max_num(smax, (*cell).p[k].y);
    }
    smin = sf_sub(smin, job.bmin.y);
    smax = sf_sub(smax, job.bmin.y);
    if (sf_lt(smax, ZERO) || sf_gt(smin, by)) { return true; }
    smin = sf_max_num(smin, ZERO);
    smax = sf_min_num(smax, by);
    let ismin = min(sf_to_u32(sf_floor(sf_add(sf_div(smin, params.ch), params.eps))), 0xffffu);
    let ismax = clamp(sf_to_u32(sf_ceil(sf_sub(sf_div(smax, params.ch), params.eps))),
                      ismin, 0xffffu);
    let column = x - item.xs0;
    if (column < 0 || u32(column) >= item.xslots) { return false; }
    let slot = item.slot_base + u32(z - item.z0) * item.xslots + u32(column);
    slots[slot] = vec2<u32>(ismin | (ismax << 16u), 0x80000000u | item.area);
    return true;
}

// One row's cells, left to right: each cut from what is left of the row.
fn row_cells(item: Item, job: Job, by: u32, row: ptr<function, Poly>, z: i32) -> u32 {
    var rmin = (*row).p[0].x;
    var rmax = (*row).p[0].x;
    for (var k = 1u; k < (*row).n; k++) {
        rmin = sf_min_num(rmin, (*row).p[k].x);
        rmax = sf_max_num(rmax, (*row).p[k].x);
    }
    let width = job.width;
    let x0 = sf_to_i32(sf_floor(sf_mul(sf_sub(rmin, job.bmin.x), params.inv_cs)));
    let x1 = sf_to_i32(sf_floor(sf_mul(sf_sub(rmax, job.bmin.x), params.inv_cs)));
    if (x1 < 0 || x0 >= width) { return 0u; }
    let xa = clamp(x0, -1, width - 1);
    let xb = clamp(x1, 0, width - 1);
    // What is left of the row, in two polygons cut from each other in turn, so nothing is
    // copied.
    var left_a = *row;
    var left_b: Poly;
    var cell: Poly;
    var parity = 0u;
    for (var x = xa; x <= xb; x++) {
        let cx = sf_add(job.bmin.x, sf_mul(sf_from_i32(x + 1), params.cs));
        var ok: bool;
        if (parity == 0u) {
            ok = split(&left_a, 0u, cx, &cell, &left_b);
        } else {
            ok = split(&left_b, 0u, cx, &cell, &left_a);
        }
        parity = parity ^ 1u;
        if (!ok) { return 1u; }
        if (cell.n < 3u || x < 0) { continue; }
        if (!emit(item, job, by, &cell, x, z)) { return 2u; }
    }
    return 0u;
}

@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let index = slice.offset + id.x;
    if (index >= slice.count) { return; }
    let item = items[index];
    let job = jobs[item.job];
    let by = sf_sub(job.bmax.y, job.bmin.y);
    // What is left of the triangle, in two polygons cut from each other in turn.
    var rest_a: Poly;
    rest_a.n = 3u;
    rest_a.p[0] = item.v0;
    rest_a.p[1] = item.v1;
    rest_a.p[2] = item.v2;
    var rest_b: Poly;
    var row: Poly;
    var parity = 0u;
    let z1 = item.z0 + i32(item.rows) - 1;
    for (var z = item.z0; z <= z1; z++) {
        let cz = sf_add(job.bmin.z, sf_mul(sf_from_i32(z + 1), params.cs));
        var ok: bool;
        if (parity == 0u) {
            ok = split(&rest_a, 2u, cz, &row, &rest_b);
        } else {
            ok = split(&rest_b, 2u, cz, &row, &rest_a);
        }
        parity = parity ^ 1u;
        if (!ok) { status[index] = 1u; return; }
        if (row.n < 3u || z < 0) { continue; }
        let result = row_cells(item, job, by, &row, z);
        if (result != 0u) { status[index] = result; return; }
    }
}
"#;

/// The three heightfield filters (`Heightfield::filter`) over every column of a batch of
/// tiles, one invocation a column. Spans' heights do not change in the filters, only their
/// areas, and each filter reads only its own column's areas (and the neighbours' heights), so a
/// column can run all three in order on its own and give the CPU's areas. Integer arithmetic
/// only: `i32` where the CPU takes `i64`, its "no ceiling" `BIG` (2^29) rather than
/// `i64::MAX / 4`, which decides the same way while a span's heights stay under 2^16 and the
/// agent's height and step under 2^20 (the CPU checks before it sends a batch).
const FILTER_WGSL: &str = r#"
struct Tile { columns: u32, width: i32, depth: i32, height: i32, climb: i32, p0: u32, p1: u32, p2: u32 }
struct Params { tiles: u32, p0: u32, p1: u32, p2: u32 }

@group(0) @binding(1) var<uniform> params: Params;
@group(0) @binding(2) var<storage, read> tiles: array<Tile>;
// Per column of the batch, its first span; one more at the end.
@group(0) @binding(3) var<storage, read> starts: array<u32>;
// Per span, bottom to top in each column: smin | smax << 16, and its area.
@group(0) @binding(4) var<storage, read> spans: array<vec2<u32>>;
@group(0) @binding(5) var<storage, read_write> areas: array<u32>;

const BIG: i32 = 536870912;

fn smin(i: u32) -> i32 { return i32(spans[i].x & 0xffffu); }
fn smax(i: u32) -> i32 { return i32(spans[i].x >> 16u); }

@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let c = slice.offset + id.x;
    if (c >= slice.count) { return; }
    // The tile: the last whose first column is at or before this one.
    var lo = 0u;
    var hi = params.tiles;
    while (hi - lo > 1u) {
        let mid = (lo + hi) / 2u;
        if (tiles[mid].columns <= c) { lo = mid; } else { hi = mid; }
    }
    let tile = tiles[lo];
    let local = i32(c - tile.columns);
    let x = local % tile.width;
    let z = local / tile.width;
    let first = starts[c];
    let end = starts[c + 1u];
    let climb = tile.climb;
    let height = tile.height;
    // `filter_low_hanging_obstacles`: from each span's original area and the one below's.
    var prev_walkable = false;
    var prev_area = 0u;
    var prev_max = 0;
    for (var i = first; i < end; i++) {
        let original = spans[i].y;
        let top_here = smax(i);
        let walkable = original != 0u;
        var area = original;
        if (!walkable && prev_walkable && max(top_here - prev_max, 0) <= climb) {
            area = prev_area;
        }
        prev_walkable = walkable;
        prev_area = original;
        prev_max = top_here;
        // `filter_ledge_spans`: a walkable span beside a drop deeper than the step.
        if (area != 0u) {
            let bot = top_here;
            var top = BIG;
            if (i + 1u < end) { top = smin(i + 1u); }
            var min_h = BIG;
            for (var d = 0; d < 4; d++) {
                var nx = x;
                var nz = z;
                if (d == 0) { nx = x - 1; } else if (d == 1) { nz = z + 1; }
                else if (d == 2) { nx = x + 1; } else { nz = z - 1; }
                if (nx < 0 || nz < 0 || nx >= tile.width || nz >= tile.depth) {
                    min_h = min(min_h, -climb - bot - 1);
                    continue;
                }
                let nc = tile.columns + u32(nx + nz * tile.width);
                let nfirst = starts[nc];
                let nend = starts[nc + 1u];
                var ntop = BIG;
                if (nfirst < nend) { ntop = smin(nfirst); }
                let under = -climb - 1;
                if (min(top, ntop) - max(bot, under) > height) {
                    min_h = min(min_h, under - bot);
                }
                for (var k = nfirst; k < nend; k++) {
                    let nbot = smax(k);
                    var nt = BIG;
                    if (k + 1u < nend) { nt = smin(k + 1u); }
                    if (min(top, nt) - max(bot, nbot) > height) {
                        min_h = min(min_h, nbot - bot);
                    }
                }
            }
            if (min_h < -climb) { area = 0u; }
        }
        // `filter_walkable_low_height`: clearance to the next span up.
        var clear_top = 0xffffffffu;
        if (i + 1u < end) { clear_top = u32(smin(i + 1u)); }
        if (clear_top - min(clear_top, u32(top_here)) < u32(height)) { area = 0u; }
        areas[i] = area;
    }
}
"#;

/// The most columns or spans one batch of the filters takes.
const MAX_FILTER_BATCH: usize = 8 << 20;

/// The largest agent height or step in cells the filter kernel's `i32` arithmetic decides as
/// the CPU's `i64` does.
const MAX_FILTER_CELLS: u32 = 1 << 20;

/// Filters heightfields on the GPU (Phase 57e), each with its agent's `(height, climb)` in
/// cells: the walkable, ledge and low-height filters of [`Heightfield::filter`], to the same
/// areas. The heightfields' spans are flattened and their areas written back on the worker
/// pool, a tile a task; the columns go to the GPU in batches.
pub fn filter_heightfields_gpu(
    jobs_device: &mut GpuJobs,
    fields: &mut [Heightfield],
    cells: &[(u32, u32)],
) -> Result<(), String> {
    if let Some(&(height, climb)) = cells
        .iter()
        .find(|(h, c)| *h >= MAX_FILTER_CELLS || *c >= MAX_FILTER_CELLS)
    {
        return Err(format!(
            "an agent {height} cells tall stepping {climb} is past what the filter kernel holds"
        ));
    }
    let shared: &[Heightfield] = fields;
    let flat = ackee_core::tasks::par_map((0..shared.len()).collect(), |t| {
        let mut spans = Vec::new();
        let mut starts = Vec::new();
        shared[t].flatten_into(&mut spans, &mut starts);
        (spans, starts)
    });
    let mut start = 0;
    let mut areas_out: Vec<Vec<u32>> = Vec::with_capacity(fields.len());
    while start < fields.len() {
        let (mut columns, mut spans) = (0usize, 0usize);
        let mut end = start;
        while end < fields.len() {
            let (s, c) = &flat[end];
            if end > start
                && (columns + c.len() > MAX_FILTER_BATCH || spans + s.len() > MAX_FILTER_BATCH)
            {
                break;
            }
            columns += c.len();
            spans += s.len();
            end += 1;
        }
        let mut tile_table = Vec::with_capacity(end - start);
        let mut all_starts = Vec::with_capacity(columns + 1);
        let mut all_spans = Vec::with_capacity(spans);
        for t in start..end {
            let (s, c) = &flat[t];
            let (height, climb) = cells[t];
            tile_table.push([
                all_starts.len() as u32,
                fields[t].width as u32,
                fields[t].depth as u32,
                height,
                climb,
                0,
                0,
                0,
            ]);
            let base = all_spans.len() as u32;
            all_starts.extend(c.iter().map(|&k| k + base));
            all_spans.extend_from_slice(s);
        }
        all_starts.push(all_spans.len() as u32);
        let params: [u32; 4] = [tile_table.len() as u32, 0, 0, 0];
        let column_count = columns as u32;
        let out = jobs_device.run_kernel(
            "navmesh filters",
            &format!("{KERNEL_PRELUDE}{FILTER_WGSL}"),
            column_count,
            &[
                Binding::Uniform(bytemuck::cast_slice(&params)),
                Binding::Read(bytemuck::cast_slice(&tile_table)),
                Binding::Read(bytemuck::cast_slice(&all_starts)),
                Binding::Read(bytemuck::cast_slice(&all_spans)),
                Binding::Output(spans.max(1) as u64 * 4),
            ],
        )?;
        let areas: &[u32] = bytemuck::cast_slice(&out[0]);
        let mut at = 0;
        for (s, _) in &flat[start..end] {
            areas_out.push(areas[at..at + s.len()].to_vec());
            at += s.len();
        }
        start = end;
    }
    let mut work: Vec<(&mut Heightfield, Vec<u32>)> = fields.iter_mut().zip(areas_out).collect();
    ackee_core::tasks::par_chunks_mut(&mut work, 1, |_, chunk| {
        for (hf, areas) in chunk {
            hf.set_areas(areas);
        }
    });
    Ok(())
}

/// One triangle of one tile, as the kernel reads it.
#[repr(C)]
#[derive(Debug, Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Item {
    v0: [u32; 3],
    job: u32,
    v1: [u32; 3],
    z0: i32,
    v2: [u32; 3],
    rows: u32,
    xs0: i32,
    xslots: u32,
    slot_base: u32,
    area: u32,
}

/// One tile of one agent, as the kernel reads it.
#[repr(C)]
#[derive(Debug, Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Job {
    bmin: [u32; 3],
    width: i32,
    bmax: [u32; 3],
    pad: u32,
}

fn bits(v: Vec3) -> [u32; 3] {
    [v.x.to_bits(), v.y.to_bits(), v.z.to_bits()]
}

/// A tile to rasterize: which agent's and where.
#[derive(Debug, Clone, Copy)]
pub struct TileJob {
    pub agent: usize,
    pub tx: i32,
    pub tz: i32,
}

/// What the GPU made of one triangle: where its slots are (from its tile's first), and which
/// rows and columns they cover.
#[derive(Debug, Clone, Copy)]
struct Placed {
    z0: i32,
    rows: u32,
    xs0: i32,
    xslots: u32,
    slot: u64,
}

/// One tile's triangles as the kernel reads them (their slots counted from the tile's first),
/// and how many slots it needs: the CPU's own checks and bounds, worked out on the pool.
struct Prepared {
    items: Vec<Item>,
    placed: Vec<Placed>,
    slots: u64,
}

fn prepare(
    input: &NavInput,
    list: &[u32],
    agent: &AgentType,
    settings: &BakeSettings,
    tile: TileJob,
) -> Prepared {
    let (bmin, bmax, width) = tile_bounds(agent, settings, tile.tx, tile.tz);
    let inv_cs = 1.0 / settings.cell_size;
    let walkable_cos = det_cos_degrees(agent.max_slope);
    let mut prepared = Prepared {
        items: Vec::new(),
        placed: Vec::new(),
        slots: 0,
    };
    for &t in list {
        let tri = input.triangles[t as usize];
        let v = [
            input.vertices[tri[0] as usize],
            input.vertices[tri[1] as usize],
            input.vertices[tri[2] as usize],
        ];
        // What `rasterize_triangle` checks first, the same arithmetic on the CPU.
        let tmin = v[0].min(v[1]).min(v[2]);
        let tmax = v[0].max(v[1]).max(v[2]);
        if tmax.x < bmin.x
            || tmin.x > bmax.x
            || tmax.z < bmin.z
            || tmin.z > bmax.z
            || tmax.y < bmin.y
            || tmin.y > bmax.y
        {
            continue;
        }
        let z0 = (((tmin.z - bmin.z) * inv_cs).floor() as i32).clamp(-1, width - 1);
        let z1 = (((tmax.z - bmin.z) * inv_cs).floor() as i32).clamp(0, width - 1);
        let rows = (z1 - z0 + 1).max(0) as u32;
        // A column either side of the triangle's own: a clipped point can round past its
        // corner by an ulp. A span outside these marks the tile for the CPU.
        let xa = (((tmin.x - bmin.x) * inv_cs).floor() as i32 - 1).clamp(0, width - 1);
        let xb = (((tmax.x - bmin.x) * inv_cs).floor() as i32 + 1).clamp(0, width - 1);
        let xslots = (xb - xa + 1).max(1) as u32;
        prepared.items.push(Item {
            v0: bits(v[0]),
            job: 0,
            v1: bits(v[1]),
            z0,
            v2: bits(v[2]),
            rows,
            xs0: xa,
            xslots,
            slot_base: 0,
            area: u32::from(triangle_area(input, t, walkable_cos)),
        });
        prepared.placed.push(Placed {
            z0,
            rows,
            xs0: xa,
            xslots,
            slot: prepared.slots,
        });
        prepared.slots += u64::from(rows) * u64::from(xslots);
    }
    prepared
}

/// Rasterizes tiles on the GPU: for each tile in `tiles`, its heightfield with every span its
/// triangles (`lists[tile]`) make merged in, the same spans the CPU's [`rasterize_tile`]
/// gives. A tile the kernel could not hold is rasterized on the CPU. The tiles' triangles are
/// prepared and their spans merged on the worker pool, a tile a task.
pub fn rasterize_tiles_gpu(
    jobs_device: &mut GpuJobs,
    input: &NavInput,
    lists: &[Vec<u32>],
    agents: &[AgentType],
    settings: &BakeSettings,
    tiles: &[TileJob],
) -> Result<Vec<Heightfield>, String> {
    jobs_device.require_dxc("the navmesh's rasterization")?;
    let (tw, _) = tile_counts(settings);
    let cs = settings.cell_size;
    let params: [u32; 4] = [
        cs.to_bits(),
        settings.cell_height.to_bits(),
        (1.0 / cs).to_bits(),
        1e-3f32.to_bits(),
    ];
    let list = |tile: &TileJob| &lists[(tile.tx + tile.tz * tw) as usize];
    let prepared = ackee_core::tasks::par_map(tiles.to_vec(), |tile| {
        prepare(input, list(&tile), &agents[tile.agent], settings, tile)
    });
    let mut out: Vec<Option<Heightfield>> = Vec::with_capacity(tiles.len());
    let mut start = 0;
    while start < tiles.len() {
        // The tiles in batches whose slots and triangles fit.
        let mut end = start;
        let (mut slots, mut count) = (0u64, 0usize);
        while end < tiles.len() {
            let p = &prepared[end];
            if end > start
                && (slots + p.slots > MAX_BATCH_SLOTS || count + p.items.len() > MAX_BATCH_ITEMS)
            {
                break;
            }
            slots += p.slots;
            count += p.items.len();
            end += 1;
        }
        if slots > u64::from(u32::MAX) {
            return Err("a tile's spans do not fit a GPU batch".to_owned());
        }
        let mut job_table = Vec::with_capacity(end - start);
        let mut items = Vec::with_capacity(count);
        let mut bases = Vec::with_capacity(end - start);
        let mut base = 0u64;
        for (j, p) in prepared[start..end].iter().enumerate() {
            let tile = tiles[start + j];
            let (bmin, bmax, width) = tile_bounds(&agents[tile.agent], settings, tile.tx, tile.tz);
            job_table.push(Job {
                bmin: bits(bmin),
                width,
                bmax: bits(bmax),
                pad: 0,
            });
            items.extend(p.items.iter().map(|item| Item {
                job: j as u32,
                slot_base: 0,
                ..*item
            }));
            // Each item's slots from the batch's first.
            let first = items.len() - p.items.len();
            for (item, placed) in items[first..].iter_mut().zip(&p.placed) {
                item.slot_base = (base + placed.slot) as u32;
            }
            bases.push(base);
            base += p.slots;
        }
        let item_count = items.len() as u32;
        let results = jobs_device.run_kernel(
            "navmesh rasterization",
            &format!("{KERNEL_PRELUDE}{SOFT_F32}{RASTER_WGSL}"),
            item_count,
            &[
                Binding::Uniform(bytemuck::cast_slice(&params)),
                Binding::Read(bytemuck::cast_slice(&job_table)),
                Binding::Read(bytemuck::cast_slice(&items)),
                Binding::Output(slots.max(1) * 8),
                Binding::Output(u64::from(item_count).max(1) * 4),
            ],
        )?;
        let written: &[[u32; 2]] = bytemuck::cast_slice(&results[0]);
        let status: &[u32] = bytemuck::cast_slice(&results[1]);
        let mut first_item = Vec::with_capacity(end - start);
        let mut at = 0;
        for p in &prepared[start..end] {
            first_item.push(at);
            at += p.items.len();
        }
        let batch: Vec<usize> = (start..end).collect();
        let fields = ackee_core::tasks::par_map(batch, |t| {
            let j = t - start;
            let tile = tiles[t];
            let agent = &agents[tile.agent];
            let p = &prepared[t];
            let failed = status[first_item[j]..first_item[j] + p.items.len()]
                .iter()
                .any(|&s| s != 0);
            if failed {
                ackee_core::log::warn!(
                    tx = tile.tx,
                    tz = tile.tz,
                    "a navmesh tile's triangle did not fit the GPU's kernel; rasterizing it on \
                     the CPU"
                );
                return rasterize_tile(input, list(&tile), agent, settings, tile.tx, tile.tz);
            }
            let merge = AgentCells::of(agent, settings).climb.max(0) as u32;
            let (bmin, bmax, width) = tile_bounds(agent, settings, tile.tx, tile.tz);
            let mut hf = Heightfield::new(width, width, bmin, bmax, cs, settings.cell_height);
            for placed in &p.placed {
                let first = bases[j] + placed.slot;
                for r in 0..placed.rows {
                    let z = placed.z0 + r as i32;
                    let row = first + u64::from(r) * u64::from(placed.xslots);
                    for c in 0..placed.xslots {
                        let [spans, area] = written[(row + u64::from(c)) as usize];
                        if area & 0x8000_0000 != 0 {
                            hf.add_span(
                                placed.xs0 + c as i32,
                                z,
                                spans & 0xffff,
                                spans >> 16,
                                (area & 0xff) as u8,
                                merge,
                            );
                        }
                    }
                }
            }
            hf
        });
        out.extend(fields.into_iter().map(Some));
        start = end;
    }
    Ok(out
        .into_iter()
        .map(|hf| hf.expect("every tile rasterized"))
        .collect())
}

/// [`crate::bake()`] with the walking agents' tiles rasterized and filtered on a GPU the caller
/// holds: the same [`NavData`] to the byte. Everything after the filters -- the compact
/// heightfield, regions, contours, polygons and detail, and a flyer's grid -- is the CPU's, on
/// the worker pool.
pub fn bake_gpu(
    jobs: &mut GpuJobs,
    input: &NavInput,
    settings: &BakeSettings,
    agents: &[AgentType],
) -> Result<NavData, String> {
    let margin = agents
        .iter()
        .filter(|a| !a.fly)
        .map(|a| AgentCells::of(a, settings).border)
        .max()
        .unwrap_or(0);
    let lists = tile_triangles(input, settings, margin);
    let (tw, td) = tile_counts(settings);
    let mut tiles = Vec::new();
    for (a, agent) in agents.iter().enumerate() {
        if !agent.fly {
            for t in 0..tw * td {
                tiles.push(TileJob {
                    agent: a,
                    tx: t % tw,
                    tz: t / tw,
                });
            }
        }
    }
    let mut heightfields = {
        let _scope = ackee_core::profile::scope("nav rasterize (GPU)");
        rasterize_tiles_gpu(jobs, input, &lists, agents, settings, &tiles)?
    };
    {
        let _scope = ackee_core::profile::scope("nav filters (GPU)");
        let cells: Vec<(u32, u32)> = tiles
            .iter()
            .map(|tile| {
                let cells = AgentCells::of(&agents[tile.agent], settings);
                (cells.height as u32, cells.climb as u32)
            })
            .collect();
        filter_heightfields_gpu(jobs, &mut heightfields, &cells)?;
    }
    enum Out {
        Tile(NavTile),
        Fly(FlyGrid),
    }
    let mut work: Vec<(usize, Option<(TileJob, Heightfield)>)> = Vec::new();
    let mut fields = tiles.into_iter().zip(heightfields);
    for (a, agent) in agents.iter().enumerate() {
        if agent.fly {
            work.push((a, None));
        } else {
            for _ in 0..tw * td {
                work.push((a, fields.next()));
            }
        }
    }
    let results = ackee_core::tasks::par_map(work, |(a, tile)| match tile {
        None => Out::Fly(FlyGrid::build(input, settings, &agents[a])),
        Some((tile, hf)) => Out::Tile(finish_filtered_tile(
            hf,
            input,
            &lists[(tile.tx + tile.tz * tw) as usize],
            &agents[a],
            settings,
            tile.tx,
            tile.tz,
        )),
    });
    let mut results = results.into_iter();
    let mut navs = Vec::with_capacity(agents.len());
    for (a, agent) in agents.iter().enumerate() {
        if agent.fly {
            match results.next() {
                Some(Out::Fly(grid)) => navs.push(AgentNav::Fly(grid)),
                _ => unreachable!("a flyer's job is its grid"),
            }
        } else {
            let tiles: Vec<NavTile> = (0..tw * td)
                .map(|_| match results.next() {
                    Some(Out::Tile(tile)) => tile,
                    _ => unreachable!("a walker's jobs are its tiles"),
                })
                .collect();
            let mut mesh = NavMesh::new(agent.clone(), a as u32, settings.clone(), tiles);
            mesh.connect(&input.links);
            navs.push(AgentNav::Walk(mesh));
        }
    }
    Ok(NavData {
        input_hash: input_hash(input, settings, agents),
        settings: settings.clone(),
        agents: agents.to_vec(),
        navs,
    })
}

/// [`crate::bake()`] on the device asked for (Phase 57e). The GPU's rasterization gives the
/// CPU's spans to the byte ([`Equivalence::Identical`]); `verify` bakes on both and fails on
/// any byte of difference.
///
/// `auto` keeps the CPU all the same: measured on an RTX 4070 against a Ryzen 5 7600's worker
/// pool, the exact arithmetic makes the GPU's rasterization no faster than the pool's (and
/// its kernel takes the driver seconds to build the first time in a process), the filters are
/// a few list walks a column that the pool finishes before their spans reach the GPU, and the
/// rest of the bake is the CPU's either way. `--gpu` takes it.
pub fn bake_on(
    input: &NavInput,
    settings: &BakeSettings,
    agents: &[AgentType],
    device: ToolDevice,
    verify: bool,
) -> Result<(NavData, Ran), String> {
    if device == ToolDevice::Auto && !verify {
        return Ok((
            crate::bake(input, settings, agents),
            Ran::Cpu { reason: None },
        ));
    }
    let compare = |a: &NavData, b: &NavData| {
        ackee_gpu_jobs::identical(&crate::format::write(a), &crate::format::write(b))
    };
    let task = Task {
        name: "navigation",
        equivalence: Equivalence::Identical,
        compare: &compare,
    };
    ackee_gpu_jobs::run(
        device,
        verify,
        &task,
        |jobs| bake_gpu(jobs, input, settings, agents),
        || crate::bake(input, settings, agents),
    )
}

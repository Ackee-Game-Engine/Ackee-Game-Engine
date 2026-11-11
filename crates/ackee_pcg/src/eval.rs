//! Evaluating a point graph, cell by cell.
//!
//! The world is cut into square cells of the graph's `cell` metres, on a grid anchored at the
//! world's origin. A cell is evaluated on its own: its sources make only the points they own
//! there (a sampler's points inside it; a spline's, volume's or mesh's points whose place falls
//! in it), from seeds made of the cell's coordinates, the run's seed and each node's id. So a
//! cell depends only on the graph, the seed and the world inside it, and editing one area never
//! moves anything in another (`editing_one_cell_leaves_its_neighbours_byte_identical`).
//!
//! The CPU evaluates cells in parallel, each on its own. The GPU path ([`crate::gpu`])
//! evaluates a batch of cells together, every point-wise node (grid, noise, thin, transform)
//! one dispatch over all their points, and gives the same bytes.

use rayon::prelude::*;

use crate::graph::{Op, PointGraph};
use crate::points::{CellOutput, Instance, Point, Points};
use crate::random::{self, cell_seed, combine, draw, key, salt};
use crate::sources::{Ground, Library, MAX_DEPTH};

/// A box in world metres: `[min, max]`.
pub type Aabb = [[f32; 3]; 2];

/// One run of a graph: what it reads and where.
pub struct Run<'a> {
    pub graph: &'a PointGraph,
    pub seed: u32,
    pub ground: &'a dyn Ground,
    pub library: &'a Library,
    /// Only within this box (a volume): sources keep the points over it, spawns the points
    /// inside it.
    pub bounds: Option<Aabb>,
}

impl std::fmt::Debug for Run<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Run")
            .field("seed", &self.seed)
            .field("bounds", &self.bounds)
            .finish_non_exhaustive()
    }
}

/// The cells covering an area `[min x, min z, max x, max z]` of `cell` metres, row by row.
pub fn cells_in(cell: f32, area: [f32; 4]) -> Vec<(i32, i32)> {
    let c = |v: f32| (v / cell).floor() as i32;
    let (x0, z0) = (c(area[0]), c(area[1]));
    let (x1, z1) = (c(area[2] - 1e-3).max(x0), c(area[3] - 1e-3).max(z0));
    (z0..=z1)
        .flat_map(|z| (x0..=x1).map(move |x| (x, z)))
        .collect()
}

/// Where the point-wise nodes run.
pub(crate) enum Backend<'j> {
    Cpu,
    Gpu(&'j mut ackee_gpu_jobs::GpuJobs),
}

impl Run<'_> {
    /// The cells the run's bounds cover (none without bounds).
    pub fn cells(&self) -> Vec<(i32, i32)> {
        match self.bounds {
            Some([min, max]) => cells_in(self.graph.cell, [min[0], min[2], max[0], max[2]]),
            None => Vec::new(),
        }
    }

    /// One cell, on the CPU: the reference.
    pub fn cell(&self, cell: (i32, i32)) -> Result<CellOutput, String> {
        let (_, mut spawned) = self.eval(
            self.graph,
            self.seed,
            &[cell],
            vec![Points::default()],
            &mut Backend::Cpu,
            0,
        )?;
        Ok(CellOutput {
            cell,
            instances: spawned.pop().unwrap_or_default(),
        })
    }

    /// Cells on the CPU, in parallel (on the caller's thread pool), in the order given.
    pub fn cells_cpu(&self, cells: &[(i32, i32)]) -> Result<Vec<CellOutput>, String> {
        cells.par_iter().map(|&cell| self.cell(cell)).collect()
    }

    /// Cells on a GPU, the point-wise nodes in one dispatch each over every cell's points.
    /// The same bytes as [`Self::cells_cpu`].
    pub fn cells_gpu(
        &self,
        jobs: &mut ackee_gpu_jobs::GpuJobs,
        cells: &[(i32, i32)],
    ) -> Result<Vec<CellOutput>, String> {
        jobs.require_dxc("a point graph's GPU nodes")?;
        let inputs = vec![Points::default(); cells.len()];
        let (_, spawned) = self.eval(
            self.graph,
            self.seed,
            cells,
            inputs,
            &mut Backend::Gpu(jobs),
            0,
        )?;
        Ok(cells
            .iter()
            .zip(spawned)
            .map(|(&cell, instances)| CellOutput { cell, instances })
            .collect())
    }

    /// Cells on the device asked for, and with `verify` on both, the GPU's held to the CPU's
    /// byte for byte.
    ///
    /// `auto` keeps the CPU. The GPU path gives the CPU's bytes, which would let `auto` take it,
    /// but it is slower: its kernels do their floats in exact soft arithmetic and the points go
    /// up and come back for each point-wise node, while the CPU evaluates the cells in parallel
    /// (measured in `tests/gpu.rs`: a million grid points through noise, thinning and a
    /// transform, CPU about 32–65 ms, GPU about 160–450 ms on an RTX 4070 shared with other
    /// builds). `--gpu` asks for it.
    pub fn cells_on(
        &self,
        device: ackee_gpu_jobs::ToolDevice,
        verify: bool,
        cells: &[(i32, i32)],
    ) -> Result<(Vec<CellOutput>, ackee_gpu_jobs::Ran), String> {
        let device = match device {
            ackee_gpu_jobs::ToolDevice::Auto => ackee_gpu_jobs::ToolDevice::Cpu,
            other => other,
        };
        let task = task();
        ackee_gpu_jobs::run(
            device,
            verify,
            &task,
            |jobs| self.cells_gpu(jobs, cells).map(Ok),
            || self.cells_cpu(cells),
        )
        .and_then(|(result, ran)| result.map(|cells| (cells, ran)))
    }

    /// [`Self::cells_on`] on a device the caller holds (the tests').
    pub fn cells_on_jobs(
        &self,
        jobs: &mut ackee_gpu_jobs::GpuJobs,
        verify: bool,
        cells: &[(i32, i32)],
    ) -> Result<(Vec<CellOutput>, ackee_gpu_jobs::Ran), String> {
        let task = task();
        ackee_gpu_jobs::run_on(
            jobs,
            verify,
            &task,
            |jobs| self.cells_gpu(jobs, cells).map(Ok),
            || self.cells_cpu(cells),
        )
        .and_then(|(result, ran)| result.map(|cells| (cells, ran)))
    }

    fn eval(
        &self,
        graph: &PointGraph,
        seed: u32,
        cells: &[(i32, i32)],
        input: Vec<Points>,
        backend: &mut Backend<'_>,
        depth: usize,
    ) -> Result<(Vec<Points>, Vec<Vec<Instance>>), String> {
        if depth > MAX_DEPTH {
            return Err(format!(
                "subgraphs nest more than {MAX_DEPTH} deep (does one run itself?)"
            ));
        }
        let order = graph.order()?;
        let index = |id: &str| graph.nodes.iter().position(|n| n.id == id);
        let mut values: Vec<Option<Vec<Points>>> = vec![None; graph.nodes.len()];
        // How many more times each node's points are read: the last read takes them rather
        // than copying them.
        let mut uses = vec![0usize; graph.nodes.len()];
        for node in &graph.nodes {
            for id in &node.inputs {
                if let Some(j) = index(id) {
                    uses[j] += 1;
                }
            }
        }
        if let Some(j) = graph.output.as_deref().and_then(index) {
            uses[j] += 1;
        }
        let mut spawned: Vec<Vec<Instance>> = vec![Vec::new(); cells.len()];
        for &i in &order {
            let node = &graph.nodes[i];
            let s = salt(&node.id);
            let mut ins: Vec<Vec<Points>> = node
                .inputs
                .iter()
                .map(|id| {
                    let Some(j) = index(id) else {
                        return vec![Points::default(); cells.len()];
                    };
                    uses[j] -= 1;
                    match uses[j] {
                        0 => values[j].take(),
                        _ => values[j].clone(),
                    }
                    .unwrap_or_else(|| vec![Points::default(); cells.len()])
                })
                .collect();
            let mut read = |k: usize| -> Vec<Points> {
                ins.get_mut(k)
                    .map(std::mem::take)
                    .unwrap_or_else(|| vec![Points::default(); cells.len()])
            };
            let out: Vec<Points> = match &node.op {
                Op::Input => input.clone(),
                Op::Grid { spacing, jitter } => {
                    self.grid(cells, seed, s, *spacing, *jitter, graph.cell, backend)?
                }
                Op::Noise {
                    attribute,
                    scale,
                    octaves,
                } => {
                    let mut sets = read(0);
                    let noise_seed = combine(seed, s);
                    let xz: Vec<[f32; 2]> = sets
                        .iter()
                        .flat_map(|set| set.points.iter().map(|p| [p.position[0], p.position[2]]))
                        .collect();
                    let values = match backend {
                        Backend::Gpu(jobs) if !xz.is_empty() => {
                            crate::gpu::noise(jobs, &xz, *scale, *octaves, noise_seed)?
                        }
                        _ => xz
                            .iter()
                            .map(|p| random::fbm01(p[0], p[1], *scale, *octaves, noise_seed))
                            .collect(),
                    };
                    let mut at = 0;
                    for set in &mut sets {
                        let n = set.len();
                        set.set_all(attribute, values[at..at + n].iter().copied());
                        at += n;
                    }
                    sets
                }
                Op::Thin => {
                    let mut sets = read(0);
                    let keys: Vec<(u64, f32)> = sets
                        .iter()
                        .flat_map(|set| set.points.iter().map(|p| (p.key, p.density)))
                        .collect();
                    let keep = match backend {
                        Backend::Gpu(jobs) if !keys.is_empty() => {
                            crate::gpu::thin(jobs, &keys, seed, s)?
                        }
                        _ => keys
                            .iter()
                            .map(|&(k, density)| draw(k, seed, s, 0) < density)
                            .collect(),
                    };
                    let mut at = 0;
                    for set in &mut sets {
                        let flags = &keep[at..at + set.len()];
                        at += set.len();
                        set.retain(flags);
                    }
                    sets
                }
                Op::Transform {
                    yaw,
                    scale,
                    tilt,
                    offset,
                    jitter,
                } => {
                    let params = TransformParams {
                        seed,
                        salt: s,
                        yaw: (yaw.0.to_radians(), yaw.1.to_radians()),
                        scale: *scale,
                        tilt: tilt.to_radians(),
                        offset: *offset,
                        jitter: *jitter,
                    };
                    let mut sets = read(0);
                    let all: Vec<Point> = sets.iter().flat_map(|set| set.points.clone()).collect();
                    let moved = match backend {
                        Backend::Gpu(jobs) if !all.is_empty() => {
                            crate::gpu::transform(jobs, &all, &params)?
                        }
                        _ => all.iter().map(|p| params.apply(*p)).collect(),
                    };
                    let mut at = 0;
                    for set in &mut sets {
                        let n = set.len();
                        set.points.copy_from_slice(&moved[at..at + n]);
                        at += n;
                    }
                    sets
                }
                Op::Subgraph { graph: name } => {
                    let sub = self.subgraph(name)?;
                    let (points, more) =
                        self.eval(sub, combine(seed, s), cells, read(0), backend, depth + 1)?;
                    for (all, added) in spawned.iter_mut().zip(more) {
                        all.extend(added);
                    }
                    points
                }
                Op::Loop { graph: name, times } => {
                    let sub = self.subgraph(name)?;
                    let mut points = read(0);
                    for iteration in 0..*times {
                        let (next, more) = self.eval(
                            sub,
                            combine(combine(seed, s), iteration),
                            cells,
                            points,
                            backend,
                            depth + 1,
                        )?;
                        for (all, added) in spawned.iter_mut().zip(more) {
                            all.extend(added);
                        }
                        points = next;
                        // Each iteration's points are new points: keys of their own, so the
                        // iterations' spawns never share one.
                        for set in &mut points {
                            for k in 0..set.len() {
                                set.set("iteration", k, iteration as f32);
                                let p = &mut set.points[k];
                                p.key = random::derive(p.key, s, iteration);
                            }
                        }
                    }
                    points
                }
                op => {
                    // Each cell on its own, in parallel (a batch of many cells on the GPU path).
                    let per_cell: Vec<Vec<Points>> = (0..cells.len())
                        .map(|c| {
                            (0..node.inputs.len())
                                .map(|k| {
                                    ins.get_mut(k)
                                        .map_or_else(Points::default, |b| std::mem::take(&mut b[c]))
                                })
                                .collect()
                        })
                        .collect();
                    let made: Vec<(Points, Vec<Instance>)> = cells
                        .par_iter()
                        .zip(per_cell)
                        .map(|(&cell, inputs)| {
                            let mut placed = Vec::new();
                            self.cell_op(op, cell, seed, s, graph.cell, inputs, &mut placed)
                                .map(|points| (points, placed))
                        })
                        .collect::<Result<_, String>>()?;
                    let mut out = Vec::with_capacity(cells.len());
                    for (all, (points, placed)) in spawned.iter_mut().zip(made) {
                        all.extend(placed);
                        out.push(points);
                    }
                    out
                }
            };
            values[i] = Some(out);
        }
        let output = graph
            .output
            .as_deref()
            .and_then(index)
            .and_then(|i| values[i].take())
            .unwrap_or_else(|| vec![Points::default(); cells.len()]);
        Ok((output, spawned))
    }

    fn subgraph(&self, name: &str) -> Result<&PointGraph, String> {
        self.library
            .graphs
            .get(name)
            .ok_or_else(|| format!("the subgraph `{name}` was not read"))
    }

    /// Whether a point's place is over the run's bounds (across the ground).
    fn over_bounds(&self, x: f32, z: f32) -> bool {
        self.bounds
            .is_none_or(|[min, max]| x >= min[0] && x <= max[0] && z >= min[2] && z <= max[2])
    }

    fn inside_bounds(&self, p: [f32; 3]) -> bool {
        self.bounds
            .is_none_or(|[min, max]| (0..3).all(|a| p[a] >= min[a] && p[a] <= max[a]))
    }

    /// A point made on the ground at `(x, z)`, or `None` off it or off the bounds.
    fn on_ground(&self, x: f32, z: f32, key: u64) -> Option<Point> {
        if !self.over_bounds(x, z) {
            return None;
        }
        let y = self.ground.height(x, z)?;
        let mut point = Point::at([x, y, z], key);
        point.slope = self.ground.slope(x, z);
        Some(point)
    }

    #[allow(clippy::too_many_arguments)]
    fn grid(
        &self,
        cells: &[(i32, i32)],
        seed: u32,
        s: u32,
        spacing: f32,
        jitter: f32,
        size: f32,
        backend: &mut Backend<'_>,
    ) -> Result<Vec<Points>, String> {
        let n = grid_rows(size, spacing);
        let seeds: Vec<u32> = cells.iter().map(|&c| cell_seed(seed, c)).collect();
        let candidates: Vec<(f32, f32, u64)> = match backend {
            Backend::Gpu(jobs) if !cells.is_empty() => {
                crate::gpu::grid(jobs, cells, &seeds, size, n, jitter, seed, s)?
            }
            _ => cells
                .iter()
                .zip(&seeds)
                .flat_map(|(&cell, &cs)| {
                    (0..n * n)
                        .map(move |local| grid_point(cell, cs, local, n, size, jitter, seed, s))
                })
                .collect(),
        };
        let per = (n * n) as usize;
        Ok(candidates
            .par_chunks(per)
            .map(|chunk| {
                Points::new(
                    chunk
                        .iter()
                        .filter_map(|&(x, z, k)| self.on_ground(x, z, k))
                        .collect(),
                )
            })
            .collect())
    }

    /// A node that works on one cell's points on its own, on the CPU.
    #[allow(clippy::too_many_arguments)]
    fn cell_op(
        &self,
        op: &Op,
        cell: (i32, i32),
        seed: u32,
        s: u32,
        size: f32,
        mut inputs: Vec<Points>,
        spawned: &mut Vec<Instance>,
    ) -> Result<Points, String> {
        let (cx, cz) = (cell.0 as f32 * size, cell.1 as f32 * size);
        let in_cell = |x: f32, z: f32| x >= cx && x < cx + size && z >= cz && z < cz + size;
        let cs = cell_seed(seed, cell);
        let first = |inputs: &mut Vec<Points>| {
            if inputs.is_empty() {
                Points::default()
            } else {
                inputs.swap_remove(0)
            }
        };
        Ok(match op {
            Op::Surface { radius } => {
                let inset = radius * 0.5;
                if size <= 2.0 * inset {
                    return Ok(Points::default());
                }
                let mut stream = random::Stream::new(combine(cs, s));
                let found = bridson(
                    &mut stream,
                    (cx + inset, cz + inset),
                    size - 2.0 * inset,
                    *radius,
                );
                Points::new(
                    found
                        .into_iter()
                        .enumerate()
                        .filter_map(|(i, (x, z))| self.on_ground(x, z, key(s, cs, i as u32)))
                        .collect(),
                )
            }
            Op::Spline {
                spline,
                spacing,
                offset,
                jitter,
            } => {
                let path = self
                    .library
                    .splines
                    .get(spline)
                    .ok_or_else(|| format!("the spline `{spline}` was not read"))?;
                let sides: &[f32] = if *offset > 0.0 { &[-1.0, 1.0] } else { &[0.0] };
                let mut out = Points::default();
                for (piece, line) in path.pieces().into_iter().enumerate() {
                    if line.len() < 2 {
                        continue;
                    }
                    let curve = ackee_terragen::spline_mesh::CurvePath::new(line);
                    let length = curve.length();
                    let piece_seed = combine(seed, piece as u32);
                    let mut k = 0u32;
                    loop {
                        let along = (k as f32 + 0.5) * spacing;
                        if along > length {
                            break;
                        }
                        let frame = curve.frame(along);
                        for (side, &sign) in sides.iter().enumerate() {
                            let id = key(s, piece_seed, k * 2 + side as u32);
                            let angle = draw(id, seed, s, 0) * std::f32::consts::TAU;
                            let reach = draw(id, seed, s, 1) * jitter;
                            let x = frame.position[0]
                                + frame.right[0] * offset * sign
                                + libm::cosf(angle) * reach;
                            let z = frame.position[2]
                                + frame.right[2] * offset * sign
                                + libm::sinf(angle) * reach;
                            if !in_cell(x, z) || !self.over_bounds(x, z) {
                                continue;
                            }
                            let y = self.ground.height(x, z).unwrap_or(frame.position[1]);
                            let mut point = Point::at([x, y, z], id);
                            point.slope = self.ground.slope(x, z);
                            point.yaw = libm::atan2f(-frame.tangent[2], frame.tangent[0]);
                            out.points.push(point);
                            let at = out.len() - 1;
                            out.set("along", at, along);
                            out.set("piece", at, piece as f32);
                        }
                        k += 1;
                    }
                }
                out
            }
            Op::Volume {
                min,
                max,
                spacing,
                jitter,
            } => {
                let lattice = |lo: f32, hi: f32| {
                    let first = (lo / spacing - 0.5).floor() as i64;
                    let last = (hi / spacing - 0.5).ceil() as i64;
                    (first..=last).filter(move |&i| {
                        let at = (i as f32 + 0.5) * spacing;
                        at >= lo && at <= hi
                    })
                };
                let mut out = Points::default();
                let (x0, x1) = (min[0].max(cx), max[0].min(cx + size));
                let (z0, z1) = (min[2].max(cz), max[2].min(cz + size));
                if x0 > x1 || z0 > z1 {
                    return Ok(out);
                }
                for iz in lattice(z0, z1) {
                    for iy in lattice(min[1], max[1]) {
                        for ix in lattice(x0, x1) {
                            let base = [
                                (ix as f32 + 0.5) * spacing,
                                (iy as f32 + 0.5) * spacing,
                                (iz as f32 + 0.5) * spacing,
                            ];
                            if !in_cell(base[0], base[2]) {
                                continue;
                            }
                            let id =
                                key(s, combine(combine(seed, ix as u32), iy as u32), iz as u32);
                            let mut p = base;
                            for (a, v) in p.iter_mut().enumerate() {
                                *v += (draw(id, seed, s, a as u32) - 0.5) * jitter * spacing;
                            }
                            if self.over_bounds(p[0], p[2]) {
                                out.points.push(Point::at(p, id));
                            }
                        }
                    }
                }
                out
            }
            Op::Mesh { mesh, spacing, at } => {
                let triangles = self
                    .library
                    .meshes
                    .get(mesh)
                    .ok_or_else(|| format!("the mesh `{mesh}` was not read"))?;
                let mut out = Points::default();
                let area_each = spacing * spacing;
                for (t, tri) in triangles.iter().enumerate() {
                    let v = |k: usize| [tri[k][0] + at[0], tri[k][1] + at[1], tri[k][2] + at[2]];
                    let (a, b, c) = (v(0), v(1), v(2));
                    let e1 = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
                    let e2 = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
                    let n = [
                        e1[1] * e2[2] - e1[2] * e2[1],
                        e1[2] * e2[0] - e1[0] * e2[2],
                        e1[0] * e2[1] - e1[1] * e2[0],
                    ];
                    let length = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
                    if length <= 0.0 {
                        continue;
                    }
                    let tri_seed = combine(seed, t as u32);
                    let count = (length * 0.5 / area_each
                        + draw(key(s, tri_seed, u32::MAX), seed, s, 0))
                    .floor() as u32;
                    let slope = libm::acosf((n[1].abs() / length).min(1.0)).to_degrees();
                    for k in 0..count.min(1 << 16) {
                        let id = key(s, tri_seed, k);
                        let r = draw(id, seed, s, 0).sqrt();
                        let w = draw(id, seed, s, 1);
                        let (wa, wb, wc) = (1.0 - r, r * (1.0 - w), r * w);
                        let p = [
                            a[0] * wa + b[0] * wb + c[0] * wc,
                            a[1] * wa + b[1] * wb + c[1] * wc,
                            a[2] * wa + b[2] * wb + c[2] * wc,
                        ];
                        if in_cell(p[0], p[2]) && self.over_bounds(p[0], p[2]) {
                            let mut point = Point::at(p, id);
                            point.slope = slope;
                            out.points.push(point);
                        }
                    }
                }
                out
            }
            Op::Literal { points } => Points::new(
                points
                    .iter()
                    .enumerate()
                    .map(|(i, &p)| Point::at(p, key(s, seed, i as u32)))
                    .collect(),
            ),
            Op::Sample { attributes } => {
                let mut set = first(&mut inputs);
                for k in 0..set.len() {
                    let [x, _, z] = set.points[k].position;
                    for name in attributes {
                        let v = self.ground.attribute(name, x, z).unwrap_or(0.0);
                        set.set(name, k, v);
                    }
                }
                set
            }
            Op::SetAttribute { attribute, value } => {
                let mut set = first(&mut inputs);
                for k in 0..set.len() {
                    set.set(attribute, k, *value);
                }
                set
            }
            Op::Density {
                attribute,
                multiply,
            } => {
                let mut set = first(&mut inputs);
                for k in 0..set.len() {
                    let by = attribute.as_ref().map_or(1.0, |a| set.get(a, k));
                    let p = &mut set.points[k];
                    p.density *= by;
                    p.density *= multiply;
                }
                set
            }
            Op::Filter {
                attribute,
                min,
                max,
                invert,
            } => {
                let mut set = first(&mut inputs);
                let keep: Vec<bool> = (0..set.len())
                    .map(|k| {
                        let v = set.get(attribute, k);
                        (v >= *min && v <= *max) != *invert
                    })
                    .collect();
                set.retain(&keep);
                set
            }
            Op::Bounds { min, max, invert } => {
                let mut set = first(&mut inputs);
                let keep: Vec<bool> = set
                    .points
                    .iter()
                    .map(|p| {
                        (0..3).all(|a| p.position[a] >= min[a] && p.position[a] <= max[a])
                            != *invert
                    })
                    .collect();
                set.retain(&keep);
                set
            }
            Op::Prune { radius } => {
                let set = first(&mut inputs);
                let mut order: Vec<usize> = (0..set.len()).collect();
                order.sort_by(|&a, &b| {
                    let (pa, pb) = (&set.points[a], &set.points[b]);
                    pb.density.total_cmp(&pa.density).then(pa.key.cmp(&pb.key))
                });
                let r2 = radius * radius;
                let mut kept: Vec<usize> = Vec::new();
                for i in order {
                    let p = set.points[i].position;
                    let crowded = kept.iter().any(|&j| {
                        let q = set.points[j].position;
                        let (dx, dy, dz) = (p[0] - q[0], p[1] - q[1], p[2] - q[2]);
                        dx * dx + dy * dy + dz * dz < r2
                    });
                    if !crowded {
                        kept.push(i);
                    }
                }
                // Back in the order they came in.
                kept.sort_unstable();
                set.select(&kept)
            }
            Op::Difference { radius } => {
                let mut set = first(&mut inputs);
                let against = inputs.pop().unwrap_or_default();
                let r2 = radius * radius;
                let keep: Vec<bool> = set
                    .points
                    .iter()
                    .map(|p| {
                        !against.points.iter().any(|q| {
                            let (dx, dy, dz) = (
                                p.position[0] - q.position[0],
                                p.position[1] - q.position[1],
                                p.position[2] - q.position[2],
                            );
                            dx * dx + dy * dy + dz * dz < r2
                        })
                    })
                    .collect();
                set.retain(&keep);
                set
            }
            Op::Project => {
                let mut set = first(&mut inputs);
                let mut keep = Vec::with_capacity(set.len());
                for p in &mut set.points {
                    let (x, z) = (p.position[0], p.position[2]);
                    match self.ground.height(x, z) {
                        Some(y) => {
                            p.position[1] = y;
                            p.slope = self.ground.slope(x, z);
                            keep.push(true);
                        }
                        None => keep.push(false),
                    }
                }
                set.retain(&keep);
                set
            }
            Op::Merge => {
                let mut all = Points::default();
                for set in &inputs {
                    all.extend(set);
                }
                all
            }
            Op::Copy => {
                let pattern = first(&mut inputs);
                let targets = inputs.pop().unwrap_or_default();
                let mut out = Points::default();
                for (t, target) in targets.points.iter().enumerate() {
                    let (c, sn) = (libm::cosf(target.yaw), libm::sinf(target.yaw));
                    for (k, p) in pattern.points.iter().enumerate() {
                        let [lx, ly, lz] = p.position;
                        let local = [
                            (c * lx + sn * lz) * target.scale,
                            ly * target.scale,
                            (c * lz - sn * lx) * target.scale,
                        ];
                        let mut point = *target;
                        point.position = [
                            target.position[0] + local[0],
                            target.position[1] + local[1],
                            target.position[2] + local[2],
                        ];
                        point.yaw = target.yaw + p.yaw;
                        point.scale = target.scale * p.scale;
                        point.density = target.density * p.density;
                        point.key = random::derive(target.key, s ^ (p.key as u32), k as u32);
                        out.points.push(point);
                        let at = out.len() - 1;
                        for (name, column) in &targets.attributes {
                            out.set(name, at, column[t]);
                        }
                    }
                }
                out
            }
            Op::Spawn { place } => {
                let set = first(&mut inputs);
                for p in &set.points {
                    if !self.inside_bounds(p.position) {
                        continue;
                    }
                    let pick = ((draw(p.key, seed, s, 0) * place.len() as f32) as usize)
                        .min(place.len() - 1);
                    spawned.push(Instance {
                        // The point's key and this node's: two spawns at one point differ.
                        key: random::derive(p.key, s, 0),
                        place: place[pick].clone(),
                        position: p.position,
                        yaw: p.yaw,
                        tilt: p.tilt,
                        lean: p.lean,
                        scale: p.scale,
                    });
                }
                set
            }
            Op::Input
            | Op::Grid { .. }
            | Op::Noise { .. }
            | Op::Thin
            | Op::Transform { .. }
            | Op::Subgraph { .. }
            | Op::Loop { .. } => unreachable!("evaluated over the whole batch"),
        })
    }
}

/// The task a run is on the tool device: identical bytes, so `auto` takes the GPU.
fn task() -> ackee_gpu_jobs::Task<'static, Result<Vec<CellOutput>, String>> {
    ackee_gpu_jobs::Task {
        name: "point graph",
        equivalence: ackee_gpu_jobs::Equivalence::Identical,
        compare: &|gpu, cpu| match (gpu, cpu) {
            (Ok(gpu), Ok(cpu)) => {
                if gpu.len() != cpu.len() {
                    return Err(format!("{} cells against {}", gpu.len(), cpu.len()));
                }
                for (g, c) in gpu.iter().zip(cpu) {
                    ackee_gpu_jobs::identical(&g.to_bytes(), &c.to_bytes())
                        .map_err(|e| format!("cell {:?}: {e}", c.cell))?;
                }
                Ok(())
            }
            (Err(e), _) | (_, Err(e)) => Err(e.clone()),
        },
    }
}

/// Rows of a grid to a cell: the whole number nearest `size / spacing`, at least one.
pub(crate) fn grid_rows(size: f32, spacing: f32) -> u32 {
    ((size / spacing).round() as u32).clamp(1, 4096)
}

/// The `local`th point of a cell's grid, before the ground: `(x, z, key)`. The GPU's grid
/// kernel does these operations in this order.
#[allow(clippy::too_many_arguments)]
pub(crate) fn grid_point(
    cell: (i32, i32),
    cs: u32,
    local: u32,
    n: u32,
    size: f32,
    jitter: f32,
    seed: u32,
    s: u32,
) -> (f32, f32, u64) {
    let (i, j) = (local % n, local / n);
    let id = key(s, cs, local);
    let step = size / n as f32;
    let (d0, d1) = (draw(id, seed, s, 0), draw(id, seed, s, 1));
    let ox = cell.0 as f32 * size;
    let oz = cell.1 as f32 * size;
    let x = ox + ((i as f32 + 0.5) + (d0 - 0.5) * jitter) * step;
    let z = oz + ((j as f32 + 0.5) + (d1 - 0.5) * jitter) * step;
    (x, z, id)
}

/// What a transform node does to each point: the GPU's transform kernel does these operations
/// in this order.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct TransformParams {
    pub seed: u32,
    pub salt: u32,
    /// Radians.
    pub yaw: (f32, f32),
    pub scale: (f32, f32),
    /// Radians.
    pub tilt: f32,
    pub offset: [f32; 3],
    pub jitter: [f32; 3],
}

impl TransformParams {
    pub(crate) fn apply(&self, mut p: Point) -> Point {
        let d = |n: u32| draw(p.key, self.seed, self.salt, n);
        p.yaw += self.yaw.0 + (self.yaw.1 - self.yaw.0) * d(0);
        p.scale *= self.scale.0 + (self.scale.1 - self.scale.0) * d(1);
        if self.tilt > 0.0 {
            p.tilt = self.tilt * d(2);
            p.lean = std::f32::consts::TAU * d(3);
        }
        for a in 0..3 {
            let moved = p.position[a] + self.offset[a];
            p.position[a] = moved + (d(4 + a as u32) * 2.0 - 1.0) * self.jitter[a];
        }
        p
    }
}

/// Bridson's Poisson-disk sampling over a square from `corner`, `size` metres across, no two
/// points closer than `r`.
fn bridson(draw: &mut random::Stream, corner: (f32, f32), size: f32, r: f32) -> Vec<(f32, f32)> {
    const TRIES: u32 = 30;
    let grid_cell = r / std::f32::consts::SQRT_2;
    let n = (size / grid_cell).ceil() as usize + 1;
    let mut grid: Vec<Option<usize>> = vec![None; n * n];
    let mut points: Vec<(f32, f32)> = Vec::new();
    let mut active = Vec::new();
    let slot = |p: (f32, f32)| {
        (
            (((p.0 - corner.0) / grid_cell) as usize).min(n - 1),
            (((p.1 - corner.1) / grid_cell) as usize).min(n - 1),
        )
    };
    let first = (
        corner.0 + draw.next_unit() * size,
        corner.1 + draw.next_unit() * size,
    );
    let (gx, gz) = slot(first);
    grid[gz * n + gx] = Some(0);
    points.push(first);
    active.push(0);
    while !active.is_empty() {
        let pick = ((draw.next_unit() * active.len() as f32) as usize).min(active.len() - 1);
        let centre = points[active[pick]];
        let mut found = false;
        for _ in 0..TRIES {
            let angle = draw.next_unit() * std::f32::consts::TAU;
            let distance = r * (1.0 + draw.next_unit());
            let p = (
                centre.0 + distance * libm::cosf(angle),
                centre.1 + distance * libm::sinf(angle),
            );
            if p.0 < corner.0 || p.1 < corner.1 || p.0 >= corner.0 + size || p.1 >= corner.1 + size
            {
                continue;
            }
            let (gx, gz) = slot(p);
            let clear = (gz.saturating_sub(2)..(gz + 3).min(n)).all(|z| {
                (gx.saturating_sub(2)..(gx + 3).min(n)).all(|x| {
                    grid[z * n + x].is_none_or(|i| {
                        let (dx, dz) = (points[i].0 - p.0, points[i].1 - p.1);
                        dx * dx + dz * dz >= r * r
                    })
                })
            });
            if clear {
                grid[gz * n + gx] = Some(points.len());
                active.push(points.len());
                points.push(p);
                found = true;
                break;
            }
        }
        if !found {
            active.swap_remove(pick);
        }
    }
    points
}

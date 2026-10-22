//! Evaluating generator graphs (Phase 51b) without seams.
//!
//! **Every node gives the same value at a sample however the terrain is cut up.** Point nodes
//! (noise, shapes, arithmetic, selectors of one sample) depend only on where a sample is.
//! Neighbourhood nodes (blur, slope, warps, erosion) depend only on the field within their
//! *reach* of it (see [`crate::erosion`]), so a region evaluated with a margin of the reach of
//! every neighbourhood node between it and the output gives exactly the samples the whole
//! terrain evaluated at once would. The margin stops at the terrain's edges, where the whole
//! terrain stops too, so the edges agree as well. [`Graph::needs`] works out each node's margin
//! from the outputs back.
//!
//! **Hydrology is global.** How much water reaches a sample depends on the whole catchment
//! above it, which no margin covers, so [`Graph::prepare`] routes water over the whole terrain
//! before anything is cut into tiles: for each field a `FlowAccumulation` or `RiverCarve` reads,
//! it is evaluated over the whole terrain (a tile at a time, every `stride`th sample on terrains
//! too big to hold at once), the water is routed over it, and the result is what those nodes
//! read at any sample.
//!
//! Because both hold, a tile evaluated alone is byte-identical to the same tile cut from the
//! whole terrain, so neighbouring tiles share their edges exactly and nothing needs stitching.
//! A terrain of up to [`WHOLE_SAMPLES`] samples is evaluated whole (faster: no margins); a larger
//! one a tile at a time, so a 16 km terrain needs memory for a few tiles and the flow grid.

use std::collections::HashMap;
use std::sync::Arc;

use rayon::prelude::*;

use crate::erosion;
use crate::field::{Field, Rect};
use crate::graph::{
    Graph, Images, Op, TileFields, band, bilinear, blur, curvature_of, curve, slope_degrees,
};
use crate::hydrology;
use crate::math as m;
use crate::noise::{self, Fractal};

/// The most samples a terrain evaluated whole has: 8 × 8 tiles.
pub const WHOLE_SAMPLES: usize = 2049 * 2049;

/// The most samples along a side the flow grid has: a terrain wider than eight tiles routes its
/// water over every second (fourth, ...) sample.
pub const FLOW_SIDE: usize = 2049;

/// How a prepared graph evaluates its regions.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Mode {
    /// Whole when it fits in [`WHOLE_SAMPLES`], tiled otherwise.
    #[default]
    Auto,
    /// Every node over the whole terrain at once, the regions cut from it.
    Whole,
    /// Each region with its margins. Gives the same bits as `Whole`.
    Tiled,
}

/// The water routed over the whole terrain for one node's input.
#[derive(Debug, Clone)]
pub struct Flow {
    /// Terrain samples between the grid's samples.
    pub stride: usize,
    /// Over the whole terrain, every `stride`th sample, 0 to 1.
    pub field: Field,
    /// The heights the water was routed over, on the same grid (for tracing rivers).
    pub height: Field,
}

impl Flow {
    /// The flow at a sample of the terrain's grid.
    fn at(&self, x: i64, z: i64) -> f32 {
        if self.stride == 1 {
            return self.field.get_clamped(x, z);
        }
        let s = self.stride as f32;
        bilinear(&self.field, x as f32 / s, z as f32 / s)
    }

    /// The flow over a rectangle of the terrain (which it must be inside).
    pub fn over(&self, rect: Rect) -> Field {
        if self.stride == 1 {
            return self.field.window(rect);
        }
        Field::from_fn((rect.x, rect.z), rect.width, rect.height, |x, z| {
            self.at(x, z)
        })
    }
}

/// A graph ready to give the fields of any region: its hydrology routed over the whole terrain,
/// and in whole mode every output already evaluated.
#[derive(Debug, Clone)]
pub struct Prepared {
    graph: Graph,
    images: Arc<Images>,
    flows: HashMap<String, Flow>,
    /// The outputs over the whole terrain (whole mode).
    whole: Option<HashMap<String, Field>>,
    terrain: Rect,
}

/// Where flow fields come from while a region is evaluated.
enum Flows<'a> {
    /// Routed already ([`Graph::prepare`]).
    Ready(&'a HashMap<String, Flow>),
    /// Routed as they are reached, from fields over the whole terrain (whole mode).
    Building(&'a mut HashMap<String, Flow>),
}

impl Flows<'_> {
    fn get(&mut self, input: &str, field: Option<&Field>, terrain: Rect) -> Result<&Flow, String> {
        match self {
            Flows::Ready(flows) => flows
                .get(input)
                .ok_or_else(|| format!("no water was routed over `{input}`")),
            Flows::Building(flows) => {
                if !flows.contains_key(input) {
                    let field = field
                        .filter(|f| f.rect() == terrain)
                        .ok_or_else(|| format!("`{input}` is not over the whole terrain"))?;
                    flows.insert(
                        input.to_owned(),
                        Flow {
                            stride: 1,
                            field: hydrology::flow_accumulation(field),
                            height: field.clone(),
                        },
                    );
                }
                Ok(&flows[input])
            }
        }
    }
}

impl Graph {
    /// The samples beyond each side a node's value at a sample depends on.
    pub fn reach(&self, op: &Op) -> usize {
        match op {
            Op::DomainWarp { strength, .. } => {
                (strength.abs() * self.samples_x()).ceil() as usize + 2
            }
            Op::Blur { radius, .. } => *radius as usize,
            Op::Slope { .. } | Op::Curvature { .. } => 1,
            Op::HydraulicErosion { settings, .. } => erosion::hydraulic_reach(settings),
            Op::ThermalErosion { iterations, .. } => erosion::thermal_reach(*iterations),
            Op::DropletErosion {
                lifetime, rounds, ..
            } => erosion::droplet_reach(*lifetime, *rounds),
            _ => 0,
        }
    }

    /// The input whose water a node reads from the whole terrain's routing.
    pub(crate) fn global_input(op: &Op) -> Option<&str> {
        match op {
            Op::FlowAccumulation { input } | Op::RiverCarve { input, .. } => Some(input),
            _ => None,
        }
    }

    /// The inputs a node reads over its own region (all but what only feeds the routing).
    fn local_inputs(op: &Op) -> Vec<&str> {
        match op {
            Op::FlowAccumulation { .. } => Vec::new(),
            _ => Self::inputs(op),
        }
    }

    /// For each node, the margin it must be evaluated with for `wanted` to be exact over a
    /// region; `None` for the nodes `wanted` does not need. With `routing`, the inputs of the
    /// flow nodes are needed too (to route water over them).
    pub fn needs(&self, wanted: &[&str], routing: bool) -> Vec<Option<usize>> {
        let index: HashMap<&str, usize> = self
            .nodes
            .iter()
            .enumerate()
            .map(|(i, n)| (n.name.as_str(), i))
            .collect();
        let mut need: Vec<Option<usize>> = vec![None; self.nodes.len()];
        for name in wanted {
            if let Some(&i) = index.get(name) {
                need[i] = Some(0);
            }
        }
        for k in (0..self.nodes.len()).rev() {
            let Some(margin) = need[k] else {
                continue;
            };
            let op = &self.nodes[k].op;
            let reach = margin + self.reach(op);
            let mut inputs = Self::local_inputs(op);
            if routing && let Some(global) = Self::global_input(op) {
                inputs.push(global);
            }
            for input in inputs {
                let i = index[input];
                need[i] = Some(need[i].map_or(reach, |n| n.max(reach)));
            }
        }
        need
    }

    /// The names of the graph's outputs, each once.
    fn output_names(&self) -> Vec<&str> {
        let mut names: Vec<&str> = std::iter::once(self.outputs.height.as_str())
            .chain(self.outputs.splat.iter().map(|s| s.mask.as_str()))
            .chain(self.outputs.density.as_deref())
            .chain(self.outputs.biome.as_deref())
            .chain(self.outputs.flow.as_deref())
            .collect();
        let mut seen = std::collections::HashSet::new();
        names.retain(|n| seen.insert(*n));
        names
    }

    /// Every sample of the terrain.
    pub fn terrain_rect(&self) -> Rect {
        Rect::terrain(self.tiles)
    }

    /// Routes the graph's water over the whole terrain (and, for a terrain that fits, evaluates
    /// its outputs there): what every region's fields are then cut from.
    pub fn prepare(&self, images: &Images) -> Result<Prepared, String> {
        self.prepare_with(Arc::new(images.clone()), Mode::Auto)
    }

    pub fn prepare_with(&self, images: Arc<Images>, mode: Mode) -> Result<Prepared, String> {
        ackee_core::profile_scope!("terragen::prepare");
        self.check()?;
        let terrain = self.terrain_rect();
        let whole = match mode {
            Mode::Auto => terrain.width * terrain.height <= WHOLE_SAMPLES,
            Mode::Whole => true,
            Mode::Tiled => false,
        };
        let mut flows = HashMap::new();
        if whole {
            let wanted = self.output_names();
            let fields = evaluate(
                self,
                &images,
                &mut Flows::Building(&mut flows),
                terrain,
                &wanted,
            )?;
            return Ok(Prepared {
                graph: self.clone(),
                images,
                flows,
                whole: Some(fields),
                terrain,
            });
        }
        // Tiled: each field the routing reads, over the whole terrain a tile at a time, then
        // the water routed over it. Earlier routings are ready for later ones to read.
        let stride = flow_stride(terrain);
        let cell = ackee_terrain::CELL_RESOLUTION;
        for node in &self.nodes {
            let Some(input) = Self::global_input(&node.op) else {
                continue;
            };
            if flows.contains_key(input) {
                continue;
            }
            let coords: Vec<(u32, u32)> = (0..self.tiles.1)
                .flat_map(|z| (0..self.tiles.0).map(move |x| (x, z)))
                .collect();
            let tiles: Vec<((u32, u32), Field)> = ackee_core::tasks::install(|| {
                coords
                    .par_iter()
                    .map(|&(x, z)| {
                        let mut ready = Flows::Ready(&flows);
                        let mut fields =
                            evaluate(self, &images, &mut ready, Rect::tile(x, z), &[input])?;
                        Ok(((x, z), fields.remove(input).expect("asked for")))
                    })
                    .collect::<Result<_, String>>()
            })?;
            let side = |samples: usize| (samples - 1) / stride + 1;
            let mut coarse = Field::new((0, 0), side(terrain.width), side(terrain.height), 0.0);
            for ((x, z), field) in tiles {
                let (ox, oz) = ((x * cell) as usize, (z * cell) as usize);
                for row in (0..field.height).step_by(stride) {
                    for column in (0..field.width).step_by(stride) {
                        coarse.set(
                            (ox + column) / stride,
                            (oz + row) / stride,
                            field.get(column, row),
                        );
                    }
                }
            }
            let field = hydrology::flow_accumulation_scaled(&coarse, (stride * stride) as f32);
            flows.insert(
                input.to_owned(),
                Flow {
                    stride,
                    field,
                    height: coarse,
                },
            );
        }
        Ok(Prepared {
            graph: self.clone(),
            images,
            flows,
            whole: None,
            terrain,
        })
    }
}

impl Graph {
    /// [`Graph::prepare_with`] in whole mode with every field evaluated on the GPU (Phase 57f):
    /// each routed input over the whole terrain on the GPU and routed on the CPU as whole mode
    /// routes it, then every output over the whole terrain on the GPU. The fields are held to
    /// the CPU's within `gpu::TOLERANCE`. A terrain the CPU prepares a tile at a time (more than
    /// [`WHOLE_SAMPLES`] samples) is refused: its routing is on a coarser grid the GPU path does
    /// not build.
    pub fn prepare_gpu(
        &self,
        images: Arc<Images>,
        jobs: &mut ackee_gpu_jobs::GpuJobs,
    ) -> Result<Prepared, String> {
        ackee_core::profile_scope!("terragen::prepare_gpu");
        self.check()?;
        let terrain = self.terrain_rect();
        if terrain.width * terrain.height > WHOLE_SAMPLES {
            return Err(format!(
                "a terrain of {} x {} samples is prepared a tile at a time, on the CPU",
                terrain.width, terrain.height
            ));
        }
        let mut prepared = Prepared {
            graph: self.clone(),
            images,
            flows: HashMap::new(),
            whole: None,
            terrain,
        };
        for node in &self.nodes {
            let Some(input) = Self::global_input(&node.op) else {
                continue;
            };
            if prepared.flows.contains_key(input) {
                continue;
            }
            let mut fields = crate::gpu::fields_on_gpu(&prepared, jobs, terrain, &[input])?;
            let field = fields
                .remove(input)
                .ok_or_else(|| format!("no `{input}` from the GPU"))?;
            prepared.flows.insert(
                input.to_owned(),
                Flow {
                    stride: 1,
                    field: hydrology::flow_accumulation(&field),
                    height: field,
                },
            );
        }
        let wanted = self.output_names();
        prepared.whole = Some(crate::gpu::fields_on_gpu(
            &prepared, jobs, terrain, &wanted,
        )?);
        Ok(prepared)
    }
}

/// Terrain samples between the flow grid's samples: one, or the least power of two that keeps
/// the grid within [`FLOW_SIDE`] along each side.
fn flow_stride(terrain: Rect) -> usize {
    let mut stride = 1;
    while (terrain.width.max(terrain.height) - 1) / stride + 1 > FLOW_SIDE {
        stride *= 2;
    }
    stride
}

impl Prepared {
    pub fn graph(&self) -> &Graph {
        &self.graph
    }

    /// Whether every output was evaluated over the whole terrain at once.
    pub fn is_whole(&self) -> bool {
        self.whole.is_some()
    }

    /// The water routed for a node's input, over the whole terrain.
    pub fn flow(&self, input: &str) -> Option<&Flow> {
        self.flows.get(input)
    }

    /// One tile's fields.
    pub fn tile(&self, x: u32, z: u32) -> Result<TileFields, String> {
        self.region(Rect::tile(x, z))
    }

    /// The outputs over a region of the terrain (clipped to it).
    pub fn region(&self, rect: Rect) -> Result<TileFields, String> {
        let names = self.graph.output_names();
        let fields = self.fields(rect, &names)?;
        let get = |name: &str| {
            fields
                .get(name)
                .cloned()
                .ok_or_else(|| format!("no node `{name}`"))
        };
        let outputs = &self.graph.outputs;
        Ok(TileFields {
            height: get(&outputs.height)?,
            splat: outputs
                .splat
                .iter()
                .map(|s| Ok((s.layer, get(&s.mask)?)))
                .collect::<Result<_, String>>()?,
            density: outputs.density.as_deref().map(get).transpose()?,
            biome: outputs.biome.as_deref().map(get).transpose()?,
            flow: outputs.flow.as_deref().map(get).transpose()?,
        })
    }

    /// One node over `region` on the CPU, its inputs given over that region (the GPU path's
    /// way back for the nodes it leaves to the CPU).
    pub(crate) fn cpu_node(
        &self,
        index: usize,
        region: Rect,
        inputs: &HashMap<&str, Field>,
    ) -> Result<Field, String> {
        node_field(
            &self.graph,
            &self.images,
            &mut Flows::Ready(&self.flows),
            index,
            region,
            self.terrain,
            inputs,
        )
    }

    /// Any nodes' fields over a region (clipped to the terrain): for previews and exports.
    pub fn fields(&self, rect: Rect, names: &[&str]) -> Result<HashMap<String, Field>, String> {
        let rect = rect.intersect(self.terrain);
        if let Some(whole) = &self.whole
            && names.iter().all(|n| whole.contains_key(*n))
        {
            return Ok(names
                .iter()
                .map(|n| ((*n).to_owned(), whole[*n].window(rect)))
                .collect());
        }
        evaluate(
            &self.graph,
            &self.images,
            &mut Flows::Ready(&self.flows),
            rect,
            names,
        )
    }
}

/// The fields `wanted` over `target`, every node it needs evaluated over its margin.
fn evaluate(
    graph: &Graph,
    images: &Images,
    flows: &mut Flows<'_>,
    target: Rect,
    wanted: &[&str],
) -> Result<HashMap<String, Field>, String> {
    let terrain = graph.terrain_rect();
    let target = target.intersect(terrain);
    let routing = matches!(flows, Flows::Building(_));
    let needs = graph.needs(wanted, routing);
    for name in wanted {
        if !graph.nodes.iter().any(|n| n.name == *name) {
            return Err(format!("no node `{name}`"));
        }
    }
    // The last node reading each one, so a field is dropped once nothing else needs it.
    let mut last_use = vec![0usize; graph.nodes.len()];
    let index: HashMap<&str, usize> = graph
        .nodes
        .iter()
        .enumerate()
        .map(|(i, n)| (n.name.as_str(), i))
        .collect();
    for (k, node) in graph.nodes.iter().enumerate() {
        if needs[k].is_none() {
            continue;
        }
        for input in Graph::inputs(&node.op) {
            last_use[index[input]] = k;
        }
    }
    let mut fields: HashMap<&str, Field> = HashMap::new();
    for (k, node) in graph.nodes.iter().enumerate() {
        let Some(margin) = needs[k] else {
            continue;
        };
        let rect = target.grow(margin).intersect(terrain);
        let field = node_field(graph, images, flows, k, rect, terrain, &fields)?;
        // Free what this node was the last to read.
        for input in Graph::inputs(&node.op) {
            if last_use[index[input]] == k && !wanted.contains(&input) {
                fields.remove(input);
            }
        }
        fields.insert(node.name.as_str(), field);
    }
    Ok(wanted
        .iter()
        .map(|name| ((*name).to_owned(), fields[name].window(target)))
        .collect())
}

/// One node over `rect`, its inputs over (at least) `rect` grown by its reach.
fn node_field(
    graph: &Graph,
    images: &Images,
    flows: &mut Flows<'_>,
    index: usize,
    rect: Rect,
    terrain: Rect,
    fields: &HashMap<&str, Field>,
) -> Result<Field, String> {
    let node = &graph.nodes[index];
    let n = graph.samples_x();
    let seed = graph.seed;
    let spacing = graph.spacing();
    let range = graph.height_range;
    let node_seed = seed.wrapping_add(index as u32 * 1_000_003);
    let reach = graph.reach(&node.op);
    let input = |name: &String| fields.get(name.as_str()).expect("checked: an earlier node");
    // An input over this node's own region, and over it grown by the node's reach.
    let here = |name: &String| input(name).window(rect);
    let around = |name: &String| input(name).window(rect.grow(reach).intersect(terrain));
    // A sample's position as a fraction of the terrain's width (both axes, so it is square).
    let at = move |x: i64, z: i64| (x as f32 / n, z as f32 / n);
    let positional = |f: &(dyn Fn(f32, f32) -> f32 + Sync)| {
        Field::from_fn((rect.x, rect.z), rect.width, rect.height, |x, z| {
            let (u, v) = at(x, z);
            f(u, v)
        })
    };
    use Op::*;
    let field = match &node.op {
        Fbm {
            frequency,
            octaves,
            lacunarity,
            gain,
        }
        | Ridged {
            frequency,
            octaves,
            lacunarity,
            gain,
        }
        | Billow {
            frequency,
            octaves,
            lacunarity,
            gain,
        } => {
            let kind = match node.op {
                Fbm { .. } => Fractal::Fbm,
                Ridged { .. } => Fractal::Ridged,
                _ => Fractal::Billow,
            };
            let (f, o, l, g) = (*frequency, *octaves, *lacunarity, *gain);
            positional(&|u, v| {
                let value = noise::fractal(kind, u * f, v * f, node_seed, o, l, g);
                // Fbm runs -1..1; bring every kind to 0..1.
                if kind == Fractal::Fbm {
                    value * 0.5 + 0.5
                } else {
                    value
                }
            })
        }
        Worley { frequency, jitter } => {
            let (f, j) = (*frequency, *jitter);
            positional(&|u, v| noise::worley(u * f, v * f, node_seed, j))
        }
        DomainWarp {
            input: source,
            frequency,
            strength,
            curl,
        } => {
            // The source read again at positions pushed by noise, at most `strength` of the
            // terrain's width along each axis: within the node's reach, so a region's warped
            // samples are the whole terrain's.
            let src = around(source);
            let (f, c) = (*frequency, *curl);
            let push = strength.abs() * n;
            Field::from_fn((rect.x, rect.z), rect.width, rect.height, |x, z| {
                let (u, v) = at(x, z);
                let (dx, dz) = if c {
                    noise::curl(u * f, v * f, node_seed)
                } else {
                    (
                        noise::perlin(u * f, v * f, node_seed),
                        noise::perlin(u * f + 31.7, v * f + 17.3, node_seed),
                    )
                };
                // Whole samples and a fraction, never the region's own coordinates in a float,
                // so the push rounds the same way whichever region holds the sample.
                let (px, pz) = (dx.clamp(-1.0, 1.0) * push, dz.clamp(-1.0, 1.0) * push);
                let (ix, iz) = (px.floor(), pz.floor());
                bilinear_at(
                    &src,
                    x - src.origin.0 + ix as i64,
                    z - src.origin.1 + iz as i64,
                    px - ix,
                    pz - iz,
                )
            })
        }
        Constant(value) => Field::over(rect, *value),
        Ramp { from, to } => {
            let (a, b) = (*from, *to);
            let (dx, dz) = (b.0 - a.0, b.1 - a.1);
            let length = (dx * dx + dz * dz).max(1e-12);
            positional(&|u, v| (((u - a.0) * dx + (v - a.1) * dz) / length).clamp(0.0, 1.0))
        }
        IslandFalloff { radius, power } => {
            let (r, p) = (*radius, *power);
            let depth = graph.tiles.1 as f32 / graph.tiles.0 as f32;
            positional(&|u, v| {
                let (dx, dz) = (u - 0.5, v - depth * 0.5);
                let d = (dx * dx + dz * dz).sqrt();
                let t = ((0.5 - d) / (0.5 - r).max(1e-3)).clamp(0.0, 1.0);
                if d <= r { 1.0 } else { m::powf(t, p) }
            })
        }
        Mountain {
            center,
            radius,
            height: h,
        } => {
            let (c, r, h) = (*center, *radius, *h);
            positional(&|u, v| {
                let d = (m::sq(u - c.0) + m::sq(v - c.1)).sqrt() / r.max(1e-4);
                // A smooth cone: cos² falloff to the radius.
                if d >= 1.0 {
                    0.0
                } else {
                    h * m::sq(m::cos(d * std::f32::consts::FRAC_PI_2))
                }
            })
        }
        Crater {
            center,
            radius,
            depth,
            rim,
        } => {
            let (c, r, d0, rim) = (*center, *radius, *depth, *rim);
            positional(&|u, v| {
                let d = (m::sq(u - c.0) + m::sq(v - c.1)).sqrt() / r.max(1e-4);
                if d < 1.0 {
                    -d0 * (1.0 - d * d) + rim * m::sq(d * d * d)
                } else {
                    rim * m::exp(-(d - 1.0) * 4.0)
                }
            })
        }
        Plateau {
            input: source,
            height: h,
            sharpness,
        } => {
            let (h, k) = (*h, *sharpness);
            here(source).map(|v| {
                if v <= h {
                    v
                } else {
                    h + (v - h) / (1.0 + k * (v - h) * 10.0)
                }
            })
        }
        Stamp {
            image,
            center,
            size,
            height: h,
        } => {
            let picture = images
                .get(image)
                .ok_or_else(|| format!("`{}`: no stamp image `{image}`", node.name))?;
            let (c, s, h) = (*center, *size, *h);
            let (iw, ih) = (picture.width() as f32, picture.height() as f32);
            positional(&|u, v| {
                let px = ((u - c.0) / s + 0.5) * iw;
                let pz = ((v - c.1) / s + 0.5) * ih;
                if px < 0.0 || pz < 0.0 || px >= iw || pz >= ih {
                    return 0.0;
                }
                f32::from(picture.get_pixel(px as u32, pz as u32).0[0]) / 255.0 * h
            })
        }
        Add { a, b } => here(a).zip(&here(b), |x, y| x + y),
        Subtract { a, b } => here(a).zip(&here(b), |x, y| x - y),
        Multiply { a, b } => here(a).zip(&here(b), |x, y| x * y),
        Max { a, b } => here(a).zip(&here(b), f32::max),
        Min { a, b } => here(a).zip(&here(b), f32::min),
        Lerp { a, b, t } => {
            let (base, other, weights) = (here(a), here(b), here(t));
            Field {
                data: base
                    .data
                    .iter()
                    .zip(&other.data)
                    .zip(&weights.data)
                    .map(|((&x, &y), &w)| x + (y - x) * w.clamp(0.0, 1.0))
                    .collect(),
                ..base
            }
        }
        Mask {
            input: source,
            mask,
            otherwise,
        } => {
            let (s, m, o) = (here(source), here(mask), here(otherwise));
            Field {
                data: s
                    .data
                    .iter()
                    .zip(&m.data)
                    .zip(&o.data)
                    .map(|((&s, &m), &o)| o + (s - o) * m.clamp(0.0, 1.0))
                    .collect(),
                ..s
            }
        }
        Scale {
            input: source,
            scale,
            offset,
        } => {
            let (k, o) = (*scale, *offset);
            here(source).map(|v| v * k + o)
        }
        Terrace {
            input: source,
            steps,
            sharpness,
        } => {
            let (n, s) = (*steps.max(&1) as f32, sharpness.clamp(0.0, 1.0));
            here(source).map(|v| {
                let scaled = v * n;
                let base = scaled.floor();
                let t = scaled - base;
                // Flat treads with a smoothstep riser, as sharp as asked.
                let edge = (t - (1.0 - s * 0.9)).max(0.0) / (s * 0.9).max(1e-3);
                let riser = edge * edge * (3.0 - 2.0 * edge);
                (base + riser) / n
            })
        }
        Curve {
            input: source,
            points,
        } => here(source).map(|v| curve(points, v)),
        Blur {
            input: source,
            radius,
        } => blur(&around(source), *radius as usize).window(rect),
        Clamp {
            input: source,
            min,
            max,
        } => {
            let (lo, hi) = (*min, *max);
            here(source).map(|v| v.clamp(lo, hi))
        }
        Level {
            input: source,
            in_min,
            in_max,
            out_min,
            out_max,
        } => {
            let (a, b, c, d) = (*in_min, *in_max, *out_min, *out_max);
            here(source).map(|v| c + (d - c) * ((v - a) / (b - a).max(1e-6)).clamp(0.0, 1.0))
        }
        HydraulicErosion {
            input: source,
            settings,
        } => erosion::hydraulic(&around(source), spacing, range, *settings)
            .height
            .window(rect),
        ThermalErosion {
            input: source,
            iterations,
            angle,
        } => erosion::thermal(&around(source), spacing, range, *iterations, *angle)
            .height
            .window(rect),
        DropletErosion {
            input: source,
            droplets,
            lifetime,
            rounds,
        } => erosion::droplets(&around(source), *droplets, *lifetime, *rounds, node_seed)
            .height
            .window(rect),
        Wear { before, eroded } => {
            here(before).zip(&here(eroded), |b, a| ((b - a) * 20.0).clamp(0.0, 1.0))
        }
        Deposition { before, eroded } => {
            here(before).zip(&here(eroded), |b, a| ((a - b) * 20.0).clamp(0.0, 1.0))
        }
        FlowAccumulation { input: source } => flows
            .get(source, fields.get(source.as_str()), terrain)?
            .over(rect),
        RiverCarve {
            input: source,
            threshold,
            depth,
        } => {
            let flow = flows
                .get(source, fields.get(source.as_str()), terrain)?
                .over(rect);
            let (t, d) = (*threshold, *depth);
            here(source).zip(&flow, |h, f| {
                h - d * ((f - t) / (1.0 - t).max(1e-3)).clamp(0.0, 1.0)
            })
        }
        Slope {
            input: source,
            min,
            max,
            blend,
        } => {
            let degrees = slope_degrees(&around(source), spacing, range).window(rect);
            let (lo, hi, b) = (*min, *max, blend.max(1e-3));
            degrees.map(|s| band(s, lo, hi, b))
        }
        Height {
            input: source,
            min,
            max,
            blend,
        } => {
            let (lo, hi, b) = (*min, *max, blend.max(1e-6));
            here(source).map(|v| band(v, lo, hi, b))
        }
        Curvature { input: source } => curvature_of(&around(source), spacing, range).window(rect),
        Biomes {
            height: h,
            moisture,
            table,
        } => table.classify(&here(h), &here(moisture)),
    };
    debug_assert_eq!(field.rect(), rect, "`{}`", node.name);
    Ok(field)
}

/// A bilinear read of a field at whole sample `(x, z)` of it plus a fraction, clamped to its
/// edges.
fn bilinear_at(field: &Field, x: i64, z: i64, fx: f32, fz: f32) -> f32 {
    let a = field.get_clamped(x, z);
    let b = field.get_clamped(x + 1, z);
    let c = field.get_clamped(x, z + 1);
    let d = field.get_clamped(x + 1, z + 1);
    let top = a + (b - a) * fx;
    let bottom = c + (d - c) * fx;
    top + (bottom - top) * fz
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_flow_grid_stays_within_its_side() {
        assert_eq!(flow_stride(Rect::terrain((8, 8))), 1);
        assert_eq!(flow_stride(Rect::terrain((9, 2))), 2);
        assert_eq!(flow_stride(Rect::terrain((64, 64))), 8);
        assert!((Rect::terrain((64, 64)).width - 1) / 8 < FLOW_SIDE);
    }
}

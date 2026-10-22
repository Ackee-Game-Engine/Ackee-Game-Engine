//! Generator graphs on the GPU (Phase 51b): the path interactive previews take.
//!
//! The CPU evaluation ([`crate::eval`]) is the reference: it is what tiles, hashes and the
//! cook use, and it gives the same bits on every machine. This path evaluates the same graph on
//! the tools' GPU device ([`ackee_gpu_jobs`]) for the editor's live preview, and is held to the
//! CPU as Phase 34's bakes are held to theirs: within [`TOLERANCE`] of a normalized height (and
//! of a mask) at every sample, which [`preview`] checks when asked to verify and the tests
//! check on every run.
//!
//! - **On the GPU:** every noise node (the CPU's hash and gradient noise operation for
//!   operation), the shapes but stamps, every combine and filter node (curves of up to eight
//!   points), the warps, slope, height and curvature, wear and deposition, river carving, and
//!   thermal and hydraulic erosion (each step of the CPU's Jacobi passes a dispatch, every
//!   buffer kept on the GPU between them).
//! - **On the CPU, the rest of the way:** droplet erosion (its drops are added up in an order a
//!   GPU would have to serialize), stamps, longer curves and biome tables (small, and cheap on
//!   the CPU), whose inputs are read back and whose results are uploaded again.
//! - **Hydrology** reads the water the [`Prepared`] graph already routed over the whole
//!   terrain, as the CPU path does.
//!
//! Every node is evaluated over one region: the asked-for region grown by the largest margin
//! any node needs ([`Graph::needs`]), so the asked-for samples are exact for the GPU's
//! arithmetic the way the CPU's are for its own.

use std::collections::HashMap;

use ackee_gpu_jobs::{Equivalence, GpuJobs, Task};
pub use ackee_gpu_jobs::{Ran, ToolDevice};
use wgpu::util::DeviceExt;

use crate::eval::Prepared;
use crate::field::{Field, Rect};
use crate::graph::{Graph, Op};

/// How far the GPU path may stray from the CPU's, in normalized height (or mask) at any
/// sample: a two-hundred-and-fifty-sixth. On a 900 m range that is 3.5 m, and it is reached
/// only on eroded ground, where a different rounding in an early step moves a little sediment
/// elsewhere; noise and shapes agree to a few millionths.
pub const TOLERANCE: f64 = 1.0 / 256.0;

const NODES_SHADER: &str = include_str!("gpu_nodes.wgsl");
const EROSION_SHADER: &str = include_str!("gpu_erosion.wgsl");

/// The node kinds `gpu_nodes.wgsl` switches on.
mod kind {
    pub const FRACTAL: u32 = 0;
    pub const WORLEY: u32 = 1;
    pub const CONSTANT: u32 = 2;
    pub const RAMP: u32 = 3;
    pub const ISLAND: u32 = 4;
    pub const MOUNTAIN: u32 = 5;
    pub const CRATER: u32 = 6;
    pub const PLATEAU: u32 = 7;
    pub const ADD: u32 = 8;
    pub const SUBTRACT: u32 = 9;
    pub const MULTIPLY: u32 = 10;
    pub const MAX: u32 = 11;
    pub const MIN: u32 = 12;
    pub const LERP: u32 = 13;
    pub const MASK: u32 = 14;
    pub const SCALE: u32 = 15;
    pub const TERRACE: u32 = 16;
    pub const CURVE: u32 = 17;
    pub const CLAMP: u32 = 18;
    pub const LEVEL: u32 = 19;
    pub const WEAR: u32 = 20;
    pub const DEPOSITION: u32 = 21;
    pub const HEIGHT: u32 = 22;
    pub const BLUR_X: u32 = 23;
    pub const BLUR_Z: u32 = 24;
    pub const SLOPE: u32 = 25;
    pub const CURVATURE: u32 = 26;
    pub const WARP: u32 = 27;
    pub const RIVER: u32 = 28;
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, bytemuck::Pod, bytemuck::Zeroable)]
struct NodeParams {
    origin: [i32; 2],
    size: [u32; 2],
    kind: u32,
    seed: u32,
    count: u32,
    flag: u32,
    samples_x: f32,
    spacing: f32,
    range: f32,
    depth_ratio: f32,
    a: [f32; 4],
    b: [f32; 4],
    c: [f32; 4],
    d: [f32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, bytemuck::Pod, bytemuck::Zeroable)]
struct ErosionParams {
    size: [u32; 2],
    step: u32,
    pad: u32,
    a: [f32; 4],
    b: [f32; 4],
}

/// The compiled kernels, kept with the device between previews.
#[derive(Clone)]
struct Kernels {
    nodes: wgpu::ComputePipeline,
    nodes_layout: wgpu::BindGroupLayout,
    erosion_layout: wgpu::BindGroupLayout,
    erosion: HashMap<&'static str, wgpu::ComputePipeline>,
}

const EROSION_ENTRIES: [&str; 13] = [
    "thermal_sends",
    "thermal_gather",
    "hydraulic_start",
    "hydraulic_rain",
    "hydraulic_flux",
    "hydraulic_water",
    "hydraulic_speed",
    "hydraulic_erode",
    "hydraulic_settle",
    "hydraulic_leaving",
    "hydraulic_transport",
    "hydraulic_finish",
    "hydraulic_done",
];

impl Kernels {
    fn new(device: &wgpu::Device) -> Self {
        let storage = |binding, read_only| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let uniform = wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let nodes_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("terragen nodes"),
            entries: &[
                uniform,
                storage(1, true),
                storage(2, true),
                storage(3, true),
                storage(4, false),
            ],
        });
        let erosion_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("terragen erosion"),
            entries: &[
                uniform,
                storage(1, false),
                storage(2, false),
                storage(3, false),
                storage(4, false),
                storage(5, false),
                storage(6, false),
                storage(7, false),
                storage(8, false),
            ],
        });
        let pipeline = |label, layout: &wgpu::BindGroupLayout, source: &str, entry: &str| {
            let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some(label),
                source: wgpu::ShaderSource::Wgsl(source.into()),
            });
            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(label),
                bind_group_layouts: &[Some(layout)],
                immediate_size: 0,
            });
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(label),
                layout: Some(&layout),
                module: &module,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                cache: None,
            })
        };
        let nodes = pipeline("terragen nodes", &nodes_layout, NODES_SHADER, "main");
        let erosion = EROSION_ENTRIES
            .iter()
            .map(|&entry| {
                (
                    entry,
                    pipeline("terragen erosion", &erosion_layout, EROSION_SHADER, entry),
                )
            })
            .collect();
        Self {
            nodes,
            nodes_layout,
            erosion_layout,
            erosion,
        }
    }
}

/// A node's field while the GPU path runs: on the GPU, or read back to the CPU for a node only
/// the CPU evaluates.
enum Resident {
    Gpu(wgpu::Buffer),
    Cpu(Field),
}

struct Run<'a> {
    jobs: &'a mut GpuJobs,
    device: wgpu::Device,
    queue: wgpu::Queue,
    kernels: Kernels,
    region: Rect,
    empty: wgpu::Buffer,
    /// Distinct buffers for an erosion's unused writable bindings, which may not alias.
    spare: [wgpu::Buffer; 5],
}

impl Run<'_> {
    fn cells(&self) -> u64 {
        (self.region.width * self.region.height) as u64
    }

    fn buffer(&self, floats: u64) -> wgpu::Buffer {
        self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("terragen field"),
            size: (floats * 4).max(4),
            usage: wgpu::BufferUsages::STORAGE
                | wgpu::BufferUsages::COPY_SRC
                | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    fn upload(&self, field: &Field) -> wgpu::Buffer {
        self.device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("terragen field"),
                contents: bytemuck::cast_slice(&field.data),
                usage: wgpu::BufferUsages::STORAGE
                    | wgpu::BufferUsages::COPY_SRC
                    | wgpu::BufferUsages::COPY_DST,
            })
    }

    fn download(&self, buffer: &wgpu::Buffer) -> Result<Field, String> {
        let bytes = self.jobs.read_buffer(buffer, self.cells() * 4)?;
        Ok(Field {
            origin: (self.region.x, self.region.z),
            width: self.region.width,
            height: self.region.height,
            data: bytemuck::cast_slice(&bytes).to_vec(),
        })
    }

    fn groups(&self) -> (u32, u32) {
        (
            (self.region.width as u32).div_ceil(8),
            (self.region.height as u32).div_ceil(8),
        )
    }

    /// One node kernel: `inputs` read, a new field written.
    fn node(&self, params: NodeParams, inputs: [Option<&wgpu::Buffer>; 3]) -> wgpu::Buffer {
        let out = self.buffer(self.cells());
        let uniform = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("terragen node"),
                contents: bytemuck::bytes_of(&params),
                usage: wgpu::BufferUsages::UNIFORM,
            });
        let input = |k: usize| inputs[k].unwrap_or(&self.empty).as_entire_binding();
        let group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("terragen node"),
            layout: &self.kernels.nodes_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: input(0),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: input(1),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: input(2),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: out.as_entire_binding(),
                },
            ],
        });
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("terragen node"),
            });
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("terragen node"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.kernels.nodes);
            pass.set_bind_group(0, &group, &[]);
            let (x, z) = self.groups();
            pass.dispatch_workgroups(x, z, 1);
        }
        self.queue.submit([encoder.finish()]);
        out
    }

    /// Erosion: `steps` of `entries`, each a dispatch over every cell, submitted a step at a
    /// time so no one submission runs long.
    fn erode(
        &self,
        buffers: &[&wgpu::Buffer; 8],
        params: ErosionParams,
        start: &[&str],
        entries: &[&str],
        steps: u32,
        end: &[&str],
    ) -> Result<(), String> {
        let uniform = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("terragen erosion"),
                contents: bytemuck::bytes_of(&params),
                usage: wgpu::BufferUsages::UNIFORM,
            });
        let mut entries_list = vec![wgpu::BindGroupEntry {
            binding: 0,
            resource: uniform.as_entire_binding(),
        }];
        for (k, buffer) in buffers.iter().enumerate() {
            entries_list.push(wgpu::BindGroupEntry {
                binding: k as u32 + 1,
                resource: buffer.as_entire_binding(),
            });
        }
        let group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("terragen erosion"),
            layout: &self.kernels.erosion_layout,
            entries: &entries_list,
        });
        let (x, z) = self.groups();
        let dispatch = |names: &[&str]| {
            let mut encoder = self
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("terragen erosion"),
                });
            for name in names {
                let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                    label: Some(name),
                    timestamp_writes: None,
                });
                pass.set_pipeline(&self.kernels.erosion[name]);
                pass.set_bind_group(0, &group, &[]);
                pass.dispatch_workgroups(x, z, 1);
            }
            self.queue.submit([encoder.finish()]);
        };
        dispatch(start);
        for _ in 0..steps {
            dispatch(entries);
            self.jobs.wait()?;
        }
        dispatch(end);
        Ok(())
    }
}

/// The base of a node kernel's parameters for this graph and region.
fn params(graph: &Graph, region: Rect, kind: u32, seed: u32) -> NodeParams {
    NodeParams {
        origin: [region.x as i32, region.z as i32],
        size: [region.width as u32, region.height as u32],
        kind,
        seed,
        samples_x: graph.samples_x(),
        spacing: graph.spacing(),
        range: graph.height_range,
        depth_ratio: graph.tiles.1 as f32 / graph.tiles.0 as f32,
        ..Default::default()
    }
}

/// `wanted` nodes over `rect` (clipped to the terrain), evaluated on `jobs`' GPU.
pub fn fields_on_gpu(
    prepared: &Prepared,
    jobs: &mut GpuJobs,
    rect: Rect,
    wanted: &[&str],
) -> Result<HashMap<String, Field>, String> {
    jobs.begin()?;
    let graph = prepared.graph();
    let terrain = graph.terrain_rect();
    let target = rect.intersect(terrain);
    for name in wanted {
        if !graph.nodes.iter().any(|n| n.name == *name) {
            return Err(format!("no node `{name}`"));
        }
    }
    let needs = graph.needs(wanted, false);
    let margin = needs.iter().flatten().copied().max().unwrap_or(0);
    let region = target.grow(margin).intersect(terrain);
    let device = jobs.device().clone();
    let queue = jobs.queue().clone();
    let kernels = jobs.kept(|device, _| Kernels::new(device)).clone();
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let empty = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("terragen empty"),
        size: 4,
        usage: wgpu::BufferUsages::STORAGE,
        mapped_at_creation: false,
    });
    let spare = std::array::from_fn(|_| {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("terragen spare"),
            size: 4,
            usage: wgpu::BufferUsages::STORAGE,
            mapped_at_creation: false,
        })
    });
    let run = Run {
        jobs,
        device,
        queue,
        kernels,
        region,
        empty,
        spare,
    };
    let mut fields: HashMap<&str, Resident> = HashMap::new();
    for (index, node) in graph.nodes.iter().enumerate() {
        if needs[index].is_none() {
            continue;
        }
        let resident = gpu_node(prepared, &run, index, &mut fields)?;
        fields.insert(node.name.as_str(), resident);
    }
    let mut out = HashMap::new();
    for name in wanted {
        let field = match &fields[name] {
            Resident::Gpu(buffer) => run.download(buffer)?,
            Resident::Cpu(field) => field.clone(),
        };
        out.insert((*name).to_owned(), field.window(target));
    }
    if let Some(error) = pollster::block_on(scope.pop()) {
        return Err(format!("the generator's GPU path failed: {error}"));
    }
    Ok(out)
}

/// One node on the GPU, or on the CPU with its inputs read back.
fn gpu_node<'g>(
    prepared: &'g Prepared,
    run: &Run<'_>,
    index: usize,
    fields: &mut HashMap<&'g str, Resident>,
) -> Result<Resident, String> {
    let graph = prepared.graph();
    let node = &graph.nodes[index];
    let region = run.region;
    let seed = graph.seed.wrapping_add(index as u32 * 1_000_003);
    // An input on the GPU, uploaded if it had been read back.
    let gpu = |name: &str| -> wgpu::Buffer {
        match fields.get(name) {
            Some(Resident::Gpu(buffer)) => buffer.clone(),
            Some(Resident::Cpu(field)) => run.upload(field),
            None => unreachable!("checked: an earlier node"),
        }
    };
    let base = |kind| params(graph, region, kind, seed);
    use Op::*;
    let out = match &node.op {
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
            let flag = match node.op {
                Fbm { .. } => 0,
                Billow { .. } => 1,
                _ => 2,
            };
            run.node(
                NodeParams {
                    count: *octaves,
                    flag,
                    a: [*frequency, *lacunarity, *gain, 0.0],
                    ..base(kind::FRACTAL)
                },
                [None; 3],
            )
        }
        Worley { frequency, jitter } => run.node(
            NodeParams {
                a: [*frequency, *jitter, 0.0, 0.0],
                ..base(kind::WORLEY)
            },
            [None; 3],
        ),
        Constant(value) => run.node(
            NodeParams {
                a: [*value, 0.0, 0.0, 0.0],
                ..base(kind::CONSTANT)
            },
            [None; 3],
        ),
        Ramp { from, to } => run.node(
            NodeParams {
                a: [from.0, from.1, to.0, to.1],
                ..base(kind::RAMP)
            },
            [None; 3],
        ),
        IslandFalloff { radius, power } => run.node(
            NodeParams {
                a: [*radius, *power, 0.0, 0.0],
                ..base(kind::ISLAND)
            },
            [None; 3],
        ),
        Mountain {
            center,
            radius,
            height,
        } => run.node(
            NodeParams {
                a: [center.0, center.1, *radius, *height],
                ..base(kind::MOUNTAIN)
            },
            [None; 3],
        ),
        Crater {
            center,
            radius,
            depth,
            rim,
        } => run.node(
            NodeParams {
                a: [center.0, center.1, *radius, *depth],
                b: [*rim, 0.0, 0.0, 0.0],
                ..base(kind::CRATER)
            },
            [None; 3],
        ),
        Plateau {
            input,
            height,
            sharpness,
        } => {
            let a = gpu(input);
            run.node(
                NodeParams {
                    a: [*height, *sharpness, 0.0, 0.0],
                    ..base(kind::PLATEAU)
                },
                [Some(&a), None, None],
            )
        }
        Add { a, b } | Subtract { a, b } | Multiply { a, b } | Max { a, b } | Min { a, b } => {
            let k = match node.op {
                Add { .. } => kind::ADD,
                Subtract { .. } => kind::SUBTRACT,
                Multiply { .. } => kind::MULTIPLY,
                Max { .. } => kind::MAX,
                _ => kind::MIN,
            };
            let (a, b) = (gpu(a), gpu(b));
            run.node(base(k), [Some(&a), Some(&b), None])
        }
        Lerp { a, b, t } => {
            let (a, b, t) = (gpu(a), gpu(b), gpu(t));
            run.node(base(kind::LERP), [Some(&a), Some(&b), Some(&t)])
        }
        Mask {
            input,
            mask,
            otherwise,
        } => {
            let (a, m, o) = (gpu(input), gpu(mask), gpu(otherwise));
            run.node(base(kind::MASK), [Some(&a), Some(&m), Some(&o)])
        }
        Scale {
            input,
            scale,
            offset,
        } => {
            let a = gpu(input);
            run.node(
                NodeParams {
                    a: [*scale, *offset, 0.0, 0.0],
                    ..base(kind::SCALE)
                },
                [Some(&a), None, None],
            )
        }
        Terrace {
            input,
            steps,
            sharpness,
        } => {
            let a = gpu(input);
            run.node(
                NodeParams {
                    a: [(*steps).max(1) as f32, *sharpness, 0.0, 0.0],
                    ..base(kind::TERRACE)
                },
                [Some(&a), None, None],
            )
        }
        Curve { input, points } if points.len() <= 8 => {
            let a = gpu(input);
            let mut packed = [0.0f32; 16];
            for (k, (x, y)) in points.iter().enumerate() {
                packed[2 * k] = *x;
                packed[2 * k + 1] = *y;
            }
            let quarter = |k: usize| [packed[k], packed[k + 1], packed[k + 2], packed[k + 3]];
            run.node(
                NodeParams {
                    count: points.len() as u32,
                    a: quarter(0),
                    b: quarter(4),
                    c: quarter(8),
                    d: quarter(12),
                    ..base(kind::CURVE)
                },
                [Some(&a), None, None],
            )
        }
        Blur { input, radius } => {
            let a = gpu(input);
            let across = run.node(
                NodeParams {
                    count: *radius,
                    ..base(kind::BLUR_X)
                },
                [Some(&a), None, None],
            );
            run.node(
                NodeParams {
                    count: *radius,
                    ..base(kind::BLUR_Z)
                },
                [Some(&across), None, None],
            )
        }
        Clamp { input, min, max } => {
            let a = gpu(input);
            run.node(
                NodeParams {
                    a: [*min, *max, 0.0, 0.0],
                    ..base(kind::CLAMP)
                },
                [Some(&a), None, None],
            )
        }
        Level {
            input,
            in_min,
            in_max,
            out_min,
            out_max,
        } => {
            let a = gpu(input);
            run.node(
                NodeParams {
                    a: [*in_min, *in_max, *out_min, *out_max],
                    ..base(kind::LEVEL)
                },
                [Some(&a), None, None],
            )
        }
        Wear { before, eroded } | Deposition { before, eroded } => {
            let k = match node.op {
                Wear { .. } => kind::WEAR,
                _ => kind::DEPOSITION,
            };
            let (a, b) = (gpu(before), gpu(eroded));
            run.node(base(k), [Some(&a), Some(&b), None])
        }
        Height {
            input,
            min,
            max,
            blend,
        } => {
            let a = gpu(input);
            run.node(
                NodeParams {
                    a: [*min, *max, *blend, 0.0],
                    ..base(kind::HEIGHT)
                },
                [Some(&a), None, None],
            )
        }
        Slope {
            input,
            min,
            max,
            blend,
        } => {
            let a = gpu(input);
            run.node(
                NodeParams {
                    a: [*min, *max, *blend, 0.0],
                    ..base(kind::SLOPE)
                },
                [Some(&a), None, None],
            )
        }
        Curvature { input } => {
            let a = gpu(input);
            run.node(base(kind::CURVATURE), [Some(&a), None, None])
        }
        DomainWarp {
            input,
            frequency,
            strength,
            curl,
        } => {
            let a = gpu(input);
            run.node(
                NodeParams {
                    flag: u32::from(*curl),
                    a: [*frequency, strength.abs() * graph.samples_x(), 0.0, 0.0],
                    ..base(kind::WARP)
                },
                [Some(&a), None, None],
            )
        }
        FlowAccumulation { input } => {
            let flow = prepared
                .flow(input)
                .ok_or_else(|| format!("no water was routed over `{input}`"))?;
            run.upload(&flow.over(region))
        }
        RiverCarve {
            input,
            threshold,
            depth,
        } => {
            let flow = prepared
                .flow(input)
                .ok_or_else(|| format!("no water was routed over `{input}`"))?;
            let (a, f) = (gpu(input), run.upload(&flow.over(region)));
            run.node(
                NodeParams {
                    a: [*threshold, *depth, 0.0, 0.0],
                    ..base(kind::RIVER)
                },
                [Some(&a), Some(&f), None],
            )
        }
        ThermalErosion {
            input,
            iterations,
            angle,
        } => {
            let n = run.cells();
            let ground = run.buffer(n);
            let source = gpu(input);
            let mut encoder = run
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
            encoder.copy_buffer_to_buffer(&source, 0, &ground, 0, n * 4);
            run.queue.submit([encoder.finish()]);
            let (sends, next) = (run.buffer(n * 6), run.buffer(n));
            let talus = crate::math::tan(angle.to_radians()) * graph.spacing() / graph.height_range;
            let params = ErosionParams {
                size: [region.width as u32, region.height as u32],
                a: [talus, 0.0, 0.0, 0.0],
                ..Default::default()
            };
            // Each step reads `ground` and writes `next`, then the two swap places.
            let (mut a, mut b) = (ground, next);
            for _ in 0..*iterations {
                run.erode(
                    &[
                        &a,
                        &sends,
                        &b,
                        &run.spare[0],
                        &run.spare[1],
                        &run.spare[2],
                        &run.spare[3],
                        &run.spare[4],
                    ],
                    params,
                    &[],
                    &["thermal_sends", "thermal_gather"],
                    1,
                    &[],
                )?;
                std::mem::swap(&mut a, &mut b);
            }
            a
        }
        HydraulicErosion { input, settings } => {
            let n = run.cells();
            let ground = run.buffer(n);
            let source = gpu(input);
            let mut encoder = run
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
            encoder.copy_buffer_to_buffer(&source, 0, &ground, 0, n * 4);
            run.queue.submit([encoder.finish()]);
            let buffers = [
                ground,
                run.buffer(n),
                run.buffer(n),
                run.buffer(n * 4),
                run.buffer(n * 4),
                run.buffer(n),
                run.buffer(n),
                run.buffer(n * 2),
            ];
            let params = ErosionParams {
                size: [region.width as u32, region.height as u32],
                a: [
                    settings.rain,
                    settings.evaporation,
                    settings.capacity,
                    settings.dissolve,
                ],
                b: [
                    settings.deposit,
                    settings.step,
                    graph.spacing(),
                    graph.height_range,
                ],
                ..Default::default()
            };
            let refs = [
                &buffers[0],
                &buffers[1],
                &buffers[2],
                &buffers[3],
                &buffers[4],
                &buffers[5],
                &buffers[6],
                &buffers[7],
            ];
            run.erode(
                &refs,
                params,
                &["hydraulic_start"],
                &[
                    "hydraulic_rain",
                    "hydraulic_flux",
                    "hydraulic_water",
                    "hydraulic_speed",
                    "hydraulic_erode",
                    "hydraulic_settle",
                    "hydraulic_leaving",
                    "hydraulic_transport",
                    "hydraulic_finish",
                ],
                settings.iterations,
                &["hydraulic_done"],
            )?;
            let [ground, ..] = buffers;
            ground
        }
        // The rest on the CPU: its inputs read back, its own evaluation, uploaded again.
        _ => {
            let mut cpu_fields: HashMap<&str, Field> = HashMap::new();
            for input in Graph::inputs(&node.op) {
                let field = match fields.get(input) {
                    Some(Resident::Gpu(buffer)) => run.download(buffer)?,
                    Some(Resident::Cpu(field)) => field.clone(),
                    None => unreachable!("checked: an earlier node"),
                };
                cpu_fields.insert(input, field);
            }
            return Ok(Resident::Cpu(prepared.cpu_node(
                index,
                region,
                &cpu_fields,
            )?));
        }
    };
    Ok(Resident::Gpu(out))
}

/// The preview's fields over `rect`: on the GPU where `device` says so and the machine has one,
/// on the CPU otherwise. With `verify`, both run and the GPU's are held to the CPU's within
/// [`TOLERANCE`] (the CPU's are returned either way).
pub fn preview(
    prepared: &Prepared,
    rect: Rect,
    wanted: &[&str],
    device: ToolDevice,
    verify: bool,
) -> Result<(HashMap<String, Field>, Ran), String> {
    let compare = |gpu: &HashMap<String, Field>, cpu: &HashMap<String, Field>| {
        for (name, field) in cpu {
            let other = gpu
                .get(name)
                .ok_or_else(|| format!("no `{name}` from the GPU"))?;
            ackee_gpu_jobs::within(&other.data, &field.data, TOLERANCE)
                .map_err(|e| format!("`{name}`: {e}"))?;
        }
        Ok(())
    };
    let task = Task {
        name: "terrain preview",
        equivalence: Equivalence::Within(TOLERANCE),
        compare: &compare,
    };
    let mut failure = None;
    let result = ackee_gpu_jobs::run(
        device,
        verify,
        &task,
        |jobs| fields_on_gpu(prepared, jobs, rect, wanted),
        || match prepared.fields(rect, wanted) {
            Ok(fields) => fields,
            Err(error) => {
                failure = Some(error);
                HashMap::new()
            }
        },
    )?;
    match failure {
        Some(error) => Err(error),
        None => Ok(result),
    }
}

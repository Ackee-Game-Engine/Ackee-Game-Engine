//! Smoke and simple fluids on grids, and neighbour queries (76c).
//!
//! [`Smoke`] is a cell-centred grid of velocity, density and temperature, 2D (one cell deep) or
//! 3D. A step adds the source's density and heat, lifts by buoyancy, advects everything
//! semi-Lagrangian, and projects the velocity free of divergence with Jacobi iterations. The
//! Full tier runs it on the GPU (`grid.wgsl`, one kernel a stage, every step in one submission);
//! [`Smoke::step_cpu`] is the reference, the same stages with the same arithmetic in the same
//! order, and the tests hold the GPU's smoke column to the CPU's reference images.
//!
//! [`neighbours_cpu`] and [`neighbours_gpu`] find each particle's neighbours within a radius --
//! the query fluids and flocking build on -- through a grid of cells one radius wide, built on
//! the GPU with a count, a prefix sum and a scatter.
//!
//! Depth-buffer collision for GPU particles is Phase 41c's, on the Full tier already. On the
//! Downlevel tier, which has no compute grids, a grid emitter lowers to CPU particles at
//! [`GridDesc::downlevel_fraction`](crate::GridDesc::downlevel_fraction) of its count
//! ([`crate::effect::lower`]).

use crate::GridDesc;

/// The step's settings: the grid and its source.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SmokeSettings {
    pub cells: [u32; 3],
    pub cell_size: f32,
    pub buoyancy: f32,
    pub dissipation: f32,
    pub iterations: u32,
    /// The source's centre, in cells.
    pub source: [f32; 3],
    /// The source's radius, in cells.
    pub source_radius: f32,
    /// Density and heat the source adds a second.
    pub density_rate: f32,
    pub heat_rate: f32,
}

impl SmokeSettings {
    /// A column rising from a source near the floor's middle.
    pub fn column(grid: &GridDesc) -> Self {
        let [nx, _, nz] = grid.cells;
        Self {
            cells: grid.cells,
            cell_size: grid.cell_size,
            buoyancy: grid.buoyancy,
            dissipation: grid.dissipation,
            iterations: grid.iterations,
            source: [(nx as f32 - 1.0) * 0.5, 2.0, (nz as f32 - 1.0) * 0.5],
            source_radius: (nx as f32 * 0.12).max(1.5),
            density_rate: 4.0,
            heat_rate: 3.0,
        }
    }

    pub fn count(&self) -> usize {
        self.cells.iter().map(|&n| n.max(1) as usize).product()
    }
}

/// A grid's fields.
#[derive(Debug, Clone, PartialEq)]
pub struct Smoke {
    pub settings: SmokeSettings,
    pub velocity: Vec<[f32; 3]>,
    /// Density and temperature.
    pub scalars: Vec<[f32; 2]>,
}

type V3 = [f32; 3];

fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn add(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn scale(a: V3, s: f32) -> V3 {
    [a[0] * s, a[1] * s, a[2] * s]
}
fn lerp3(a: V3, b: V3, f: f32) -> V3 {
    add(a, scale(sub(b, a), f))
}
fn lerp2(a: [f32; 2], b: [f32; 2], f: f32) -> [f32; 2] {
    [a[0] + (b[0] - a[0]) * f, a[1] + (b[1] - a[1]) * f]
}

/// The step's uniform (`Params` in `grid.wgsl`).
#[repr(C)]
#[derive(Debug, Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Params {
    cells: [u32; 4],
    step: [f32; 4],
    source: [f32; 4],
    rates: [f32; 4],
}

impl Smoke {
    pub fn new(settings: SmokeSettings) -> Self {
        let n = settings.count();
        Self {
            settings,
            velocity: vec![[0.0; 3]; n],
            scalars: vec![[0.0; 2]; n],
        }
    }

    fn dims(&self) -> [i32; 3] {
        self.settings.cells.map(|n| n.max(1) as i32)
    }

    fn cell_of(&self, i: usize) -> [i32; 3] {
        let [nx, ny, _] = self.dims();
        let i = i as i32;
        [i % nx, (i / nx) % ny, i / (nx * ny)]
    }

    fn index_of(&self, c: [i32; 3]) -> usize {
        let [nx, ny, _] = self.dims();
        (c[0] + nx * (c[1] + ny * c[2])) as usize
    }

    fn inside(&self, c: [i32; 3]) -> bool {
        let n = self.dims();
        (0..3).all(|k| c[k] >= 0 && c[k] < n[k])
    }

    fn sample<T: Copy>(&self, field: &[T], p: V3, lerp: impl Fn(T, T, f32) -> T) -> T {
        let n = self.dims();
        let q: V3 = std::array::from_fn(|k| p[k].clamp(0.0, n[k] as f32 - 1.0));
        let base: [i32; 3] = std::array::from_fn(|k| q[k].floor() as i32);
        let top: [i32; 3] = std::array::from_fn(|k| (base[k] + 1).min(n[k] - 1));
        let f: V3 = std::array::from_fn(|k| q[k] - q[k].floor());
        let at = |x: i32, y: i32, z: i32| field[self.index_of([x, y, z])];
        let x00 = lerp(
            at(base[0], base[1], base[2]),
            at(top[0], base[1], base[2]),
            f[0],
        );
        let x10 = lerp(
            at(base[0], top[1], base[2]),
            at(top[0], top[1], base[2]),
            f[0],
        );
        let x01 = lerp(
            at(base[0], base[1], top[2]),
            at(top[0], base[1], top[2]),
            f[0],
        );
        let x11 = lerp(
            at(base[0], top[1], top[2]),
            at(top[0], top[1], top[2]),
            f[0],
        );
        let y0 = lerp(x00, x10, f[1]);
        let y1 = lerp(x01, x11, f[1]);
        lerp(y0, y1, f[2])
    }

    /// One step of `dt` seconds on the CPU: the reference the GPU is held to.
    pub fn step_cpu(&mut self, dt: f32) {
        let s = self.settings;
        let n = self.velocity.len();
        let h = s.cell_size;
        // Forces: the source, then buoyancy.
        for i in 0..n {
            let c = self.cell_of(i).map(|x| x as f32);
            let d = sub(c, s.source);
            let mut sc = self.scalars[i];
            if d[0] * d[0] + d[1] * d[1] + d[2] * d[2] <= s.source_radius * s.source_radius {
                sc[0] += s.density_rate * dt;
                sc[1] += s.heat_rate * dt;
            }
            self.scalars[i] = sc;
            self.velocity[i][1] += s.buoyancy * sc[1] * dt;
        }
        // Advection.
        let keep = 1.0 / (1.0 + dt * s.dissipation);
        let mut velocity_b = vec![[0.0; 3]; n];
        let mut scalars_b = vec![[0.0; 2]; n];
        for i in 0..n {
            let c = self.cell_of(i).map(|x| x as f32);
            let back = sub(c, scale(self.velocity[i], dt / h));
            velocity_b[i] = self.sample(&self.velocity, back, lerp3);
            let sc = self.sample(&self.scalars, back, lerp2);
            scalars_b[i] = [sc[0] * keep, sc[1] * keep];
        }
        // Divergence.
        let velocity_at = |c: [i32; 3]| -> V3 {
            if self.inside(c) {
                velocity_b[self.index_of(c)]
            } else {
                [0.0; 3]
            }
        };
        let offset = |c: [i32; 3], d: [i32; 3]| [c[0] + d[0], c[1] + d[1], c[2] + d[2]];
        let mut divergence = vec![0.0f32; n];
        for (i, out) in divergence.iter_mut().enumerate() {
            let c = self.cell_of(i);
            let dx = velocity_at(offset(c, [1, 0, 0]))[0] - velocity_at(offset(c, [-1, 0, 0]))[0];
            let dy = velocity_at(offset(c, [0, 1, 0]))[1] - velocity_at(offset(c, [0, -1, 0]))[1];
            let dz = velocity_at(offset(c, [0, 0, 1]))[2] - velocity_at(offset(c, [0, 0, -1]))[2];
            *out = (dx + dy + dz) / (2.0 * h);
        }
        // Pressure.
        let clamped = |c: [i32; 3], own: usize| {
            if self.inside(c) {
                self.index_of(c)
            } else {
                own
            }
        };
        let mut pressure = vec![0.0f32; n];
        let mut next = vec![0.0f32; n];
        for _ in 0..s.iterations {
            for (i, out) in next.iter_mut().enumerate() {
                let c = self.cell_of(i);
                let sum = pressure[clamped(offset(c, [-1, 0, 0]), i)]
                    + pressure[clamped(offset(c, [1, 0, 0]), i)]
                    + pressure[clamped(offset(c, [0, -1, 0]), i)]
                    + pressure[clamped(offset(c, [0, 1, 0]), i)]
                    + pressure[clamped(offset(c, [0, 0, -1]), i)]
                    + pressure[clamped(offset(c, [0, 0, 1]), i)];
                *out = (sum - divergence[i] * h * h) / 6.0;
            }
            pressure.copy_from_slice(&next);
        }
        // Projection.
        let mut projected = vec![[0.0; 3]; n];
        for (i, out) in projected.iter_mut().enumerate() {
            let c = self.cell_of(i);
            let gx = pressure[clamped(offset(c, [1, 0, 0]), i)]
                - pressure[clamped(offset(c, [-1, 0, 0]), i)];
            let gy = pressure[clamped(offset(c, [0, 1, 0]), i)]
                - pressure[clamped(offset(c, [0, -1, 0]), i)];
            let gz = pressure[clamped(offset(c, [0, 0, 1]), i)]
                - pressure[clamped(offset(c, [0, 0, -1]), i)];
            let twice = 2.0 * h;
            *out = sub(velocity_b[i], [gx / twice, gy / twice, gz / twice]);
        }
        self.velocity = projected;
        self.scalars = scalars_b;
    }

    /// `steps` steps of `dt` on the GPU, every stage of every step in one submission, then the
    /// fields read back.
    pub fn step_gpu(
        &mut self,
        jobs: &mut ackee_gpu_jobs::GpuJobs,
        dt: f32,
        steps: u32,
    ) -> Result<(), String> {
        jobs.begin()?;
        let s = self.settings;
        let n = self.velocity.len();
        let params = Params {
            cells: [
                s.cells[0].max(1),
                s.cells[1].max(1),
                s.cells[2].max(1),
                n as u32,
            ],
            step: [dt, s.cell_size, s.buoyancy, s.dissipation],
            source: [s.source[0], s.source[1], s.source[2], s.source_radius],
            rates: [s.density_rate, s.heat_rate, 0.0, 0.0],
        };
        let velocity: Vec<[f32; 4]> = self
            .velocity
            .iter()
            .map(|v| [v[0], v[1], v[2], 0.0])
            .collect();
        let scalars: Vec<[f32; 4]> = self
            .scalars
            .iter()
            .map(|v| [v[0], v[1], 0.0, 0.0])
            .collect();
        let vec4s = (n * 16) as u64;
        let floats = (n * 4) as u64;
        for (what, size) in [
            ("velocity", vec4s),
            ("scalars", vec4s),
            ("pressure", floats),
        ] {
            jobs.check_buffer(&format!("the smoke grid's {what}"), size, true)?;
        }
        let kernels = Kernels::new(
            jobs,
            "fx smoke",
            include_str!("grid.wgsl"),
            &[
                Slot::Uniform(bytemuck::bytes_of(&params)),
                Slot::Storage(Some(bytemuck::cast_slice(&velocity)), vec4s),
                Slot::Storage(None, vec4s),
                Slot::Storage(Some(bytemuck::cast_slice(&scalars)), vec4s),
                Slot::Storage(None, vec4s),
                Slot::Storage(None, floats),
                Slot::Storage(None, floats),
                Slot::Storage(None, floats),
            ],
            &[
                "forces",
                "advect",
                "divergence_of",
                "jacobi",
                "swap_pressure",
                "project",
            ],
        )?;
        let groups = (n as u32).div_ceil(64);
        let mut encoder = jobs
            .device()
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("fx smoke"),
            });
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("fx smoke"),
                timestamp_writes: None,
            });
            pass.set_bind_group(0, &kernels.group, &[]);
            for _ in 0..steps {
                for stage in ["forces", "advect", "divergence_of"] {
                    kernels.dispatch(&mut pass, stage, groups);
                }
                for _ in 0..s.iterations {
                    kernels.dispatch(&mut pass, "jacobi", groups);
                    kernels.dispatch(&mut pass, "swap_pressure", groups);
                }
                kernels.dispatch(&mut pass, "project", groups);
            }
        }
        jobs.submit([encoder.finish()]);
        jobs.wait()?;
        let velocity = jobs.read_buffer(&kernels.buffers[1], vec4s)?;
        let scalars = jobs.read_buffer(&kernels.buffers[3], vec4s)?;
        let velocity: &[[f32; 4]] = bytemuck::cast_slice(&velocity);
        let scalars: &[[f32; 4]] = bytemuck::cast_slice(&scalars);
        self.velocity = velocity.iter().map(|v| [v[0], v[1], v[2]]).collect();
        self.scalars = scalars.iter().map(|v| [v[0], v[1]]).collect();
        Ok(())
    }

    /// The smoke seen from the front: density summed through z, as light absorbed, one byte a
    /// cell from the top row down (the column rises up the image).
    pub fn image(&self) -> GrayImage {
        let [nx, ny, nz] = self.dims();
        let mut pixels = Vec::with_capacity((nx * ny) as usize);
        for y in (0..ny).rev() {
            for x in 0..nx {
                let mut sum = 0.0f32;
                for z in 0..nz {
                    sum += self.scalars[self.index_of([x, y, z])][0];
                }
                let absorbed = 1.0 - (-sum * self.settings.cell_size * 4.0).exp();
                pixels.push((absorbed.clamp(0.0, 1.0) * 255.0).round() as u8);
            }
        }
        GrayImage {
            width: nx as u32,
            height: ny as u32,
            pixels,
        }
    }

    /// Total density in the grid.
    pub fn mass(&self) -> f32 {
        self.scalars.iter().map(|s| s[0]).sum()
    }
}

/// An 8-bit grey image: the reference images the smoke tests compare against, kept as binary
/// PGM (`P5`) files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GrayImage {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

impl GrayImage {
    pub fn to_pgm(&self) -> Vec<u8> {
        let mut out = format!("P5\n{} {}\n255\n", self.width, self.height).into_bytes();
        out.extend_from_slice(&self.pixels);
        out
    }

    pub fn from_pgm(bytes: &[u8]) -> Result<Self, String> {
        let mut fields = Vec::new();
        let mut at = 0;
        while fields.len() < 4 {
            while at < bytes.len() && bytes[at].is_ascii_whitespace() {
                at += 1;
            }
            let start = at;
            while at < bytes.len() && !bytes[at].is_ascii_whitespace() {
                at += 1;
            }
            if start == at {
                return Err("a PGM header is cut short".into());
            }
            fields.push(String::from_utf8_lossy(&bytes[start..at]).into_owned());
        }
        if fields[0] != "P5" || fields[3] != "255" {
            return Err("not an 8-bit binary PGM".into());
        }
        let width: u32 = fields[1].parse().map_err(|_| "a bad PGM width")?;
        let height: u32 = fields[2].parse().map_err(|_| "a bad PGM height")?;
        let pixels = bytes[at + 1..].to_vec();
        if pixels.len() != (width * height) as usize {
            return Err("a PGM's pixels do not fill it".into());
        }
        Ok(Self {
            width,
            height,
            pixels,
        })
    }

    /// The largest difference between two images of one size, and how many pixels differ by
    /// more than `levels`.
    pub fn compare(&self, other: &Self, levels: u8) -> Result<(u8, usize), String> {
        if (self.width, self.height) != (other.width, other.height) {
            return Err(format!(
                "{}x{} against {}x{}",
                self.width, self.height, other.width, other.height
            ));
        }
        let mut worst = 0;
        let mut over = 0;
        for (a, b) in self.pixels.iter().zip(&other.pixels) {
            let d = a.abs_diff(*b);
            worst = worst.max(d);
            if d > levels {
                over += 1;
            }
        }
        Ok((worst, over))
    }
}

/// A buffer of a [`Kernels`] set: a uniform, or read-write storage of a size, uploaded from
/// bytes or zeroed.
enum Slot<'a> {
    Uniform(&'a [u8]),
    Storage(Option<&'a [u8]>, u64),
}

/// Several entry points of one module over one bind group of buffers that stay on the device:
/// what a simulation whose stages feed each other needs, where `run_kernel`'s one dispatch with
/// its upload and read-back does not fit.
struct Kernels {
    buffers: Vec<wgpu::Buffer>,
    group: wgpu::BindGroup,
    pipelines: Vec<(String, wgpu::ComputePipeline)>,
}

impl Kernels {
    fn new(
        jobs: &ackee_gpu_jobs::GpuJobs,
        label: &str,
        source: &str,
        slots: &[Slot<'_>],
        entries: &[&str],
    ) -> Result<Self, String> {
        use wgpu::util::DeviceExt;
        jobs.scoped(&format!("cannot build `{label}`"), |device| {
            let buffers: Vec<wgpu::Buffer> = slots
                .iter()
                .map(|slot| match slot {
                    Slot::Uniform(bytes) => {
                        device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                            label: Some(label),
                            contents: bytes,
                            usage: wgpu::BufferUsages::UNIFORM,
                        })
                    }
                    Slot::Storage(Some(bytes), _) => {
                        device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                            label: Some(label),
                            contents: bytes,
                            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
                        })
                    }
                    Slot::Storage(None, size) => device.create_buffer(&wgpu::BufferDescriptor {
                        label: Some(label),
                        size: (*size).max(16),
                        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
                        mapped_at_creation: false,
                    }),
                })
                .collect();
            let layout_entries: Vec<wgpu::BindGroupLayoutEntry> = slots
                .iter()
                .enumerate()
                .map(|(i, slot)| wgpu::BindGroupLayoutEntry {
                    binding: i as u32,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: match slot {
                            Slot::Uniform(_) => wgpu::BufferBindingType::Uniform,
                            Slot::Storage(..) => {
                                wgpu::BufferBindingType::Storage { read_only: false }
                            }
                        },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                })
                .collect();
            let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some(label),
                entries: &layout_entries,
            });
            let group_entries: Vec<wgpu::BindGroupEntry<'_>> = buffers
                .iter()
                .enumerate()
                .map(|(i, buffer)| wgpu::BindGroupEntry {
                    binding: i as u32,
                    resource: buffer.as_entire_binding(),
                })
                .collect();
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some(label),
                layout: &layout,
                entries: &group_entries,
            });
            let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some(label),
                source: wgpu::ShaderSource::Wgsl(std::borrow::Cow::Borrowed(source)),
            });
            let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(label),
                bind_group_layouts: &[Some(&layout)],
                immediate_size: 0,
            });
            let pipelines = entries
                .iter()
                .map(|entry| {
                    let pipeline =
                        device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                            label: Some(entry),
                            layout: Some(&pipeline_layout),
                            module: &module,
                            entry_point: Some(entry),
                            compilation_options: Default::default(),
                            cache: None,
                        });
                    ((*entry).to_owned(), pipeline)
                })
                .collect();
            Self {
                buffers,
                group,
                pipelines,
            }
        })
    }

    fn dispatch(&self, pass: &mut wgpu::ComputePass<'_>, entry: &str, groups: u32) {
        let (_, pipeline) = self
            .pipelines
            .iter()
            .find(|(name, _)| name == entry)
            .expect("an entry point the kernels were built with");
        pass.set_pipeline(pipeline);
        pass.dispatch_workgroups(groups, 1, 1);
    }
}

/// Each particle's neighbours within `radius`: how many, and the SPH-style density, sum of
/// `(r² - d²)³` over them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Neighbourhood {
    pub count: u32,
    pub density: f32,
}

/// The reference: every pair tested.
pub fn neighbours_cpu(positions: &[[f32; 3]], radius: f32) -> Vec<Neighbourhood> {
    let r2 = radius * radius;
    positions
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let mut count = 0;
            let mut density = 0.0f32;
            for (j, q) in positions.iter().enumerate() {
                if i == j {
                    continue;
                }
                let d = sub(*q, *p);
                let d2 = d[0] * d[0] + d[1] * d[1] + d[2] * d[2];
                if d2 < r2 {
                    count += 1;
                    let w = r2 - d2;
                    density += w * w * w;
                }
            }
            Neighbourhood { count, density }
        })
        .collect()
}

/// The GPU path: a grid of cells one radius wide over the particles' bounds, built and walked
/// on the device (`neighbours.wgsl`).
pub fn neighbours_gpu(
    jobs: &mut ackee_gpu_jobs::GpuJobs,
    positions: &[[f32; 3]],
    radius: f32,
) -> Result<Vec<Neighbourhood>, String> {
    jobs.begin()?;
    if positions.is_empty() {
        return Ok(Vec::new());
    }
    let mut low = positions[0];
    let mut high = positions[0];
    for p in positions {
        for k in 0..3 {
            low[k] = low[k].min(p[k]);
            high[k] = high[k].max(p[k]);
        }
    }
    let cells: [u32; 3] =
        std::array::from_fn(|k| (((high[k] - low[k]) / radius).floor() as u32 + 1).max(1));
    let cell_count = cells[0] * cells[1] * cells[2];
    #[repr(C)]
    #[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
    struct NParams {
        counts: [u32; 4],
        more: [u32; 4],
        origin_radius: [f32; 4],
    }
    let params = NParams {
        counts: [positions.len() as u32, cell_count, cells[0], cells[1]],
        more: [cells[2], 0, 0, 0],
        origin_radius: [low[0], low[1], low[2], radius],
    };
    let packed: Vec<[f32; 4]> = positions.iter().map(|p| [p[0], p[1], p[2], 0.0]).collect();
    let n = positions.len() as u64;
    let c = u64::from(cell_count);
    jobs.check_buffer("the neighbour grid", c * 4, true)?;
    let kernels = Kernels::new(
        jobs,
        "fx neighbours",
        include_str!("neighbours.wgsl"),
        &[
            Slot::Uniform(bytemuck::bytes_of(&params)),
            Slot::Storage(Some(bytemuck::cast_slice(&packed)), n * 16),
            Slot::Storage(None, c * 4),
            Slot::Storage(None, c * 4),
            Slot::Storage(None, c * 4),
            Slot::Storage(None, n * 4),
            Slot::Storage(None, n * 8),
        ],
        &["count_cells", "prefix", "scatter", "query"],
    )?;
    let groups = (positions.len() as u32).div_ceil(64);
    let mut encoder = jobs
        .device()
        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("fx neighbours"),
        });
    {
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("fx neighbours"),
            timestamp_writes: None,
        });
        pass.set_bind_group(0, &kernels.group, &[]);
        kernels.dispatch(&mut pass, "count_cells", groups);
        kernels.dispatch(&mut pass, "prefix", 1);
        kernels.dispatch(&mut pass, "scatter", groups);
        kernels.dispatch(&mut pass, "query", groups);
    }
    jobs.submit([encoder.finish()]);
    jobs.wait()?;
    let bytes = jobs.read_buffer(&kernels.buffers[6], n * 8)?;
    let results: &[[u32; 2]] = bytemuck::cast_slice(&bytes);
    Ok(results
        .iter()
        .map(|r| Neighbourhood {
            count: r[0],
            density: f32::from_bits(r[1]),
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pgm_round_trips() {
        let image = GrayImage {
            width: 3,
            height: 2,
            pixels: vec![0, 10, 20, 30, 40, 255],
        };
        assert_eq!(GrayImage::from_pgm(&image.to_pgm()).unwrap(), image);
    }

    #[test]
    fn a_cpu_column_rises_and_keeps_its_walls() {
        let grid = GridDesc {
            cells: [16, 32, 1],
            ..Default::default()
        };
        let mut smoke = Smoke::new(SmokeSettings::column(&grid));
        let height = |smoke: &Smoke| {
            let (mut weighted, mut total) = (0.0f32, 0.0f32);
            for (i, s) in smoke.scalars.iter().enumerate() {
                weighted += s[0] * smoke.cell_of(i)[1] as f32;
                total += s[0];
            }
            weighted / total.max(1e-6)
        };
        for _ in 0..60 {
            smoke.step_cpu(1.0 / 30.0);
        }
        // The smoke's middle has risen above its source, and nothing is lost to the walls or
        // blown up.
        let risen = height(&smoke);
        assert!(
            risen > smoke.settings.source[1] + 1.0,
            "the smoke's middle is at {risen}"
        );
        assert!(smoke.mass() > 0.0);
        assert!(
            smoke
                .velocity
                .iter()
                .all(|v| v.iter().all(|x| x.is_finite()))
        );
    }

    #[test]
    fn neighbours_are_symmetric_on_the_cpu() {
        let positions: Vec<[f32; 3]> = (0..200)
            .map(|i| {
                let r = crate::cpu::random(i);
                let s = crate::cpu::random(i + 1000);
                let t = crate::cpu::random(i + 2000);
                [r * 2.0, s * 2.0, t * 2.0]
            })
            .collect();
        let found = neighbours_cpu(&positions, 0.3);
        let total: u32 = found.iter().map(|n| n.count).sum();
        assert_eq!(total % 2, 0, "every pair is counted from both ends");
    }
}

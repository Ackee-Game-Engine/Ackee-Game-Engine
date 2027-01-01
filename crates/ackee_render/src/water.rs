//! Water surfaces (Phase 52c): each body's mesh, lifted on the GPU by the same Gerstner waves
//! `ackee_water` evaluates for gameplay, and shaded in a pass of its own after the opaque
//! scene (`shaders/water.wgsl`), in a bind group of its own.
//!
//! On the Full tier the pass first copies the lit scene, and the water refracts it, absorbs it
//! over the depth it crosses (read from the depth buffer, bound read-only) and adds foam along
//! the shore; the Downlevel tier blends the water over the scene, as opaque as the body's depth
//! makes it. A scene without water records no pass at all.
//!
//! On the Full tier an ocean also wears the FFT ocean (Phase 52b, `shaders/water_fft.wgsl`): its
//! spectrum's short waves above the Gerstner band, three tiles evolved and transformed on the
//! GPU each frame in a pass of their own, sampled by the surface for displacement near the
//! camera, slopes and folding. Visual only: no query reads them.

use std::sync::Arc;

use ackee_core::math::{Mat4, Vec3};
use ackee_ecs::Component;
use ackee_water::body::weather_scale;
use ackee_water::mesh::SurfaceMesh;
use ackee_water::spectrum::{CASCADES, FFT_SIZE, REPEAT, Spectrum};
use ackee_water::{Shape, WaterBody, WaveSettings, Waves};
use bytemuck::{Pod, Zeroable};

/// Waves the shader evaluates at most (`MAX_WAVES` in `water.wgsl`).
pub const MAX_WAVES: usize = 32;

/// What the renderer draws of a water body: the engine gives an entity one, and moves its
/// clock on every frame.
#[derive(Debug, Clone)]
pub struct WaterSurface {
    pub body: Arc<WaterBody>,
    pub waves: Arc<Waves>,
    pub mesh: Arc<SurfaceMesh>,
    /// The waves' time, seconds: the physics' water clock, so what is drawn is what floats.
    pub time: f64,
    /// The weather's wind the waves were made for, when they follow it.
    pub wind: Option<f32>,
    /// How hard rain is falling on it, 0 to 1: the rings drops make (Phase 52g).
    pub rain: f32,
    /// How far above its mesh it is drawn: the body's level from the one the mesh was made at,
    /// so water that rises and drains keeps its mesh (ABI 1.61).
    pub lift: f32,
    /// What pours into it, in the air (ABI 1.61).
    pub falls: Option<Arc<SurfaceMesh>>,
    /// The levels the surface's and the falls' meshes were made for.
    made_at: [f32; 2],
    spacing: f32,
}

impl Component for WaterSurface {}

impl WaterSurface {
    pub fn new(body: WaterBody, spacing: f32) -> Self {
        let mesh = ackee_water::mesh::surface_mesh(&body, spacing);
        let waves = body.wave_set();
        let level = body.level;
        let mut surface = Self {
            body: Arc::new(body),
            waves: Arc::new(waves),
            mesh: Arc::new(mesh),
            time: 0.0,
            wind: None,
            rain: 0.0,
            lift: 0.0,
            falls: None,
            made_at: [level; 2],
            spacing,
        };
        surface.place(true);
        surface
    }

    /// Takes the body as it is now, making again only what changed of what is drawn.
    pub fn refresh(&mut self, body: &WaterBody) {
        if *self.body == *body {
            return;
        }
        let old = std::mem::replace(&mut self.body, Arc::new(body.clone()));
        if old.waves != body.waves {
            self.waves = Arc::new(body.wave_set_in(self.wind));
        }
        let poured = old.inflows != body.inflows;
        // Where water lands moves with the level, and the foam and the current with it.
        let moved = !body.inflows.is_empty() && (body.level - self.made_at[0]).abs() > 0.5;
        if old.shape != body.shape
            || old.flow_map != body.flow_map
            || old.flow_speed != body.flow_speed
            || poured
            || moved
        {
            self.mesh = Arc::new(ackee_water::mesh::surface_mesh(body, self.spacing));
            self.made_at[0] = body.level;
        }
        self.place(poured);
    }

    fn place(&mut self, poured: bool) {
        let level = self.body.level;
        self.lift = match self.body.shape {
            // Its mesh is at the heights of its spline, whatever its level.
            Shape::River { .. } => 0.0,
            // Its mesh is at 0.
            Shape::Ocean => level,
            _ => level - self.made_at[0],
        };
        if poured || (self.falls.is_some() && (level - self.made_at[1]).abs() > 0.1) {
            self.falls = ackee_water::mesh::falls(&self.body, level).map(Arc::new);
            self.made_at[1] = level;
        }
    }
}

/// A surface as the frame draws it, and what pours into it.
pub fn draws_of(surface: &WaterSurface, origin: Vec3) -> impl Iterator<Item = WaterDraw> + use<> {
    let falls = surface.falls.as_ref().map(|mesh| WaterDraw {
        surface: WaterSurface {
            mesh: mesh.clone(),
            waves: Arc::default(),
            lift: 0.0,
            falls: None,
            ..surface.clone()
        },
        origin,
        falling: true,
    });
    let water = WaterDraw {
        surface: surface.clone(),
        origin,
        falling: false,
    };
    std::iter::once(water).chain(falls)
}

/// Puts the lowest water first: nothing of water is in the depth buffer, so what is drawn last
/// is what is seen where two are in line, and that is nearly always the higher.
pub fn sort_draws(draws: &mut [WaterDraw]) {
    draws.sort_by(|a, b| {
        let level = |d: &WaterDraw| d.origin.y + d.surface.body.level;
        (a.falling, level(a))
            .partial_cmp(&(b.falling, level(b)))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, Pod, Zeroable)]
pub(crate) struct WaveGpu {
    a: [f32; 4],
    b: [f32; 4],
}

/// `WaterUniform` in `water.wgsl`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub(crate) struct WaterUniform {
    origin: [f32; 4],
    snap: [f32; 4],
    absorption: [f32; 4],
    scattering: [f32; 4],
    counts: [u32; 4],
    rain: [f32; 4],
    detail: [f32; 4],
    ripple: [f32; 4],
    fft: [f32; 4],
    dry: [f32; 4],
    inv_view_proj: [[f32; 4]; 4],
    waves: [WaveGpu; MAX_WAVES],
}

impl WaterUniform {
    /// A body's constants at a moment, its origin at `origin`, seen by a camera at `camera`
    /// whose inverse view-projection is `inv_view_proj`; `fft` is the FFT ocean's tiles when
    /// it wears them (zero otherwise).
    pub(crate) fn new(
        surface: &WaterSurface,
        origin: Vec3,
        camera: Vec3,
        inv_view_proj: Mat4,
        ripple: [f32; 4],
        fft: [f32; 4],
        dry: [f32; 4],
    ) -> Self {
        let mut waves = [WaveGpu::default(); MAX_WAVES];
        for (gpu, wave) in waves.iter_mut().zip(&surface.waves.waves) {
            // The phase at this time, reduced in f64 as the CPU reduces it.
            let phase = (f64::from(wave.phase) - f64::from(wave.omega) * surface.time)
                .rem_euclid(std::f64::consts::TAU);
            *gpu = WaveGpu {
                a: [wave.direction[0], wave.direction[1], wave.k, wave.omega],
                b: [wave.amplitude, wave.steepness, phase as f32, 0.0],
            };
        }
        // The camera-following mesh moves in whole steps of its inner spacing, so its vertices
        // sample the same rest points while the camera moves within one.
        let follows = surface.mesh.follows_camera;
        let step = 1.0f32;
        let snap = [
            ((camera.x - origin.x) / step).floor() * step,
            ((camera.z - origin.z) / step).floor() * step,
        ];
        let body = &surface.body;
        Self {
            origin: [
                origin.x,
                origin.y + surface.lift,
                origin.z,
                if follows { 1.0 } else { 0.0 },
            ],
            snap: [
                snap[0],
                snap[1],
                step,
                surface
                    .body
                    .rest_level(camera.x - origin.x, camera.z - origin.z)
                    - surface.lift,
            ],
            absorption: [
                body.absorption[0],
                body.absorption[1],
                body.absorption[2],
                body.depth,
            ],
            scattering: [
                body.scattering[0],
                body.scattering[1],
                body.scattering[2],
                1.0,
            ],
            counts: [surface.waves.waves.len().min(MAX_WAVES) as u32, 0, 0, 0],
            // The rings' clock repeats every ten minutes, reduced in f64 like the waves' phase.
            rain: [
                surface.rain.clamp(0.0, 1.0),
                surface.time.rem_euclid(600.0) as f32,
                0.0,
                0.0,
            ],
            detail: detail_constants(&surface.waves),
            ripple,
            fft,
            dry,
            inv_view_proj: inv_view_proj.to_cols_array_2d(),
            waves,
        }
    }
}

/// The visual detail's constants (Phase 52b): how strong the ripples over the waves are, the
/// way the waves mostly run, and their significant height, which the crests' glow is scaled
/// by. Still water gets a faint ruffle and no glow.
fn detail_constants(waves: &Waves) -> [f32; 4] {
    let hs = waves.significant_height();
    let (mut x, mut z) = (0.0f32, 0.0f32);
    for wave in &waves.waves {
        x += wave.direction[0] * wave.amplitude;
        z += wave.direction[1] * wave.amplitude;
    }
    let direction = if x == 0.0 && z == 0.0 {
        0.0
    } else {
        z.atan2(x)
    };
    [(0.15 + hs * 0.5).min(1.0), direction, hs, 0.0]
}

/// A body's vertices as the pipeline reads them: position, flow, then foam.
fn vertex_data(mesh: &SurfaceMesh) -> Vec<[f32; 6]> {
    mesh.positions
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let f = mesh.flow.get(i).copied().unwrap_or_default();
            let foam = mesh.foam.get(i).copied().unwrap_or_default();
            [p[0], p[1], p[2], f[0], f[1], foam]
        })
        .collect()
}

/// Cells along each side of the ripple field (Phase 52e).
pub const RIPPLE_CELLS: u32 = 256;
/// Metres a ripple cell spans: the field is 64 m across, centred on the camera.
pub const RIPPLE_CELL: f32 = 0.25;
/// The most movers the field takes impulses from at once.
pub const MAX_MOVERS: usize = 32;
/// How fast a ripple runs, m/s (well inside the step's stability limit at 20 frames a second).
const RIPPLE_SPEED: f32 = 3.0;
/// What a step keeps of a cell's velocity: ripples die out over a few seconds.
const RIPPLE_DAMPING: f32 = 0.985;
/// Frames without a mover after which the field stops, and is cleared when it starts again.
const RIPPLE_QUIET_FRAMES: u32 = 600;

/// Something moving in the water that makes ripples (Phase 52e): a floating body, a swimmer.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct RippleMover {
    pub position: Vec3,
    pub velocity: Vec3,
    /// How wide a disturbance it makes, metres.
    pub radius: f32,
}

/// The movers in the water this frame. A world resource the engine fills; the renderer reads
/// it. Visual only: nothing reads the ripples back.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct WaterMovers(pub Vec<RippleMover>);

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, Pod, Zeroable)]
struct RippleStep {
    // xy: cells the field moved by since the last step (where each cell reads its old self)
    shift: [i32; 4],
    // x: seconds; y: speed; z: damping; w: how many movers
    params: [f32; 4],
    // xy: world XZ of the field's corner; z: metres a cell
    origin: [f32; 4],
    // xy: world XZ; z: radius; w: how hard it pushes
    movers: [[f32; 4]; MAX_MOVERS],
}

/// The ripple field (Full): a height and velocity per cell around the camera, stepped by the
/// wave equation once a frame on the GPU and kicked by the movers.
struct Ripples {
    textures: [(wgpu::Texture, wgpu::TextureView); 2],
    /// Which texture holds the latest state.
    current: usize,
    /// The field's corner, in cells.
    origin: Option<[i32; 2]>,
    pipeline: wgpu::ComputePipeline,
    uniform: wgpu::Buffer,
    last_time: Option<f64>,
    quiet: u32,
    /// The step this frame asks for, uploaded and waiting for [`WaterRenderer::step_ripples`].
    pending: bool,
}

impl Ripples {
    fn new(device: &wgpu::Device, module: &wgpu::ShaderModule) -> Self {
        let texture = |label| {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width: RIPPLE_CELLS,
                    height: RIPPLE_CELLS,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba16Float,
                usage: wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::STORAGE_BINDING
                    | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            });
            let view = texture.create_view(&Default::default());
            (texture, view)
        };
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("ackee water ripples"),
            layout: None,
            module,
            entry_point: Some("cs_ripples"),
            compilation_options: Default::default(),
            cache: None,
        });
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ackee water ripple step"),
            size: size_of::<RippleStep>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self {
            textures: [
                texture("ackee water ripples a"),
                texture("ackee water ripples b"),
            ],
            current: 0,
            origin: None,
            pipeline,
            uniform,
            last_time: None,
            quiet: RIPPLE_QUIET_FRAMES,
            pending: false,
        }
    }

    /// Moves the field onto the camera and uploads this frame's step; returns what the water
    /// shader needs to read it: the corner's world XZ, the field's width and whether it is on.
    fn prepare(
        &mut self,
        queue: &wgpu::Queue,
        movers: &[RippleMover],
        camera: Vec3,
        time: f64,
    ) -> [f32; 4] {
        let half = RIPPLE_CELLS as i32 / 2;
        let wanted = [
            (camera.x / RIPPLE_CELL).floor() as i32 - half,
            (camera.z / RIPPLE_CELL).floor() as i32 - half,
        ];
        let corner = [
            wanted[0] as f32 * RIPPLE_CELL,
            wanted[1] as f32 * RIPPLE_CELL,
        ];
        let extent = RIPPLE_CELL * RIPPLE_CELLS as f32;
        let reach = extent * 0.5;
        let near: Vec<&RippleMover> = movers
            .iter()
            .filter(|m| {
                (m.position.x - camera.x).abs() < reach && (m.position.z - camera.z).abs() < reach
            })
            .take(MAX_MOVERS)
            .collect();
        let was_quiet = self.quiet >= RIPPLE_QUIET_FRAMES;
        self.quiet = if near.is_empty() {
            self.quiet.saturating_add(1)
        } else {
            0
        };
        let dt = self
            .last_time
            .map_or(0.0, |last| (time - last).clamp(0.0, 0.05) as f32);
        self.last_time = Some(time);
        let active = self.quiet < RIPPLE_QUIET_FRAMES;
        self.pending = active && dt > 0.0;
        if self.pending {
            // A field waking from quiet starts from still water: every cell reads outside it.
            let shift = match self.origin {
                Some(origin) if !was_quiet => [wanted[0] - origin[0], wanted[1] - origin[1]],
                _ => [RIPPLE_CELLS as i32 * 4, 0],
            };
            let mut step = RippleStep {
                shift: [shift[0], shift[1], 0, 0],
                params: [dt, RIPPLE_SPEED, RIPPLE_DAMPING, near.len() as f32],
                origin: [corner[0], corner[1], RIPPLE_CELL, 0.0],
                movers: [[0.0; 4]; MAX_MOVERS],
            };
            for (slot, mover) in step.movers.iter_mut().zip(&near) {
                // A mover pushes the harder the faster it goes, and a little when it only bobs.
                let speed = Vec3::new(mover.velocity.x, 0.0, mover.velocity.z).length();
                let strength = 0.3 + 0.8 * speed + 0.5 * mover.velocity.y.abs();
                *slot = [
                    mover.position.x,
                    mover.position.z,
                    mover.radius.max(0.2),
                    strength,
                ];
            }
            queue.write_buffer(&self.uniform, 0, bytemuck::bytes_of(&step));
            self.origin = Some(wanted);
        }
        [corner[0], corner[1], extent, if active { 1.0 } else { 0.0 }]
    }

    fn step(&mut self, device: &wgpu::Device, encoder: &mut wgpu::CommandEncoder) {
        if !std::mem::take(&mut self.pending) {
            return;
        }
        let next = 1 - self.current;
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ackee water ripple step"),
            layout: &self.pipeline.get_bind_group_layout(3),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&self.textures[self.current].1),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&self.textures[next].1),
                },
            ],
        });
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("ackee water ripples"),
            timestamp_writes: crate::gpu_timing::stamp().compute(),
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(3, &group, &[]);
        pass.dispatch_workgroups(RIPPLE_CELLS / 8, RIPPLE_CELLS / 8, 1);
        drop(pass);
        self.current = next;
    }
}

/// An `f16`'s value.
fn half_to_f32(bits: u16) -> f32 {
    let sign = if bits & 0x8000 != 0 { -1.0 } else { 1.0 };
    let exponent = i32::from((bits >> 10) & 0x1f);
    let mantissa = f32::from(bits & 0x3ff);
    sign * match exponent {
        0 => mantissa * 2f32.powi(-24),
        31 => f32::INFINITY,
        e => (1.0 + mantissa / 1024.0) * 2f32.powi(e - 15),
    }
}

/// `FftParams` in `water_fft.wgsl`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, Pod, Zeroable)]
struct FftParams {
    // x: seconds into the sea's repeat; y: how high (the weather's scale); z: the choppiness
    time: [f32; 4],
    // xyz: each cascade's tile, metres
    sizes: [f32; 4],
}

/// The complex spectra the transform works on: four packed fields per cascade.
const FFT_FIELDS: usize = 4;

/// One cascade's tile of the FFT ocean as read back (for tests and tools), row by row.
#[derive(Debug, Clone, PartialEq)]
pub struct FftTile {
    /// Metres the tile spans.
    pub size: f32,
    /// x, y and z displacement, and dDx/dz.
    pub displacement: Vec<[f32; 4]>,
    /// dh/dx, dh/dz, dDx/dx and dDz/dz.
    pub slopes: Vec<[f32; 4]>,
}

/// A frame's FFT ocean work (Phase 52b), recorded in a pass of its own: the spectrum moved to
/// the frame's time, transformed along rows and columns, and packed into the textures the
/// surface samples.
#[derive(Debug, Clone)]
pub struct SpectrumWork {
    pipelines: [wgpu::ComputePipeline; 4],
    group: wgpu::BindGroup,
}

impl SpectrumWork {
    pub fn record(&self, encoder: &mut wgpu::CommandEncoder) {
        let n = FFT_SIZE as u32;
        let layers = (CASCADES * FFT_FIELDS) as u32;
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("ackee water spectrum"),
            timestamp_writes: crate::gpu_timing::stamp().compute(),
        });
        pass.set_bind_group(0, &self.group, &[]);
        // Each dispatch sees the last one's writes: they are separate usage scopes.
        pass.set_pipeline(&self.pipelines[0]);
        pass.dispatch_workgroups(n / 8, n / 8, CASCADES as u32);
        pass.set_pipeline(&self.pipelines[1]);
        pass.dispatch_workgroups(n, layers, 1);
        pass.set_pipeline(&self.pipelines[2]);
        pass.dispatch_workgroups(n, layers, 1);
        pass.set_pipeline(&self.pipelines[3]);
        pass.dispatch_workgroups(n / 8, n / 8, CASCADES as u32);
    }
}

/// The FFT ocean (Phase 52b, Full): the spectrum's buffers, the transform's pipelines and the
/// two textures of tiles the surface samples, one layer a cascade.
struct FftOcean {
    work: SpectrumWork,
    params: wgpu::Buffer,
    h0: wgpu::Buffer,
    omega: wgpu::Buffer,
    displacement: (wgpu::Texture, wgpu::TextureView),
    slopes: (wgpu::Texture, wgpu::TextureView),
    /// The waves the spectrum was drawn from, its tiles' sizes and its choppiness.
    drawn: Option<(WaveSettings, [f32; CASCADES], f32)>,
    /// Whether this frame asked for the work.
    pending: bool,
}

fn storage_entry(binding: u32, read_only: bool) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only },
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}

fn tile_texture_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty: wgpu::BindingType::StorageTexture {
            access: wgpu::StorageTextureAccess::WriteOnly,
            format: wgpu::TextureFormat::Rgba16Float,
            view_dimension: wgpu::TextureViewDimension::D2Array,
        },
        count: None,
    }
}

impl FftOcean {
    fn new(device: &wgpu::Device, shader: &str) -> Self {
        let n = FFT_SIZE as u64;
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("ackee water spectrum shader"),
            source: wgpu::ShaderSource::Wgsl(std::borrow::Cow::Borrowed(shader)),
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ackee water spectrum layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                storage_entry(1, true),
                storage_entry(2, true),
                storage_entry(3, false),
                tile_texture_entry(4),
                tile_texture_entry(5),
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ackee water spectrum pipeline layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = |entry: &'static str| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(entry),
                layout: Some(&pipeline_layout),
                module: &module,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                cache: None,
            })
        };
        let pipelines = [
            pipeline("cs_evolve"),
            pipeline("cs_fft_rows"),
            pipeline("cs_fft_columns"),
            pipeline("cs_pack"),
        ];
        let buffer = |label, size: u64, usage| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size,
                usage,
                mapped_at_creation: false,
            })
        };
        let params = buffer(
            "ackee water spectrum params",
            size_of::<FftParams>() as u64,
            wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        );
        let points = CASCADES as u64 * n * n;
        let h0 = buffer(
            "ackee water spectrum h0",
            points * 16,
            wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        );
        let omega = buffer(
            "ackee water spectrum omega",
            points * 4,
            wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        );
        let spectra = buffer(
            "ackee water spectra",
            points * FFT_FIELDS as u64 * 8,
            wgpu::BufferUsages::STORAGE,
        );
        let tiles = |label| {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width: FFT_SIZE as u32,
                    height: FFT_SIZE as u32,
                    depth_or_array_layers: CASCADES as u32,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba16Float,
                usage: wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::STORAGE_BINDING
                    | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            });
            let view = texture.create_view(&wgpu::TextureViewDescriptor {
                dimension: Some(wgpu::TextureViewDimension::D2Array),
                ..Default::default()
            });
            (texture, view)
        };
        let displacement = tiles("ackee water spectrum displacement");
        let slopes = tiles("ackee water spectrum slopes");
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ackee water spectrum group"),
            layout: &layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: params.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: h0.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: omega.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: spectra.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(&displacement.1),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::TextureView(&slopes.1),
                },
            ],
        });
        Self {
            work: SpectrumWork { pipelines, group },
            params,
            h0,
            omega,
            displacement,
            slopes,
            drawn: None,
            pending: false,
        }
    }

    /// Readies this frame's work for an ocean's waves, `factor` times as high as designed (the
    /// weather's scale) at time `t`: draws the spectrum anew when the waves changed. Returns the
    /// body's `fft` constants, zero for still water.
    fn prepare(
        &mut self,
        queue: &wgpu::Queue,
        settings: &WaveSettings,
        factor: f32,
        t: f64,
    ) -> [f32; 4] {
        if self
            .drawn
            .as_ref()
            .is_none_or(|(drawn, _, _)| drawn != settings)
        {
            self.drawn = None;
            let spectrum = Spectrum::for_waves(settings);
            if spectrum.cascades.len() != CASCADES {
                return [0.0; 4];
            }
            let n = FFT_SIZE;
            let mut h0 = Vec::with_capacity(CASCADES * n * n);
            let mut omega = Vec::with_capacity(CASCADES * n * n);
            for cascade in &spectrum.cascades {
                for j in 0..n {
                    for i in 0..n {
                        let a = cascade.h0[j * n + i];
                        let b = cascade.h0[((n - j) % n) * n + (n - i) % n];
                        h0.push([a[0], a[1], b[0], b[1]]);
                    }
                }
                omega.extend_from_slice(&cascade.omega);
            }
            queue.write_buffer(&self.h0, 0, bytemuck::cast_slice(&h0));
            queue.write_buffer(&self.omega, 0, bytemuck::cast_slice(&omega));
            let sizes = std::array::from_fn(|c| spectrum.cascades[c].size);
            self.drawn = Some((*settings, sizes, spectrum.choppiness));
        }
        let Some((_, sizes, chop)) = self.drawn else {
            return [0.0; 4];
        };
        let params = FftParams {
            // Reduced in f64: the sea repeats after REPEAT seconds exactly.
            time: [
                t.rem_euclid(REPEAT) as f32,
                factor,
                chop / factor.max(1.0),
                0.0,
            ],
            sizes: [sizes[0], sizes[1], sizes[2], 0.0],
        };
        queue.write_buffer(&self.params, 0, bytemuck::bytes_of(&params));
        self.pending = true;
        [1.0 / sizes[0], 1.0 / sizes[1], 1.0 / sizes[2], 1.0]
    }

    fn read(&self, device: &wgpu::Device, queue: &wgpu::Queue) -> Option<Vec<FftTile>> {
        let (_, sizes, _) = self.drawn?;
        let n = FFT_SIZE as u32;
        let row = n * 8;
        let read = |texture: &wgpu::Texture| -> Vec<[f32; 4]> {
            let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("ackee water spectrum readback"),
                size: u64::from(row * n) * CASCADES as u64,
                usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let mut encoder = device.create_command_encoder(&Default::default());
            encoder.copy_texture_to_buffer(
                texture.as_image_copy(),
                wgpu::TexelCopyBufferInfo {
                    buffer: &buffer,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(row),
                        rows_per_image: Some(n),
                    },
                },
                texture.size(),
            );
            queue.submit([encoder.finish()]);
            let slice = buffer.slice(..);
            slice.map_async(wgpu::MapMode::Read, |_| {});
            let _ = device.poll(wgpu::PollType::wait_indefinitely());
            let data = slice
                .get_mapped_range()
                .expect("the spectrum readback is mapped");
            let halves: &[u16] = bytemuck::cast_slice(&data);
            halves
                .chunks(4)
                .map(|t| std::array::from_fn(|c| half_to_f32(t[c])))
                .collect()
        };
        let displacement = read(&self.displacement.0);
        let slopes = read(&self.slopes.0);
        let per = (n * n) as usize;
        Some(
            (0..CASCADES)
                .map(|c| FftTile {
                    size: sizes[c],
                    displacement: displacement[c * per..(c + 1) * per].to_vec(),
                    slopes: slopes[c * per..(c + 1) * per].to_vec(),
                })
                .collect(),
        )
    }
}

/// A water body as the frame draws it.
#[derive(Debug, Clone)]
pub struct WaterDraw {
    pub surface: WaterSurface,
    pub origin: Vec3,
    /// Whether it is the water in the air that pours into a body, not its surface.
    pub falling: bool,
}

/// One body's GPU side, kept between frames while its mesh is the same.
struct BodyGpu {
    mesh: Arc<SurfaceMesh>,
    vertices: wgpu::Buffer,
    indices: wgpu::Buffer,
    count: u32,
    uniform: wgpu::Buffer,
}

/// The most cells across a mask of ground kept dry is drawn with.
const DRY_CELLS: u32 = 2048;

/// Ground an ocean is kept off, as the fragment shader reads it.
struct DryGpu {
    mask: ackee_water::Shared<ackee_water::DryMask>,
    view: wgpu::TextureView,
    /// `WaterUniform::dry`.
    place: [f32; 4],
}

fn dry_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    size: [u32; 2],
    cells: &[u8],
) -> wgpu::TextureView {
    use wgpu::util::DeviceExt;
    device
        .create_texture_with_data(
            queue,
            &wgpu::TextureDescriptor {
                label: Some("ackee water dry ground"),
                size: wgpu::Extent3d {
                    width: size[0],
                    height: size[1],
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::R8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            },
            wgpu::util::TextureDataOrder::LayerMajor,
            cells,
        )
        .create_view(&Default::default())
}

/// The water pipelines and the bodies' buffers.
pub struct WaterRenderer {
    refraction: bool,
    layout: wgpu::BindGroupLayout,
    pipeline: wgpu::RenderPipeline,
    underwater_pipeline: wgpu::RenderPipeline,
    /// The body the camera is under this frame, by index into the bodies.
    underwater: Option<usize>,
    sampler: wgpu::Sampler,
    bodies: Vec<BodyGpu>,
    /// The dry ground of the oceans that have any, and what stands in for the rest.
    dry: Vec<DryGpu>,
    /// Which of `dry` each body wears.
    dry_of: Vec<Option<usize>>,
    no_dry: Option<wgpu::TextureView>,
    /// The lit scene, copied for refraction (Full).
    scene_copy: Option<(wgpu::Texture, wgpu::TextureView)>,
    /// The ripple field (Full).
    ripples: Option<Ripples>,
    /// This frame's ripple constants for the bodies' uniforms.
    ripple: [f32; 4],
    /// The FFT ocean (Full), and which body wears it this frame.
    fft: Option<FftOcean>,
    fft_body: Option<usize>,
    /// The repeating sampler the FFT ocean's tiles are read through.
    fft_sampler: wgpu::Sampler,
    /// The water shader, for the checks' compute entry points.
    module: wgpu::ShaderModule,
}

impl std::fmt::Debug for WaterRenderer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WaterRenderer")
            .field("refraction", &self.refraction)
            .field("bodies", &self.bodies.len())
            .finish_non_exhaustive()
    }
}

fn texture_entry(binding: u32, sample_type: wgpu::TextureSampleType) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type,
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

impl WaterRenderer {
    /// Moves the ripple field with the world (a floating origin's rebase, Phase 55c): its
    /// corner, in cells, by the shift. A shift that is not whole cells starts it over.
    pub fn shift_origin(&mut self, delta: ackee_core::math::Vec3) {
        let Some(ripples) = self.ripples.as_mut() else {
            return;
        };
        let cells = [delta.x / RIPPLE_CELL, delta.z / RIPPLE_CELL];
        ripples.origin = match ripples.origin {
            Some([x, z]) if cells.iter().all(|c| c.fract() == 0.0) => {
                Some([x - cells[0] as i32, z - cells[1] as i32])
            }
            _ => None,
        };
    }
}

impl WaterRenderer {
    /// The pipelines for a tier: `refraction` when the shader was built with
    /// `WATER_REFRACTION` (the Full tier), which also draws the FFT ocean from `fft_shader`.
    pub fn new(
        device: &wgpu::Device,
        shader: &str,
        fft_shader: Option<&str>,
        refraction: bool,
        frame_layout: &wgpu::BindGroupLayout,
        cache: Option<&wgpu::PipelineCache>,
    ) -> Self {
        let mut entries = vec![wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::VERTEX_FRAGMENT | wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        }];
        if refraction {
            entries.push(texture_entry(
                1,
                wgpu::TextureSampleType::Float { filterable: true },
            ));
            entries.push(texture_entry(2, wgpu::TextureSampleType::Depth));
            entries.push(wgpu::BindGroupLayoutEntry {
                binding: 3,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            });
            let mut ripples = texture_entry(4, wgpu::TextureSampleType::Float { filterable: true });
            ripples.visibility = wgpu::ShaderStages::VERTEX_FRAGMENT;
            entries.push(ripples);
            // The FFT ocean's tiles (Phase 52b), a layer a cascade, and their repeating sampler.
            for binding in [5, 6] {
                entries.push(wgpu::BindGroupLayoutEntry {
                    binding,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2Array,
                        multisampled: false,
                    },
                    count: None,
                });
            }
            entries.push(wgpu::BindGroupLayoutEntry {
                binding: 7,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            });
        }
        // Ground an ocean is kept off (ABI 1.61), on both tiers, read a cell at a time.
        entries.push(texture_entry(
            8,
            wgpu::TextureSampleType::Float { filterable: false },
        ));
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ackee water layout"),
            entries: &entries,
        });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("ackee water shader"),
            source: wgpu::ShaderSource::Wgsl(std::borrow::Cow::Borrowed(shader)),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ackee water pipeline layout"),
            bind_group_layouts: &[Some(frame_layout), Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("ackee water"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs_water"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: 24,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &wgpu::vertex_attr_array![
                        0 => Float32x3,
                        1 => Float32x2,
                        2 => Float32,
                    ],
                })],
            },
            primitive: wgpu::PrimitiveState {
                // Seen from below too, when the camera is under the surface.
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: crate::renderer::DEPTH_FORMAT,
                // The depth buffer is bound for reading on the Full tier, so nothing writes it.
                depth_write_enabled: Some(false),
                depth_compare: Some(wgpu::CompareFunction::LessEqual),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs_water"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: crate::post::HDR_FORMAT,
                    blend: (!refraction).then_some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache,
        });
        let underwater_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("ackee underwater"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs_underwater"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: Some(wgpu::DepthStencilState {
                format: crate::renderer::DEPTH_FORMAT,
                depth_write_enabled: Some(false),
                depth_compare: Some(wgpu::CompareFunction::Always),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs_underwater"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: crate::post::HDR_FORMAT,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("ackee water sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            ..Default::default()
        });
        let ripples = refraction.then(|| Ripples::new(device, &module));
        let fft = fft_shader
            .filter(|_| refraction)
            .map(|shader| FftOcean::new(device, shader));
        let fft_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("ackee water spectrum sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            ..Default::default()
        });
        Self {
            refraction,
            layout,
            pipeline,
            underwater_pipeline,
            underwater: None,
            sampler,
            bodies: Vec::new(),
            dry: Vec::new(),
            dry_of: Vec::new(),
            no_dry: None,
            scene_copy: None,
            ripples,
            ripple: [0.0; 4],
            fft,
            fft_body: None,
            fft_sampler,
            module,
        }
    }

    /// Whether the water refracts a copy of the scene (Full) or blends over it (Downlevel).
    pub fn refracts(&self) -> bool {
        self.refraction
    }

    /// Uploads the frame's bodies: their meshes when new, their constants every frame.
    pub fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        draws: &[WaterDraw],
        movers: &[RippleMover],
        camera: Vec3,
        view_proj: Mat4,
    ) {
        use wgpu::util::DeviceExt;
        let inverse = view_proj.inverse();
        let time = draws.first().map_or(0.0, |d| d.surface.time);
        self.ripple = match (&mut self.ripples, draws.is_empty()) {
            (Some(ripples), false) => ripples.prepare(queue, movers, camera, time),
            _ => [0.0; 4],
        };
        self.bodies.truncate(draws.len());
        self.underwater = draws
            .iter()
            .position(|draw| !draw.falling && camera_underwater(draw, camera));
        self.prepare_dry(device, queue, draws);
        // The FFT ocean (Full): the first ocean with waves wears it, as high as the weather
        // has its swell.
        self.fft_body = None;
        let mut fft = [0.0f32; 4];
        if let Some(ocean) = self.fft.as_mut()
            && let Some((index, settings, factor)) =
                draws.iter().enumerate().find_map(|(i, draw)| {
                    let body = &draw.surface.body;
                    let settings = body.waves.as_ref()?;
                    if draw.falling || !matches!(body.shape, Shape::Ocean) {
                        return None;
                    }
                    let factor = match (settings.follow_weather, draw.surface.wind) {
                        (true, Some(wind)) => weather_scale(settings.wind_speed, wind),
                        _ => 1.0,
                    };
                    Some((i, *settings, factor))
                })
        {
            fft = ocean.prepare(queue, &settings, factor, draws[index].surface.time);
            if fft[3] > 0.0 {
                self.fft_body = Some(index);
            }
        }
        for (i, draw) in draws.iter().enumerate() {
            let worn = if self.fft_body == Some(i) {
                fft
            } else {
                [0.0; 4]
            };
            let uniform = WaterUniform::new(
                &draw.surface,
                draw.origin,
                camera,
                inverse,
                self.ripple,
                worn,
                self.dry_of[i].map_or([0.0; 4], |d| self.dry[d].place),
            );
            let current = self
                .bodies
                .get(i)
                .is_some_and(|b| Arc::ptr_eq(&b.mesh, &draw.surface.mesh));
            if !current {
                let mesh = &draw.surface.mesh;
                let vertices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("ackee water vertices"),
                    contents: bytemuck::cast_slice(&vertex_data(mesh)),
                    usage: wgpu::BufferUsages::VERTEX,
                });
                let indices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("ackee water indices"),
                    contents: bytemuck::cast_slice(&mesh.indices),
                    usage: wgpu::BufferUsages::INDEX,
                });
                let gpu_uniform = device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("ackee water uniform"),
                    size: size_of::<WaterUniform>() as u64,
                    usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                let body = BodyGpu {
                    mesh: mesh.clone(),
                    vertices,
                    indices,
                    count: mesh.indices.len() as u32,
                    uniform: gpu_uniform,
                };
                if i < self.bodies.len() {
                    self.bodies[i] = body;
                } else {
                    self.bodies.push(body);
                }
            }
            queue.write_buffer(&self.bodies[i].uniform, 0, bytemuck::bytes_of(&uniform));
        }
    }

    /// Uploads the masks of ground kept dry that are new, and drops those no longer worn.
    fn prepare_dry(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, draws: &[WaterDraw]) {
        if self.no_dry.is_none() {
            self.no_dry = Some(dry_texture(device, queue, [1, 1], &[0]));
        }
        let worn = |draw: &WaterDraw| match draw.falling {
            true => None,
            false => draw.surface.body.dry.clone(),
        };
        self.dry
            .retain(|d| draws.iter().filter_map(worn).any(|mask| mask.is(&d.mask)));
        self.dry_of.clear();
        for draw in draws {
            let index = worn(draw).and_then(|mask| {
                if let Some(known) = self.dry.iter().position(|d| d.mask.is(&mask)) {
                    return Some(known);
                }
                let image = mask.image(DRY_CELLS)?;
                self.dry.push(DryGpu {
                    view: dry_texture(device, queue, image.size, &image.dry),
                    place: [image.min[0], image.min[1], image.cell, 1.0],
                    mask,
                });
                Some(self.dry.len() - 1)
            });
            self.dry_of.push(index);
        }
    }

    /// The body the camera was under in the last prepared frame, by index.
    pub fn underwater(&self) -> Option<usize> {
        self.underwater
    }

    /// The FFT ocean's work this frame asked for (Full, an ocean drawn), to record in a pass
    /// before [`Self::draw`]; `None` when there is none.
    pub fn take_spectrum_work(&mut self) -> Option<SpectrumWork> {
        let fft = self.fft.as_mut()?;
        std::mem::take(&mut fft.pending).then(|| fft.work.clone())
    }

    /// The FFT ocean's tiles as last drawn (for tests and tools); `None` on Downlevel or with
    /// no ocean drawn.
    pub fn read_fft(&self, device: &wgpu::Device, queue: &wgpu::Queue) -> Option<Vec<FftTile>> {
        self.fft_body?;
        self.fft.as_ref()?.read(device, queue)
    }

    /// The FFT ocean's heights over points through `cs_fft_probe`, the surface's own sampling:
    /// each cascade's in x, y and z, their sum in w. For tests; `None` without the FFT ocean.
    pub fn probe_fft(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        points: &[[f32; 2]],
    ) -> Option<Vec<[f32; 4]>> {
        use wgpu::util::DeviceExt;
        let body = &self.bodies[self.fft_body?];
        let fft = self.fft.as_ref()?;
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("ackee water spectrum probe"),
            layout: None,
            module: &self.module,
            entry_point: Some("cs_fft_probe"),
            compilation_options: Default::default(),
            cache: None,
        });
        let input = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("ackee water spectrum probe points"),
            contents: bytemuck::cast_slice(points),
            usage: wgpu::BufferUsages::STORAGE,
        });
        let size = (points.len() * 16) as u64;
        let output = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ackee water spectrum probe out"),
            size,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ackee water spectrum probe readback"),
            size,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let empty = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[],
        });
        let water = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &pipeline.get_bind_group_layout(1),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: body.uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::TextureView(&fft.displacement.1),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: wgpu::BindingResource::TextureView(&fft.slopes.1),
                },
                wgpu::BindGroupEntry {
                    binding: 7,
                    resource: wgpu::BindingResource::Sampler(&self.fft_sampler),
                },
            ],
        });
        let probe = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &pipeline.get_bind_group_layout(2),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: input.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: output.as_entire_binding(),
                },
            ],
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &empty, &[]);
            pass.set_bind_group(1, &water, &[]);
            pass.set_bind_group(2, &probe, &[]);
            pass.dispatch_workgroups((points.len() as u32).div_ceil(64), 1, 1);
        }
        encoder.copy_buffer_to_buffer(&output, 0, &readback, 0, size);
        queue.submit([encoder.finish()]);
        let slice = readback.slice(..);
        slice.map_async(wgpu::MapMode::Read, |_| {});
        let _ = device.poll(wgpu::PollType::wait_indefinitely());
        let data = slice.get_mapped_range().expect("the probe is mapped");
        Some(bytemuck::cast_slice(&data).to_vec())
    }

    /// Whether there is anything to draw.
    pub fn is_empty(&self) -> bool {
        self.bodies.is_empty()
    }

    /// Steps the ripple field once, if this frame asked for it (Full). Before [`Self::draw`].
    pub fn step_ripples(&mut self, device: &wgpu::Device, encoder: &mut wgpu::CommandEncoder) {
        if let Some(ripples) = &mut self.ripples {
            ripples.step(device, encoder);
        }
    }

    /// The ripple field's heights, row by row from its −X, −Z corner (for tests and tools);
    /// `None` on Downlevel, which has none.
    pub fn read_ripples(&self, device: &wgpu::Device, queue: &wgpu::Queue) -> Option<Vec<f32>> {
        let ripples = self.ripples.as_ref()?;
        let texture = &ripples.textures[ripples.current].0;
        let row = RIPPLE_CELLS * 8;
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ackee water ripples readback"),
            size: u64::from(row * RIPPLE_CELLS),
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row),
                    rows_per_image: None,
                },
            },
            texture.size(),
        );
        queue.submit([encoder.finish()]);
        let slice = buffer.slice(..);
        slice.map_async(wgpu::MapMode::Read, |_| {});
        let _ = device.poll(wgpu::PollType::wait_indefinitely());
        let data = slice
            .get_mapped_range()
            .expect("the ripples readback is mapped");
        let halves: &[u16] = bytemuck::cast_slice(&data);
        Some(
            halves
                .chunks(4)
                .map(|texel| half_to_f32(texel[0]))
                .collect(),
        )
    }

    /// Copies the lit scene for refraction (Full), making the copy when the scene's size or
    /// format changed.
    pub fn copy_scene(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        scene: &wgpu::Texture,
    ) {
        if !self.refraction {
            return;
        }
        let stale = self
            .scene_copy
            .as_ref()
            .is_none_or(|(t, _)| t.size() != scene.size() || t.format() != scene.format());
        if stale {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("ackee water scene copy"),
                size: scene.size(),
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: scene.format(),
                usage: wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            });
            let view = texture.create_view(&Default::default());
            self.scene_copy = Some((texture, view));
        }
        let (copy, _) = self.scene_copy.as_ref().expect("made above");
        encoder.copy_texture_to_texture(scene.as_image_copy(), copy.as_image_copy(), scene.size());
    }

    /// Draws every body into `color` over `depth` (bound read-only, and sampled on the Full
    /// tier).
    pub fn draw(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        frame_bind_group: &wgpu::BindGroup,
        color: &wgpu::TextureView,
        depth: &wgpu::TextureView,
    ) {
        if self.bodies.is_empty() {
            return;
        }
        let groups: Vec<wgpu::BindGroup> = self
            .bodies
            .iter()
            .zip(&self.dry_of)
            .filter_map(|(body, dry)| {
                let mut entries = vec![wgpu::BindGroupEntry {
                    binding: 0,
                    resource: body.uniform.as_entire_binding(),
                }];
                let dry = match dry {
                    Some(index) => &self.dry[*index].view,
                    None => self.no_dry.as_ref()?,
                };
                entries.push(wgpu::BindGroupEntry {
                    binding: 8,
                    resource: wgpu::BindingResource::TextureView(dry),
                });
                if self.refraction {
                    let (_, scene) = self.scene_copy.as_ref()?;
                    entries.push(wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(scene),
                    });
                    entries.push(wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::TextureView(depth),
                    });
                    entries.push(wgpu::BindGroupEntry {
                        binding: 3,
                        resource: wgpu::BindingResource::Sampler(&self.sampler),
                    });
                    let ripples = self.ripples.as_ref()?;
                    entries.push(wgpu::BindGroupEntry {
                        binding: 4,
                        resource: wgpu::BindingResource::TextureView(
                            &ripples.textures[ripples.current].1,
                        ),
                    });
                    let fft = self.fft.as_ref()?;
                    entries.push(wgpu::BindGroupEntry {
                        binding: 5,
                        resource: wgpu::BindingResource::TextureView(&fft.displacement.1),
                    });
                    entries.push(wgpu::BindGroupEntry {
                        binding: 6,
                        resource: wgpu::BindingResource::TextureView(&fft.slopes.1),
                    });
                    entries.push(wgpu::BindGroupEntry {
                        binding: 7,
                        resource: wgpu::BindingResource::Sampler(&self.fft_sampler),
                    });
                }
                Some(device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("ackee water group"),
                    layout: &self.layout,
                    entries: &entries,
                }))
            })
            .collect();
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("ackee water"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: color,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: depth,
                // Read-only, so the same depth can be sampled for the water's thickness.
                depth_ops: None,
                stencil_ops: None,
            }),
            timestamp_writes: crate::gpu_timing::stamp().render(),
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, frame_bind_group, &[]);
        for (body, group) in self.bodies.iter().zip(&groups) {
            pass.set_bind_group(1, group, &[]);
            pass.set_vertex_buffer(0, body.vertices.slice(..));
            pass.set_index_buffer(body.indices.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..body.count, 0, 0..1);
        }
        // Under the surface: the body the camera is in fogs what is seen through it.
        if let Some(group) = self.underwater.and_then(|i| groups.get(i)) {
            pass.set_pipeline(&self.underwater_pipeline);
            pass.set_bind_group(1, group, &[]);
            pass.draw(0..3, 0..1);
        }
    }
}

/// Whether the camera is under a body's surface (its waves included), on the CPU.
pub fn camera_underwater(draw: &WaterDraw, camera: Vec3) -> bool {
    let (x, z) = (camera.x - draw.origin.x, camera.z - draw.origin.z);
    draw.surface
        .body
        .sample(&draw.surface.waves, x, z, draw.surface.time)
        .is_some_and(|sample| camera.y < draw.origin.y + sample.height)
}

/// The GPU's surface heights over points, through `cs_heights` (for tests): the same shader
/// the water is drawn with.
pub fn gpu_heights(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    shader: &str,
    surface: &WaterSurface,
    points: &[[f32; 2]],
) -> Vec<f32> {
    use wgpu::util::DeviceExt;
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("ackee water heights"),
        source: wgpu::ShaderSource::Wgsl(std::borrow::Cow::Borrowed(shader)),
    });
    let uniform = WaterUniform::new(
        surface,
        Vec3::ZERO,
        Vec3::ZERO,
        Mat4::IDENTITY,
        [0.0; 4],
        [0.0; 4],
        [0.0; 4],
    );
    let uniform_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("ackee water heights uniform"),
        contents: bytemuck::bytes_of(&uniform),
        usage: wgpu::BufferUsages::UNIFORM,
    });
    let input = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("ackee water heights points"),
        contents: bytemuck::cast_slice(points),
        usage: wgpu::BufferUsages::STORAGE,
    });
    let size = (points.len() * 4) as u64;
    let output = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("ackee water heights out"),
        size,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("ackee water heights readback"),
        size,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some("ackee water heights"),
        layout: None,
        module: &module,
        entry_point: Some("cs_heights"),
        compilation_options: Default::default(),
        cache: None,
    });
    let water_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &pipeline.get_bind_group_layout(1),
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: uniform_buffer.as_entire_binding(),
        }],
    });
    let probe_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &pipeline.get_bind_group_layout(2),
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: input.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: output.as_entire_binding(),
            },
        ],
    });
    let empty = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &pipeline.get_bind_group_layout(0),
        entries: &[],
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    {
        let mut pass = encoder.begin_compute_pass(&Default::default());
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &empty, &[]);
        pass.set_bind_group(1, &water_group, &[]);
        pass.set_bind_group(2, &probe_group, &[]);
        pass.dispatch_workgroups((points.len() as u32).div_ceil(64), 1, 1);
    }
    encoder.copy_buffer_to_buffer(&output, 0, &readback, 0, size);
    queue.submit([encoder.finish()]);
    let slice = readback.slice(..);
    slice.map_async(wgpu::MapMode::Read, |_| {});
    let _ = device.poll(wgpu::PollType::wait_indefinitely());
    let data = slice.get_mapped_range().expect("the heights are mapped");
    bytemuck::cast_slice(&data).to_vec()
}

/// The water shader as the height check runs it (the Full tier's, refraction and all).
pub fn check_shader() -> Result<String, crate::shader::ShaderError> {
    crate::shader::ShaderSources::Builtin.build(
        "water.wgsl",
        &[crate::Tier::Full.define(), "WATER_REFRACTION"],
    )
}

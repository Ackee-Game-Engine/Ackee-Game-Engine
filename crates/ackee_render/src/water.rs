//! Water surfaces (Phase 52c): each body's mesh, lifted on the GPU by the same Gerstner waves
//! `ackee_water` evaluates for gameplay, and shaded in a pass of its own after the opaque
//! scene (`shaders/water.wgsl`), in a bind group of its own.
//!
//! On the Full tier the pass first copies the lit scene, and the water refracts it, absorbs it
//! over the depth it crosses (read from the depth buffer, bound read-only) and adds foam along
//! the shore; the Downlevel tier blends the water over the scene, as opaque as the body's depth
//! makes it. A scene without water records no pass at all.

use std::sync::Arc;

use ackee_core::math::{Mat4, Vec3};
use ackee_ecs::Component;
use ackee_water::mesh::SurfaceMesh;
use ackee_water::{WaterBody, Waves};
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
}

impl Component for WaterSurface {}

impl WaterSurface {
    pub fn new(body: WaterBody, spacing: f32) -> Self {
        let mesh = ackee_water::mesh::surface_mesh(&body, spacing);
        let waves = body.wave_set();
        Self {
            body: Arc::new(body),
            waves: Arc::new(waves),
            mesh: Arc::new(mesh),
            time: 0.0,
            wind: None,
            rain: 0.0,
        }
    }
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
    inv_view_proj: [[f32; 4]; 4],
    waves: [WaveGpu; MAX_WAVES],
}

impl WaterUniform {
    /// A body's constants at a moment, its origin at `origin`, seen by a camera at `camera`
    /// whose inverse view-projection is `inv_view_proj`.
    pub(crate) fn new(
        surface: &WaterSurface,
        origin: Vec3,
        camera: Vec3,
        inv_view_proj: Mat4,
        ripple: [f32; 4],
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
                origin.y,
                origin.z,
                if follows { 1.0 } else { 0.0 },
            ],
            snap: [
                snap[0],
                snap[1],
                step,
                surface
                    .body
                    .rest_level(camera.x - origin.x, camera.z - origin.z),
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

/// A body's vertices as the pipeline reads them: position, then flow.
fn vertex_data(mesh: &SurfaceMesh) -> Vec<[f32; 5]> {
    mesh.positions
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let f = mesh.flow.get(i).copied().unwrap_or_default();
            [p[0], p[1], p[2], f[0], f[1]]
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
            timestamp_writes: None,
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

/// A water body as the frame draws it.
#[derive(Debug, Clone)]
pub struct WaterDraw {
    pub surface: WaterSurface,
    pub origin: Vec3,
}

/// One body's GPU side, kept between frames while its mesh is the same.
struct BodyGpu {
    mesh: Arc<SurfaceMesh>,
    vertices: wgpu::Buffer,
    indices: wgpu::Buffer,
    count: u32,
    uniform: wgpu::Buffer,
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
    /// The lit scene, copied for refraction (Full).
    scene_copy: Option<(wgpu::Texture, wgpu::TextureView)>,
    /// The ripple field (Full).
    ripples: Option<Ripples>,
    /// This frame's ripple constants for the bodies' uniforms.
    ripple: [f32; 4],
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
    /// `WATER_REFRACTION` (the Full tier).
    pub fn new(
        device: &wgpu::Device,
        shader: &str,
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
        }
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
                    array_stride: 20,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x2],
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
        Self {
            refraction,
            layout,
            pipeline,
            underwater_pipeline,
            underwater: None,
            sampler,
            bodies: Vec::new(),
            scene_copy: None,
            ripples,
            ripple: [0.0; 4],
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
            .position(|draw| camera_underwater(draw, camera));
        for (i, draw) in draws.iter().enumerate() {
            let uniform =
                WaterUniform::new(&draw.surface, draw.origin, camera, inverse, self.ripple);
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

    /// The body the camera was under in the last prepared frame, by index.
    pub fn underwater(&self) -> Option<usize> {
        self.underwater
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
            .filter_map(|body| {
                let mut entries = vec![wgpu::BindGroupEntry {
                    binding: 0,
                    resource: body.uniform.as_entire_binding(),
                }];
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
            timestamp_writes: None,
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
    let uniform = WaterUniform::new(surface, Vec3::ZERO, Vec3::ZERO, Mat4::IDENTITY, [0.0; 4]);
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

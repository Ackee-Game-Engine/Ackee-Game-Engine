//! Smoke clouds: a smoke grenade's screen, ray-marched as a volume.
//!
//! A [`SmokeVolume`] on an entity is a cloud standing on the ground there: it grows to its full
//! size in a second or two, billows, climbs a little, drifts with the wind and thins away. The
//! engine ages it (`update_smoke_volumes` in `ackee_engine`); this module draws it.
//!
//! **How it is drawn** (`shaders/smoke.wesl`, the Full tier):
//!
//! 1. **March**, at half the frame's resolution in each direction: each pixel's ray is cut
//!    against the bounds of every cloud in view, then walked through the ones it crosses up to
//!    the scene's depth, so a tank inside a cloud is hidden by the smoke in front of it and
//!    nothing behind it. The density at a point is each cloud's envelope -- a dome on a column,
//!    flat where it meets the ground -- eroded by the cloud deck's own Perlin-Worley shape volume
//!    and its Worley detail volume ([`crate::clouds`]), sampled a few metres to a tile, so the
//!    surface is a heap of hard-edged rounded billows. The noise is fixed to the cloud and scrolls
//!    up through it, so the billows roll and climb. Each sample is lit by the sun through a short
//!    march towards it (the cloud's own shadow), the sun's shadow cascades and the cloud deck's
//!    shadow, with the cloud deck's multiple-scattering approximation, and by the sky's ambient
//!    light from above, which is what makes the crevices blue-grey. The fog and the air in front
//!    of the cloud dim it as they dim a surface there.
//! 2. **Resolve**, at the same half resolution: blends the march with last frame's at the point
//!    the cloud's front was, clamped to the march's own neighbourhood, so the march can afford a
//!    jittered handful of steps and the history smooths the jitter away.
//! 3. **Composite**, at full resolution, over the opaque scene and under everything that blends:
//!    a depth-aware upsample that picks the half-resolution samples whose depth matches the
//!    pixel's, so a hull's edge in front of the smoke stays sharp.
//!
//! In a thermal frame ([`crate::thermal_view`]) the same march returns the cloud's own signal, a
//! cool flat mass, in place of its light, and what is behind it is hidden by exactly as much as
//! the eye would lose.
//!
//! **Cost.** Nothing at all without a cloud in view: no pass is added to the graph. With one, the
//! march's work is in the pixels that cross a cloud, and it stops where the cloud is opaque.
//!
//! The Downlevel tier draws no smoke volumes.

use std::borrow::Cow;

use ackee_core::math::{Mat4, Vec3};
use ackee_ecs::Component;
use ackee_scene::format::SmokeVolumeDesc;
use bytemuck::{Pod, Zeroable};

use crate::graph::BeginPass as _;

/// The most clouds a frame draws: the nearest ones, if there are more in view.
pub const MAX_SMOKE_VOLUMES: usize = 64;
/// How many of them one pixel's ray walks through at most (the nearest along it).
pub const MAX_PER_RAY: usize = 16;
/// How much of last frame's resolved march a pixel keeps.
pub const HISTORY_BLEND: f32 = 0.82;
/// How wide a tile of the shape volume is, in billows: the Perlin-Worley's lowest cells are
/// four to a tile.
const SHAPE_CELLS: f32 = 4.0;

const COLOUR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rg32Float;

/// A cloud of smoke on an entity ([`SmokeVolumeDesc`]), and how old it is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SmokeVolume {
    pub desc: SmokeVolumeDesc,
    /// Seconds since the burst.
    pub age: f32,
    /// How far the wind and its own rise have carried it from where the entity stands.
    pub drift: Vec3,
}

impl Component for SmokeVolume {}

impl SmokeVolume {
    pub fn new(desc: SmokeVolumeDesc) -> Self {
        Self {
            desc,
            age: 0.0,
            drift: Vec3::ZERO,
        }
    }

    /// Ages it by `delta` seconds in a wind of `wind` metres a second: it is carried by its
    /// share of the wind and climbs at its own speed.
    pub fn advance(&mut self, delta: f32, wind: Vec3) {
        if !(delta.is_finite() && delta > 0.0) {
            return;
        }
        self.age += delta;
        let carried = Vec3::new(wind.x, 0.0, wind.z) * self.desc.wind.clamp(0.0, 1.0);
        // A cloud that has not grown yet is a jet of smoke still pouring out of the canister,
        // and stays where it was thrown.
        let grown = smoothstep(0.0, self.desc.growth.max(1e-3), self.age);
        let rising = Vec3::Y * self.desc.rise * (1.0 - self.life());
        if carried.is_finite() {
            self.drift += (carried * grown + rising) * delta;
        }
    }

    /// How far through its life it is, 0 to 1.
    pub fn life(&self) -> f32 {
        (self.age / self.desc.lifetime.max(1e-3)).clamp(0.0, 1.0)
    }

    /// Whether it has thinned away.
    pub fn finished(&self) -> bool {
        self.age >= self.desc.lifetime
    }

    /// Its shape at its age.
    pub fn state(&self) -> SmokeState {
        smoke_state(&self.desc, self.age)
    }
}

/// What a cloud is at one moment.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SmokeState {
    /// Its radius across the ground and its height, in metres.
    pub radius: f32,
    pub height: f32,
    /// How grown it is, 0 at the burst to 1.
    pub grown: f32,
    /// How much of its density is left, 0 to 1.
    pub opacity: f32,
    /// How far it has thinned into wisps, 0 to 1: the erosion eats more of it as it goes.
    pub thin: f32,
}

/// A cloud described by `desc`, `age` seconds after its burst.
pub fn smoke_state(desc: &SmokeVolumeDesc, age: f32) -> SmokeState {
    let lifetime = desc.lifetime.max(1e-3);
    let age = age.max(0.0);
    let life = (age / lifetime).clamp(0.0, 1.0);
    // Out fast and then slower: a canister's first second throws most of what it holds.
    let g = (age / desc.growth.max(1e-3)).clamp(0.0, 1.0);
    let grown = 1.0 - (1.0 - g).powi(3);
    let spread = 1.0 + desc.spread.max(0.0) * life.sqrt();
    let radius = desc.radius.max(0.0) * (0.18 + 0.82 * grown) * spread;
    let height = desc.height.max(0.0) * (0.12 + 0.88 * grown) * (1.0 + 0.5 * (spread - 1.0));
    let fade = desc.fade.clamp(1e-3, lifetime);
    let thin = smoothstep(lifetime - fade, lifetime, age);
    // It thins first by coming apart (the erosion) and then by going pale.
    let opacity = smoothstep(0.0, 0.12, age) * (1.0 - smoothstep(0.35, 1.0, thin));
    SmokeState {
        radius,
        height,
        grown,
        opacity,
        thin,
    }
}

fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0).max(1e-6)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// A cloud as the frame has it: its smoke and where its base is now.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct PlacedSmoke {
    pub volume: SmokeVolume,
    /// Where the entity stands (the middle of the cloud's base before it drifted).
    pub origin: Vec3,
}

/// One cloud, as `smoke.wesl` reads it. Must match `SmokeCloud` there.
#[repr(C)]
#[derive(Clone, Copy, Default, Pod, Zeroable, Debug, PartialEq)]
pub(crate) struct SmokeGpu {
    /// xyz: the middle of its base, w: its radius.
    base: [f32; 4],
    /// x: height, y: density a metre, z: 1 / a shape tile in metres, w: 1 / a detail tile.
    shape: [f32; 4],
    /// rgb: albedo, w: how far it has thinned.
    look: [f32; 4],
    /// xyz: where in the noise it is cut from, w: its age in seconds.
    noise: [f32; 4],
    /// x: erosion, y: kelvin, z: 1 when it hides heat, w: how grown it is.
    extra: [f32; 4],
}

impl SmokeGpu {
    /// The cloud's bounding sphere.
    fn sphere(&self) -> (Vec3, f32) {
        let half = self.shape[0] * 0.5;
        let centre = Vec3::new(self.base[0], self.base[1] + half, self.base[2]);
        (centre, (self.base[3] * self.base[3] + half * half).sqrt())
    }
}

/// The GPU record of a placed cloud, or `None` for one with nothing left to draw.
pub(crate) fn gpu_cloud(placed: &PlacedSmoke) -> Option<SmokeGpu> {
    let volume = &placed.volume;
    let desc = &volume.desc;
    let state = volume.state();
    if volume.finished() || state.opacity <= 0.0 || state.radius <= 0.0 || state.height <= 0.0 {
        return None;
    }
    let base = placed.origin + volume.drift;
    if !base.is_finite() {
        return None;
    }
    // The noise is cut from a place fixed by where the cloud burst, so every client that sees
    // the same grenade sees the same cloud, and two grenades side by side are not twins.
    let seed = hash(placed.origin);
    let offset = [
        (seed & 0x3ff) as f32 / 1024.0,
        ((seed >> 10) & 0x3ff) as f32 / 1024.0,
        ((seed >> 20) & 0x3ff) as f32 / 1024.0,
    ];
    // The billows grow with the cloud rather than being uncovered by it.
    let scale = 0.45 + 0.55 * state.grown;
    let billow = (desc.billow.max(0.05) * scale).max(0.05);
    let detail = (desc.detail.max(0.02) * scale).max(0.02);
    Some(SmokeGpu {
        base: [base.x, base.y, base.z, state.radius],
        shape: [
            state.height,
            desc.density.max(0.0) * state.opacity,
            1.0 / (billow * SHAPE_CELLS),
            1.0 / (detail * SHAPE_CELLS),
        ],
        look: [
            desc.albedo[0].clamp(0.0, 1.0),
            desc.albedo[1].clamp(0.0, 1.0),
            desc.albedo[2].clamp(0.0, 1.0),
            state.thin,
        ],
        noise: [offset[0], offset[1], offset[2], volume.age],
        extra: [
            desc.erosion.clamp(0.0, 1.0),
            desc.kelvin,
            f32::from(u8::from(desc.blocks_thermal)),
            state.grown,
        ],
    })
}

fn hash(p: Vec3) -> u32 {
    let q = (p * 4.0).round();
    let mut x = (q.x as i32 as u32).wrapping_mul(0x9e37_79b9)
        ^ (q.y as i32 as u32).wrapping_mul(0x85eb_ca6b)
        ^ (q.z as i32 as u32).wrapping_mul(0xc2b2_ae35);
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb_352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846c_a68b);
    x ^ (x >> 16)
}

/// The clouds a frame draws: the ones whose bounds are in front of the camera and inside the
/// frustum, nearest first, at most [`MAX_SMOKE_VOLUMES`].
pub(crate) fn select(placed: &[PlacedSmoke], view_proj: &Mat4, camera: Vec3) -> Vec<SmokeGpu> {
    let planes = frustum_planes(view_proj);
    let mut out: Vec<(f32, SmokeGpu)> = placed
        .iter()
        .filter_map(gpu_cloud)
        .filter(|cloud| {
            let (centre, radius) = cloud.sphere();
            planes
                .iter()
                .all(|plane| plane.truncate().dot(centre) + plane.w >= -radius)
        })
        .map(|cloud| {
            let (centre, radius) = cloud.sphere();
            ((centre - camera).length() - radius, cloud)
        })
        .collect();
    out.sort_by(|a, b| a.0.total_cmp(&b.0));
    out.truncate(MAX_SMOKE_VOLUMES);
    out.into_iter().map(|(_, cloud)| cloud).collect()
}

/// The frustum's six planes from a view-projection (Gribb and Hartmann), normalised, inside
/// where `dot(n, p) + w >= 0`. Depth is 0 to 1.
fn frustum_planes(m: &Mat4) -> [ackee_core::math::Vec4; 6] {
    let r = [m.row(0), m.row(1), m.row(2), m.row(3)];
    let planes = [
        r[3] + r[0],
        r[3] - r[0],
        r[3] + r[1],
        r[3] - r[1],
        r[2],
        r[3] - r[2],
    ];
    planes.map(|p| {
        let length = p.truncate().length();
        match length > 1e-6 {
            true => p / length,
            false => ackee_core::math::Vec4::new(0.0, 0.0, 0.0, 1.0),
        }
    })
}

/// The passes' uniform. Must match `SmokeParams` in `smoke.wesl`.
#[repr(C)]
#[derive(Clone, Copy, Default, Pod, Zeroable)]
struct SmokeUniform {
    inverse_view_proj: [[f32; 4]; 4],
    previous_view_proj: [[f32; 4]; 4],
    /// xyz: the camera, w: how many clouds there are.
    camera: [f32; 4],
    /// xy: the half-resolution targets' size, zw: the frame's.
    size: [f32; 4],
    /// x: this frame's offset along a step, y: 1 when the history holds last frame's clouds,
    /// z: how much of it to keep, w: the frame counter.
    params: [f32; 4],
    /// x: 1 to march the cloud deck instead of the smoke, y: how deep its billows are cut.
    deck: [f32; 4],
    /// rgb: the sun on the deck, or the moon once the sun has set.
    deck_sun: [f32; 4],
    /// xyz: towards it.
    deck_from: [f32; 4],
}

/// What a frame tells the smoke about the camera.
pub(crate) struct SmokeView {
    pub view_proj: Mat4,
    pub previous_view_proj: Mat4,
    pub camera: Vec3,
    pub size: (u32, u32),
    /// The cloud deck, for a camera that flies among the clouds: how deep its billows are cut,
    /// the sun (or moon) on it, and the way to that. Marched in place of the smoke.
    pub deck: Option<(f32, [f32; 3], Vec3)>,
}

struct Targets {
    size: (u32, u32),
    colour: wgpu::TextureView,
    depth: wgpu::TextureView,
    /// The resolved march, ping-ponged: one is this frame's, the other last frame's.
    history: [wgpu::TextureView; 2],
}

/// The smoke clouds' passes and targets.
pub(crate) struct Smoke {
    uniform: wgpu::Buffer,
    clouds: wgpu::Buffer,
    march_layout: wgpu::BindGroupLayout,
    post_layout: wgpu::BindGroupLayout,
    march: wgpu::RenderPipeline,
    resolve: wgpu::RenderPipeline,
    composite: wgpu::RenderPipeline,
    noise_sampler: wgpu::Sampler,
    clamp_sampler: wgpu::Sampler,
    targets: Option<Targets>,
    /// How many clouds this frame draws.
    count: u32,
    /// Whether it marches the cloud deck.
    deck: bool,
    /// Which history the frame writes.
    current: usize,
    /// Whether last frame drew clouds into the other history.
    history_valid: bool,
    frame: u64,
}

impl Smoke {
    pub fn new(
        device: &wgpu::Device,
        frame_layout: &wgpu::BindGroupLayout,
        shader: &str,
        cache: Option<&wgpu::PipelineCache>,
    ) -> Self {
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ackee smoke"),
            size: size_of::<SmokeUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let clouds = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ackee smoke clouds"),
            size: (size_of::<SmokeGpu>() * MAX_SMOKE_VOLUMES) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let fragment = wgpu::ShaderStages::FRAGMENT;
        let uniform_entry = wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: fragment,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let depth_entry = wgpu::BindGroupLayoutEntry {
            binding: 2,
            visibility: fragment,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Depth,
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let texture = |binding, dimension, filterable| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: fragment,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable },
                view_dimension: dimension,
                multisampled: false,
            },
            count: None,
        };
        let sampler = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: fragment,
            ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
            count: None,
        };
        let march_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ackee smoke march layout"),
            entries: &[
                uniform_entry,
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: fragment,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                depth_entry,
                texture(3, wgpu::TextureViewDimension::D3, true),
                texture(4, wgpu::TextureViewDimension::D3, true),
                sampler(5),
                sampler(6),
            ],
        });
        let post_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ackee smoke post layout"),
            entries: &[
                uniform_entry,
                depth_entry,
                sampler(6),
                texture(7, wgpu::TextureViewDimension::D2, true),
                texture(8, wgpu::TextureViewDimension::D2, false),
                texture(9, wgpu::TextureViewDimension::D2, true),
            ],
        });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("ackee smoke shader"),
            source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(shader)),
        });
        let pipeline = |label: &str,
                        second: &wgpu::BindGroupLayout,
                        entry: &str,
                        targets: &[Option<wgpu::ColorTargetState>]| {
            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(label),
                bind_group_layouts: &[Some(frame_layout), Some(second)],
                immediate_size: 0,
            });
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some("vs_fullscreen"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    targets,
                }),
                multiview_mask: None,
                cache,
            })
        };
        let march = pipeline(
            "ackee smoke march",
            &march_layout,
            "fs_march",
            &[Some(COLOUR_FORMAT.into()), Some(DEPTH_FORMAT.into())],
        );
        let resolve = pipeline(
            "ackee smoke resolve",
            &post_layout,
            "fs_resolve",
            &[Some(COLOUR_FORMAT.into())],
        );
        let composite = pipeline(
            "ackee smoke composite",
            &post_layout,
            "fs_composite",
            &[Some(wgpu::ColorTargetState {
                format: crate::post::HDR_FORMAT,
                // What is behind, times what the smoke lets through, plus what it scatters.
                blend: Some(wgpu::BlendState {
                    color: wgpu::BlendComponent {
                        src_factor: wgpu::BlendFactor::One,
                        dst_factor: wgpu::BlendFactor::SrcAlpha,
                        operation: wgpu::BlendOperation::Add,
                    },
                    alpha: wgpu::BlendComponent {
                        src_factor: wgpu::BlendFactor::Zero,
                        dst_factor: wgpu::BlendFactor::One,
                        operation: wgpu::BlendOperation::Add,
                    },
                }),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        );
        let noise_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("ackee smoke noise sampler"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            address_mode_w: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let clamp_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("ackee smoke sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        Self {
            uniform,
            clouds,
            march_layout,
            post_layout,
            march,
            resolve,
            composite,
            noise_sampler,
            clamp_sampler,
            targets: None,
            count: 0,
            deck: false,
            current: 0,
            history_valid: false,
            frame: 0,
        }
    }

    /// Whether this frame draws any smoke.
    pub fn active(&self) -> bool {
        (self.count > 0 || self.deck) && self.targets.is_some()
    }

    /// Picks this frame's clouds and writes what the passes read. A frame with none frees
    /// nothing and costs nothing, and forgets the history, which no longer shows this camera.
    pub fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        placed: &[PlacedSmoke],
        view: &SmokeView,
    ) {
        let drawn_last = self.count > 0 || self.deck;
        let clouds = match placed.is_empty() {
            true => Vec::new(),
            false => select(placed, &view.view_proj, view.camera),
        };
        self.count = clouds.len() as u32;
        self.deck = view.deck.is_some();
        if clouds.is_empty() && !self.deck {
            self.history_valid = false;
            return;
        }
        let half = (
            view.size.0.div_ceil(2).max(1),
            view.size.1.div_ceil(2).max(1),
        );
        if self.targets.as_ref().is_none_or(|t| t.size != half) {
            self.targets = Some(make_targets(device, half));
            self.history_valid = false;
        } else {
            self.history_valid = drawn_last;
        }
        self.current = 1 - self.current;
        self.frame = self.frame.wrapping_add(1);
        if !clouds.is_empty() {
            queue.write_buffer(&self.clouds, 0, bytemuck::cast_slice(&clouds));
        }
        let (billow, sun, from) = view.deck.unwrap_or_default();
        let golden = 0.618_034_f32;
        let uniform = SmokeUniform {
            inverse_view_proj: view.view_proj.inverse().to_cols_array_2d(),
            previous_view_proj: view.previous_view_proj.to_cols_array_2d(),
            camera: [
                view.camera.x,
                view.camera.y,
                view.camera.z,
                clouds.len() as f32,
            ],
            size: [
                half.0 as f32,
                half.1 as f32,
                view.size.0 as f32,
                view.size.1 as f32,
            ],
            params: [
                ((self.frame % 64) as f32 * golden).fract(),
                f32::from(u8::from(self.history_valid)),
                HISTORY_BLEND,
                (self.frame % 1024) as f32,
            ],
            deck: [f32::from(u8::from(self.deck)), billow, 0.0, 0.0],
            deck_sun: [sun[0], sun[1], sun[2], 0.0],
            deck_from: [from.x, from.y, from.z, 0.0],
        };
        queue.write_buffer(&self.uniform, 0, bytemuck::bytes_of(&uniform));
    }

    /// Marches, resolves and composites this frame's clouds over `target`, the lit frame, in
    /// front of the scene whose depth is `depth`. `noise` is the cloud deck's shape and detail
    /// volumes.
    #[allow(clippy::too_many_arguments)]
    pub fn record(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        frame_bind_group: &wgpu::BindGroup,
        noise: (&wgpu::TextureView, &wgpu::TextureView),
        target: &wgpu::TextureView,
        depth: &wgpu::TextureView,
        size: (u32, u32),
    ) {
        let Some(targets) = self.targets.as_ref().filter(|_| self.active()) else {
            return;
        };
        let march_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ackee smoke march"),
            layout: &self.march_layout,
            entries: &[
                buffer(0, &self.uniform),
                buffer(1, &self.clouds),
                view(2, depth),
                view(3, noise.0),
                view(4, noise.1),
                sampler(5, &self.noise_sampler),
                sampler(6, &self.clamp_sampler),
            ],
        });
        let post_group = |a: &wgpu::TextureView, b: &wgpu::TextureView| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("ackee smoke post"),
                layout: &self.post_layout,
                entries: &[
                    buffer(0, &self.uniform),
                    view(2, depth),
                    sampler(6, &self.clamp_sampler),
                    view(7, a),
                    view(8, &targets.depth),
                    view(9, b),
                ],
            })
        };
        let written = &targets.history[self.current];
        let previous = &targets.history[1 - self.current];
        let resolve_group = post_group(&targets.colour, previous);
        let composite_group = post_group(written, &targets.colour);
        let half = targets.size;
        {
            let mut pass = begin(
                encoder,
                "ackee smoke march",
                &[&targets.colour, &targets.depth],
            );
            pass.set_viewport(0.0, 0.0, half.0 as f32, half.1 as f32, 0.0, 1.0);
            pass.set_pipeline(&self.march);
            pass.set_bind_group(0, frame_bind_group, &[]);
            pass.set_bind_group(1, &march_group, &[]);
            pass.draw(0..3, 0..1);
        }
        {
            let mut pass = begin(encoder, "ackee smoke resolve", &[written]);
            pass.set_viewport(0.0, 0.0, half.0 as f32, half.1 as f32, 0.0, 1.0);
            pass.set_pipeline(&self.resolve);
            pass.set_bind_group(0, frame_bind_group, &[]);
            pass.set_bind_group(1, &resolve_group, &[]);
            pass.draw(0..3, 0..1);
        }
        let mut pass = encoder.begin_pass(&wgpu::RenderPassDescriptor {
            label: Some("ackee smoke composite"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_viewport(0.0, 0.0, size.0 as f32, size.1 as f32, 0.0, 1.0);
        pass.set_pipeline(&self.composite);
        pass.set_bind_group(0, frame_bind_group, &[]);
        pass.set_bind_group(1, &composite_group, &[]);
        pass.draw(0..3, 0..1);
    }
}

fn buffer(binding: u32, buffer: &wgpu::Buffer) -> wgpu::BindGroupEntry<'_> {
    wgpu::BindGroupEntry {
        binding,
        resource: buffer.as_entire_binding(),
    }
}

fn view(binding: u32, view: &wgpu::TextureView) -> wgpu::BindGroupEntry<'_> {
    wgpu::BindGroupEntry {
        binding,
        resource: wgpu::BindingResource::TextureView(view),
    }
}

fn sampler(binding: u32, sampler: &wgpu::Sampler) -> wgpu::BindGroupEntry<'_> {
    wgpu::BindGroupEntry {
        binding,
        resource: wgpu::BindingResource::Sampler(sampler),
    }
}

/// A pass that clears `targets` and writes all of them.
fn begin<'e>(
    encoder: &'e mut wgpu::CommandEncoder,
    label: &str,
    targets: &[&wgpu::TextureView],
) -> wgpu::RenderPass<'e> {
    let attachments: Vec<_> = targets
        .iter()
        .map(|view| {
            Some(wgpu::RenderPassColorAttachment {
                view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color {
                        r: 0.0,
                        g: 0.0,
                        b: 0.0,
                        a: 1.0,
                    }),
                    store: wgpu::StoreOp::Store,
                },
            })
        })
        .collect();
    encoder.begin_pass(&wgpu::RenderPassDescriptor {
        label: Some(label),
        color_attachments: &attachments,
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    })
}

fn make_targets(device: &wgpu::Device, size: (u32, u32)) -> Targets {
    let make = |label: &str, format| {
        device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width: size.0,
                    height: size.1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
            .create_view(&Default::default())
    };
    Targets {
        size,
        colour: make("ackee smoke march", COLOUR_FORMAT),
        depth: make("ackee smoke depth", DEPTH_FORMAT),
        history: [
            make("ackee smoke history a", COLOUR_FORMAT),
            make("ackee smoke history b", COLOUR_FORMAT),
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grenade() -> SmokeVolumeDesc {
        SmokeVolumeDesc::default()
    }

    #[test]
    fn a_cloud_grows_then_holds_then_thins_away() {
        let desc = grenade();
        let burst = smoke_state(&desc, 0.0);
        assert!(
            burst.radius < desc.radius * 0.3 && burst.opacity == 0.0,
            "{burst:?}"
        );
        let grown = smoke_state(&desc, desc.growth);
        assert!((grown.grown - 1.0).abs() < 1e-6);
        assert!(
            grown.radius >= desc.radius && grown.opacity == 1.0,
            "{grown:?}"
        );
        let middle = smoke_state(&desc, 10.0);
        assert!(middle.radius > grown.radius, "it spreads: {middle:?}");
        assert_eq!((middle.opacity, middle.thin), (1.0, 0.0));
        let late = smoke_state(&desc, desc.lifetime - desc.fade * 0.5);
        assert!(late.thin > 0.3 && late.thin < 0.7, "{late:?}");
        assert!(late.opacity > 0.0 && late.opacity < 1.0, "{late:?}");
        let gone = smoke_state(&desc, desc.lifetime);
        assert_eq!(gone.opacity, 0.0);
    }

    #[test]
    fn the_wind_carries_a_grown_cloud_and_it_climbs() {
        let mut cloud = SmokeVolume::new(grenade());
        let wind = Vec3::new(4.0, 9.0, 0.0);
        for _ in 0..60 {
            cloud.advance(1.0 / 60.0, wind);
        }
        let early = cloud.drift;
        assert!(
            early.x < 4.0 * cloud.desc.wind * 0.5,
            "held while it pours out: {early:?}"
        );
        assert!(early.y > 0.0, "{early:?}");
        for _ in 0..600 {
            cloud.advance(1.0 / 60.0, wind);
        }
        assert!(cloud.drift.x > 20.0, "{:?}", cloud.drift);
        assert!(
            cloud.drift.z.abs() < 1e-4 && cloud.drift.y < 2.0,
            "{:?}",
            cloud.drift
        );
        cloud.advance(f32::NAN, wind);
        assert!(cloud.drift.is_finite() && !cloud.finished());
        cloud.advance(cloud.desc.lifetime, wind);
        assert!(cloud.finished());
    }

    #[test]
    fn a_frame_draws_the_nearest_clouds_in_view() {
        use ackee_core::math::camera::rh::{proj::directx::perspective, view::look_at_mat4};
        let view_proj = perspective(1.2, 16.0 / 9.0, 0.1, 5000.0)
            * look_at_mat4(Vec3::new(0.0, 2.0, 0.0), Vec3::new(0.0, 2.0, -1.0), Vec3::Y);
        let at = |x: f32, z: f32, age: f32| PlacedSmoke {
            volume: SmokeVolume {
                age,
                ..SmokeVolume::new(grenade())
            },
            origin: Vec3::new(x, 0.0, z),
        };
        let placed = vec![
            at(0.0, -80.0, 5.0),
            at(0.0, -20.0, 5.0),
            at(0.0, 60.0, 5.0),    // behind the camera
            at(400.0, -20.0, 5.0), // off to the side
            at(0.0, -30.0, 0.0),   // not out yet
            at(0.0, -40.0, 99.0),  // gone
        ];
        let drawn = select(&placed, &view_proj, Vec3::new(0.0, 2.0, 0.0));
        assert_eq!(drawn.len(), 2);
        assert_eq!(drawn[0].base[2], -20.0);
        assert_eq!(drawn[1].base[2], -80.0);
        let many: Vec<_> = (0..100).map(|i| at(0.0, -10.0 - i as f32, 5.0)).collect();
        let drawn = select(&many, &view_proj, Vec3::new(0.0, 2.0, 0.0));
        assert_eq!(drawn.len(), MAX_SMOKE_VOLUMES);
        assert_eq!(drawn[0].base[2], -10.0);
    }

    #[test]
    fn two_grenades_are_cut_from_different_noise_and_one_from_the_same() {
        let one = PlacedSmoke {
            volume: SmokeVolume {
                age: 5.0,
                ..SmokeVolume::new(grenade())
            },
            origin: Vec3::new(10.0, 0.0, 3.0),
        };
        let two = PlacedSmoke {
            origin: Vec3::new(14.0, 0.0, 3.0),
            ..one
        };
        let a = gpu_cloud(&one).unwrap();
        assert_eq!(a, gpu_cloud(&one).unwrap());
        assert_ne!(a.noise, gpu_cloud(&two).unwrap().noise);
    }

    #[test]
    fn the_record_matches_the_shader() {
        assert_eq!(size_of::<SmokeGpu>(), 80);
        assert_eq!(size_of::<SmokeUniform>(), 224);
    }
}

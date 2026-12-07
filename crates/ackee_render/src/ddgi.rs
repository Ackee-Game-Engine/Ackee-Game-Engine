//! Dynamic diffuse global illumination: a grid of probes around the camera that trace the
//! voxel clipmap every frame, so indirect light follows a door opening or the sun moving
//! ([ADR 0030](../../../docs/adr/0030-ddgi.md)).
//!
//! [`PROBE_CASCADES`] cascades of [`PROBE_COUNTS`] probes sit around the camera, snapped to
//! their own spacing the way the clipmap's cascades are. Each probe keeps two octahedral maps
//! in an atlas: the irradiance arriving from every direction ([`PROBE_IRRADIANCE_SIZE`]²) and
//! how far away the geometry in that direction is, with the square of that distance
//! ([`PROBE_DISTANCE_SIZE`]²) — the moments a Chebyshev test uses to stop light leaking
//! through walls.
//!
//! A frame updates an eighth of the probes, in two compute passes:
//! 1. **Rays** ([`probe_rays.wgsl`](../shaders/probe_rays.wgsl)) traces [`PROBE_RAYS`] rays
//!    from each of them through the clipmap, writing the radiance and distance each one met.
//!    The directions are a spherical Fibonacci set turned by a rotation hashed from the frame
//!    counter, so the set differs every frame and is the same on every run.
//! 2. **Blend** ([`probe_blend.wgsl`](../shaders/probe_blend.wgsl)) gathers the rays into each
//!    texel of the probe's maps, weighted by the cosine with the texel's direction, and blends
//!    the result into what the atlas already holds.
//! 3. **Classify** ([`probe_classify.wgsl`](../shaders/probe_classify.wgsl)) reads the same
//!    rays once more and decides where the probe should sit and whether it counts: a probe
//!    whose rays mostly meet back faces is inside geometry and stops contributing, and one
//!    with a surface too close steps away from it. The next update traces from there.
//!
//! Which probes update is `index % 8 == frame % 8`, so every probe is refreshed within eight
//! frames and the choice is a pure function of the frame counter — nothing here depends on
//! what a previous run did, which is what keeps two runs of a frame identical.

use crate::graph::BeginPass as _;
use std::borrow::Cow;

use ackee_asset::probes::ProbeVolumeData;
use ackee_core::math::Vec3;
use bytemuck::{Pod, Zeroable};

/// Probes along each axis of a cascade. Must match `common/probes.wgsl`.
pub const PROBE_COUNTS: [u32; 3] = [16, 8, 16];
/// Probe grids around the camera, from the finest to the coarsest.
pub const PROBE_CASCADES: usize = 2;
/// Probes in one cascade.
pub const PROBES_PER_CASCADE: usize =
    (PROBE_COUNTS[0] * PROBE_COUNTS[1] * PROBE_COUNTS[2]) as usize;
/// Texels across a probe's irradiance map, before its one-texel border.
pub const PROBE_IRRADIANCE_SIZE: u32 = 8;
/// Texels across a probe's distance map, before its one-texel border.
pub const PROBE_DISTANCE_SIZE: u32 = 16;
/// Rays a probe traces when it updates.
pub const PROBE_RAYS: u32 = 128;
/// One probe in this many updates each frame.
pub const PROBE_UPDATE_FRACTION: u32 = 8;
/// How far a probe may move from its grid position, as a share of the spacing. Must match
/// `probe_classify.wgsl`.
pub const PROBE_MAX_OFFSET: f32 = 0.45;
/// How much coarser each cascade is than the one before it.
const CASCADE_RATIO: f32 = 4.0;
/// Probes that update in a frame.
const UPDATING: u32 = (PROBES_PER_CASCADE * PROBE_CASCADES) as u32 / PROBE_UPDATE_FRACTION;
/// Rays per ray-pass workgroup (`@workgroup_size(64)`).
const RAYS_PER_GROUP: u32 = 64;

const ATLAS_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

/// Whether the probes are traced, and how far apart they sit.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ProbeSettings {
    /// Whether frames update the probes. Off by default, like the clipmap they trace: a game
    /// that shades from baked lighting pays nothing.
    pub enabled: bool,
    /// Meters between probes in the finest cascade. The cascade is [`PROBE_COUNTS`] probes
    /// across, and each cascade after it four times that.
    pub spacing: f32,
}

impl Default for ProbeSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            spacing: 1.0,
        }
    }
}

impl ProbeSettings {
    /// The spacing of a cascade in meters.
    pub fn spacing_of(&self, cascade: usize) -> f32 {
        self.spacing * CASCADE_RATIO.powi(cascade as i32)
    }
}

/// Where one cascade of probes sits.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ProbeCascade {
    /// The world position of probe (0, 0, 0).
    pub origin: Vec3,
    pub spacing: f32,
}

impl ProbeCascade {
    /// The cascade around `camera`, snapped to whole probe spacings so that a probe keeps
    /// covering the same piece of the world as the camera moves.
    pub fn around(camera: Vec3, spacing: f32) -> Self {
        let counts = Vec3::new(
            PROBE_COUNTS[0] as f32,
            PROBE_COUNTS[1] as f32,
            PROBE_COUNTS[2] as f32,
        );
        let corner = camera - (counts - Vec3::ONE) * spacing * 0.5;
        Self {
            origin: (corner / spacing).floor() * spacing,
            spacing,
        }
    }

    /// The probe at a grid position.
    pub fn probe(&self, [x, y, z]: [u32; 3]) -> Vec3 {
        self.origin + Vec3::new(x as f32, y as f32, z as f32) * self.spacing
    }

    /// The corner past the last probe.
    pub fn end(&self) -> Vec3 {
        self.probe([
            PROBE_COUNTS[0] - 1,
            PROBE_COUNTS[1] - 1,
            PROBE_COUNTS[2] - 1,
        ])
    }
}

/// A probe's irradiance map read back from the GPU, for tests and tools.
#[derive(Debug, Clone, PartialEq)]
pub struct ProbeSnapshot {
    pub cascade: ProbeCascade,
    /// Every probe's octahedral irradiance map, `PROBE_IRRADIANCE_SIZE`² texels each, probes
    /// in x, then y, then z order.
    pub irradiance: Vec<[f32; 3]>,
    /// Per probe, in the same order: how far it moved from its grid position, in meters.
    pub offsets: Vec<Vec3>,
    /// Per probe: whether it is out in the open, and so counts. A probe inside geometry sees
    /// nothing but the inside of the world.
    pub live: Vec<bool>,
}

impl ProbeSnapshot {
    /// A probe's flat index.
    pub fn index([x, y, z]: [u32; 3]) -> usize {
        (x + y * PROBE_COUNTS[0] + z * PROBE_COUNTS[0] * PROBE_COUNTS[1]) as usize
    }

    /// The light a probe sees arriving from `direction`, from the texel that direction lands
    /// on in its octahedral map.
    pub fn irradiance_at(&self, probe: [u32; 3], direction: Vec3) -> [f32; 3] {
        let size = PROBE_IRRADIANCE_SIZE;
        let uv = octahedral_uv(direction.normalize_or_zero()) * size as f32;
        let column = (uv.x as u32).min(size - 1);
        let row = (uv.y as u32).min(size - 1);
        self.irradiance
            [Self::index(probe) * (size * size) as usize + (row * size + column) as usize]
    }

    /// Where a probe ended up: its grid position plus what the classification moved it by.
    pub fn position(&self, probe: [u32; 3]) -> Vec3 {
        self.cascade.probe(probe) + self.offsets[Self::index(probe)]
    }

    /// Whether a probe is out in the open.
    pub fn is_live(&self, probe: [u32; 3]) -> bool {
        self.live[Self::index(probe)]
    }

    /// Turns what the probes hold into a baked light probe volume, so the Downlevel tier --
    /// which has no clipmap and no probes -- can be lit by the same light. Every probe of the
    /// volume gathers the live dynamic probes around it, trilinearly, and each octahedral map
    /// is projected onto the L1 spherical harmonics the baked format stores.
    ///
    /// This is the editor's "Bake from DDGI": milliseconds, against seconds for the CPU path
    /// tracer, and it bakes the light as it stands rather than as the tracer imagines it.
    pub fn bake_volume(&self, min: Vec3, max: Vec3, counts: [u32; 3]) -> ProbeVolumeData {
        let size = Vec3::new(
            (counts[0] - 1).max(1) as f32,
            (counts[1] - 1).max(1) as f32,
            (counts[2] - 1).max(1) as f32,
        );
        let cell = (max - min) / size;
        let probes = (0..counts[0] * counts[1] * counts[2])
            .map(|index| {
                let at = [
                    index % counts[0],
                    (index / counts[0]) % counts[1],
                    index / (counts[0] * counts[1]),
                ];
                let position = min + Vec3::new(at[0] as f32, at[1] as f32, at[2] as f32) * cell;
                self.baked_probe(position)
            })
            .collect();
        ProbeVolumeData {
            min: min.to_array(),
            max: max.to_array(),
            counts,
            probes,
        }
    }

    /// One baked probe: the dynamic probes around `position`, weighted trilinearly and by
    /// whether they count at all, with their octahedral maps projected onto L1.
    fn baked_probe(&self, position: Vec3) -> ackee_asset::probes::Probe {
        let last = Vec3::new(
            (PROBE_COUNTS[0] - 1) as f32,
            (PROBE_COUNTS[1] - 1) as f32,
            (PROBE_COUNTS[2] - 1) as f32,
        );
        let grid =
            ((position - self.cascade.origin) / self.cascade.spacing).clamp(Vec3::ZERO, last);
        let base = grid.floor();
        let f = grid - base;
        let mut sh = [Vec3::ZERO; 4];
        let mut weights = 0.0;
        let mut live = 0.0;
        for corner in 0..8u32 {
            let offset = Vec3::new(
                (corner & 1) as f32,
                ((corner >> 1) & 1) as f32,
                ((corner >> 2) & 1) as f32,
            );
            let at = (base + offset).min(last);
            let probe = [at.x as u32, at.y as u32, at.z as u32];
            let trilinear = (Vec3::ONE - f) * (Vec3::ONE - offset) + f * offset;
            let weight = trilinear.x * trilinear.y * trilinear.z;
            if weight <= 0.0 {
                continue;
            }
            live += weight * f32::from(u8::from(self.is_live(probe)));
            if !self.is_live(probe) {
                continue;
            }
            for (coefficient, value) in sh.iter_mut().zip(self.probe_harmonics(probe)) {
                *coefficient += value * weight;
            }
            weights += weight;
        }
        if weights > 1e-6 {
            for coefficient in &mut sh {
                *coefficient /= weights;
            }
        }
        ackee_asset::probes::Probe {
            sh: sh.map(|coefficient| coefficient.to_array()),
            // The dynamic probes keep their distances in an atlas of their own, which this
            // doesn't read; a large mean distance leaves the baked volume's visibility test
            // neutral rather than guessing.
            distance: self.cascade.spacing * PROBE_COUNTS[0] as f32,
            validity: f32::from(u8::from(live > 0.5)),
        }
    }

    /// A probe's octahedral map projected onto the L1 spherical harmonics, in the order the
    /// baked format stores (constant, y, z, x).
    fn probe_harmonics(&self, probe: [u32; 3]) -> [Vec3; 4] {
        let size = PROBE_IRRADIANCE_SIZE;
        let texels = (size * size) as usize;
        let start = Self::index(probe) * texels;
        let mut sh = [Vec3::ZERO; 4];
        for texel in 0..texels {
            let x = texel as u32 % size;
            let y = texel as u32 / size;
            let uv = (ackee_core::math::Vec2::new(x as f32, y as f32)
                + ackee_core::math::Vec2::splat(0.5))
                / size as f32;
            let direction = octahedral_direction(uv);
            let value = Vec3::from(self.irradiance[start + texel]);
            // Y00 and Y1m, the same basis `ackee_asset::environment::sh_basis` uses.
            let basis = [
                0.282_095_f32,
                0.488_603 * direction.y,
                0.488_603 * direction.z,
                0.488_603 * direction.x,
            ];
            for (coefficient, b) in sh.iter_mut().zip(basis) {
                *coefficient += value * b;
            }
        }
        // The map already holds irradiance over pi as a function of the normal, so this is a
        // plain projection: no cosine convolution, which is what the path tracer's bands do.
        let weight = 4.0 * std::f32::consts::PI / texels as f32;
        sh.map(|coefficient| coefficient * weight)
    }

    /// The average light a probe sees, over its whole map.
    pub fn average(&self, probe: [u32; 3]) -> [f32; 3] {
        let size = (PROBE_IRRADIANCE_SIZE * PROBE_IRRADIANCE_SIZE) as usize;
        let start = Self::index(probe) * size;
        let mut total = [0.0f32; 3];
        for texel in &self.irradiance[start..start + size] {
            for channel in 0..3 {
                total[channel] += texel[channel];
            }
        }
        total.map(|c| c / size as f32)
    }
}

/// The direction a point on an octahedral map looks along. Mirrors `octahedral_direction` in
/// `common/probes.wgsl`.
fn octahedral_direction(uv: ackee_core::math::Vec2) -> Vec3 {
    let p = uv * 2.0 - ackee_core::math::Vec2::splat(1.0);
    let mut direction = Vec3::new(p.x, p.y, 1.0 - p.x.abs() - p.y.abs());
    if direction.z < 0.0 {
        direction = Vec3::new(
            (1.0 - direction.y.abs()) * direction.x.signum(),
            (1.0 - direction.x.abs()) * direction.y.signum(),
            direction.z,
        );
    }
    direction.normalize_or_zero()
}

/// Where a direction lands on an octahedral map, in [0, 1]. Mirrors `octahedral_uv` in
/// `common/probes.wgsl`.
fn octahedral_uv(direction: Vec3) -> ackee_core::math::Vec2 {
    use ackee_core::math::Vec2;
    let n = direction / (direction.x.abs() + direction.y.abs() + direction.z.abs()).max(1e-6);
    let uv = if n.z < 0.0 {
        Vec2::new(
            (1.0 - n.y.abs()) * if n.x >= 0.0 { 1.0 } else { -1.0 },
            (1.0 - n.x.abs()) * if n.y >= 0.0 { 1.0 } else { -1.0 },
        )
    } else {
        Vec2::new(n.x, n.y)
    };
    uv * 0.5 + Vec2::splat(0.5)
}

/// The probe passes' preprocessed sources.
pub(crate) struct ProbeShaders<'a> {
    pub rays: &'a str,
    /// The same rays against the acceleration structures, where the GPU has them.
    pub traced_rays: Option<&'a str>,
    pub blend: &'a str,
    pub classify: &'a str,
    pub debug: &'a str,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct FrameUniform {
    /// Per cascade: xyz the world position of probe (0, 0, 0), w the spacing.
    cascades: [[f32; 4]; PROBE_CASCADES],
    /// x: the frame counter
    params: [u32; 4],
}

struct Layouts {
    /// Group 1 of the ray pass: the clipmap it traces.
    clipmap: wgpu::BindGroupLayout,
    /// Group 2 of the ray pass.
    rays: wgpu::BindGroupLayout,
    /// The blend pass's only group, one bind group per atlas, and the classify pass's, which
    /// has the same shape: a uniform, the rays, a history texture and a target.
    blend: wgpu::BindGroupLayout,
    /// The debug view's only group: the clipmap behind the probes, and the probes.
    debug: wgpu::BindGroupLayout,
}

struct Pipelines {
    rays: wgpu::ComputePipeline,
    /// The ray pass that traces the scene instead of marching the clipmap. `None` on a GPU
    /// without ray queries.
    traced_rays: Option<wgpu::ComputePipeline>,
    irradiance: wgpu::ComputePipeline,
    distance: wgpu::ComputePipeline,
    classify: wgpu::ComputePipeline,
    debug: wgpu::RenderPipeline,
}

/// An atlas and the copy of it a frame blends against.
struct Atlas {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    history: wgpu::Texture,
    /// The copy the passes read. Other passes bind it too: the rays read where the probes
    /// moved to at their last update.
    history_view: wgpu::TextureView,
    group: wgpu::BindGroup,
    size: wgpu::Extent3d,
}

/// The probe grid on the GPU.
pub(crate) struct ProbeVolumes {
    settings: ProbeSettings,
    cascades: [ProbeCascade; PROBE_CASCADES],
    frame: wgpu::Buffer,
    irradiance: Atlas,
    distance: Atlas,
    layouts: Layouts,
    pipelines: Pipelines,
    clipmap_group: wgpu::BindGroup,
    rays_group: wgpu::BindGroup,
    debug_group: wgpu::BindGroup,
    /// How many frames have been traced, which picks the probes and turns the rays.
    frames: u32,
}

impl ProbeVolumes {
    pub fn new(
        device: &wgpu::Device,
        shaders: &ProbeShaders<'_>,
        frame_layout: &wgpu::BindGroupLayout,
        ray_scene_layout: Option<&wgpu::BindGroupLayout>,
        clipmap: [&wgpu::TextureView; 3],
        clipmap_frame: &wgpu::Buffer,
        cache: Option<&wgpu::PipelineCache>,
    ) -> Self {
        let layouts = Layouts::new(device);
        let pipelines = Pipelines::new(
            device,
            &layouts,
            shaders,
            frame_layout,
            ray_scene_layout,
            cache,
        );
        let frame = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ackee probe frame"),
            size: size_of::<FrameUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let rays = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("ackee probe rays"),
            size: wgpu::Extent3d {
                width: PROBE_RAYS,
                height: UPDATING,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: ATLAS_FORMAT,
            usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let rays_view = rays.create_view(&Default::default());
        let irradiance = Atlas::new(
            device,
            &layouts.blend,
            (&frame, &rays_view),
            atlas_size(PROBE_IRRADIANCE_SIZE),
        );
        let distance = Atlas::new(
            device,
            &layouts.blend,
            (&frame, &rays_view),
            atlas_size(PROBE_DISTANCE_SIZE),
        );

        let clipmap_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ackee probe clipmap"),
            layout: &layouts.clipmap,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: clipmap_frame.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(clipmap[0]),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(clipmap[1]),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(clipmap[2]),
                },
            ],
        });
        let rays_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ackee probe rays"),
            layout: &layouts.rays,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: frame.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&rays_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    // The irradiance atlas's own history: its lower rows are where each probe
                    // moved to at its last update.
                    resource: wgpu::BindingResource::TextureView(&irradiance.history_view),
                },
            ],
        });
        let debug_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ackee probe debug"),
            layout: &layouts.debug,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: clipmap_frame.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(clipmap[0]),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(clipmap[2]),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: frame.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(&irradiance.view),
                },
            ],
        });
        Self {
            settings: ProbeSettings::default(),
            cascades: cascades_around(Vec3::ZERO, ProbeSettings::default()),
            frame,
            irradiance,
            distance,
            layouts,
            pipelines,
            clipmap_group,
            rays_group,
            debug_group,
            frames: 0,
        }
    }

    pub fn settings(&self) -> ProbeSettings {
        self.settings
    }

    pub fn set_settings(&mut self, settings: ProbeSettings) {
        self.settings = settings;
    }

    /// The irradiance atlas, which the frame graph imports: it is this frame's result and the
    /// next frame's history at once.
    pub fn view(&self) -> &wgpu::TextureView {
        &self.irradiance.view
    }

    /// What the shading reads: where the cascades sit and whether the probes are on, then the
    /// irradiance atlas (whose lower rows place each probe) and the distance atlas.
    pub fn frame_resources(&self) -> (&wgpu::Buffer, [&wgpu::TextureView; 2]) {
        (&self.frame, [&self.irradiance.view, &self.distance.view])
    }

    pub fn rebuild_pipelines(
        &mut self,
        device: &wgpu::Device,
        shaders: &ProbeShaders<'_>,
        frame_layout: &wgpu::BindGroupLayout,
        ray_scene_layout: Option<&wgpu::BindGroupLayout>,
        cache: Option<&wgpu::PipelineCache>,
    ) {
        self.pipelines = Pipelines::new(
            device,
            &self.layouts,
            shaders,
            frame_layout,
            ray_scene_layout,
            cache,
        );
    }

    /// Places the cascades around the camera and counts the frame, which picks the probes
    /// that update and turns their rays. `tracing` says whether this frame updates them at
    /// all: the shading reads that flag, so a frame that stops tracing stops reading too.
    pub fn prepare(&mut self, queue: &wgpu::Queue, camera: Vec3, tracing: bool) {
        self.cascades = cascades_around(camera, self.settings);
        queue.write_buffer(
            &self.frame,
            0,
            bytemuck::bytes_of(&FrameUniform {
                cascades: self
                    .cascades
                    .map(|c| [c.origin.x, c.origin.y, c.origin.z, c.spacing]),
                params: [self.frames, u32::from(tracing), 0, 0],
            }),
        );
        if tracing {
            self.frames = self.frames.wrapping_add(1);
        }
    }

    /// Records the ray and blend passes. `frame` is the renderer's frame bind group, which the
    /// rays read the sky from.
    /// Whether the probes can trace the scene rather than march the clipmap on this device.
    pub fn can_trace(&self) -> bool {
        self.pipelines.traced_rays.is_some()
    }

    /// `ray_scene` is this frame's ray-scene bind group, on a frame that traces; without one
    /// the probes march the voxel clipmap as they always have.
    pub fn record(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        frame: &wgpu::BindGroup,
        ray_scene: Option<&wgpu::BindGroup>,
    ) {
        // The blend passes read the value a probe already had, so each atlas keeps a copy of
        // itself from before this frame. A probe that isn't updating is simply left alone.
        for atlas in [&self.irradiance, &self.distance] {
            encoder.copy_texture_to_texture(
                atlas.texture.as_image_copy(),
                atlas.history.as_image_copy(),
                atlas.size,
            );
        }
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("ackee probe rays"),
                timestamp_writes: None,
            });
            match ray_scene.zip(self.pipelines.traced_rays.as_ref()) {
                Some((scene, traced)) => {
                    pass.set_pipeline(traced);
                    pass.set_bind_group(0, frame, &[]);
                    pass.set_bind_group(1, scene, &[]);
                }
                None => {
                    pass.set_pipeline(&self.pipelines.rays);
                    pass.set_bind_group(0, frame, &[]);
                    pass.set_bind_group(1, &self.clipmap_group, &[]);
                }
            }
            pass.set_bind_group(2, &self.rays_group, &[]);
            pass.dispatch_workgroups(PROBE_RAYS.div_ceil(RAYS_PER_GROUP), UPDATING, 1);
        }
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("ackee probe blend"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.pipelines.irradiance);
            pass.set_bind_group(0, &self.irradiance.group, &[]);
            pass.dispatch_workgroups(UPDATING, 1, 1);
            pass.set_pipeline(&self.pipelines.distance);
            pass.set_bind_group(0, &self.distance.group, &[]);
            pass.dispatch_workgroups(UPDATING, 1, 1);
        }
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("ackee probe classify"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.pipelines.classify);
            // The state lives in the irradiance atlas, so the classify pass writes it there.
            pass.set_bind_group(0, &self.irradiance.group, &[]);
            pass.dispatch_workgroups(UPDATING.div_ceil(RAYS_PER_GROUP), 1, 1);
        }
    }

    /// Draws the Probes debug view over `target`.
    pub fn draw_debug(&self, encoder: &mut wgpu::CommandEncoder, target: &wgpu::TextureView) {
        let mut pass = encoder.begin_pass(&wgpu::RenderPassDescriptor {
            label: Some("ackee probe debug"),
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
        pass.set_pipeline(&self.pipelines.debug);
        pass.set_bind_group(0, &self.debug_group, &[]);
        pass.draw(0..3, 0..1);
    }

    /// Reads a cascade's irradiance maps back (blocks on the GPU).
    pub fn snapshot(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        cascade: usize,
    ) -> ProbeSnapshot {
        // Every texture here is Rgba16Float, so a row is four halves a texel.
        let read = |texture: &wgpu::Texture, size: wgpu::Extent3d| -> Vec<[f32; 4]> {
            let bytes_per_row = size.width * 8;
            let staging = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("ackee probe readback"),
                size: u64::from(bytes_per_row * size.height),
                usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let mut encoder = device.create_command_encoder(&Default::default());
            encoder.copy_texture_to_buffer(
                texture.as_image_copy(),
                wgpu::TexelCopyBufferInfo {
                    buffer: &staging,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(bytes_per_row),
                        rows_per_image: Some(size.height),
                    },
                },
                size,
            );
            queue.submit([encoder.finish()]);
            staging.map_async(wgpu::MapMode::Read, .., |_| {});
            device
                .poll(wgpu::PollType::wait_indefinitely())
                .expect("the device polls");
            let data = staging.get_mapped_range(..).expect("mapped").to_vec();
            data.as_chunks::<8>()
                .0
                .iter()
                .map(|texel| {
                    [0, 1, 2, 3].map(|channel| {
                        let at = channel * 2;
                        crate::voxel::from_half(u16::from_le_bytes([texel[at], texel[at + 1]]))
                    })
                })
                .collect()
        };
        let size = PROBE_IRRADIANCE_SIZE;
        let atlas = read(&self.irradiance.texture, self.irradiance.size);
        let width = self.irradiance.size.width as usize;
        // Probe by probe, the interior of each tile.
        let mut irradiance = Vec::with_capacity(PROBES_PER_CASCADE * (size * size) as usize);
        let mut offsets = Vec::with_capacity(PROBES_PER_CASCADE);
        let mut live = Vec::with_capacity(PROBES_PER_CASCADE);
        for z in 0..PROBE_COUNTS[2] {
            for y in 0..PROBE_COUNTS[1] {
                for x in 0..PROBE_COUNTS[0] {
                    let [start_x, start_y] = tile_start(cascade, [x, y, z], size);
                    for row in 0..size {
                        for column in 0..size {
                            let at = (start_y + row) as usize * width + (start_x + column) as usize;
                            let texel = atlas[at];
                            irradiance.push([texel[0], texel[1], texel[2]]);
                        }
                    }
                    let [column, row] = state_texel(cascade, [x, y, z]);
                    let at = row as usize * width + column as usize;
                    offsets.push(Vec3::from_slice(&atlas[at][..3]));
                    live.push(atlas[at][3] > 0.5);
                }
            }
        }
        ProbeSnapshot {
            cascade: self.cascades[cascade],
            irradiance,
            offsets,
            live,
        }
    }
}

/// Where a probe's tile starts in an atlas of `size` texels a probe. Mirrors `probe_tile` in
/// `common/probes.wgsl`.
fn tile_start(cascade: usize, [x, y, z]: [u32; 3], size: u32) -> [u32; 2] {
    let bordered = size + 2;
    [
        (x + y * PROBE_COUNTS[0]) * bordered + 1,
        (z + cascade as u32 * PROBE_COUNTS[2]) * bordered + 1,
    ]
}

/// The whole size of an atlas with `size` texels a probe. The irradiance atlas carries the
/// per-probe state (where each probe moved to, and whether it counts) in a strip of rows under
/// its tiles: a texel a probe, and one texture binding instead of two, which the frame bind
/// group is at the edge of what a shader stage may hold.
fn atlas_size(size: u32) -> wgpu::Extent3d {
    let bordered = size + 2;
    let state_rows = match size == PROBE_IRRADIANCE_SIZE {
        true => STATE_ROWS,
        false => 0,
    };
    wgpu::Extent3d {
        width: PROBE_COUNTS[0] * PROBE_COUNTS[1] * bordered,
        height: PROBE_COUNTS[2] * PROBE_CASCADES as u32 * bordered + state_rows,
        depth_or_array_layers: 1,
    }
}

/// Rows of per-probe state under the irradiance tiles. Must match `common/probes.wgsl`.
const STATE_ROWS: u32 = PROBE_COUNTS[2] * PROBE_CASCADES as u32;

/// Where a probe's state texel sits in the irradiance atlas.
fn state_texel(cascade: usize, [x, y, z]: [u32; 3]) -> [u32; 2] {
    [
        x + y * PROBE_COUNTS[0],
        PROBE_COUNTS[2] * PROBE_CASCADES as u32 * (PROBE_IRRADIANCE_SIZE + 2)
            + z
            + cascade as u32 * PROBE_COUNTS[2],
    ]
}

fn cascades_around(camera: Vec3, settings: ProbeSettings) -> [ProbeCascade; PROBE_CASCADES] {
    std::array::from_fn(|cascade| ProbeCascade::around(camera, settings.spacing_of(cascade)))
}

impl Atlas {
    /// A texture the probe passes write and read the last frame's copy of, with the bind
    /// group that does both.
    fn new(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        (frame, rays): (&wgpu::Buffer, &wgpu::TextureView),
        size: wgpu::Extent3d,
    ) -> Self {
        let texture = |label, usage| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: ATLAS_FORMAT,
                usage,
                view_formats: &[],
            })
        };
        use wgpu::TextureUsages as U;
        let atlas = texture(
            "ackee probe atlas",
            U::STORAGE_BINDING | U::TEXTURE_BINDING | U::COPY_SRC,
        );
        let history = texture(
            "ackee probe atlas history",
            U::TEXTURE_BINDING | U::COPY_DST,
        );
        let history_view = history.create_view(&Default::default());
        Self {
            view: atlas.create_view(&Default::default()),
            group: device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("ackee probe blend"),
                layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: frame.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        // The rays of this frame, which both atlases gather from.
                        resource: wgpu::BindingResource::TextureView(rays),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::TextureView(&history_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: wgpu::BindingResource::TextureView(
                            &atlas.create_view(&Default::default()),
                        ),
                    },
                ],
            }),
            texture: atlas,
            history,
            history_view,
            size,
        }
    }
}

impl Layouts {
    fn new(device: &wgpu::Device) -> Self {
        let compute = wgpu::ShaderStages::COMPUTE;
        let uniform = |binding, size| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: compute,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: wgpu::BufferSize::new(size),
            },
            count: None,
        };
        let texture = |binding, dimension| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: compute,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: dimension,
                multisampled: false,
            },
            count: None,
        };
        let storage_texture = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: compute,
            ty: wgpu::BindingType::StorageTexture {
                access: wgpu::StorageTextureAccess::WriteOnly,
                format: ATLAS_FORMAT,
                view_dimension: wgpu::TextureViewDimension::D2,
            },
            count: None,
        };
        let layout = |label, entries: &[wgpu::BindGroupLayoutEntry]| {
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some(label),
                entries,
            })
        };
        let d3 = wgpu::TextureViewDimension::D3;
        let d2 = wgpu::TextureViewDimension::D2;
        Self {
            clipmap: layout(
                "ackee probe clipmap",
                &[
                    uniform(0, size_of::<crate::voxel::FrameUniform>() as u64),
                    texture(1, d3),
                    texture(2, d3),
                    texture(3, d3),
                ],
            ),
            rays: layout(
                "ackee probe rays",
                &[
                    uniform(0, size_of::<FrameUniform>() as u64),
                    storage_texture(1),
                    texture(2, d2),
                ],
            ),
            blend: layout(
                "ackee probe blend",
                &[
                    uniform(0, size_of::<FrameUniform>() as u64),
                    texture(1, d2),
                    texture(2, d2),
                    storage_texture(3),
                ],
            ),
            debug: layout("ackee probe debug", &{
                let fragment = |entry: wgpu::BindGroupLayoutEntry| wgpu::BindGroupLayoutEntry {
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ..entry
                };
                [
                    fragment(uniform(0, size_of::<crate::voxel::FrameUniform>() as u64)),
                    fragment(texture(1, d3)),
                    fragment(texture(2, d3)),
                    fragment(uniform(3, size_of::<FrameUniform>() as u64)),
                    fragment(texture(4, d2)),
                ]
            }),
        }
    }
}

impl Pipelines {
    fn new(
        device: &wgpu::Device,
        layouts: &Layouts,
        shaders: &ProbeShaders<'_>,
        frame_layout: &wgpu::BindGroupLayout,
        ray_scene_layout: Option<&wgpu::BindGroupLayout>,
        cache: Option<&wgpu::PipelineCache>,
    ) -> Self {
        let compute = |label, source: &str, entry, groups: &[Option<&wgpu::BindGroupLayout>]| {
            let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some(label),
                source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(source)),
            });
            let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(label),
                bind_group_layouts: groups,
                immediate_size: 0,
            });
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(label),
                layout: Some(&pipeline_layout),
                module: &module,
                entry_point: Some(entry),
                // Each writes its workgroup memory whole before it reads it.
                compilation_options: crate::shader::unzeroed_workgroup_memory(),
                cache,
            })
        };
        Self {
            rays: compute(
                "ackee probe rays",
                shaders.rays,
                "cs_rays",
                &[
                    Some(frame_layout),
                    Some(&layouts.clipmap),
                    Some(&layouts.rays),
                ],
            ),
            // The traced pass has no clipmap group: it reads the ray scene at group 1
            // instead, which is where `common/ray_scene.wgsl` puts it everywhere.
            traced_rays: shaders
                .traced_rays
                .zip(ray_scene_layout)
                .map(|(source, scene)| {
                    compute(
                        "ackee probe rays (traced)",
                        source,
                        "cs_rays",
                        &[Some(frame_layout), Some(scene), Some(&layouts.rays)],
                    )
                }),
            irradiance: compute(
                "ackee probe irradiance",
                shaders.blend,
                "cs_irradiance",
                &[Some(&layouts.blend)],
            ),
            distance: compute(
                "ackee probe distance",
                shaders.blend,
                "cs_distance",
                &[Some(&layouts.blend)],
            ),
            classify: compute(
                "ackee probe classify",
                shaders.classify,
                "cs_classify",
                &[Some(&layouts.blend)],
            ),
            debug: {
                let label = "ackee probe debug";
                let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                    label: Some(label),
                    source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(shaders.debug)),
                });
                let pipeline_layout =
                    device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                        label: Some(label),
                        bind_group_layouts: &[Some(&layouts.debug)],
                        immediate_size: 0,
                    });
                device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: Some(label),
                    layout: Some(&pipeline_layout),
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
                        entry_point: Some("fs_probes"),
                        compilation_options: Default::default(),
                        targets: &[Some(crate::post::HDR_FORMAT.into())],
                    }),
                    multiview_mask: None,
                    cache,
                })
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cascades_snap_to_whole_spacings_around_the_camera() {
        let settings = ProbeSettings::default();
        for camera in [Vec3::ZERO, Vec3::new(3.3, -2.0, 71.5)] {
            let cascades = cascades_around(camera, settings);
            for (index, cascade) in cascades.iter().enumerate() {
                assert_eq!(cascade.spacing, settings.spacing_of(index));
                let probes = cascade.origin / cascade.spacing;
                for axis in [probes.x, probes.y, probes.z] {
                    assert_eq!(axis, axis.round(), "{cascade:?} is off the grid");
                }
                // The camera is inside the grid, within a spacing of its middle.
                assert!(camera.cmpge(cascade.origin).all() && camera.cmple(cascade.end()).all());
                let middle = (cascade.origin + cascade.end()) * 0.5;
                assert!((camera - middle).abs().max_element() <= cascade.spacing);
            }
        }
    }

    #[test]
    fn the_atlases_hold_every_probe_of_every_cascade() {
        for size in [PROBE_IRRADIANCE_SIZE, PROBE_DISTANCE_SIZE] {
            let atlas = atlas_size(size);
            let last = tile_start(
                PROBE_CASCADES - 1,
                [
                    PROBE_COUNTS[0] - 1,
                    PROBE_COUNTS[1] - 1,
                    PROBE_COUNTS[2] - 1,
                ],
                size,
            );
            assert_eq!(last[0] + size + 1, atlas.width);
            // The irradiance atlas keeps the per-probe state in a strip under its tiles.
            let state_rows = u32::from(size == PROBE_IRRADIANCE_SIZE) * STATE_ROWS;
            assert_eq!(last[1] + size + 1 + state_rows, atlas.height);
        }
    }

    #[test]
    fn octahedral_uv_covers_the_sphere() {
        use ackee_core::math::Vec2;
        // The poles and the axes land where the mapping says they should.
        assert_eq!(octahedral_uv(Vec3::Z), Vec2::splat(0.5));
        // The other hemisphere unfolds to the edges: -Z lands on a corner.
        assert_eq!(octahedral_uv(Vec3::NEG_Z), Vec2::ONE);
        assert_eq!(octahedral_uv(Vec3::X), Vec2::new(1.0, 0.5));
        assert_eq!(octahedral_uv(Vec3::NEG_Y), Vec2::new(0.5, 0.0));
        for direction in [Vec3::X, Vec3::NEG_X, Vec3::Y, Vec3::NEG_Y, Vec3::ONE] {
            let uv = octahedral_uv(direction.normalize());
            assert!(
                uv.cmpge(Vec2::ZERO).all() && uv.cmple(Vec2::ONE).all(),
                "{uv}"
            );
        }
    }
}

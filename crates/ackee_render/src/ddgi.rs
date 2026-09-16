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
//!
//! Which probes update is `index % 8 == frame % 8`, so every probe is refreshed within eight
//! frames and the choice is a pure function of the frame counter — nothing here depends on
//! what a previous run did, which is what keeps two runs of a frame identical.

use std::borrow::Cow;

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
    pub blend: &'a str,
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
    /// The blend pass's only group, one bind group per atlas.
    blend: wgpu::BindGroupLayout,
}

struct Pipelines {
    rays: wgpu::ComputePipeline,
    irradiance: wgpu::ComputePipeline,
    distance: wgpu::ComputePipeline,
}

/// An atlas and the copy of it a frame blends against.
struct Atlas {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    history: wgpu::Texture,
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
    /// How many frames have been traced, which picks the probes and turns the rays.
    frames: u32,
}

impl ProbeVolumes {
    pub fn new(
        device: &wgpu::Device,
        shaders: &ProbeShaders<'_>,
        frame_layout: &wgpu::BindGroupLayout,
        clipmap: [&wgpu::TextureView; 3],
        clipmap_frame: &wgpu::Buffer,
        cache: Option<&wgpu::PipelineCache>,
    ) -> Self {
        let layouts = Layouts::new(device);
        let pipelines = Pipelines::new(device, &layouts, shaders, frame_layout, cache);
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
            PROBE_IRRADIANCE_SIZE,
        );
        let distance = Atlas::new(
            device,
            &layouts.blend,
            (&frame, &rays_view),
            PROBE_DISTANCE_SIZE,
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

    pub fn rebuild_pipelines(
        &mut self,
        device: &wgpu::Device,
        shaders: &ProbeShaders<'_>,
        frame_layout: &wgpu::BindGroupLayout,
        cache: Option<&wgpu::PipelineCache>,
    ) {
        self.pipelines = Pipelines::new(device, &self.layouts, shaders, frame_layout, cache);
    }

    /// Places the cascades around the camera and counts the frame, which picks the probes
    /// that update and turns their rays.
    pub fn prepare(&mut self, queue: &wgpu::Queue, camera: Vec3) {
        self.cascades = cascades_around(camera, self.settings);
        queue.write_buffer(
            &self.frame,
            0,
            bytemuck::bytes_of(&FrameUniform {
                cascades: self
                    .cascades
                    .map(|c| [c.origin.x, c.origin.y, c.origin.z, c.spacing]),
                params: [self.frames, 0, 0, 0],
            }),
        );
        self.frames = self.frames.wrapping_add(1);
    }

    /// Records the ray and blend passes. `frame` is the renderer's frame bind group, which the
    /// rays read the sky from.
    pub fn record(&self, encoder: &mut wgpu::CommandEncoder, frame: &wgpu::BindGroup) {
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
            pass.set_pipeline(&self.pipelines.rays);
            pass.set_bind_group(0, frame, &[]);
            pass.set_bind_group(1, &self.clipmap_group, &[]);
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
    }

    /// Reads a cascade's irradiance maps back (blocks on the GPU).
    pub fn snapshot(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        cascade: usize,
    ) -> ProbeSnapshot {
        let size = PROBE_IRRADIANCE_SIZE;
        let atlas = &self.irradiance;
        let width = atlas.size.width;
        let bytes_per_row = width * 8;
        let staging = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ackee probe readback"),
            size: u64::from(bytes_per_row * atlas.size.height),
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            atlas.texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &staging,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(bytes_per_row),
                    rows_per_image: Some(atlas.size.height),
                },
            },
            atlas.size,
        );
        queue.submit([encoder.finish()]);
        staging.map_async(wgpu::MapMode::Read, .., |_| {});
        device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("the device polls");
        let data = staging.get_mapped_range(..).expect("mapped").to_vec();
        let texel = |x: u32, y: u32| -> [f32; 3] {
            let at = (y * bytes_per_row + x * 8) as usize;
            [0, 1, 2].map(|channel| {
                let at = at + channel * 2;
                crate::voxel::from_half(u16::from_le_bytes([data[at], data[at + 1]]))
            })
        };
        // Probe by probe, the interior of each tile.
        let mut irradiance = Vec::with_capacity(PROBES_PER_CASCADE * (size * size) as usize);
        for z in 0..PROBE_COUNTS[2] {
            for y in 0..PROBE_COUNTS[1] {
                for x in 0..PROBE_COUNTS[0] {
                    let [start_x, start_y] = tile_start(cascade, [x, y, z], size);
                    for row in 0..size {
                        for column in 0..size {
                            irradiance.push(texel(start_x + column, start_y + row));
                        }
                    }
                }
            }
        }
        ProbeSnapshot {
            cascade: self.cascades[cascade],
            irradiance,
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

/// The whole size of an atlas with `size` texels a probe.
fn atlas_size(size: u32) -> wgpu::Extent3d {
    let bordered = size + 2;
    wgpu::Extent3d {
        width: PROBE_COUNTS[0] * PROBE_COUNTS[1] * bordered,
        height: PROBE_COUNTS[2] * PROBE_CASCADES as u32 * bordered,
        depth_or_array_layers: 1,
    }
}

fn cascades_around(camera: Vec3, settings: ProbeSettings) -> [ProbeCascade; PROBE_CASCADES] {
    std::array::from_fn(|cascade| ProbeCascade::around(camera, settings.spacing_of(cascade)))
}

impl Atlas {
    fn new(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        (frame, rays): (&wgpu::Buffer, &wgpu::TextureView),
        probe_size: u32,
    ) -> Self {
        let size = atlas_size(probe_size);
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
                        resource: wgpu::BindingResource::TextureView(
                            &history.create_view(&Default::default()),
                        ),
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
        }
    }
}

impl Pipelines {
    fn new(
        device: &wgpu::Device,
        layouts: &Layouts,
        shaders: &ProbeShaders<'_>,
        frame_layout: &wgpu::BindGroupLayout,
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
                compilation_options: Default::default(),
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
            assert_eq!(last[1] + size + 1, atlas.height);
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

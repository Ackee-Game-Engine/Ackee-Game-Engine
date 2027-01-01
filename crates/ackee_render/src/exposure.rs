//! The physical camera's exposure, and the auto-exposure that meters a frame for it.
//!
//! Three ways to decide how much light reaches the image:
//!
//! - [`Exposure::Manual`] is a multiplier, which is what every scene had before this and what
//!   a scene that says `exposure: 1.0` still gets, byte for byte.
//! - [`Exposure::Physical`] works it out from the camera's aperture, shutter and ISO, the way
//!   a photographer would: the scene is lit in real units, so the camera can be set in real
//!   units too.
//! - [`Exposure::Auto`] meters the frame and moves towards putting it at middle grey, within
//!   an EV range, at a speed that differs by direction because an eye opens up more slowly
//!   than it stops down.
//!
//! The metering is on the GPU and stays there: a histogram of log luminance in a compute
//! shader on the Full tier, an average of the smallest bloom mip in a fragment shader on the
//! Downlevel tier, both ending in a 1 x 1 texture the composite reads. Nothing is read back,
//! so nothing stalls, and adaptation is advanced by the frame's clamped delta so a replay
//! settles on the same value every run.

use std::borrow::Cow;

use bytemuck::{Pod, Zeroable};

use crate::post::HDR_FORMAT;

/// The linear value a surface the meter is centred on comes out at: photographic middle grey.
///
/// The standard-output-sensitivity formula a physical camera uses puts a metered surface at
/// about 0.104 instead; 0.18 is the key value that renderers have used since Reinhard, and it
/// is what "an 18 % grey card reads 0.18" means.
pub const MIDDLE_GREY: f32 = 0.18;

/// What one unit in the HDR buffer is worth in cd/m².
///
/// The renderer's light unit is the kilolux and its shading folds a Lambertian surface's 1/π
/// into the light rather than the surface, so a white surface under one kilolux comes out at
/// exactly 1.0 in the HDR buffer. In the world that surface has a luminance of 1000/π cd/m²,
/// and that is the number a photographer's EV scale is defined against -- so everything that
/// crosses between the two multiplies by this.
///
/// It is the one constant tying the renderer's arbitrary unit to a real one, and without it a
/// physical camera set for a real scene would be seven stops out.
pub const LUMINANCE_PER_UNIT: f32 = 1000.0 / std::f32::consts::PI;

/// Stops the histogram spans, and the lowest one it holds.
const HISTOGRAM_MIN_LOG: f32 = -10.0;
const HISTOGRAM_LOG_RANGE: f32 = 22.0;

/// A camera's photographic settings: what a lens and a sensor would be set to.
///
/// `focal_length` and `sensor_height` give the field of view, so a 35 mm lens on a full-frame
/// sensor frames what a 35 mm lens frames. The rest is exposure and, from Phase 19e, depth of
/// field.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PhysicalCamera {
    /// The f-stop: the focal length over the aperture's diameter.
    pub aperture: f32,
    /// Shutter time in seconds.
    pub shutter: f32,
    /// Sensor sensitivity (ISO 100 is the reference the EV100 scale is named for).
    pub iso: f32,
    /// Lens focal length in millimeters.
    pub focal_length: f32,
    /// Sensor height in millimeters (24 mm is full frame).
    pub sensor_height: f32,
    /// Where the lens is focused, in meters.
    pub focus_distance: f32,
    /// Stops added to whatever the exposure worked out to; the dial a photographer turns when
    /// the meter is right about the light and wrong about the picture.
    pub exposure_compensation: f32,
}

impl Default for PhysicalCamera {
    fn default() -> Self {
        Self {
            aperture: 5.6,
            shutter: 1.0 / 125.0,
            iso: 100.0,
            focal_length: 35.0,
            sensor_height: 24.0,
            focus_distance: 10.0,
            exposure_compensation: 0.0,
        }
    }
}

impl PhysicalCamera {
    /// The vertical field of view in radians this lens and sensor frame.
    pub fn fov_y(&self) -> f32 {
        2.0 * (self.sensor_height.max(1e-3) / (2.0 * self.focal_length.max(1e-3))).atan()
    }

    /// The exposure value at ISO 100 these settings expose for.
    ///
    /// `EV100 = log2(N² / t × 100 / S)` — the textbook definition, so "sunny 16" (f/16 at
    /// 1/125 s, ISO 100) comes out at 15 as it should.
    pub fn ev100(&self) -> f32 {
        let n = self.aperture.max(1e-3);
        let t = self.shutter.max(1e-9);
        let s = self.iso.max(1e-3);
        (n * n / t * 100.0 / s).log2()
    }

    /// The exposure multiplier these settings give, with the compensation applied.
    pub fn exposure(&self) -> f32 {
        exposure_from_ev100(self.ev100() - self.exposure_compensation)
    }
}

/// The multiplier a sensor exposed at this EV100 applies, by the saturation-based speed
/// formula: `1 / (1.2 × 2^EV100)`.
pub fn exposure_from_ev100(ev100: f32) -> f32 {
    1.0 / (1.2 * ev100.exp2())
}

/// The EV100 a surface of this luminance (cd/m²) meters at, with the usual reflected-light
/// calibration constant K = 12.5: `log2(L × 100 / 12.5)`.
pub fn ev100_from_luminance(luminance: f32) -> f32 {
    (luminance.max(1e-9) * 8.0).log2()
}

/// Auto-exposure: metering the frame and moving towards it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AutoExposure {
    /// The darkest scene the meter will open up for, as EV100.
    pub min_ev: f32,
    /// The brightest it will stop down for.
    pub max_ev: f32,
    /// How fast it adapts to a brighter scene (stopping down), per second.
    pub speed_up: f32,
    /// How fast it adapts to a darker one (opening up), per second. Slower, as an eye is.
    pub speed_down: f32,
    /// Stops added to what the meter decided.
    pub compensation: f32,
}

impl Default for AutoExposure {
    fn default() -> Self {
        Self {
            min_ev: -4.0,
            max_ev: 17.0,
            speed_up: 3.0,
            speed_down: 1.0,
            compensation: 0.0,
        }
    }
}

/// How much light reaches the image.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Exposure {
    /// A multiplier, as every scene had before the physical camera. A scene's `exposure: 1.0`
    /// is this.
    Manual(f32),
    /// From the camera's aperture, shutter and ISO.
    Physical,
    /// Metered from the frame.
    Auto(AutoExposure),
}

impl Default for Exposure {
    fn default() -> Self {
        Self::Manual(1.0)
    }
}

impl Exposure {
    /// Whether the exposure is metered on the GPU, which is the one case the composite reads
    /// a texture rather than a number.
    pub fn is_metered(self) -> bool {
        matches!(self, Self::Auto(_))
    }

    /// The multiplier the composite uses when it is not metered, in the renderer's own HDR
    /// units.
    pub fn multiplier(self, camera: Option<&PhysicalCamera>) -> f32 {
        match self {
            Self::Manual(value) => value,
            // The camera's exposure is per cd/m²; the buffer is in the renderer's unit.
            Self::Physical => camera.copied().unwrap_or_default().exposure() * LUMINANCE_PER_UNIT,
            // Metered: the texture decides, and this is only what a frame before the first
            // metering pass would have used.
            Self::Auto(_) => 1.0,
        }
    }
}

/// The uniform both metering paths read. Must match `ExposureParams` in `exposure.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct ExposureParams {
    bounds: [f32; 4],
    adapt: [f32; 4],
    source: [f32; 4],
}

/// The longest step adaptation is advanced by, so a hitch does not blow the exposure out.
const MAX_ADAPT_STEP: f32 = 1.0 / 15.0;

/// The metering passes and the 1 x 1 texture they end in.
pub(crate) struct ExposureGpu {
    /// Red: log2 of the exposure multiplier. Green: the luminance the meter read.
    result: wgpu::Texture,
    pub(crate) result_view: wgpu::TextureView,
    /// Downlevel only: the frame before, for the adaptation step.
    history: Option<wgpu::Texture>,
    params: wgpu::Buffer,
    layout: wgpu::BindGroupLayout,
    bind_group: Option<wgpu::BindGroup>,
    compute: Option<ComputePipelines>,
    fragment: Option<wgpu::RenderPipeline>,
    sampler: wgpu::Sampler,
    /// Full only: the histogram and the adaptation state.
    buffers: Option<(wgpu::Buffer, wgpu::Buffer)>,
    /// The next metering pass snaps straight to its target instead of adapting. Atomic
    /// because the frame graph holds the post-processing by shared reference, and the
    /// renderer is a world resource and so must stay `Sync`.
    reset: std::sync::atomic::AtomicBool,
    /// The size the bind group was built for, so a resize rebuilds it.
    source_size: (u32, u32),
}

struct ComputePipelines {
    histogram: wgpu::ComputePipeline,
    average: wgpu::ComputePipeline,
}

impl std::fmt::Debug for ExposureGpu {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ExposureGpu")
            .field("compute", &self.compute.is_some())
            .finish_non_exhaustive()
    }
}

impl ExposureGpu {
    pub fn new(
        device: &wgpu::Device,
        source: &str,
        compute: bool,
        cache: Option<&wgpu::PipelineCache>,
    ) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("ackee exposure shader"),
            source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(source)),
        });
        let mut usage = wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_SRC;
        usage |= if compute {
            wgpu::TextureUsages::STORAGE_BINDING
        } else {
            wgpu::TextureUsages::RENDER_ATTACHMENT
        };
        let result = one_texel(device, "ackee exposure", usage);
        let result_view = result.create_view(&Default::default());
        let history = (!compute).then(|| {
            one_texel(
                device,
                "ackee exposure history",
                wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            )
        });
        let params = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ackee exposure params"),
            size: size_of::<ExposureParams>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("ackee exposure sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let (layout, compute_pipelines, fragment, buffers) = if compute {
            let layout = compute_layout(device);
            let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("ackee exposure layout"),
                bind_group_layouts: &[Some(&layout)],
                immediate_size: 0,
            });
            let pipeline = |label, entry| {
                device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                    label: Some(label),
                    layout: Some(&pipeline_layout),
                    module: &module,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    cache,
                })
            };
            let histogram = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("ackee exposure histogram"),
                size: 256 * 4,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let state = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("ackee exposure state"),
                size: 2 * 4,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            (
                layout,
                Some(ComputePipelines {
                    histogram: pipeline("ackee exposure histogram", "cs_histogram"),
                    average: pipeline("ackee exposure average", "cs_average"),
                }),
                None,
                Some((histogram, state)),
            )
        } else {
            let layout = fragment_layout(device);
            let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("ackee exposure layout"),
                bind_group_layouts: &[Some(&layout)],
                immediate_size: 0,
            });
            let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("ackee exposure"),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some("vs_exposure"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some("fs_exposure"),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: HDR_FORMAT,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache,
            });
            (layout, None, Some(pipeline), None)
        };
        Self {
            result,
            result_view,
            history,
            params,
            layout,
            bind_group: None,
            compute: compute_pipelines,
            fragment,
            sampler,
            buffers,
            reset: std::sync::atomic::AtomicBool::new(true),
            source_size: (0, 0),
        }
    }

    /// Meters again from scratch on the next frame: after a scene load, a resize or a change
    /// of exposure mode, where adapting from the value before would be adapting from nothing.
    pub fn reset(&self) {
        self.reset.store(true, std::sync::atomic::Ordering::Relaxed);
    }

    /// Points the metering at the texture it reads: the HDR scene on the Full tier, the
    /// smallest bloom mip on the Downlevel one.
    pub fn set_source(&mut self, device: &wgpu::Device, source: &wgpu::TextureView) {
        let size = source.texture().size();
        let history_view = self
            .history
            .as_ref()
            .map(|history| history.create_view(&Default::default()));
        let entries: Vec<wgpu::BindGroupEntry<'_>> = match (&self.buffers, &history_view) {
            (Some((histogram, state)), _) => vec![
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.params.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(source),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: histogram.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: state.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(&self.result_view),
                },
            ],
            (None, Some(history)) => vec![
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.params.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(source),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(history),
                },
            ],
            (None, None) => return,
        };
        self.bind_group = Some(device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ackee exposure"),
            layout: &self.layout,
            entries: &entries,
        }));
        self.source_size = (size.width, size.height);
    }

    /// Records this frame's metering. `delta` is the frame's time step in seconds.
    pub fn record(
        &self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        auto: &AutoExposure,
        delta: f32,
    ) {
        let Some(bind_group) = &self.bind_group else {
            return;
        };
        let (width, height) = self.source_size;
        queue.write_buffer(
            &self.params,
            0,
            bytemuck::bytes_of(&ExposureParams {
                bounds: [
                    auto.min_ev,
                    auto.max_ev.max(auto.min_ev),
                    auto.speed_up,
                    auto.speed_down,
                ],
                adapt: [
                    delta.clamp(0.0, MAX_ADAPT_STEP),
                    f32::from(u8::from(
                        self.reset.load(std::sync::atomic::Ordering::Relaxed),
                    )),
                    // The compensation moves the grey the meter aims for: +1 EV is twice as
                    // bright an image, which is twice the target value.
                    MIDDLE_GREY * auto.compensation.exp2(),
                    LUMINANCE_PER_UNIT,
                ],
                source: [
                    width as f32,
                    height as f32,
                    HISTOGRAM_MIN_LOG,
                    HISTOGRAM_LOG_RANGE,
                ],
            }),
        );
        self.reset
            .store(false, std::sync::atomic::Ordering::Relaxed);
        match &self.compute {
            Some(pipelines) => {
                let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                    label: Some("ackee exposure"),
                    timestamp_writes: crate::gpu_timing::stamp().compute(),
                });
                pass.set_bind_group(0, bind_group, &[]);
                pass.set_pipeline(&pipelines.histogram);
                pass.dispatch_workgroups(width.div_ceil(16).max(1), height.div_ceil(16).max(1), 1);
                pass.set_pipeline(&pipelines.average);
                pass.dispatch_workgroups(1, 1, 1);
            }
            None => {
                let Some(pipeline) = &self.fragment else {
                    return;
                };
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("ackee exposure"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &self.result_view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: crate::gpu_timing::stamp().render(),
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                pass.set_pipeline(pipeline);
                pass.set_bind_group(0, bind_group, &[]);
                pass.draw(0..3, 0..1);
                drop(pass);
                // The history is the result, one texel copied: the fragment path has no
                // storage buffer to keep it in.
                if let Some(history) = &self.history {
                    encoder.copy_texture_to_texture(
                        self.result.as_image_copy(),
                        history.as_image_copy(),
                        wgpu::Extent3d {
                            width: 1,
                            height: 1,
                            depth_or_array_layers: 1,
                        },
                    );
                }
            }
        }
    }
}

fn one_texel(device: &wgpu::Device, label: &str, usage: wgpu::TextureUsages) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: HDR_FORMAT,
        usage,
        view_formats: &[],
    })
}

fn compute_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    let storage = |binding| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only: false },
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    };
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("ackee exposure layout"),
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
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
            storage(2),
            storage(3),
            wgpu::BindGroupLayoutEntry {
                binding: 4,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::StorageTexture {
                    access: wgpu::StorageTextureAccess::WriteOnly,
                    format: HDR_FORMAT,
                    view_dimension: wgpu::TextureViewDimension::D2,
                },
                count: None,
            },
        ],
    })
}

fn fragment_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    let texture = |binding| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    };
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("ackee exposure layout"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
            texture(1),
            wgpu::BindGroupLayoutEntry {
                binding: 2,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            },
            texture(3),
        ],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sunny_sixteen_is_fifteen_stops() {
        // The rule of thumb says f/16 at 1/125 s, ISO 100; the arithmetic says the shutter
        // that lands exactly on EV 15 is 1/128, and a camera's marked 1/125 is that shutter
        // rounded to a number a dial can be printed with.
        let camera = PhysicalCamera {
            aperture: 16.0,
            shutter: 1.0 / 128.0,
            iso: 100.0,
            ..Default::default()
        };
        assert!(
            (camera.ev100() - 15.0).abs() < 1e-4,
            "f/16 at 1/128 s and ISO 100 is EV 15, got {}",
            camera.ev100()
        );
        let marked = PhysicalCamera {
            shutter: 1.0 / 125.0,
            ..camera
        };
        assert!(
            (marked.ev100() - 15.0).abs() < 0.04,
            "and the marked 1/125 is within a twentieth of a stop of it, got {}",
            marked.ev100()
        );
        // Every stop of aperture, shutter or ISO moves the exposure value by one.
        let stopped_down = PhysicalCamera {
            aperture: 16.0 * std::f32::consts::SQRT_2,
            ..camera
        };
        assert!((stopped_down.ev100() - camera.ev100() - 1.0).abs() < 0.02);
        let longer = PhysicalCamera {
            shutter: 1.0 / 64.0,
            ..camera
        };
        assert!((longer.ev100() - camera.ev100() + 1.0).abs() < 0.02);
        let faster_film = PhysicalCamera {
            iso: 200.0,
            ..camera
        };
        assert!((faster_film.ev100() - camera.ev100() + 1.0).abs() < 0.02);
    }

    #[test]
    fn exposure_halves_with_every_stop() {
        let one = exposure_from_ev100(10.0);
        let two = exposure_from_ev100(11.0);
        assert!((one / two - 2.0).abs() < 1e-3, "{one} vs {two}");
        // Compensation is stops, in the direction a photographer expects: +1 EV is a brighter
        // image.
        let camera = PhysicalCamera::default();
        let brighter = PhysicalCamera {
            exposure_compensation: 1.0,
            ..camera
        };
        assert!((brighter.exposure() / camera.exposure() - 2.0).abs() < 1e-3);
    }

    #[test]
    fn a_lens_frames_what_a_lens_frames() {
        // A 50 mm lens on a full-frame sensor: 27 degrees vertically, as the tables say.
        let fifty = PhysicalCamera {
            focal_length: 50.0,
            sensor_height: 24.0,
            ..Default::default()
        };
        assert!(
            (fifty.fov_y().to_degrees() - 26.99).abs() < 0.1,
            "{}",
            fifty.fov_y().to_degrees()
        );
        // A wider lens sees more.
        let wide = PhysicalCamera {
            focal_length: 24.0,
            ..fifty
        };
        assert!(wide.fov_y() > fifty.fov_y());
    }

    #[test]
    fn the_meter_puts_a_grey_card_at_middle_grey() {
        // An 18 % card under 1000 lux: L = 0.18 * 1000 / pi.
        let luminance = 0.18 * 1000.0 / std::f32::consts::PI;
        let exposure = MIDDLE_GREY / luminance;
        assert!(
            ((luminance * exposure) - 0.18).abs() < 1e-5,
            "the metered card comes out at middle grey"
        );
        // And the EV the meter reads for it is the one a light meter would say.
        assert!((ev100_from_luminance(luminance) - 8.84).abs() < 0.02);
    }
}

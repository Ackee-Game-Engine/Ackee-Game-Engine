//! AMD FidelityFX Super Resolution 1 for the Downlevel tier (Phase 22): EASU, an edge-adaptive
//! spatial upscale, then RCAS, a contrast-adaptive sharpen, each as a full-screen fragment pass.
//!
//! The shaders are a port of the 32-bit paths of the FidelityFX SDK v1.1.4 (MIT; see
//! `LICENSES.md`) and use nothing a WebGL2-class device lacks: no compute, no storage buffers or
//! textures, one uniform buffer and one sampled texture per pass, and `textureLoad` rather than
//! `textureGather` (which GLSL ES 3.00 does not have). The constants the SDK sets up with
//! `ffxFsrPopulateEasuConstants` and `FsrRcasCon` are computed here on the CPU.
//!
//! # Where it runs
//!
//! FSR 1 is spatial: it keeps no history and needs no depth, motion or jitter, so it does not
//! implement [`crate::Upscaler`], whose inputs are the linear HDR frame. Its filters expect
//! *perceptual* colour, tonemapped and gamma-encoded, in 0 to 1. The caller runs it after
//! tonemapping: the Downlevel composite tonemaps at the render size into an LDR texture, and
//! [`Fsr1::record`] takes that to the output size.
//!
//! # Colour encoding
//!
//! The filters run on encoded values. The source is read with `textureLoad`, so:
//!
//! - a source in a plain format (`Rgba8Unorm`, or a float format holding encoded values) is
//!   read as it is, and [`Fsr1Frame::source_srgb`] is `false`;
//! - a source in an sRGB format (`Rgba8UnormSrgb`) is decoded to linear by the hardware on
//!   read, so set [`Fsr1Frame::source_srgb`] and the shader encodes it again (with the exact
//!   sRGB curve) and rounds it to the nearest 1/255 before filtering. Every sRGB format is 8 bits
//!   a channel, so that recovers the stored bytes exactly and an sRGB source upscales to the
//!   same result as the same bytes in a plain format.
//!
//! The output is encoded the same way: when the output format is an sRGB format (the surface's
//! `Bgra8UnormSrgb`, say), the last pass decodes its result to linear and the hardware encodes
//! it again on write, so the stored bytes are the encoded values FSR computed; in any other
//! format the encoded values are written as they are. The SDK's own sRGB option approximates
//! the curve with a 2.2 power; this port uses the exact curve both ways, so an sRGB target
//! stores what a plain one would to within the hardware's rounding (one step in 255).
//!
//! Between the passes, EASU writes to an internal [`INTERMEDIATE_FORMAT`] (`Rgba8Unorm`)
//! texture at the output size holding encoded values, which is what the SDK does with an 8-bit
//! output format. When sharpening is off, EASU writes to the output directly and the
//! intermediate is not allocated.

use bytemuck::{Pod, Zeroable};

const EASU_SHADER: &str = concat!(
    include_str!("shaders/fsr1_common.wgsl"),
    include_str!("shaders/fsr1_easu.wgsl"),
);

const RCAS_SHADER: &str = concat!(
    include_str!("shaders/fsr1_common.wgsl"),
    include_str!("shaders/fsr1_rcas.wgsl"),
);

/// The format of the texture between EASU and RCAS: 8-bit encoded colour, which every
/// WebGL2-class device can render to and sample.
pub const INTERMEDIATE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

/// One upscale's inputs for [`Fsr1::record`].
#[derive(Clone, Copy, Debug)]
pub struct Fsr1Frame<'a> {
    /// The tonemapped, encoded colour to upscale (a float-sampled 2D view, read with
    /// `textureLoad`; see the module documentation for sRGB views).
    pub source: &'a wgpu::TextureView,
    /// The size of the texture `source` views.
    pub source_texture_size: [u32; 2],
    /// The valid rectangle of the source, from the top left: the render size. The texture may
    /// be larger (a pool), and nothing outside this rectangle is read.
    pub source_size: [u32; 2],
    /// Whether `source` is an sRGB view, which the hardware decodes to linear on read.
    pub source_srgb: bool,
    /// Where the result goes: a view of a texture in the format given to [`Fsr1::new`],
    /// created with `RENDER_ATTACHMENT`.
    pub output: &'a wgpu::TextureView,
    /// The output size. The passes draw the rectangle from the top left of `output`.
    pub output_size: [u32; 2],
    /// Sharpening from 0 (RCAS off) to 1 (the most). See [`rcas_constant`].
    pub sharpness: f32,
}

/// The EASU pass's uniform, matching `EasuParams` in `fsr1_easu.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct EasuParams {
    con0: [f32; 4],
    source_max: [i32; 2],
    source_srgb: u32,
    target_srgb: u32,
}

/// The RCAS pass's uniform, matching `RcasParams` in `fsr1_rcas.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct RcasParams {
    sharpness: f32,
    target_srgb: u32,
    source_max: [i32; 2],
}

/// The first of the four EASU constants from `ffxFsrPopulateEasuConstants`: the scale from an
/// output pixel to a source pixel (x, y) and the offset (z, w) that puts the output pixel's
/// centre on the source's texel grid, for a valid source rectangle of `source_size` upscaled to
/// `output_size`. The other three constants are the centres of the SDK's gathers, which the
/// `textureLoad` port does not need.
pub fn easu_con0(source_size: [u32; 2], output_size: [u32; 2]) -> [f32; 4] {
    let viewport_x = source_size[0] as f32;
    let viewport_y = source_size[1] as f32;
    let rcp_output_x = 1.0 / output_size[0].max(1) as f32;
    let rcp_output_y = 1.0 / output_size[1].max(1) as f32;
    [
        viewport_x * rcp_output_x,
        viewport_y * rcp_output_y,
        0.5 * viewport_x * rcp_output_x - 0.5,
        0.5 * viewport_y * rcp_output_y - 0.5,
    ]
}

/// RCAS's `con.x` for a sharpness from 0 to 1, or `None` when the sharpness is 0 (or less) and
/// RCAS should not run.
///
/// Above zero this follows the SDK's own mapping (`ffx_fsr1.cpp`): the sharpness becomes
/// `(1 - sharpness) * 2` stops of reduction, and `FsrRcasCon` turns stops into the linear amount
/// `2^-stops`. So 1 is RCAS at full strength (1.0), 0.5 is half (0.5), and a sharpness just
/// above 0 is a quarter (0.25), the SDK's weakest. The SDK has a separate switch to turn RCAS
/// off; here that is a sharpness of 0.
pub fn rcas_constant(sharpness: f32) -> Option<f32> {
    // NaN is not above zero either.
    if sharpness.is_nan() || sharpness <= 0.0 {
        return None;
    }
    let stops = (1.0 - sharpness.min(1.0)) * 2.0;
    Some((-stops).exp2())
}

/// FSR 1's two passes and the texture between them. See the module documentation.
pub struct Fsr1 {
    output_format: wgpu::TextureFormat,
    easu_layout: wgpu::BindGroupLayout,
    rcas_layout: wgpu::BindGroupLayout,
    /// EASU writing to the output: sharpening off.
    easu_to_output: wgpu::RenderPipeline,
    /// EASU writing to the intermediate, for RCAS to read.
    easu_to_intermediate: wgpu::RenderPipeline,
    rcas: wgpu::RenderPipeline,
    easu_params: wgpu::Buffer,
    rcas_params: wgpu::Buffer,
    /// The EASU result at the output size, allocated on the first sharpened frame and
    /// reallocated when the output size changes.
    intermediate: Option<Intermediate>,
}

struct Intermediate {
    size: [u32; 2],
    view: wgpu::TextureView,
}

impl std::fmt::Debug for Fsr1 {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Fsr1")
            .field("output_format", &self.output_format)
            .field("intermediate", &self.intermediate.as_ref().map(|i| i.size))
            .finish_non_exhaustive()
    }
}

impl Fsr1 {
    /// Creates the pipelines for writing to `output_format`, which may be any renderable colour
    /// format (sRGB or not; see the module documentation).
    pub fn new(device: &wgpu::Device, output_format: wgpu::TextureFormat) -> Self {
        let layout_for = |label: &str| {
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some(label),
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
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: false },
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                ],
            })
        };
        let easu_layout = layout_for("ackee fsr1 easu");
        let rcas_layout = layout_for("ackee fsr1 rcas");

        let easu_module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("ackee fsr1 easu"),
            source: wgpu::ShaderSource::Wgsl(EASU_SHADER.into()),
        });
        let rcas_module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("ackee fsr1 rcas"),
            source: wgpu::ShaderSource::Wgsl(RCAS_SHADER.into()),
        });

        let pipeline = |label: &str,
                        layout: &wgpu::BindGroupLayout,
                        module: &wgpu::ShaderModule,
                        entry: &str,
                        format: wgpu::TextureFormat| {
            let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(label),
                bind_group_layouts: &[Some(layout)],
                immediate_size: 0,
            });
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module,
                    entry_point: Some("vs_fullscreen"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    targets: &[Some(format.into())],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let easu_to_output = pipeline(
            "ackee fsr1 easu",
            &easu_layout,
            &easu_module,
            "fs_easu",
            output_format,
        );
        let easu_to_intermediate = pipeline(
            "ackee fsr1 easu (to rcas)",
            &easu_layout,
            &easu_module,
            "fs_easu",
            INTERMEDIATE_FORMAT,
        );
        let rcas = pipeline(
            "ackee fsr1 rcas",
            &rcas_layout,
            &rcas_module,
            "fs_rcas",
            output_format,
        );

        let uniform = |label: &str, size: usize| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: size as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        let easu_params = uniform("ackee fsr1 easu", std::mem::size_of::<EasuParams>());
        let rcas_params = uniform("ackee fsr1 rcas", std::mem::size_of::<RcasParams>());

        Self {
            output_format,
            easu_layout,
            rcas_layout,
            easu_to_output,
            easu_to_intermediate,
            rcas,
            easu_params,
            rcas_params,
            intermediate: None,
        }
    }

    /// The output format the pipelines were built for.
    pub fn output_format(&self) -> wgpu::TextureFormat {
        self.output_format
    }

    /// Records the upscale of `frame.source` to `frame.output` into `encoder`: EASU, then RCAS
    /// when [`Fsr1Frame::sharpness`] is above 0.
    ///
    /// The constants go through `queue.write_buffer`, so an `Fsr1` records one upscale per
    /// submission; use one `Fsr1` per view to upscale several in the same submission.
    pub fn record(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        frame: &Fsr1Frame<'_>,
    ) {
        let source_size = [
            frame.source_size[0].clamp(1, frame.source_texture_size[0].max(1)),
            frame.source_size[1].clamp(1, frame.source_texture_size[1].max(1)),
        ];
        let output_size = [frame.output_size[0].max(1), frame.output_size[1].max(1)];
        let target_srgb = u32::from(self.output_format.is_srgb());
        let sharpness = rcas_constant(frame.sharpness);

        let easu = EasuParams {
            con0: easu_con0(source_size, output_size),
            source_max: [source_size[0] as i32 - 1, source_size[1] as i32 - 1],
            source_srgb: u32::from(frame.source_srgb),
            // EASU writes encoded values into the plain intermediate when RCAS follows.
            target_srgb: if sharpness.is_some() { 0 } else { target_srgb },
        };
        queue.write_buffer(&self.easu_params, 0, bytemuck::bytes_of(&easu));
        let easu_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ackee fsr1 easu"),
            layout: &self.easu_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.easu_params.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(frame.source),
                },
            ],
        });

        let Some(sharpness) = sharpness else {
            draw(
                encoder,
                "ackee fsr1 easu",
                frame.output,
                output_size,
                &self.easu_to_output,
                &easu_group,
            );
            return;
        };

        self.ensure_intermediate(device, output_size);
        let intermediate = &self.intermediate.as_ref().expect("allocated above").view;
        draw(
            encoder,
            "ackee fsr1 easu",
            intermediate,
            output_size,
            &self.easu_to_intermediate,
            &easu_group,
        );

        let rcas = RcasParams {
            sharpness,
            target_srgb,
            source_max: [output_size[0] as i32 - 1, output_size[1] as i32 - 1],
        };
        queue.write_buffer(&self.rcas_params, 0, bytemuck::bytes_of(&rcas));
        let rcas_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ackee fsr1 rcas"),
            layout: &self.rcas_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.rcas_params.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(intermediate),
                },
            ],
        });
        draw(
            encoder,
            "ackee fsr1 rcas",
            frame.output,
            output_size,
            &self.rcas,
            &rcas_group,
        );
    }

    /// Allocates the intermediate at `size`, or reallocates it when its size has changed.
    fn ensure_intermediate(&mut self, device: &wgpu::Device, size: [u32; 2]) {
        if self.intermediate.as_ref().is_none_or(|i| i.size != size) {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("ackee fsr1 intermediate"),
                size: wgpu::Extent3d {
                    width: size[0],
                    height: size[1],
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: INTERMEDIATE_FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            });
            let view = texture.create_view(&Default::default());
            self.intermediate = Some(Intermediate { size, view });
        }
    }
}

/// One full-screen pass over the `size` rectangle at the top left of `target`.
fn draw(
    encoder: &mut wgpu::CommandEncoder,
    label: &str,
    target: &wgpu::TextureView,
    size: [u32; 2],
    pipeline: &wgpu::RenderPipeline,
    bind_group: &wgpu::BindGroup,
) {
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some(label),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: target,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                // Every pixel of the rectangle is written, so what was there does not matter.
                load: wgpu::LoadOp::Load,
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: None,
        timestamp_writes: crate::stamp().render(),
        occlusion_query_set: None,
        multiview_mask: None,
    });
    pass.set_viewport(0.0, 0.0, size[0] as f32, size[1] as f32, 0.0, 1.0);
    pass.set_pipeline(pipeline);
    pass.set_bind_group(0, bind_group, &[]);
    pass.draw(0..3, 0..1);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn easu_con0_matches_the_sdk_formula() {
        // 1280x720 to 1920x1080: two thirds of a source pixel per output pixel, and the first
        // output centre (0.5) lands at 0.5 * 2/3 - 0.5 on the texel grid.
        let con0 = easu_con0([1280, 720], [1920, 1080]);
        assert!((con0[0] - 2.0 / 3.0).abs() < 1e-6);
        assert!((con0[1] - 2.0 / 3.0).abs() < 1e-6);
        assert!((con0[2] - (1.0 / 3.0 - 0.5)).abs() < 1e-6);
        assert!((con0[3] - (1.0 / 3.0 - 0.5)).abs() < 1e-6);
        // At 1:1 every output pixel lands on its own texel.
        assert_eq!(easu_con0([640, 360], [640, 360]), [1.0, 1.0, 0.0, 0.0]);
    }

    #[test]
    fn the_sharpness_maps_like_the_sdk() {
        assert_eq!(rcas_constant(0.0), None);
        assert_eq!(rcas_constant(-1.0), None);
        assert_eq!(rcas_constant(f32::NAN), None);
        assert_eq!(rcas_constant(1.0), Some(1.0));
        assert_eq!(rcas_constant(2.0), Some(1.0));
        assert_eq!(rcas_constant(0.5), Some(0.5));
        assert!((rcas_constant(1e-6).unwrap() - 0.25).abs() < 1e-5);
    }

    #[test]
    fn the_uniforms_are_std140_sized() {
        assert_eq!(std::mem::size_of::<EasuParams>(), 32);
        assert_eq!(std::mem::size_of::<RcasParams>(), 16);
    }
}

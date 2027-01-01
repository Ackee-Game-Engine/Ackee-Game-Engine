//! Depth of field and motion blur: the two things a camera does that a pinhole does not.
//!
//! Both read the depth and motion pre-pass, so both turn it on when they are on. Both run
//! after TAA — a blur fed into the history feeds back into itself and the frame melts — and
//! the order between them is motion blur first, because a lens blurs light that has already
//! been smeared by the shutter and not the other way round.
//!
//! The depth of field is a real lens formula rather than a distance curve: the circle a point
//! images to depends on the aperture, the focal length and where the lens is focused, which
//! is what makes a focus pull look like a focus pull.

use std::borrow::Cow;

use bytemuck::{Pod, Zeroable};

use crate::exposure::PhysicalCamera;
use crate::post::HDR_FORMAT;

/// Depth of field: what is in focus and how quickly everything else leaves it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DepthOfField {
    /// The largest circle of confusion, in pixels at the frame's height. The gather walks it,
    /// so this is the cost as much as it is the look.
    pub max_radius: f32,
    /// Taps in the gather (the Full tier) or in each half of the separable blur (Downlevel).
    pub samples: u32,
}

impl Default for DepthOfField {
    fn default() -> Self {
        Self {
            max_radius: 24.0,
            samples: 32,
        }
    }
}

/// Motion blur from the velocity buffer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MotionBlur {
    /// How much of the frame the shutter is open for, 0 to 1. One is a full shutter: a thing
    /// moving a hundred pixels a frame smears a hundred pixels.
    pub shutter: f32,
    /// Samples along the smear.
    pub samples: u32,
    /// The longest smear, in pixels. A velocity past it is clamped rather than sampled over,
    /// because the cost of a smear is its length.
    pub max_pixels: f32,
}

impl Default for MotionBlur {
    fn default() -> Self {
        Self {
            shutter: 0.5,
            samples: 16,
            max_pixels: 96.0,
        }
    }
}

/// Pixels a tile of the velocity maximum covers.
const TILE: u32 = 16;

/// The circle of confusion at `distance` meters, in pixels, for a camera and a frame height.
///
/// Signed: negative in front of the focus plane, positive behind it. The lens formula, so a
/// chart at twice the focus distance blurs by what the arithmetic says it does.
pub fn circle_of_confusion(camera: &PhysicalCamera, distance: f32, frame_height: f32) -> f32 {
    let focal = camera.focal_length.max(1e-3);
    let aperture = focal / camera.aperture.max(1e-3);
    let focus = camera.focus_distance.max(1e-3) * 1000.0;
    let sensor = camera.sensor_height.max(1e-3);
    let d = (distance * 1000.0).max(focal + 1e-3);
    let mm = aperture * focal * (d - focus) / (d * (focus - focal).max(1e-3));
    mm / sensor * frame_height
}

/// The uniform both effects read. Must match `CameraEffects` in `camera_effects.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct EffectsUniform {
    screen: [f32; 4],
    depth: [f32; 4],
    lens: [f32; 4],
    dof: [f32; 4],
    blur: [f32; 4],
}

/// The pre-pass targets the effects read, and the frame they write back into.
pub(crate) struct EffectsTargets<'a> {
    pub hdr: &'a wgpu::TextureView,
    pub depth: &'a wgpu::TextureView,
    pub velocity: &'a wgpu::TextureView,
}

/// What a frame asks the camera effects for.
#[derive(Debug, Clone, Copy)]
pub(crate) struct EffectsFrame {
    pub camera: PhysicalCamera,
    pub near: f32,
    pub far: f32,
    pub depth_of_field: Option<DepthOfField>,
    pub motion_blur: Option<MotionBlur>,
    /// 0 none, 1 circle of confusion, 2 velocity.
    pub debug: u32,
}

impl EffectsFrame {
    /// Whether anything at all is to be done, which is also whether the pre-pass is needed.
    pub fn wanted(&self) -> bool {
        self.depth_of_field.is_some() || self.motion_blur.is_some() || self.debug != 0
    }
}

struct Targets {
    width: u32,
    height: u32,
    /// Half-resolution colour and signed circle of confusion, and the field gathered from it.
    coc: wgpu::TextureView,
    field: wgpu::TextureView,
    /// The tile velocity maxima and their neighbourhood maxima.
    tiles: wgpu::TextureView,
    neighbours: wgpu::TextureView,
    /// Full resolution: what a pass writes before it is copied back over the scene.
    scratch: wgpu::Texture,
    scratch_view: wgpu::TextureView,
}

pub(crate) struct CameraEffectsGpu {
    full: bool,
    packed_depth: bool,
    layout: wgpu::BindGroupLayout,
    coc: wgpu::RenderPipeline,
    gather: wgpu::RenderPipeline,
    blur: wgpu::RenderPipeline,
    composite: wgpu::RenderPipeline,
    tile_max: wgpu::RenderPipeline,
    neighbour_max: wgpu::RenderPipeline,
    motion_blur: wgpu::RenderPipeline,
    debug: wgpu::RenderPipeline,
    params: wgpu::Buffer,
    /// The same uniform with the separable blur's direction turned round.
    ///
    /// Two buffers and not one write between the passes: a queue write lands before every
    /// command in the buffer it is submitted with, so writing the direction between two
    /// recorded passes would have both of them read whichever was written last -- and a
    /// separable blur that goes down twice is not a blur at all.
    params_vertical: wgpu::Buffer,
    sampler: wgpu::Sampler,
    /// 1 x 1 black, for the bindings a pass does not use.
    placeholder: wgpu::TextureView,
    targets: Option<Targets>,
}

impl std::fmt::Debug for CameraEffectsGpu {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CameraEffectsGpu")
            .field("full", &self.full)
            .finish_non_exhaustive()
    }
}

impl CameraEffectsGpu {
    pub fn new(
        device: &wgpu::Device,
        source: &str,
        full: bool,
        packed_depth: bool,
        cache: Option<&wgpu::PipelineCache>,
    ) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("ackee camera effects"),
            source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(source)),
        });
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
        let unfiltered = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: false },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ackee camera effects layout"),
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
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                texture(2),
                // The depth and the velocity are read with textureLoad and never sampled, so
                // they bind unfilterable: the pre-pass depth is R32Float on the Full tier,
                // which a filtering binding would refuse.
                unfiltered(3),
                unfiltered(4),
                texture(5),
                texture(6),
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ackee camera effects layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = |label, entry| {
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
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: HDR_FORMAT,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache,
            })
        };
        let uniform_buffer = |label| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: size_of::<EffectsUniform>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        let params = uniform_buffer("ackee camera effects params");
        let params_vertical = uniform_buffer("ackee camera effects params (down)");
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("ackee camera effects sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let placeholder = device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("ackee camera effects placeholder"),
                size: wgpu::Extent3d {
                    width: 1,
                    height: 1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: HDR_FORMAT,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
            .create_view(&Default::default());
        Self {
            full,
            packed_depth,
            coc: pipeline("ackee dof coc", "fs_coc"),
            gather: pipeline("ackee dof gather", "fs_dof_gather"),
            blur: pipeline("ackee dof blur", "fs_dof_blur"),
            composite: pipeline("ackee dof composite", "fs_dof_composite"),
            tile_max: pipeline("ackee motion tile max", "fs_tile_max"),
            neighbour_max: pipeline("ackee motion neighbour max", "fs_neighbour_max"),
            motion_blur: pipeline("ackee motion blur", "fs_motion_blur"),
            debug: pipeline("ackee camera effects debug", "fs_debug"),
            layout,
            params,
            params_vertical,
            sampler,
            placeholder,
            targets: None,
        }
    }

    /// Makes the targets for a frame size, if they are not already that size.
    pub fn ensure_targets(&mut self, device: &wgpu::Device, width: u32, height: u32) {
        let (width, height) = (width.max(1), height.max(1));
        if self
            .targets
            .as_ref()
            .is_some_and(|t| t.width == width && t.height == height)
        {
            return;
        }
        let target = |w: u32, h: u32, label: &str| {
            device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some(label),
                    size: wgpu::Extent3d {
                        width: w.max(1),
                        height: h.max(1),
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: HDR_FORMAT,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                        | wgpu::TextureUsages::TEXTURE_BINDING
                        | wgpu::TextureUsages::COPY_SRC,
                    view_formats: &[],
                })
                .create_view(&Default::default())
        };
        let scratch = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("ackee camera effects scratch"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: HDR_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let scratch_view = scratch.create_view(&Default::default());
        let (tiles_x, tiles_y) = (width.div_ceil(TILE), height.div_ceil(TILE));
        self.targets = Some(Targets {
            width,
            height,
            coc: target(width / 2, height / 2, "ackee dof coc"),
            field: target(width / 2, height / 2, "ackee dof field"),
            tiles: target(tiles_x, tiles_y, "ackee motion tiles"),
            neighbours: target(tiles_x, tiles_y, "ackee motion neighbours"),
            scratch,
            scratch_view,
        });
    }

    /// Runs whatever the frame asked for, writing the result back into `hdr`.
    pub fn record(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        frame: &EffectsFrame,
        views: EffectsTargets<'_>,
    ) {
        let Some(targets) = &self.targets else {
            return;
        };
        let EffectsTargets {
            hdr,
            depth,
            velocity,
        } = views;
        let dof = frame.depth_of_field.unwrap_or_default();
        let blur = frame.motion_blur.unwrap_or_default();
        let camera = frame.camera;
        let uniform = EffectsUniform {
            screen: [
                1.0 / targets.width as f32,
                1.0 / targets.height as f32,
                targets.width as f32,
                targets.height as f32,
            ],
            depth: [
                frame.near,
                frame.far,
                f32::from(u8::from(self.packed_depth)),
                frame.debug as f32,
            ],
            lens: [
                camera.focal_length.max(1e-3) / camera.aperture.max(1e-3),
                camera.focal_length,
                camera.focus_distance,
                camera.sensor_height,
            ],
            dof: [
                dof.max_radius.max(1.0),
                f32::from(u8::from(self.full)),
                dof.samples.max(1) as f32,
                0.0,
            ],
            blur: [
                blur.shutter,
                blur.samples.max(2) as f32,
                blur.max_pixels.max(1.0),
                TILE as f32,
            ],
        };
        queue.write_buffer(&self.params, 0, bytemuck::bytes_of(&uniform));
        let mut vertical = uniform;
        vertical.dof[3] = 1.0;
        queue.write_buffer(&self.params_vertical, 0, bytemuck::bytes_of(&vertical));

        let with_params = |params: &wgpu::Buffer,
                           scene: &wgpu::TextureView,
                           source: &wgpu::TextureView,
                           second: &wgpu::TextureView| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("ackee camera effects"),
                layout: &self.layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: params.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(&self.sampler),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::TextureView(scene),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: wgpu::BindingResource::TextureView(depth),
                    },
                    wgpu::BindGroupEntry {
                        binding: 4,
                        resource: wgpu::BindingResource::TextureView(velocity),
                    },
                    wgpu::BindGroupEntry {
                        binding: 5,
                        resource: wgpu::BindingResource::TextureView(source),
                    },
                    wgpu::BindGroupEntry {
                        binding: 6,
                        resource: wgpu::BindingResource::TextureView(second),
                    },
                ],
            })
        };
        let group =
            |scene: &wgpu::TextureView, source: &wgpu::TextureView, second: &wgpu::TextureView| {
                with_params(&self.params, scene, source, second)
            };
        let copy_back = |encoder: &mut wgpu::CommandEncoder| {
            encoder.copy_texture_to_texture(
                targets.scratch.as_image_copy(),
                hdr.texture().as_image_copy(),
                wgpu::Extent3d {
                    width: targets.width,
                    height: targets.height,
                    depth_or_array_layers: 1,
                },
            );
        };

        // A debug view replaces the frame rather than adding to it.
        if frame.debug != 0 {
            let group = group(hdr, &self.placeholder, &self.placeholder);
            fullscreen(encoder, &targets.scratch_view, &self.debug, &group);
            copy_back(encoder);
            return;
        }

        if frame.motion_blur.is_some() {
            let tiles = group(hdr, &self.placeholder, &self.placeholder);
            fullscreen(encoder, &targets.tiles, &self.tile_max, &tiles);
            let neighbours = group(hdr, &targets.tiles, &self.placeholder);
            fullscreen(
                encoder,
                &targets.neighbours,
                &self.neighbour_max,
                &neighbours,
            );
            let blur = group(hdr, &self.placeholder, &targets.neighbours);
            fullscreen(encoder, &targets.scratch_view, &self.motion_blur, &blur);
            copy_back(encoder);
        }

        if frame.depth_of_field.is_some() {
            let coc = group(hdr, &self.placeholder, &self.placeholder);
            fullscreen(encoder, &targets.coc, &self.coc, &coc);
            if self.full {
                let gather = group(hdr, &targets.coc, &self.placeholder);
                fullscreen(encoder, &targets.field, &self.gather, &gather);
            } else {
                // Across, then down: the separable pass writes the field and reads it back.
                let across = group(hdr, &targets.coc, &self.placeholder);
                fullscreen(encoder, &targets.field, &self.blur, &across);
                let down = with_params(
                    &self.params_vertical,
                    hdr,
                    &targets.field,
                    &self.placeholder,
                );
                fullscreen(encoder, &targets.coc, &self.blur, &down);
                // The second pass landed in the first target, so that is the field.
                let composite = group(hdr, &targets.coc, &self.placeholder);
                fullscreen(encoder, &targets.scratch_view, &self.composite, &composite);
                copy_back(encoder);
                return;
            }
            let composite = group(hdr, &targets.field, &self.placeholder);
            fullscreen(encoder, &targets.scratch_view, &self.composite, &composite);
            copy_back(encoder);
        }
    }
}

fn fullscreen(
    encoder: &mut wgpu::CommandEncoder,
    target: &wgpu::TextureView,
    pipeline: &wgpu::RenderPipeline,
    group: &wgpu::BindGroup,
) {
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("ackee camera effects pass"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: target,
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
    pass.set_bind_group(0, group, &[]);
    pass.draw(0..3, 0..1);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lens() -> PhysicalCamera {
        PhysicalCamera {
            aperture: 2.8,
            focal_length: 50.0,
            sensor_height: 24.0,
            focus_distance: 5.0,
            ..Default::default()
        }
    }

    #[test]
    fn the_focus_plane_is_sharp_and_everything_else_is_not() {
        let camera = lens();
        let height = 1080.0;
        assert!(
            circle_of_confusion(&camera, camera.focus_distance, height).abs() < 1e-3,
            "a point at the focus distance images to a point"
        );
        // Behind the focus plane is positive, in front of it negative.
        assert!(circle_of_confusion(&camera, 10.0, height) > 0.0);
        assert!(circle_of_confusion(&camera, 2.0, height) < 0.0);
    }

    #[test]
    fn a_chart_at_twice_the_focus_distance_blurs_by_the_formula() {
        let camera = lens();
        let height = 1080.0;
        let distance = camera.focus_distance * 2.0;
        // A = f / N = 50 / 2.8 mm; s = 5000 mm; d = 10000 mm; f = 50 mm.
        let aperture = camera.focal_length / camera.aperture;
        let expected_mm = aperture * camera.focal_length * (10000.0 - 5000.0)
            / (10000.0 * (5000.0 - camera.focal_length));
        let expected_px = expected_mm / camera.sensor_height * height;
        let got = circle_of_confusion(&camera, distance, height);
        assert!(
            (got - expected_px).abs() < 1.0,
            "the formula says {expected_px} pixels and the code says {got}"
        );
        // And the number is one a photographer would recognise: a 50 mm at f/2.8 focused at
        // five meters puts a chart at ten meters four pixels out of focus at 1080p, which is
        // a soft background and not a melted one.
        assert!(
            (got - 4.06).abs() < 0.05,
            "{got} pixels is not what that lens does"
        );
    }

    #[test]
    fn a_wider_aperture_blurs_more_and_a_longer_lens_blurs_more() {
        let camera = lens();
        let height = 1080.0;
        let base = circle_of_confusion(&camera, 10.0, height);
        let wide = circle_of_confusion(
            &PhysicalCamera {
                aperture: 1.4,
                ..camera
            },
            10.0,
            height,
        );
        assert!(
            wide > base * 1.9,
            "two stops wider is about twice the circle: {base} -> {wide}"
        );
        let long = circle_of_confusion(
            &PhysicalCamera {
                focal_length: 100.0,
                ..camera
            },
            10.0,
            height,
        );
        assert!(long > base, "a longer lens has less depth of field");
    }

    #[test]
    fn the_circle_grows_towards_the_hyperfocal_limit_and_stops() {
        let camera = lens();
        let height = 1080.0;
        // Far away, the circle approaches A f / (s - f) and goes no further.
        let limit = (camera.focal_length / camera.aperture) * camera.focal_length
            / (camera.focus_distance * 1000.0 - camera.focal_length)
            / camera.sensor_height
            * height;
        let far = circle_of_confusion(&camera, 100_000.0, height);
        assert!(
            (far - limit).abs() < 0.05,
            "at infinity the circle is {limit}, and the code says {far}"
        );
    }
}

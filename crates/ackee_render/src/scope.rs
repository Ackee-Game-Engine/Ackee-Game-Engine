//! A scope's lens: the scene drawn a second time from the camera at a narrower field of view,
//! and laid into the frame as a circle ([ADR 0154](../../../docs/adr/0154-a-scope-view.md)).
//!
//! A rifle scope in a game that keeps the world round the lens at the player's own field of
//! view needs two pictures a frame: the frame as it always is, and inside the lens the same
//! eye looking the same way through a narrower frustum. A [`ScopeView`] in the world asks for
//! the second. The renderer draws it into a square target the size of the lens on screen,
//! after the camera's own frame has been drawn, and lays it into the lit frame as a circle
//! before the exposure, the bloom and the tonemapping, so that both pictures are developed
//! alike, and under everything the game's interface draws.
//!
//! Because the lens looks from the camera's own eye along its own forward, its frustum is a
//! part of the camera's. That is what lets it borrow what belongs to the camera: what the
//! camera culled (rooms, the GPU's per-camera choice of terrain and foliage detail and its
//! occlusion) is right for it, and a fragment in the lens finds its light cluster, its fog
//! froxel and its haze by where the camera sees it rather than by its own pixel
//! ([`ScopeFrame`]). Nothing is drawn while no scope is asked for, and the frame is then what it
//! was. The Full tier.

use std::borrow::Cow;

use ackee_core::math::{Mat4, Vec2};
use bytemuck::{Pod, Zeroable};

use crate::graph::BeginPass as _;

/// A scope's lens: a second view of the scene from the active camera, at a narrower field of
/// view, shown in a circle over the frame.
///
/// A world resource: insert it to show a lens, remove it to take the lens away. Gameplay sets
/// it with `set_scope_view` (ABI 1.55).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScopeView {
    /// Vertical field of view inside the lens, in degrees (75 / 6 for a 6x scope on a camera
    /// with a vertical field of view of 75). No wider than the camera's own.
    pub fov_degrees: f32,
    /// The centre of the lens on screen, 0 to 1 from the window's left and top.
    pub center: Vec2,
    /// The lens's radius, as a share of the window's height.
    pub radius: f32,
    /// How wide the soft edge is, as a share of the radius (0 for a hard edge).
    pub feather: f32,
}

impl ScopeView {
    /// The smallest and largest lens drawn, in pixels across.
    pub const MIN_PIXELS: u32 = 64;
    pub const MAX_PIXELS: u32 = 1024;

    /// Whether every field is something a lens can be: a field of view above nothing and
    /// below a half turn, a radius above nothing, and numbers throughout. The centre may be
    /// off the screen, and the feather is held to 0 to 1 where it is drawn.
    pub fn is_valid(&self) -> bool {
        self.fov_degrees.is_finite()
            && self.fov_degrees > 0.0
            && self.fov_degrees < 180.0
            && self.center.is_finite()
            && self.radius.is_finite()
            && self.radius > 0.0
            && self.feather.is_finite()
    }

    /// The lens's square target, in pixels across, for a frame `height` pixels tall: the
    /// lens's diameter on screen, held between [`Self::MIN_PIXELS`] and [`Self::MAX_PIXELS`].
    pub fn pixels(&self, height: u32) -> u32 {
        let across = (2.0 * self.radius * height as f32).round();
        if across.is_finite() {
            (across as u32).clamp(Self::MIN_PIXELS, Self::MAX_PIXELS)
        } else {
            Self::MAX_PIXELS
        }
    }
}

/// A lens as a frame draws it: the view it is drawn from and where its pixels are the
/// camera's.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ScopeFrame {
    /// What gameplay asked for, its feather held to 0 to 1.
    pub view: ScopeView,
    /// The square target's size, in pixels across.
    pub pixels: u32,
    /// The camera's view seen through the lens's projection.
    pub view_proj: Mat4,
    /// The camera's pixel (of a frame at the render size) under one of the lens's: the
    /// lens's times xy plus zw. What the frame uniform's `view_remap` carries.
    pub pixel_remap: [f32; 4],
    /// The same between 0-to-1 coordinates across the two pictures: what the sky's passes
    /// read the camera's cloud deck and fog through.
    pub uv_remap: [f32; 4],
}

impl ScopeFrame {
    /// The lens `view` for a camera with `view` (world to view) and a perspective
    /// `projection`, drawing `render` pixels for a window `output_height` pixels tall. `None`
    /// for a projection that is not one.
    pub fn new(
        scope: &ScopeView,
        view: Mat4,
        projection: Mat4,
        (near, far): (f32, f32),
        render: (u32, u32),
        output_height: u32,
    ) -> Option<Self> {
        if !scope.is_valid() || projection.y_axis.y <= 0.0 || projection.x_axis.x <= 0.0 {
            return None;
        }
        // No wider than the camera: the lens's frustum stays inside the camera's, which is
        // what lets it borrow what the camera culled and binned.
        let camera_fov = 2.0 * (1.0 / projection.y_axis.y).atan();
        let fov = scope.fov_degrees.to_radians().min(camera_fov);
        let lens = ackee_core::math::camera::rh::proj::directx::perspective(fov, 1.0, near, far);
        let pixels = scope.pixels(output_height);
        // The same eye and the same way: a point's place on the camera's picture is its
        // place on the lens's, scaled about the middle by how much narrower the lens is.
        let kx = projection.x_axis.x / lens.x_axis.x;
        let ky = projection.y_axis.y / lens.y_axis.y;
        let (width, height) = (render.0.max(1) as f32, render.1.max(1) as f32);
        let across = pixels as f32;
        let out = Self {
            view: ScopeView {
                feather: scope.feather.clamp(0.0, 1.0),
                ..*scope
            },
            pixels,
            view_proj: lens * view,
            pixel_remap: [
                kx * width / across,
                ky * height / across,
                0.5 * width * (1.0 - kx),
                0.5 * height * (1.0 - ky),
            ],
            uv_remap: [kx, ky, 0.5 * (1.0 - kx), 0.5 * (1.0 - ky)],
        };
        (out.view_proj.is_finite() && out.pixel_remap.iter().all(|v| v.is_finite())).then_some(out)
    }

    /// The lens on a picture `size` pixels across: its centre and radius in pixels, and its
    /// feather. What `scope.wesl` composites by.
    pub fn placement(&self, size: (u32, u32)) -> [f32; 4] {
        let (width, height) = (size.0 as f32, size.1 as f32);
        [
            self.view.center.x * width,
            self.view.center.y * height,
            self.view.radius * height,
            self.view.feather,
        ]
    }

    /// The pixels of a picture `size` across the lens can touch, as a scissor rectangle
    /// (x, y, width, height); `None` where it is wholly off the picture.
    pub fn scissor(&self, size: (u32, u32)) -> Option<[u32; 4]> {
        let [x, y, radius, _] = self.placement(size);
        let clamp = |v: f32, most: u32| v.clamp(0.0, most as f32);
        let (left, right) = (
            clamp((x - radius).floor() - 1.0, size.0),
            clamp((x + radius).ceil() + 1.0, size.0),
        );
        let (top, bottom) = (
            clamp((y - radius).floor() - 1.0, size.1),
            clamp((y + radius).ceil() + 1.0, size.1),
        );
        let (left, top) = (left as u32, top as u32);
        let (right, bottom) = (right as u32, bottom as u32);
        (right > left && bottom > top).then(|| [left, top, right - left, bottom - top])
    }
}

/// The composite's uniform: `Lens` in `scope.wesl`.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct LensUniform {
    /// xy: the lens's centre in pixels, z: its radius in pixels, w: the feather's share of it.
    placement: [f32; 4],
}

/// The lens's targets, its view's frame uniform and the composite: all made the first frame
/// a lens is drawn, so a game that never asks for one has none of them.
pub(crate) struct ScopeTargets {
    /// The lens's frame uniform: the camera's with the view and the remap replaced.
    frame_buffer: Option<wgpu::Buffer>,
    /// The lens and its depth, at the size they were last asked for.
    target: Option<(u32, wgpu::TextureView, wgpu::TextureView)>,
    lens: Option<LensGpu>,
}

struct LensGpu {
    layout: wgpu::BindGroupLayout,
    pipeline: wgpu::RenderPipeline,
    sampler: wgpu::Sampler,
    uniform: wgpu::Buffer,
    /// Over the target as it was when the group was made.
    group: Option<wgpu::BindGroup>,
}

impl ScopeTargets {
    pub fn new() -> Self {
        Self {
            frame_buffer: None,
            target: None,
            lens: None,
        }
    }

    /// The lens's frame uniform, once a lens has been drawn.
    pub fn frame_buffer(&self) -> Option<&wgpu::Buffer> {
        self.frame_buffer.as_ref()
    }

    /// Makes the frame uniform and a target `pixels` across, where they are not already.
    /// True when the frame uniform is new, and the lens's frame group has to be made.
    pub fn ensure(&mut self, device: &wgpu::Device, pixels: u32, frame_uniform_size: u64) -> bool {
        let made = self.frame_buffer.is_none();
        if made {
            self.frame_buffer = Some(device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("ackee scope frame uniforms"),
                size: frame_uniform_size,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }));
        }
        if self
            .target
            .as_ref()
            .is_none_or(|(size, ..)| *size != pixels)
        {
            let texture = |label, format, usage| {
                device
                    .create_texture(&wgpu::TextureDescriptor {
                        label: Some(label),
                        size: wgpu::Extent3d {
                            width: pixels,
                            height: pixels,
                            depth_or_array_layers: 1,
                        },
                        mip_level_count: 1,
                        sample_count: 1,
                        dimension: wgpu::TextureDimension::D2,
                        format,
                        usage,
                        view_formats: &[],
                    })
                    .create_view(&Default::default())
            };
            let colour = texture(
                "ackee scope lens",
                crate::post::HDR_FORMAT,
                wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            );
            let depth = texture(
                "ackee scope lens depth",
                crate::renderer::DEPTH_FORMAT,
                wgpu::TextureUsages::RENDER_ATTACHMENT,
            );
            self.target = Some((pixels, colour, depth));
            if let Some(lens) = self.lens.as_mut() {
                lens.group = None;
            }
        }
        made
    }

    /// The lens and its depth, to draw into.
    pub fn attachments(&self) -> Option<(&wgpu::TextureView, &wgpu::TextureView)> {
        self.target
            .as_ref()
            .map(|(_, colour, depth)| (colour, depth))
    }

    /// Builds the composite from `source` (`scope.wesl`) the first time, and writes this
    /// frame's placement for a picture `size` across.
    pub fn prepare_lens(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        source: impl FnOnce() -> Option<String>,
        cache: Option<&wgpu::PipelineCache>,
        placement: [f32; 4],
    ) {
        if self.lens.is_none() {
            let Some(source) = source() else {
                return;
            };
            self.lens = Some(LensGpu::new(device, &source, cache));
        }
        let (Some(lens), Some((_, colour, _))) = (self.lens.as_mut(), self.target.as_ref()) else {
            return;
        };
        queue.write_buffer(
            &lens.uniform,
            0,
            bytemuck::bytes_of(&LensUniform { placement }),
        );
        if lens.group.is_none() {
            lens.group = Some(device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("ackee scope lens"),
                layout: &lens.layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: lens.uniform.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(colour),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::Sampler(&lens.sampler),
                    },
                ],
            }));
        }
    }

    /// Forgets the composite: the shaders are being built again.
    pub fn shaders_changed(&mut self) {
        self.lens = None;
    }

    /// Lays the lens into `picture` within `scissor` (x, y, width, height).
    pub fn composite(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        picture: &wgpu::TextureView,
        scissor: [u32; 4],
    ) {
        let Some((lens, Some(group))) = self.lens.as_ref().map(|lens| (lens, lens.group.as_ref()))
        else {
            return;
        };
        let mut pass = encoder.begin_pass(&wgpu::RenderPassDescriptor {
            label: Some("ackee scope lens"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: picture,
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
        let [x, y, width, height] = scissor;
        pass.set_scissor_rect(x, y, width, height);
        pass.set_pipeline(&lens.pipeline);
        pass.set_bind_group(0, group, &[]);
        pass.draw(0..3, 0..1);
    }
}

impl LensGpu {
    fn new(device: &wgpu::Device, source: &str, cache: Option<&wgpu::PipelineCache>) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("ackee scope lens shader"),
            source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(source)),
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ackee scope lens layout"),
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
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ackee scope lens pipeline layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("ackee scope lens"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_lens"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_lens"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: crate::post::HDR_FORMAT,
                    // Over the frame by the lens's coverage; the frame's own alpha is kept.
                    blend: Some(wgpu::BlendState {
                        color: wgpu::BlendComponent {
                            src_factor: wgpu::BlendFactor::SrcAlpha,
                            dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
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
            }),
            multiview_mask: None,
            cache,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("ackee scope lens sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ackee scope lens uniform"),
            size: size_of::<LensUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self {
            layout,
            pipeline,
            sampler,
            uniform,
            group: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ackee_core::math::{Vec3, Vec4};

    fn camera() -> (Mat4, Mat4) {
        let position = Vec3::new(1.0, 2.0, 5.0);
        let forward = Vec3::new(0.2, -0.1, -1.0).normalize();
        let view = ackee_core::math::camera::rh::view::look_to_mat4(position, forward, Vec3::Y);
        let projection = ackee_core::math::camera::rh::proj::directx::perspective(
            75f32.to_radians(),
            16.0 / 9.0,
            0.1,
            1000.0,
        );
        (view, projection)
    }

    fn scope(fov_degrees: f32) -> ScopeView {
        ScopeView {
            fov_degrees,
            center: Vec2::new(0.5, 0.5),
            radius: 0.3,
            feather: 0.05,
        }
    }

    fn pixel(view_proj: Mat4, point: Vec3, size: (f32, f32)) -> (f32, f32) {
        let clip = view_proj * point.extend(1.0);
        let ndc = clip / clip.w;
        ((ndc.x * 0.5 + 0.5) * size.0, (0.5 - ndc.y * 0.5) * size.1)
    }

    #[test]
    fn a_lens_pixel_is_where_the_camera_sees_the_same_point() {
        let (view, projection) = camera();
        let render = (1600, 900);
        let lens =
            ScopeFrame::new(&scope(12.5), view, projection, (0.1, 1000.0), render, 900).unwrap();
        assert_eq!(lens.pixels, 540);
        let s = lens.pixels as f32;
        for point in [
            Vec3::new(1.5, 1.8, -20.0),
            Vec3::new(4.0, 0.5, -60.0),
            Vec3::new(2.0, 2.4, -8.0),
        ] {
            let (lx, ly) = pixel(lens.view_proj, point, (s, s));
            let (cx, cy) = pixel(projection * view, point, (1600.0, 900.0));
            let [sx, sy, ox, oy] = lens.pixel_remap;
            assert!((lx * sx + ox - cx).abs() < 1e-2, "{point}: {lx} -> {cx}");
            assert!((ly * sy + oy - cy).abs() < 1e-2, "{point}: {ly} -> {cy}");
            let [ux, uy, vx, vy] = lens.uv_remap;
            assert!((lx / s * ux + vx - cx / 1600.0).abs() < 1e-5);
            assert!((ly / s * uy + vy - cy / 900.0).abs() < 1e-5);
            // The same distance along the view, so the same depth slice.
            let a = lens.view_proj * point.extend(1.0);
            let b = projection * view * point.extend(1.0);
            assert!((a.w - b.w).abs() < 1e-3);
        }
        // The middle of the lens is the middle of the frame.
        let [sx, sy, ox, oy] = lens.pixel_remap;
        assert!((0.5 * s * sx + ox - 800.0).abs() < 1e-3);
        assert!((0.5 * s * sy + oy - 450.0).abs() < 1e-3);
        let _ = Vec4::ZERO;
    }

    #[test]
    fn a_lens_is_no_wider_than_the_camera_and_its_target_is_held() {
        let (view, projection) = camera();
        let wide = ScopeFrame::new(
            &scope(120.0),
            view,
            projection,
            (0.1, 1000.0),
            (800, 600),
            600,
        )
        .unwrap();
        // As wide as the camera: the camera's pixels one for one up and down.
        assert!((wide.uv_remap[1] - 1.0).abs() < 1e-5, "{:?}", wide.uv_remap);
        let tiny = ScopeView {
            radius: 0.01,
            ..scope(10.0)
        };
        assert_eq!(tiny.pixels(600), ScopeView::MIN_PIXELS);
        let huge = ScopeView {
            radius: 2.0,
            ..scope(10.0)
        };
        assert_eq!(huge.pixels(2160), ScopeView::MAX_PIXELS);
        for bad in [
            ScopeView {
                fov_degrees: 0.0,
                ..scope(1.0)
            },
            ScopeView {
                radius: -1.0,
                ..scope(10.0)
            },
            ScopeView {
                center: Vec2::new(f32::NAN, 0.5),
                ..scope(10.0)
            },
            ScopeView {
                feather: f32::INFINITY,
                ..scope(10.0)
            },
        ] {
            assert!(!bad.is_valid(), "{bad:?}");
            assert!(
                ScopeFrame::new(&bad, view, projection, (0.1, 1000.0), (800, 600), 600).is_none()
            );
        }
    }

    #[test]
    fn the_lens_is_placed_by_the_windows_height_and_scissored_to_the_picture() {
        let (view, projection) = camera();
        let lens = ScopeFrame::new(
            &ScopeView {
                center: Vec2::new(0.25, 0.5),
                radius: 0.25,
                feather: 3.0,
                ..scope(10.0)
            },
            view,
            projection,
            (0.1, 1000.0),
            (1600, 800),
            800,
        )
        .unwrap();
        assert_eq!(lens.placement((1600, 800)), [400.0, 400.0, 200.0, 1.0]);
        assert_eq!(lens.scissor((1600, 800)), Some([199, 199, 402, 402]));
        let off = ScopeFrame {
            view: ScopeView {
                center: Vec2::new(-1.0, 0.5),
                ..lens.view
            },
            ..lens
        };
        assert_eq!(off.scissor((1600, 800)), None);
    }
}

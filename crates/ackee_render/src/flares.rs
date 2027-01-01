//! Lens flares (Phase 63a): the glow, halo and ghosts a bright light makes in a camera's lens.
//!
//! A light with a [`LensFlare`] flares while it is on screen and not hidden. Its elements lie
//! on the line from the light through the centre of the screen ([`FlareDesc`]): the glow and
//! the halo at the light, the ghosts along the line and past the centre. They are drawn as
//! instanced quads, added to the lit frame before the temporal filter and the bloom, so the
//! bloom spreads them as it spreads anything bright.
//!
//! **Hidden** is read per pixel from depth: sixteen taps round the light's place on screen,
//! each counting where the scene is no nearer than the light (for the sun, where there is
//! sky). On the Full tier with a depth pyramid built this frame the taps read a level of the
//! pyramid as coarse as the taps are far apart, so each one stands for its whole cell; without
//! one (the Downlevel tier, or a frame with no pre-pass) they read the depth target itself. A
//! sun flare also fades through the cloud deck, by the same column the shading's sun term
//! integrates (`common/clouds.wgsl`).
//!
//! **Brightness** is the flare's own, set by its asset and the component, divided by the
//! frame's exposure, so a flare looks the same in a dark cave and at noon. The light's colour
//! tints it; how bright the light is does not scale it, so a flare is an artist's choice rather
//! than a measurement. A sun or moon below the horizon draws none.
//!
//! A frame with no flare on screen adds no pass, which is what keeps every other frame exactly
//! as it was.

use std::sync::Arc;

use ackee_core::math::{Mat4, Vec3};
use ackee_ecs::Component;
use ackee_scene::render_extras::FlareDesc;
use bytemuck::{Pod, Zeroable};

/// A flare on a light: on a [`DirectionalLight`](crate::DirectionalLight),
/// [`PointLight`](crate::PointLight) or [`SpotLight`](crate::SpotLight) entity.
#[derive(Debug, Clone, PartialEq)]
pub struct LensFlare {
    pub flare: Arc<FlareDesc>,
    /// Times the asset's own intensity.
    pub intensity: f32,
}

impl Default for LensFlare {
    fn default() -> Self {
        Self {
            flare: Arc::new(FlareDesc::default()),
            intensity: 1.0,
        }
    }
}

impl Component for LensFlare {}

/// Where a flaring light is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum FlarePlace {
    /// A unit vector towards a directional light.
    Towards(Vec3),
    /// A local light's position.
    At(Vec3),
}

/// A light that flares this frame, as extraction found it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct FlareSource {
    pub place: FlarePlace,
    /// The light's colour (not its intensity), times whatever fades it: a spot light turned
    /// away from the camera, a sun at the horizon.
    pub color: [f32; 3],
    pub flare: LensFlare,
    /// A spot light's forward axis and inner and outer angles: it flares only towards the
    /// camera.
    pub spot: Option<(Vec3, f32, f32)>,
}

/// One element as the vertex stage reads it.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable, PartialEq)]
pub(crate) struct FlareElement {
    /// xy: the centre, in normalized device coordinates; z: the radius as a share of the
    /// screen's height; w: the softness.
    shape: [f32; 4],
    /// rgb: the colour, intensity and fade at the screen's edge folded in; w: a ring's width
    /// as a share of its radius, or 0 for a disc.
    color: [f32; 4],
    /// xy: the light's place in normalized device coordinates; z: its depth (1 for a
    /// directional light, which only sky reveals); w: 1 where clouds fade it.
    source: [f32; 4],
    /// xyz: towards a directional light, for the clouds.
    towards: [f32; 4],
}

const ELEMENT_SIZE: u64 = size_of::<FlareElement>() as u64;

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, Pod, Zeroable)]
struct FlareUniform {
    /// x: width over height; y: 1 to read the pyramid; z: 1 for a metered exposure;
    /// w: the manual exposure.
    params: [f32; 4],
    /// xyz: the camera.
    camera: [f32; 4],
    cloud_slab: [f32; 4],
    cloud_weather: [f32; 4],
    cloud_detail: [f32; 4],
}

/// Lays out a frame's flares on the CPU: each source's elements on the line through the centre
/// of the screen, seen with `view_proj` from `camera`.
pub(crate) fn lay_out(
    sources: &[FlareSource],
    view_proj: &Mat4,
    camera: Vec3,
) -> Vec<FlareElement> {
    let mut elements = Vec::new();
    for source in sources {
        let facing = match (source.spot, source.place) {
            (Some((forward, inner, outer)), FlarePlace::At(position)) => {
                spot_facing(position, forward, camera, inner, outer)
            }
            _ => 1.0,
        };
        let (clip, depth, towards) = match source.place {
            FlarePlace::Towards(direction) => {
                let clip = *view_proj * direction.normalize_or_zero().extend(0.0);
                (clip, 1.0, Some(direction.normalize_or_zero()))
            }
            FlarePlace::At(position) => {
                let clip = *view_proj * position.extend(1.0);
                (clip, clip.z / clip.w.max(1e-6), None)
            }
        };
        if clip.w <= 1e-6 || !(0.0..=1.0).contains(&depth) {
            continue;
        }
        let ndc = [clip.x / clip.w, clip.y / clip.w];
        // Fades out over the band just outside the screen, so a light leaving it does not
        // switch its flare off at once.
        let edge = ndc[0].abs().max(ndc[1].abs());
        let fade = 1.0 - smoothstep(1.0, 1.3, edge);
        let desc = &source.flare.flare;
        let strength = desc.intensity * source.flare.intensity * fade * facing;
        if strength <= 0.0 || source.color.iter().all(|c| *c <= 0.0) {
            continue;
        }
        let source_vec = [
            ndc[0],
            ndc[1],
            depth,
            if towards.is_some() { 1.0 } else { 0.0 },
        ];
        let towards = towards.map_or([0.0; 4], |t| [t.x, t.y, t.z, 0.0]);
        let mut push = |offset: f32, size: f32, color: [f32; 3], softness: f32, ring: f32| {
            if size <= 0.0 {
                return;
            }
            let at = [ndc[0] * (1.0 - offset), ndc[1] * (1.0 - offset)];
            elements.push(FlareElement {
                shape: [at[0], at[1], size, softness.clamp(0.0, 1.0)],
                color: [
                    color[0] * source.color[0] * strength,
                    color[1] * source.color[1] * strength,
                    color[2] * source.color[2] * strength,
                    ring,
                ],
                source: source_vec,
                towards,
            });
        };
        push(0.0, desc.glow_size, [1.0; 3], 1.0, 0.0);
        if desc.halo_radius > 0.0 && desc.halo_width > 0.0 {
            push(
                0.0,
                desc.halo_radius,
                desc.halo_color,
                0.5,
                (desc.halo_width / desc.halo_radius).min(1.0),
            );
        }
        for ghost in &desc.ghosts {
            push(ghost.offset, ghost.size, ghost.color, ghost.softness, 0.0);
        }
    }
    elements
}

fn smoothstep(low: f32, high: f32, x: f32) -> f32 {
    let t = ((x - low) / (high - low)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// What a frame's flare pass reads.
pub(crate) struct FlareInputs<'a> {
    pub depth: &'a wgpu::TextureView,
    /// The depth pyramid, where one was built this frame.
    pub pyramid: Option<&'a wgpu::TextureView>,
    /// The metered exposure's 1 x 1 texture.
    pub metered: &'a wgpu::TextureView,
}

/// The flare pipeline and the frame's elements.
pub(crate) struct FlareRenderer {
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    uniform: wgpu::Buffer,
    elements: Option<wgpu::Buffer>,
    count: u32,
    /// A 1 x 1 stand-in for the pyramid on a frame without one.
    empty_pyramid: wgpu::TextureView,
    pyramid: bool,
}

impl std::fmt::Debug for FlareRenderer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FlareRenderer")
            .field("count", &self.count)
            .finish_non_exhaustive()
    }
}

const ELEMENT_ATTRIBUTES: [wgpu::VertexAttribute; 4] =
    wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4, 2 => Float32x4, 3 => Float32x4];

impl FlareRenderer {
    pub fn new(device: &wgpu::Device, shader: &str) -> Self {
        let texture = |binding, sample_type| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type,
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let unfiltered = wgpu::TextureSampleType::Float { filterable: false };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ackee lens flare layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                // The depth target as an unfilterable float texture: the GL backend cannot
                // load from a depth texture.
                texture(1, unfiltered),
                texture(2, unfiltered),
                texture(3, unfiltered),
            ],
        });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("ackee lens flare shader"),
            source: wgpu::ShaderSource::Wgsl(std::borrow::Cow::Borrowed(shader)),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ackee lens flare pipeline layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("ackee lens flares"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs_flare"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: ELEMENT_SIZE,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &ELEMENT_ATTRIBUTES,
                })],
            },
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs_flare"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: crate::post::HDR_FORMAT,
                    blend: Some(wgpu::BlendState {
                        color: wgpu::BlendComponent {
                            src_factor: wgpu::BlendFactor::One,
                            dst_factor: wgpu::BlendFactor::One,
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
            cache: None,
        });
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ackee lens flare uniform"),
            size: size_of::<FlareUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let empty_pyramid = device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("ackee lens flare empty pyramid"),
                size: wgpu::Extent3d {
                    width: 1,
                    height: 1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::R32Float,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
            .create_view(&Default::default());
        Self {
            pipeline,
            layout,
            uniform,
            elements: None,
            count: 0,
            empty_pyramid,
            pyramid: false,
        }
    }

    /// Whether this frame draws a flare.
    pub fn active(&self) -> bool {
        self.count > 0
    }

    /// Lays out and uploads the frame's flares, seen with `view_proj` from `camera`.
    #[allow(clippy::too_many_arguments)]
    pub fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        sources: &[FlareSource],
        (view_proj, camera): (&Mat4, Vec3),
        aspect: f32,
        exposure: (bool, f32),
        clouds: [[f32; 4]; 3],
        pyramid: bool,
    ) {
        self.count = 0;
        if sources.is_empty() {
            return;
        }
        let elements = lay_out(sources, view_proj, camera);
        if elements.is_empty() {
            return;
        }
        let bytes = elements.len() as u64 * ELEMENT_SIZE;
        if self.elements.as_ref().is_none_or(|b| b.size() < bytes) {
            self.elements = Some(device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("ackee lens flare elements"),
                size: bytes.next_power_of_two(),
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }));
        }
        if let Some(buffer) = &self.elements {
            queue.write_buffer(buffer, 0, bytemuck::cast_slice(&elements));
        }
        let uniform = FlareUniform {
            params: [
                aspect.max(0.01),
                f32::from(u8::from(pyramid)),
                f32::from(u8::from(exposure.0)),
                exposure.1,
            ],
            camera: [camera.x, camera.y, camera.z, 1.0],
            cloud_slab: clouds[0],
            cloud_weather: clouds[1],
            cloud_detail: clouds[2],
        };
        queue.write_buffer(&self.uniform, 0, bytemuck::bytes_of(&uniform));
        self.pyramid = pyramid;
        self.count = elements.len() as u32;
    }

    /// Adds the frame's flares to `color`.
    pub fn draw(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        color: &wgpu::TextureView,
        inputs: FlareInputs<'_>,
    ) {
        let Some(elements) = self.elements.as_ref().filter(|_| self.count > 0) else {
            return;
        };
        let pyramid = inputs
            .pyramid
            .filter(|_| self.pyramid)
            .unwrap_or(&self.empty_pyramid);
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ackee lens flare group"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(inputs.depth),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(pyramid),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(inputs.metered),
                },
            ],
        });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("ackee lens flares"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: color,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: crate::gpu_timing::stamp().render(),
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &group, &[]);
        pass.set_vertex_buffer(0, elements.slice(..u64::from(self.count) * ELEMENT_SIZE));
        pass.draw(0..6, 0..self.count);
    }
}

/// Where a light flares from this frame: a directional light along its forward axis's reverse,
/// a local light at its position. `None` for a sun or moon below the horizon.
pub(crate) fn place_of(directional: bool, position: Vec3, forward: Vec3) -> Option<FlarePlace> {
    if directional {
        let towards = -forward.normalize_or_zero();
        (towards.length_squared() > 0.5).then_some(FlarePlace::Towards(towards))
    } else {
        Some(FlarePlace::At(position))
    }
}

/// How much of a spot light's flare a camera at `camera` sees: all of it inside the inner
/// cone, none outside the outer one.
pub(crate) fn spot_facing(
    position: Vec3,
    forward: Vec3,
    camera: Vec3,
    inner: f32,
    outer: f32,
) -> f32 {
    let to_camera = (camera - position).normalize_or_zero();
    let cos = forward.normalize_or_zero().dot(to_camera);
    let (cos_inner, cos_outer) = (inner.cos(), outer.max(inner + 1e-4).cos());
    smoothstep(cos_outer, cos_inner, cos)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view_proj() -> Mat4 {
        ackee_core::math::camera::rh::proj::directx::perspective(1.0, 1.0, 0.1, 100.0)
            * ackee_core::math::camera::rh::view::look_to_mat4(Vec3::ZERO, Vec3::NEG_Z, Vec3::Y)
    }

    fn sun(towards: Vec3) -> FlareSource {
        FlareSource {
            place: FlarePlace::Towards(towards),
            color: [1.0; 3],
            flare: LensFlare::default(),
            spot: None,
        }
    }

    #[test]
    fn elements_lie_on_the_line_through_the_centre() {
        let elements = lay_out(&[sun(Vec3::new(0.2, 0.1, -1.0))], &view_proj(), Vec3::ZERO);
        let desc = FlareDesc::default();
        assert_eq!(elements.len(), 2 + desc.ghosts.len());
        let light = [elements[0].shape[0], elements[0].shape[1]];
        assert!(light[0] > 0.0 && light[1] > 0.0);
        for (element, ghost) in elements[2..].iter().zip(&desc.ghosts) {
            let expected = [
                light[0] * (1.0 - ghost.offset),
                light[1] * (1.0 - ghost.offset),
            ];
            assert!((element.shape[0] - expected[0]).abs() < 1e-5);
            assert!((element.shape[1] - expected[1]).abs() < 1e-5);
            // Every element knows where its light is, for the occlusion test.
            assert_eq!(element.source[..2], light);
            assert_eq!(element.source[2], 1.0);
        }
    }

    #[test]
    fn a_light_behind_the_camera_or_far_off_screen_does_not_flare() {
        assert!(lay_out(&[sun(Vec3::new(0.0, 0.0, 1.0))], &view_proj(), Vec3::ZERO).is_empty());
        assert!(lay_out(&[sun(Vec3::new(5.0, 0.0, -1.0))], &view_proj(), Vec3::ZERO).is_empty());
        // Just past the edge it fades rather than stopping.
        let edge = lay_out(&[sun(Vec3::new(0.62, 0.0, -1.0))], &view_proj(), Vec3::ZERO);
        let centre = lay_out(&[sun(Vec3::new(0.0, 0.0, -1.0))], &view_proj(), Vec3::ZERO);
        assert!(!edge.is_empty() && edge[0].color[0] < centre[0].color[0]);
        // A sun below the horizon gives no place.
        assert!(place_of(true, Vec3::ZERO, Vec3::ZERO).is_none());
    }

    #[test]
    fn a_spot_light_flares_only_towards_the_camera() {
        let at = Vec3::new(0.0, 0.0, -5.0);
        let facing = spot_facing(at, Vec3::Z, Vec3::ZERO, 0.3, 0.5);
        let away = spot_facing(at, -Vec3::Z, Vec3::ZERO, 0.3, 0.5);
        assert_eq!((facing, away), (1.0, 0.0));
    }
}

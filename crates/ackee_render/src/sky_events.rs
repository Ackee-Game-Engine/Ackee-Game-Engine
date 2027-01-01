//! Sky events (Phase 53g): a rainbow at 42° from the point opposite the sun, a high cirrus
//! layer, a band of distant cloud along the horizon beyond the volumetric deck, and rain drops
//! on the camera's lens.
//!
//! One full-screen pass draws the first three over the sky alone (where the depth buffer is
//! still at the far plane), added to the light; a second draws the drops over the whole frame,
//! each refracting a copy of the scene upside down. The engine decides how strong each is from
//! the weather and hands it over as the [`SkyEvents`] resource; without it, nothing is drawn
//! and the frame is the frame it was.

use ackee_core::math::{Mat4, Vec3};
use bytemuck::{Pod, Zeroable};

/// How strong each sky event is this frame, 0 to 1. A world resource the engine fills.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SkyEvents {
    pub rainbow: f32,
    pub cirrus: f32,
    pub horizon_band: f32,
    pub lens_drops: f32,
    /// A unit vector towards the sun, and its colour.
    pub sun_direction: Vec3,
    pub sun_color: [f32; 3],
    /// The weather's clock, seconds: what the cirrus drifts and the drops run along.
    pub seconds: f32,
    /// The wind, metres a second: the way the cirrus streaks and drifts.
    pub wind: Vec3,
}

impl Default for SkyEvents {
    fn default() -> Self {
        Self {
            rainbow: 0.0,
            cirrus: 0.0,
            horizon_band: 0.0,
            lens_drops: 0.0,
            sun_direction: Vec3::Y,
            sun_color: [1.0; 3],
            seconds: 0.0,
            wind: Vec3::ZERO,
        }
    }
}

impl SkyEvents {
    /// Whether anything is drawn.
    pub fn any(&self) -> bool {
        self.rainbow > 0.0 || self.cirrus > 0.0 || self.horizon_band > 0.0 || self.lens_drops > 0.0
    }

    /// Whether the sky pass draws anything (the drops are a pass of their own).
    fn sky(&self) -> bool {
        self.rainbow > 0.0 || self.cirrus > 0.0 || self.horizon_band > 0.0
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, Pod, Zeroable)]
struct SkyEventsUniform {
    inv_view_proj: [[f32; 4]; 4],
    camera: [f32; 4],
    // xyz: towards the sun; w: the rainbow
    sun: [f32; 4],
    // rgb: the sun's colour; w: the cirrus
    sun_color: [f32; 4],
    // x: the horizon band; y: the lens drops; z: seconds; w: the frame's width over its height
    params: [f32; 4],
    wind: [f32; 4],
}

/// The sky events' pipelines.
pub struct SkyEventsRenderer {
    sky: wgpu::RenderPipeline,
    drops: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    uniform: wgpu::Buffer,
    sampler: wgpu::Sampler,
    scene_copy: Option<(wgpu::Texture, wgpu::TextureView)>,
    events: Option<SkyEvents>,
}

impl std::fmt::Debug for SkyEventsRenderer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SkyEventsRenderer")
            .field("events", &self.events)
            .finish_non_exhaustive()
    }
}

impl SkyEventsRenderer {
    pub fn new(device: &wgpu::Device, shader: &str) -> Self {
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ackee sky events layout"),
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
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("ackee sky events shader"),
            source: wgpu::ShaderSource::Wgsl(std::borrow::Cow::Borrowed(shader)),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ackee sky events pipeline layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = |label, entry, depth: bool, blend| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some("vs_full"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: Default::default(),
                depth_stencil: depth.then(|| wgpu::DepthStencilState {
                    format: crate::renderer::DEPTH_FORMAT,
                    depth_write_enabled: Some(false),
                    // The triangle is at the far plane: it passes only where nothing was drawn.
                    depth_compare: Some(wgpu::CompareFunction::LessEqual),
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: crate::post::HDR_FORMAT,
                        blend: Some(blend),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let additive = wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent::OVER,
        };
        let sky = pipeline("ackee sky events", "fs_sky", true, additive);
        let drops = pipeline(
            "ackee lens drops",
            "fs_drops",
            false,
            wgpu::BlendState::ALPHA_BLENDING,
        );
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ackee sky events uniform"),
            size: size_of::<SkyEventsUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("ackee sky events sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        Self {
            sky,
            drops,
            layout,
            uniform,
            sampler,
            scene_copy: None,
            events: None,
        }
    }

    /// Whether this frame draws anything.
    pub fn active(&self) -> bool {
        self.events.is_some_and(|e| e.any())
    }

    /// Uploads the frame's events, seen from `camera` with `view_proj`, on a frame `aspect`
    /// times as wide as it is tall.
    pub fn prepare(
        &mut self,
        queue: &wgpu::Queue,
        events: Option<SkyEvents>,
        camera: Vec3,
        view_proj: Mat4,
        aspect: f32,
    ) {
        self.events = events.filter(SkyEvents::any);
        let Some(e) = self.events else {
            return;
        };
        let uniform = SkyEventsUniform {
            inv_view_proj: view_proj.inverse().to_cols_array_2d(),
            camera: [camera.x, camera.y, camera.z, 1.0],
            sun: [
                e.sun_direction.x,
                e.sun_direction.y,
                e.sun_direction.z,
                e.rainbow.clamp(0.0, 1.0),
            ],
            sun_color: [
                e.sun_color[0],
                e.sun_color[1],
                e.sun_color[2],
                e.cirrus.clamp(0.0, 1.0),
            ],
            params: [
                e.horizon_band.clamp(0.0, 1.0),
                e.lens_drops.clamp(0.0, 1.0),
                e.seconds.rem_euclid(3600.0),
                aspect.max(0.01),
            ],
            wind: [e.wind.x, e.wind.y, e.wind.z, 0.0],
        };
        queue.write_buffer(&self.uniform, 0, bytemuck::bytes_of(&uniform));
    }

    /// Draws the events into `color` (the lit frame, `scene` its texture) over `depth`.
    pub fn draw(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        scene: &wgpu::Texture,
        color: &wgpu::TextureView,
        depth: &wgpu::TextureView,
    ) {
        let Some(events) = self.events else {
            return;
        };
        // The drops refract the frame as it stands: a copy, since the pass draws into it.
        let stale = self
            .scene_copy
            .as_ref()
            .is_none_or(|(t, _)| t.size() != scene.size() || t.format() != scene.format());
        if stale {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("ackee lens drops scene copy"),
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
        let (copy, copy_view) = self.scene_copy.as_ref().expect("made above");
        if events.lens_drops > 0.0 {
            encoder.copy_texture_to_texture(
                scene.as_image_copy(),
                copy.as_image_copy(),
                scene.size(),
            );
        }
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ackee sky events group"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(copy_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        });
        if events.sky() {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("ackee sky events"),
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
                    depth_ops: None,
                    stencil_ops: None,
                }),
                timestamp_writes: crate::gpu_timing::stamp().render(),
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.sky);
            pass.set_bind_group(0, &group, &[]);
            pass.draw(0..3, 0..1);
        }
        if events.lens_drops > 0.0 {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("ackee lens drops"),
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
            pass.set_pipeline(&self.drops);
            pass.set_bind_group(0, &group, &[]);
            pass.draw(0..3, 0..1);
        }
    }
}

/// How strong a rainbow is (Phase 53g): it needs rain falling where the viewer is looking and
/// the sun behind them low enough for the bow to stand above the horizon (below 42°) and clear
/// enough of cloud to shine. `precipitation` is the rain's intensity (0 for anything but rain),
/// `sun_elevation` degrees, `cloud_cover` 0 to 1.
pub fn rainbow_strength(precipitation: f32, sun_elevation: f32, cloud_cover: f32) -> f32 {
    if precipitation <= 0.02 || !(0.0..42.0).contains(&sun_elevation) || cloud_cover >= 0.95 {
        return 0.0;
    }
    let rain = (precipitation * 3.0).min(1.0);
    let low = ((42.0 - sun_elevation) / 10.0).clamp(0.0, 1.0);
    let sun = ((0.95 - cloud_cover) / 0.4).clamp(0.0, 1.0);
    rain * low * sun
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rainbow_appears_only_when_its_condition_holds() {
        assert!(rainbow_strength(0.5, 20.0, 0.4) > 0.9);
        assert_eq!(rainbow_strength(0.0, 20.0, 0.4), 0.0, "no rain");
        assert_eq!(rainbow_strength(0.5, 50.0, 0.4), 0.0, "the sun too high");
        assert_eq!(rainbow_strength(0.5, -3.0, 0.4), 0.0, "the sun down");
        assert_eq!(rainbow_strength(0.5, 20.0, 1.0), 0.0, "overcast");
    }
}

//! Subsurface scattering: light that goes into a surface, wanders, and comes out somewhere
//! else.
//!
//! Skin, wax, marble and milk are not surfaces that reflect light; they are volumes that
//! light enters and leaves a little way away, reddened by what it passed through. A shader
//! that only ever answers "what does this pixel reflect" cannot say that, because the answer
//! depends on the pixels around it.
//!
//! A [`DiffusionProfile`] says how far light wanders and what colour survives the trip. The
//! Full tier blurs the lit frame across the pixels that share a profile, with a separable
//! two-pass approximation of Burley's normalized diffusion; the Downlevel tier, which has no
//! second pass to spare, wraps the lighting round the terminator instead, which is the same
//! idea done in one place rather than across a neighbourhood.
//!
//! Which pixels share a profile comes out of the depth and motion pre-pass: its normal target
//! has a spare channel, and a profile index rides in it.

use std::borrow::Cow;

use bytemuck::{Pod, Zeroable};

use crate::post::HDR_FORMAT;

/// Diffusion profiles a scene can have. Sixteen is more distinct materials than a scene has
/// ever wanted: skin, wax, marble, leaves, and room to spare.
pub const MAX_DIFFUSION_PROFILES: usize = 16;

/// How light scatters inside a material.
///
/// The same shape HDRP's Diffusion Profiles have, because it is the shape an artist can
/// reason about: how far the light gets, what colour comes back, and how much of it goes all
/// the way through.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DiffusionProfile {
    /// How far light wanders inside the surface before it comes back out, in millimeters, per
    /// channel. Skin is about (4.8, 1.7, 1.1): red gets much further than blue, which is why
    /// a lit ear is red at its edge.
    pub scattering_distance: [f32; 3],
    /// The colour that survives the trip, per channel.
    pub scattering_color: [f32; 3],
    /// What tints light that goes all the way through a thin part -- an ear, a leaf, a hand
    /// over a torch.
    pub transmission_tint: [f32; 3],
    /// Multiplies the thickness a material's map gives, so one map can serve a thin leaf and
    /// a thick one.
    pub thickness_scale: f32,
}

impl Default for DiffusionProfile {
    /// Skin, which is the profile anything that does not say otherwise wants.
    fn default() -> Self {
        Self {
            scattering_distance: [4.8, 1.7, 1.1],
            scattering_color: [0.94, 0.62, 0.48],
            transmission_tint: [0.9, 0.3, 0.2],
            thickness_scale: 1.0,
        }
    }
}

impl DiffusionProfile {
    /// Skin, as the three layers a face actually has.
    ///
    /// d'Eon and Luebke fit real skin with a sum of six Gaussians over three layers -- a thin
    /// epidermis that barely scatters at all, a dermis a millimetre or two deep, and a deep
    /// layer whose widest Gaussian has a standard deviation of 2.72 mm ("Advanced Techniques
    /// for Realistic Real-Time Skin Rendering", GPU Gems 3, chapter 14). Christensen and
    /// Burley later showed that one normalized-diffusion profile per channel fits the same
    /// measurements within a few percent ("Approximate Reflectance Profiles for Efficient
    /// Subsurface Scattering", Pixar technical memo 15-04), which is the profile this renderer
    /// blurs with, so the three layers come through as three per-channel distances rather than
    /// as three passes.
    ///
    /// Which channel gets which layer is not a choice: haemoglobin and melanin absorb blue and
    /// green far more strongly than red, so blue comes back out within the epidermis, green
    /// from the dermis and red from the deep layer. That is why a lit ear is red at its edge
    /// and why the terminator on a cheek reddens before it darkens.
    pub fn skin() -> Self {
        Self {
            // Deep scatter, dermis, epidermis, in millimetres.
            scattering_distance: [4.4, 1.6, 0.9],
            scattering_color: [0.95, 0.58, 0.45],
            transmission_tint: [0.9, 0.28, 0.18],
            thickness_scale: 1.0,
        }
    }

    /// The sclera: the white of the eye.
    ///
    /// Collagen rather than skin, and much shallower -- the sclera is under a millimetre of
    /// clear conjunctiva and is itself only about half a millimetre of scattering tissue, which
    /// is why the white of an eye is bright rather than waxy. Short enough that the blur is a
    /// softening at the lid line rather than a bleed.
    pub fn sclera() -> Self {
        Self {
            scattering_distance: [1.1, 0.75, 0.55],
            scattering_color: [0.95, 0.82, 0.8],
            transmission_tint: [0.8, 0.45, 0.4],
            thickness_scale: 0.5,
        }
    }

    /// Teeth: enamel over dentine.
    ///
    /// Enamel is a translucent shell a millimetre or two thick over dentine that scatters much
    /// as bone does, so light gets a short way in and comes back slightly yellow. A tooth lit
    /// from the side glows at its edge, which is the whole reason it is not shaded as a white
    /// ceramic.
    pub fn teeth() -> Self {
        Self {
            scattering_distance: [2.2, 1.9, 1.5],
            scattering_color: [0.96, 0.92, 0.82],
            transmission_tint: [0.85, 0.78, 0.6],
            thickness_scale: 1.0,
        }
    }

    /// Wax: light gets far and comes back almost white.
    pub fn wax() -> Self {
        Self {
            scattering_distance: [12.0, 10.0, 8.0],
            scattering_color: [1.0, 0.85, 0.75],
            transmission_tint: [1.0, 0.8, 0.6],
            thickness_scale: 1.0,
        }
    }

    /// A leaf: barely any lateral scattering, and a great deal of light straight through.
    pub fn leaf() -> Self {
        Self {
            scattering_distance: [1.0, 1.4, 0.8],
            scattering_color: [0.5, 0.8, 0.35],
            transmission_tint: [0.35, 0.8, 0.25],
            thickness_scale: 1.0,
        }
    }

    /// The radius the blur walks, in millimeters: the furthest any channel gets.
    ///
    /// Burley's profile has no hard edge, so "how far" is a choice; two scattering distances
    /// is where the remaining energy stops being worth a tap.
    pub fn radius_mm(&self) -> f32 {
        let d = self.scattering_distance;
        2.0 * d[0].max(d[1]).max(d[2]).max(0.0)
    }

    /// Burley's normalized diffusion at a distance, per channel.
    ///
    /// `R(r) = (e^(-r/d) + e^(-r/(3d))) / (8 pi d r)`, with the `r` folded out because the
    /// blur weights samples along a line rather than over an area. It is the profile every
    /// engine settled on after the sum of Gaussians: one parameter, and it fits the
    /// measurements.
    pub fn falloff(&self, distance_mm: f32) -> [f32; 3] {
        std::array::from_fn(|i| {
            let d = (self.scattering_distance[i] / 3.0).max(1e-4);
            let r = distance_mm.abs().max(1e-4);
            let value =
                ((-r / d).exp() + (-r / (3.0 * d)).exp()) / (8.0 * std::f32::consts::PI * d);
            value * self.scattering_color[i]
        })
    }
}

/// A profile as the shaders read it. Must match `DiffusionProfile` in `subsurface.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Default)]
struct ProfileUniform {
    /// rgb: the scattering distance in millimeters, w: the radius the blur walks
    distance: [f32; 4],
    /// rgb: the colour that survives, w: the thickness scale
    color: [f32; 4],
    /// rgb: what tints light that goes all the way through
    transmission: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Default)]
struct SubsurfaceUniform {
    /// x: 1 / width, y: 1 / height, z: width, w: height
    screen: [f32; 4],
    /// x: near, y: far, z: 1 when the depth target is packed, w: the pass direction
    depth: [f32; 4],
    /// x: how many world meters a millimeter of the profile is worth at one meter of view
    /// depth, y: taps either side of the centre
    settings: [f32; 4],
    profiles: [ProfileUniform; MAX_DIFFUSION_PROFILES],
}

/// The diffusion profiles a scene has, in the order they were given indices.
///
/// The assets half keeps one to hand out indices as materials are made, and the frame's
/// [`SubsurfaceGpu`] keeps another, told of each new profile by message (Phase 23, step 3), so
/// the two agree on every index.
#[derive(Debug, Default)]
pub(crate) struct DiffusionProfiles {
    profiles: Vec<DiffusionProfile>,
}

impl DiffusionProfiles {
    /// The profiles, in index order.
    pub fn list(&self) -> &[DiffusionProfile] {
        &self.profiles
    }

    /// The index a profile has, adding it if the scene has not used it yet, and whether it
    /// was added. `None` once [`MAX_DIFFUSION_PROFILES`] are in use.
    ///
    /// Profiles are kept rather than replaced, so a material that took an index keeps reading
    /// the profile it asked for however many other materials are created after it.
    pub fn index(&mut self, profile: DiffusionProfile) -> (Option<u32>, bool) {
        if let Some(index) = self.profiles.iter().position(|p| *p == profile) {
            return (Some(index as u32), false);
        }
        if self.profiles.len() == MAX_DIFFUSION_PROFILES {
            ackee_core::log::warn!(
                limit = MAX_DIFFUSION_PROFILES,
                "too many diffusion profiles; this material scatters with the last one"
            );
            return (None, false);
        }
        self.profiles.push(profile);
        (Some((self.profiles.len() - 1) as u32), true)
    }
}

/// The profiles a scene has, and the passes that blur by them.
pub(crate) struct SubsurfaceGpu {
    profiles: DiffusionProfiles,
    params: [wgpu::Buffer; 2],
    layout: wgpu::BindGroupLayout,
    pipeline: wgpu::RenderPipeline,
    sampler: wgpu::Sampler,
    scratch: Option<(u32, u32, wgpu::Texture, wgpu::TextureView)>,
    dirty: bool,
}

impl std::fmt::Debug for SubsurfaceGpu {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SubsurfaceGpu")
            .field("profiles", &self.profiles.list().len())
            .finish_non_exhaustive()
    }
}

impl SubsurfaceGpu {
    pub fn new(device: &wgpu::Device, source: &str, cache: Option<&wgpu::PipelineCache>) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("ackee subsurface"),
            source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(source)),
        });
        let texture = |binding, filterable| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ackee subsurface layout"),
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
                texture(2, true),
                // The depth, the pre-pass normal target and the scatter albedo beside it, all
                // read with textureLoad.
                texture(3, false),
                texture(4, false),
                texture(5, false),
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ackee subsurface layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("ackee subsurface"),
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
                entry_point: Some("fs_diffuse"),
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
        let params = std::array::from_fn(|i| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(if i == 0 {
                    "ackee subsurface params (across)"
                } else {
                    "ackee subsurface params (down)"
                }),
                size: size_of::<SubsurfaceUniform>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        });
        Self {
            profiles: DiffusionProfiles::default(),
            params,
            layout,
            pipeline,
            sampler: device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("ackee subsurface sampler"),
                address_mode_u: wgpu::AddressMode::ClampToEdge,
                address_mode_v: wgpu::AddressMode::ClampToEdge,
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                ..Default::default()
            }),
            scratch: None,
            dirty: true,
        }
    }

    /// The profiles a scene has, in the order materials name them.
    pub fn profiles(&self) -> &[DiffusionProfile] {
        self.profiles.list()
    }

    /// The index a profile has, adding it if the scene has not used it yet (see
    /// [`DiffusionProfiles::index`]).
    pub fn profile_index(&mut self, profile: DiffusionProfile) -> Option<u32> {
        let (index, added) = self.profiles.index(profile);
        self.dirty |= added;
        index
    }

    /// Whether any material in the scene scatters.
    pub fn any(&self) -> bool {
        !self.profiles.list().is_empty()
    }

    /// Records the two blur passes over `hdr`, in place.
    pub fn record(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        view: SubsurfaceView<'_>,
    ) {
        if !self.any() {
            return;
        }
        let (width, height) = (view.width.max(1), view.height.max(1));
        if self
            .scratch
            .as_ref()
            .is_none_or(|(w, h, ..)| *w != width || *h != height)
        {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("ackee subsurface scratch"),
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
            let scratch_view = texture.create_view(&Default::default());
            self.scratch = Some((width, height, texture, scratch_view));
            self.dirty = true;
        }
        let (_, _, scratch, scratch_view) = self.scratch.as_ref().expect("just made");

        let mut uniform = SubsurfaceUniform {
            screen: [
                1.0 / width as f32,
                1.0 / height as f32,
                width as f32,
                height as f32,
            ],
            depth: [
                view.near,
                view.far,
                f32::from(u8::from(view.packed_depth)),
                0.0,
            ],
            // A millimeter on a surface a meter away covers this many pixels: the frame's
            // height over the world height it sees, divided by a thousand.
            settings: [
                height as f32 / (2.0 * (view.fov_y * 0.5).tan()) / 1000.0,
                SUBSURFACE_TAPS as f32,
                0.0,
                0.0,
            ],
            profiles: [ProfileUniform::default(); MAX_DIFFUSION_PROFILES],
        };
        for (slot, profile) in uniform.profiles.iter_mut().zip(self.profiles.list()) {
            let d = profile.scattering_distance;
            *slot = ProfileUniform {
                distance: [d[0], d[1], d[2], profile.radius_mm()],
                color: [
                    profile.scattering_color[0],
                    profile.scattering_color[1],
                    profile.scattering_color[2],
                    profile.thickness_scale,
                ],
                transmission: [
                    profile.transmission_tint[0],
                    profile.transmission_tint[1],
                    profile.transmission_tint[2],
                    0.0,
                ],
            };
        }
        queue.write_buffer(&self.params[0], 0, bytemuck::bytes_of(&uniform));
        uniform.depth[3] = 1.0;
        queue.write_buffer(&self.params[1], 0, bytemuck::bytes_of(&uniform));
        self.dirty = false;

        let group = |params: &wgpu::Buffer, source: &wgpu::TextureView| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("ackee subsurface"),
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
                        resource: wgpu::BindingResource::TextureView(source),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: wgpu::BindingResource::TextureView(view.depth),
                    },
                    wgpu::BindGroupEntry {
                        binding: 4,
                        resource: wgpu::BindingResource::TextureView(view.normal),
                    },
                    wgpu::BindGroupEntry {
                        binding: 5,
                        resource: wgpu::BindingResource::TextureView(view.scatter),
                    },
                ],
            })
        };
        // Across into the scratch, down back over the frame.
        let across = group(&self.params[0], view.hdr);
        fullscreen(encoder, scratch_view, &self.pipeline, &across);
        let down = group(&self.params[1], scratch_view);
        fullscreen(encoder, view.hdr, &self.pipeline, &down);
        let _ = scratch;
    }
}

/// Taps either side of the centre in each pass.
const SUBSURFACE_TAPS: u32 = 8;

/// What the subsurface pass reads and writes.
pub(crate) struct SubsurfaceView<'a> {
    pub hdr: &'a wgpu::TextureView,
    /// The pre-pass depth, and its normal target, whose alpha carries the profile.
    pub depth: &'a wgpu::TextureView,
    pub normal: &'a wgpu::TextureView,
    /// The pre-pass scatter target: the root of the albedo the shading divided out.
    pub scatter: &'a wgpu::TextureView,
    pub width: u32,
    pub height: u32,
    pub near: f32,
    pub far: f32,
    pub fov_y: f32,
    pub packed_depth: bool,
}

fn fullscreen(
    encoder: &mut wgpu::CommandEncoder,
    target: &wgpu::TextureView,
    pipeline: &wgpu::RenderPipeline,
    group: &wgpu::BindGroup,
) {
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("ackee subsurface pass"),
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

    #[test]
    fn red_gets_further_than_blue_in_skin() {
        let skin = DiffusionProfile::default();
        // Light reaching a millimeter away: red survives it far better than blue does.
        let at = |mm: f32| skin.falloff(mm);
        let near = at(0.2);
        let far = at(3.0);
        assert!(far[0] / near[0] > far[2] / near[2], "{near:?} -> {far:?}");
        // And the profile falls off, rather than growing.
        for i in 0..3 {
            assert!(far[i] < near[i], "channel {i}: {} -> {}", near[i], far[i]);
        }
    }

    /// The built-in profiles are ordered the way the tissues are: skin reaches furthest, a
    /// tooth's enamel a couple of millimetres, and the sclera barely at all.
    #[test]
    fn the_built_in_profiles_scatter_in_the_order_their_tissues_do() {
        let skin = DiffusionProfile::skin();
        let teeth = DiffusionProfile::teeth();
        let sclera = DiffusionProfile::sclera();
        assert!(skin.radius_mm() > teeth.radius_mm());
        assert!(teeth.radius_mm() > sclera.radius_mm());
        // And in every one of them red gets further than blue, which is what makes a lit edge
        // red rather than grey.
        for profile in [skin, teeth, sclera] {
            assert!(
                profile.scattering_distance[0] > profile.scattering_distance[2],
                "{profile:?}"
            );
        }
    }

    #[test]
    fn the_radius_follows_the_furthest_channel() {
        let skin = DiffusionProfile::default();
        assert!(
            (skin.radius_mm() - 9.6).abs() < 1e-4,
            "{}",
            skin.radius_mm()
        );
        // Wax scatters much further than skin, which is why a candle glows and a cheek does
        // not.
        assert!(DiffusionProfile::wax().radius_mm() > skin.radius_mm() * 2.0);
        // And a leaf barely scatters sideways at all.
        assert!(DiffusionProfile::leaf().radius_mm() < skin.radius_mm() / 2.0);
    }

    #[test]
    fn the_profile_is_normalized_enough_to_not_change_the_brightness() {
        // The weights a blur would use, summed over its taps, should come out near one once
        // normalized -- which is what the shader does, so this only checks that the profile is
        // positive and monotonic enough to normalize at all.
        let skin = DiffusionProfile::default();
        let radius = skin.radius_mm();
        let taps = 17;
        let mut total = [0.0f32; 3];
        for i in 0..taps {
            let t = (i as f32 / (taps - 1) as f32) * 2.0 - 1.0;
            let weight = skin.falloff(t * radius);
            for c in 0..3 {
                total[c] += weight[c];
            }
        }
        for (c, sum) in total.iter().enumerate() {
            assert!(*sum > 0.0, "channel {c} has no weight at all");
            assert!(sum.is_finite(), "channel {c} is not finite");
        }
    }
}

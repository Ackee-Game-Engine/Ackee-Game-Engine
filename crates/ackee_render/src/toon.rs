//! Toon (cel) shading and ink outlines.
//!
//! **Toon shading** is a change to the lit shading every opaque, masked and transparent path
//! shares (`shade_lit` in `common/forward_shading.wgsl`, and the terrain's own): each light's
//! n.l is cut into [`ToonSettings::bands`] soft-edged steps and its shadow into one more, the
//! side a light does not reach keeps a tinted fraction of it instead of going black, the
//! ambient light is left as it is, a rim lights the silhouette and the specular lobe becomes
//! one hard highlight. It is scene-wide -- three vectors in the frame uniform -- so it costs no
//! pipeline, and a scene without it has zeros there and takes exactly the branch it always
//! took. A material opts out with [`crate::MaterialDesc::toon`].
//!
//! **Outlines** are a pass of their own (`outline.wgsl`), drawn over the lit opaque scene and
//! its sky, under everything that blends (transparent surfaces, particles, rain, hair) and
//! before the temporal filter: from the depth and normal pre-pass,
//! a silhouette where the second difference of the inverse depth jumps (which is zero on any
//! plane, however grazing the view) and a crease where the normal turns. The ink is blended
//! over the scene through the same fog and haze the surface under it was, and its colour is
//! given as the screen should show it: the exposure, the white balance and the tonemapper are
//! undone for it here, on the CPU, once a frame. The pass is not in the frame graph at all
//! without [`OutlineSettings`], and its pipeline is not built until the first frame that asks.
//!
//! See `docs/adr/0053-toon-shading-and-outlines.md`.

use std::borrow::Cow;

use ackee_core::math::Mat4;
use bytemuck::{Pod, Zeroable};

/// Toon shading, scene-wide ([`crate::Renderer::set_toon`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ToonSettings {
    /// How many steps the light is cut into, from the unlit side to full light: 2 or more.
    pub bands: u32,
    /// How wide the edge between two bands is, as a fraction of the light. A shadow's edge
    /// is the middle of its penumbra four times this wide, so 0 is hard shadows too.
    pub softness: f32,
    /// The colour a light leaves on the side it does not reach, as a multiplier of it.
    pub shadow_tint: [f32; 3],
    /// How much of the light the darkest band keeps, before the ambient light.
    pub shadow_floor: f32,
    /// How bright the rim is, as a fraction of the main light.
    pub rim: f32,
    pub rim_color: [f32; 3],
    /// How bright the highlight is; it scales with the square of the surface's smoothness.
    pub specular: f32,
    /// How large the highlight is, roughly its angular radius in radians.
    pub specular_size: f32,
}

impl Default for ToonSettings {
    fn default() -> Self {
        Self {
            bands: 3,
            softness: 0.05,
            shadow_tint: [0.55, 0.6, 0.8],
            shadow_floor: 0.3,
            rim: 0.25,
            rim_color: [1.0, 0.85, 0.7],
            specular: 0.5,
            specular_size: 0.12,
        }
    }
}

impl ToonSettings {
    /// The three vectors of the frame uniform (`toon`, `toon_shadow`, `toon_rim` in
    /// `common/lighting.wgsl`). All zero without toon shading, which the shader reads as off.
    pub(crate) fn frame_params(settings: Option<&Self>) -> [[f32; 4]; 3] {
        let Some(toon) = settings else {
            return [[0.0; 4]; 3];
        };
        let [tr, tg, tb] = toon.shadow_tint.map(|c| c.max(0.0));
        let [rr, rg, rb] = toon.rim_color.map(|c| c.max(0.0));
        [
            [
                toon.bands.clamp(2, 16) as f32,
                toon.softness.clamp(0.0, 1.0),
                toon.shadow_floor.clamp(0.0, 1.0),
                toon.rim.max(0.0),
            ],
            [tr, tg, tb, toon.specular.max(0.0)],
            [rr, rg, rb, toon.specular_size.clamp(0.0, 1.5)],
        ]
    }
}

/// Ink outlines ([`crate::Renderer::set_outline`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OutlineSettings {
    /// How thick a line is, in pixels of a 1080-line frame. Other heights scale it.
    pub thickness: f32,
    /// The ink as the screen shows it, sRGB-encoded.
    pub color: [f32; 3],
    /// The second difference of the inverse depth, relative to it, past which a pixel is on a
    /// silhouette. Zero on a plane seen at any angle.
    pub depth_threshold: f32,
    /// One minus the cosine of the angle between two neighbours' normals past which a pixel is
    /// on a crease.
    pub normal_threshold: f32,
    /// Where the lines start to fade out and where they are gone, in metres along the view.
    pub fade_start: f32,
    pub fade_end: f32,
}

impl Default for OutlineSettings {
    fn default() -> Self {
        Self {
            thickness: 1.6,
            color: [0.09, 0.07, 0.08],
            depth_threshold: 0.1,
            normal_threshold: 0.3,
            fade_start: 35.0,
            fade_end: 60.0,
        }
    }
}

/// The frame height a line's thickness is quoted at.
pub const OUTLINE_REFERENCE_HEIGHT: f32 = 1080.0;

/// sRGB-encoded to linear.
fn srgb_to_linear(c: f32) -> f32 {
    let c = c.clamp(0.0, 1.0);
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// The scene light (after the exposure, before the white balance) that comes out of the
/// composite as `display` (linear display values): the tonemapper and the white balance
/// undone. The grade after the curve is not undone -- a grade is a look, and the ink takes
/// the look the way every other colour in the frame does.
///
/// The curves are monotonic but mix channels (AgX through its matrices, Neutral through the
/// darkest channel it subtracts from all three), so this starts from a per-channel bisection on
/// grey and then takes Newton steps on the colour, with the curve's Jacobian measured by finite
/// differences, keeping whichever guess came closest.
pub fn ink_before_tonemap(
    display: [f32; 3],
    tonemapping: bool,
    grading: &crate::grading::ColorGrading,
) -> [f32; 3] {
    let target = display.map(|c| c.clamp(0.0, 0.98));
    let balance = crate::grading::white_balance(grading.temperature, grading.tint);
    let scene = if tonemapping {
        invert_curve(grading.tonemapper, target)
    } else {
        target
    };
    std::array::from_fn(|i| scene[i] / balance[i].max(1e-4))
}

fn invert_curve(curve: crate::grading::Tonemapper, target: [f32; 3]) -> [f32; 3] {
    use crate::grading::apply;
    let error = |x: [f32; 3]| {
        let y = apply(curve, x);
        (0..3)
            .map(|i| (y[i] - target[i]).abs())
            .fold(0.0f32, f32::max)
    };
    let mut x = target.map(|t| {
        let (mut low, mut high) = (0.0f32, 64.0f32);
        for _ in 0..40 {
            let mid = 0.5 * (low + high);
            if curve.apply_grey(mid) < t {
                low = mid;
            } else {
                high = mid;
            }
        }
        0.5 * (low + high)
    });
    let mut best = (error(x), x);
    for _ in 0..24 {
        let y = apply(curve, x);
        // The Jacobian, a column per channel nudged.
        let mut j = [[0.0f32; 3]; 3];
        for c in 0..3 {
            let h = (x[c] * 1e-2).max(1e-5);
            let mut nudged = x;
            nudged[c] += h;
            let yn = apply(curve, nudged);
            for r in 0..3 {
                j[r][c] = (yn[r] - y[r]) / h;
            }
        }
        let residual: [f32; 3] = std::array::from_fn(|i| target[i] - y[i]);
        let Some(step) = solve3(j, residual) else {
            break;
        };
        // Half steps, and never below zero: the curves are flat past black.
        x = std::array::from_fn(|i| (x[i] + 0.5 * step[i]).clamp(0.0, 64.0));
        let e = error(x);
        if e < best.0 {
            best = (e, x);
        }
    }
    best.1
}

/// `m x = b` for a 3 x 3 `m`, by Cramer's rule; `None` where `m` is singular.
fn solve3(m: [[f32; 3]; 3], b: [f32; 3]) -> Option<[f32; 3]> {
    let det = |m: [[f32; 3]; 3]| {
        m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
            - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
            + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0])
    };
    let d = det(m);
    if d.abs() < 1e-12 {
        return None;
    }
    Some(std::array::from_fn(|c| {
        let mut replaced = m;
        for r in 0..3 {
            replaced[r][c] = b[r];
        }
        det(replaced) / d
    }))
}

/// The ink colour of `settings` in the scene light the outline pass writes, before the
/// exposure the shader divides it by.
pub(crate) fn ink(
    settings: &OutlineSettings,
    tonemapping: bool,
    grading: &crate::grading::ColorGrading,
) -> [f32; 3] {
    ink_before_tonemap(settings.color.map(srgb_to_linear), tonemapping, grading)
}

/// The outline pass's uniform. Must match `OutlineParams` in `outline.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct OutlineUniform {
    /// Clip space back to view space, for the inverse depth.
    pub inverse_projection: [[f32; 4]; 4],
    /// Clip space back to the world, for the fog in front of the ink.
    pub inverse_view_projection: [[f32; 4]; 4],
    /// rgb: the ink before the exposure, w: 1 when the exposure is metered
    pub ink: [f32; 4],
    /// x: how far the taps reach, in pixels, y: the depth threshold, z: the normal threshold,
    /// w: the exposure multiplier where it is not metered
    pub settings: [f32; 4],
    /// x: where the lines start to fade, y: where they are gone, z and w: the frame's size
    pub fade: [f32; 4],
}

impl OutlineUniform {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        settings: &OutlineSettings,
        projection: Mat4,
        view_proj: Mat4,
        ink: [f32; 3],
        metered: bool,
        exposure: f32,
        size: (u32, u32),
    ) -> Self {
        // Half the thickness either side of the edge, since both sides of it are marked.
        let reach =
            (settings.thickness.max(0.0) * size.1 as f32 / OUTLINE_REFERENCE_HEIGHT * 0.5).max(0.5);
        let fade_start = settings.fade_start.max(0.0);
        Self {
            inverse_projection: projection.inverse().to_cols_array_2d(),
            inverse_view_projection: view_proj.inverse().to_cols_array_2d(),
            ink: [ink[0], ink[1], ink[2], f32::from(u8::from(metered))],
            settings: [
                reach,
                settings.depth_threshold.max(1e-4),
                settings.normal_threshold.max(1e-4),
                exposure.max(1e-6),
            ],
            fade: [
                fade_start,
                settings.fade_end.max(fade_start + 1e-3),
                size.0 as f32,
                size.1 as f32,
            ],
        }
    }
}

/// The outline pass's pipeline, its uniform and the bind group over this frame's pre-pass.
pub(crate) struct OutlineGpu {
    layout: wgpu::BindGroupLayout,
    pipeline: wgpu::RenderPipeline,
    uniform: wgpu::Buffer,
    /// The bind group, and the pre-pass generation it was made over.
    group: Option<(u64, wgpu::BindGroup)>,
}

impl OutlineGpu {
    pub(crate) fn new(
        device: &wgpu::Device,
        frame_layout: &wgpu::BindGroupLayout,
        source: &str,
        cache: Option<&wgpu::PipelineCache>,
    ) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("ackee outline shader"),
            source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(source)),
        });
        let texture = |binding| wgpu::BindGroupLayoutEntry {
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
            label: Some("ackee outline layout"),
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
                texture(2),
                texture(3),
                texture(4),
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ackee outline pipeline layout"),
            bind_group_layouts: &[Some(frame_layout), Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("ackee outline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_outline"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_outline"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: crate::post::HDR_FORMAT,
                    // Over the scene by the ink's coverage; the scene's own alpha is kept.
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
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ackee outline uniform"),
            size: size_of::<OutlineUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self {
            layout,
            pipeline,
            uniform,
            group: None,
        }
    }

    /// Writes this frame's uniform and makes the bind group over the pre-pass `generation`
    /// drew into, if the last one was over another.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        uniform: &OutlineUniform,
        generation: u64,
        depth: &wgpu::TextureView,
        normals: &wgpu::TextureView,
        exposure: &wgpu::TextureView,
        coverage: &wgpu::TextureView,
    ) {
        queue.write_buffer(&self.uniform, 0, bytemuck::bytes_of(uniform));
        if self
            .group
            .as_ref()
            .is_some_and(|(made, _)| *made == generation)
        {
            return;
        }
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ackee outline"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(depth),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(normals),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(exposure),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(coverage),
                },
            ],
        });
        self.group = Some((generation, group));
    }

    /// Draws the ink over `hdr`.
    pub(crate) fn record(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        hdr: &wgpu::TextureView,
        frame_group: &wgpu::BindGroup,
    ) {
        let Some((_, group)) = &self.group else {
            return;
        };
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("ackee outline"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: hdr,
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
        pass.set_bind_group(0, frame_group, &[]);
        pass.set_bind_group(1, group, &[]);
        pass.draw(0..3, 0..1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The ink comes out of the composite as the colour asked for, whatever the curve.
    #[test]
    fn the_ink_survives_the_tonemapper() {
        let target = [0.02, 0.012, 0.015];
        for curve in crate::grading::Tonemapper::ALL {
            let grading = crate::grading::ColorGrading {
                tonemapper: curve,
                ..Default::default()
            };
            let scene = ink_before_tonemap(target, true, &grading);
            let back = crate::grading::apply(curve, scene);
            for i in 0..3 {
                assert!(
                    (back[i] - target[i]).abs() < 2e-3,
                    "{curve:?}: {back:?} is not {target:?}"
                );
            }
        }
        let flat = ink_before_tonemap(target, false, &Default::default());
        assert_eq!(flat, target, "no tonemapping, nothing to undo");
    }

    #[test]
    fn toon_off_is_all_zero() {
        assert_eq!(ToonSettings::frame_params(None), [[0.0; 4]; 3]);
        let on = ToonSettings::frame_params(Some(&ToonSettings::default()));
        assert_eq!(on[0][0], 3.0, "the band count is what switches it on");
    }
}

//! A game's own post effects (Phase 63c): full-screen WGSL at the stages Phase 23's D1 names.
//!
//! An effect is a WGSL function, `fn effect(input: PostInput) -> vec4<f32>`, written against
//! a fixed interface ([`POST_EFFECT_INTERFACE`]) that the engine puts in front of it, and run
//! once per pixel at one of three stages ([`PostStage`]):
//!
//! - **before tonemapping**, on the HDR picture after the temporal filter and the upscaler and
//!   before the bloom, the exposure and the tonemap: light, in the scene's units;
//! - **after tonemapping**, on the display picture the composite (and FXAA or FSR 1, where
//!   they run) leaves, before the debug lines and the UI;
//! - **before the UI**, on the same picture once the debug lines are on it.
//!
//! Effects at one stage run in ascending `order`, each reading what the one before it wrote.
//! Each has up to [`MAX_POST_PARAMETERS`] four-component parameters (`params.values[i]`),
//! settable while the game runs ([`Renderer::set_post_effect_parameter`]). The inputs are the
//! picture at the stage, the depth (the scene's own, `0` near and `1` at the far plane), the
//! motion vectors where the frame drew them (zero otherwise) and the frame's exposure.
//!
//! An effect is checked when it is added: the interface, the effect and the entry points the
//! engine adds after it are parsed and validated together, and an effect that does not
//! compile is refused with naga's message rather than failing the frame. Its pipeline is built
//! the first frame it runs. A frame with no effect enabled at a stage adds no pass there, so
//! a game without effects draws the frame it always drew.
//!
//! This is not per-material shading: materials stay the templates they are (ADR 0006, as the
//! Bevy review left them).
//!
//! [`Renderer::set_post_effect_parameter`]: crate::Renderer::set_post_effect_parameter

use std::collections::HashMap;
use std::sync::Arc;

pub use ackee_scene::render_extras::{MAX_POST_PARAMETERS, PostStage};
use bytemuck::{Pod, Zeroable};

/// What every effect is written against. The engine puts this in front of the effect's own
/// source; the effect defines `fn effect(input: PostInput) -> vec4<f32>`.
pub const POST_EFFECT_INTERFACE: &str = r#"// The post effect interface (ackee_render::post_effects).
struct PostInput {
    // Where the pixel is, from 0 to 1 across the picture, and in pixels.
    uv: vec2<f32>,
    pixel: vec2<i32>,
    // The picture's size in pixels.
    size: vec2<f32>,
    // The picture at this pixel: light before tonemapping, display colour after.
    color: vec4<f32>,
    // The scene's depth here: 0 at the near plane, 1 at the far plane and the sky.
    depth: f32,
    // How far this pixel moved since last frame, in normalized device coordinates; zero
    // where the frame drew no motion vectors.
    motion: vec2<f32>,
    // The frame's exposure multiplier.
    exposure: f32,
};

struct PostParams {
    values: array<vec4<f32>, 16>,
};

struct PostFrame {
    // xy: the scene's (render) size, which the depth and the motion are at
    size: vec4<f32>,
    // x: the manual exposure; y: 1 when the exposure is metered; z: the frame's seconds
    exposure: vec4<f32>,
};

@group(0) @binding(0) var post_color: texture_2d<f32>;
// The depth is bound as a plain float texture, not a depth one: GL cannot load texels from a
// depth texture (it only compares against one), and a float binding reads the same value on
// every backend.
@group(0) @binding(1) var post_depth: texture_2d<f32>;
@group(0) @binding(2) var post_motion: texture_2d<f32>;
@group(0) @binding(3) var post_metered: texture_2d<f32>;
@group(0) @binding(4) var post_sampler: sampler;
@group(0) @binding(5) var<uniform> params: PostParams;
@group(0) @binding(6) var<uniform> post_frame: PostFrame;

// The picture at a pixel, clamped to its edges.
fn post_load(pixel: vec2<i32>) -> vec4<f32> {
    let last = vec2<i32>(textureDimensions(post_color)) - 1;
    return textureLoad(post_color, clamp(pixel, vec2<i32>(0), last), 0);
}

// The picture filtered at `uv`, for effects that blur or distort.
fn post_sample(uv: vec2<f32>) -> vec4<f32> {
    return textureSampleLevel(post_color, post_sampler, uv, 0.0);
}

// The scene's depth at `uv`.
fn post_depth_at(uv: vec2<f32>) -> f32 {
    let size = vec2<i32>(textureDimensions(post_depth));
    let texel = clamp(vec2<i32>(uv * vec2<f32>(size)), vec2<i32>(0), size - 1);
    return textureLoad(post_depth, texel, 0).r;
}

// The motion at `uv`.
fn post_motion_at(uv: vec2<f32>) -> vec2<f32> {
    let size = vec2<i32>(textureDimensions(post_motion));
    let texel = clamp(vec2<i32>(uv * vec2<f32>(size)), vec2<i32>(0), size - 1);
    return textureLoad(post_motion, texel, 0).xy;
}

fn post_exposure() -> f32 {
    if post_frame.exposure.y > 0.5 {
        return exp2(textureLoad(post_metered, vec2<i32>(0, 0), 0).r);
    }
    return post_frame.exposure.x;
}

// The frame's clock, in seconds.
fn post_seconds() -> f32 {
    return post_frame.exposure.z;
}
"#;

/// What the engine adds after an effect: the full-screen triangle and the fragment that calls
/// it.
const POST_EFFECT_ENTRY: &str = r#"
// The engine's entry points (ackee_render::post_effects).
@vertex
fn ackee_post_vs(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    return vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
}

@fragment
fn ackee_post_fs(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    var input: PostInput;
    input.pixel = vec2<i32>(position.xy);
    input.size = vec2<f32>(textureDimensions(post_color));
    input.uv = position.xy / input.size;
    input.color = post_load(input.pixel);
    input.depth = post_depth_at(input.uv);
    input.motion = post_motion_at(input.uv);
    input.exposure = post_exposure();
    return effect(input);
}
"#;

/// The whole shader for an effect's source.
pub fn post_effect_shader(source: &str) -> String {
    format!("{POST_EFFECT_INTERFACE}\n{source}\n{POST_EFFECT_ENTRY}")
}

/// Checks an effect's source against the interface: `Err` with naga's message where it does
/// not parse or validate. On the web, where wgpu has no naga of its own, the browser's WebGPU
/// validates the shader when the pipeline is made, and this passes it.
#[cfg(target_arch = "wasm32")]
pub fn validate_post_effect(_source: &str) -> Result<(), String> {
    Ok(())
}

/// Checks an effect's source against the interface: `Err` with naga's message where it does
/// not parse or validate.
#[cfg(not(target_arch = "wasm32"))]
pub fn validate_post_effect(source: &str) -> Result<(), String> {
    use wgpu::naga;
    let shader = post_effect_shader(source);
    let module = naga::front::wgsl::parse_str(&shader)
        .map_err(|error| error.emit_to_string_with_path(&shader, "post effect"))?;
    naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::empty(),
    )
    .validate(&module)
    .map_err(|error| error.emit_to_string_with_path(&shader, "post effect"))?;
    Ok(())
}

/// An effect as the renderer runs it.
#[derive(Debug, Clone, PartialEq)]
pub struct PostEffect {
    pub stage: PostStage,
    /// Effects at one stage run in ascending order (then by name).
    pub order: i32,
    /// The effect's own WGSL, without the interface.
    pub source: Arc<str>,
    /// `params.values`, at most [`MAX_POST_PARAMETERS`].
    pub parameters: Vec<[f32; 4]>,
    pub enabled: bool,
}

/// Every effect, by name: part of the frame's settings, so a render thread's frame carries the
/// effects and parameters the main thread set for it.
#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct PostEffects {
    pub effects: Arc<std::collections::BTreeMap<String, PostEffect>>,
}

impl PostEffects {
    /// The enabled effects at `stage`, in the order they run.
    pub fn at(&self, stage: PostStage) -> Vec<(&str, &PostEffect)> {
        let mut effects: Vec<(&str, &PostEffect)> = self
            .effects
            .iter()
            .filter(|(_, e)| e.enabled && e.stage == stage)
            .map(|(name, e)| (name.as_str(), e))
            .collect();
        effects.sort_by(|a, b| a.1.order.cmp(&b.1.order).then(a.0.cmp(b.0)));
        effects
    }

    pub fn any(&self) -> bool {
        self.effects.values().any(|e| e.enabled)
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct PostFrameUniform {
    size: [f32; 4],
    exposure: [f32; 4],
}

/// One effect's GPU state: its pipeline (for the format it was built for) and parameters.
struct EffectGpu {
    source: Arc<str>,
    format: wgpu::TextureFormat,
    pipeline: wgpu::RenderPipeline,
    params: wgpu::Buffer,
}

/// What a frame's effects read besides the picture.
pub(crate) struct PostEffectInputs<'a> {
    pub depth: &'a wgpu::TextureView,
    /// The motion vectors, where the frame drew them.
    pub motion: Option<&'a wgpu::TextureView>,
    pub metered: &'a wgpu::TextureView,
}

/// The renderer's post effect pipelines, scratch pictures and uniforms.
pub(crate) struct PostEffectsGpu {
    layout: wgpu::BindGroupLayout,
    pipeline_layout: wgpu::PipelineLayout,
    sampler: wgpu::Sampler,
    frame: wgpu::Buffer,
    /// A 1 x 1 picture of no motion.
    still: wgpu::TextureView,
    effects: HashMap<String, EffectGpu>,
    /// The HDR scratch picture the stage before tonemapping draws into.
    hdr: Option<(wgpu::Texture, wgpu::TextureView)>,
    /// The display stages' two scratch pictures.
    display: Option<[(wgpu::Texture, wgpu::TextureView); 2]>,
}

impl std::fmt::Debug for PostEffectsGpu {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PostEffectsGpu")
            .field("effects", &self.effects.len())
            .finish_non_exhaustive()
    }
}

fn scratch(
    device: &wgpu::Device,
    label: &str,
    size: wgpu::Extent3d,
    format: wgpu::TextureFormat,
) -> (wgpu::Texture, wgpu::TextureView) {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = texture.create_view(&Default::default());
    (texture, view)
}

impl PostEffectsGpu {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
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
        let uniform = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let unfiltered = wgpu::TextureSampleType::Float { filterable: false };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ackee post effect layout"),
            entries: &[
                texture(0, wgpu::TextureSampleType::Float { filterable: true }),
                texture(1, unfiltered),
                texture(2, unfiltered),
                texture(3, unfiltered),
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                uniform(5),
                uniform(6),
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ackee post effect pipeline layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("ackee post effect sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let frame = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ackee post effect frame"),
            size: size_of::<PostFrameUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let still = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("ackee post effect still motion"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba16Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        queue.write_texture(
            still.as_image_copy(),
            &[0u8; 8],
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(8),
                rows_per_image: Some(1),
            },
            wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
        Self {
            layout,
            pipeline_layout,
            sampler,
            frame,
            still: still.create_view(&Default::default()),
            effects: HashMap::new(),
            hdr: None,
            display: None,
        }
    }

    /// Brings the GPU state up to the frame's effects: pipelines for new or changed effects at
    /// the format their stage draws in, parameters written, and the frame's uniform.
    #[allow(clippy::too_many_arguments)]
    pub fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        effects: &PostEffects,
        display_format: wgpu::TextureFormat,
        render: (u32, u32),
        exposure: (bool, f32),
        seconds: f32,
    ) {
        self.effects
            .retain(|name, _| effects.effects.get(name).is_some_and(|e| e.enabled));
        if !effects.any() {
            self.hdr = None;
            self.display = None;
            return;
        }
        for (name, effect) in effects.effects.iter().filter(|(_, e)| e.enabled) {
            let format = match effect.stage {
                PostStage::BeforeTonemap => crate::post::HDR_FORMAT,
                PostStage::AfterTonemap | PostStage::BeforeUi => display_format,
            };
            let stale = self
                .effects
                .get(name)
                .is_none_or(|gpu| gpu.source != effect.source || gpu.format != format);
            if stale {
                let gpu = self.build(device, name, effect, format);
                self.effects.insert(name.clone(), gpu);
            }
            if let Some(gpu) = self.effects.get(name) {
                let mut values = [[0.0f32; 4]; MAX_POST_PARAMETERS];
                for (slot, value) in values.iter_mut().zip(&effect.parameters) {
                    *slot = *value;
                }
                queue.write_buffer(&gpu.params, 0, bytemuck::cast_slice(&values));
            }
        }
        queue.write_buffer(
            &self.frame,
            0,
            bytemuck::bytes_of(&PostFrameUniform {
                size: [render.0 as f32, render.1 as f32, 0.0, 0.0],
                exposure: [
                    exposure.1,
                    f32::from(u8::from(exposure.0)),
                    seconds.rem_euclid(3600.0),
                    0.0,
                ],
            }),
        );
    }

    fn build(
        &self,
        device: &wgpu::Device,
        name: &str,
        effect: &PostEffect,
        format: wgpu::TextureFormat,
    ) -> EffectGpu {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some(name),
            source: wgpu::ShaderSource::Wgsl(post_effect_shader(&effect.source).into()),
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(name),
            layout: Some(&self.pipeline_layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("ackee_post_vs"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("ackee_post_fs"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let params = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ackee post effect parameters"),
            size: (MAX_POST_PARAMETERS * 16) as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        EffectGpu {
            source: effect.source.clone(),
            format,
            pipeline,
            params,
        }
    }

    /// The scratch picture the HDR stage draws into, the size and format of `source`.
    pub fn ensure_hdr(&mut self, device: &wgpu::Device, source: &wgpu::Texture) {
        if self
            .hdr
            .as_ref()
            .is_none_or(|(t, _)| t.size() != source.size() || t.format() != source.format())
        {
            self.hdr = Some(scratch(
                device,
                "ackee post effect hdr",
                source.size(),
                source.format(),
            ));
        }
    }

    /// The display stages' two scratch pictures, `size` in `format`.
    pub fn ensure_display(
        &mut self,
        device: &wgpu::Device,
        (width, height): (u32, u32),
        format: wgpu::TextureFormat,
    ) {
        let size = wgpu::Extent3d {
            width: width.max(1),
            height: height.max(1),
            depth_or_array_layers: 1,
        };
        if self
            .display
            .as_ref()
            .is_none_or(|[(t, _), _]| t.size() != size || t.format() != format)
        {
            self.display = Some([
                scratch(device, "ackee post effect display a", size, format),
                scratch(device, "ackee post effect display b", size, format),
            ]);
        }
    }

    pub fn display_views(&self) -> Option<[&wgpu::TextureView; 2]> {
        self.display.as_ref().map(|[a, b]| [&a.1, &b.1])
    }

    /// Runs `name` over `source` into `target`.
    pub fn run(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        name: &str,
        source: &wgpu::TextureView,
        target: &wgpu::TextureView,
        inputs: &PostEffectInputs<'_>,
    ) {
        let Some(effect) = self.effects.get(name) else {
            return;
        };
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ackee post effect group"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(source),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(inputs.depth),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(
                        inputs.motion.unwrap_or(&self.still),
                    ),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(inputs.metered),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: effect.params.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: self.frame.as_entire_binding(),
                },
            ],
        });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("ackee post effect"),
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
        pass.set_pipeline(&effect.pipeline);
        pass.set_bind_group(0, &group, &[]);
        pass.draw(0..3, 0..1);
    }

    /// Runs `name` over the HDR picture in `source` (a texture the post chain reads) and puts
    /// the result back in it: drawn into the scratch picture, then copied.
    pub fn run_hdr(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        name: &str,
        source: &wgpu::TextureView,
        inputs: &PostEffectInputs<'_>,
    ) {
        let Some((scratch, scratch_view)) = &self.hdr else {
            return;
        };
        self.run(device, encoder, name, source, scratch_view, inputs);
        let texture = source.texture();
        encoder.copy_texture_to_texture(
            scratch.as_image_copy(),
            texture.as_image_copy(),
            texture.size(),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const IDENTITY: &str = "fn effect(input: PostInput) -> vec4<f32> { return input.color; }";

    #[test]
    fn effects_are_checked_against_the_interface() {
        validate_post_effect(IDENTITY).unwrap();
        validate_post_effect(
            "fn effect(input: PostInput) -> vec4<f32> {
                let tint = params.values[0];
                let blur = post_sample(input.uv + vec2<f32>(0.01, 0.0));
                return mix(input.color, blur * tint, input.depth) * post_exposure() + vec4<f32>(input.motion, post_seconds(), 0.0);
            }",
        )
        .unwrap();
        let error = validate_post_effect(
            "fn effect(input: PostInput) -> vec4<f32> { return input.colour; }",
        )
        .unwrap_err();
        assert!(error.contains("colour"), "{error}");
        assert!(validate_post_effect("fn not_an_effect() {}").is_err());
    }

    #[test]
    fn effects_run_in_order_at_their_stage() {
        let effect = |stage, order, enabled| PostEffect {
            stage,
            order,
            source: IDENTITY.into(),
            parameters: Vec::new(),
            enabled,
        };
        let effects = PostEffects {
            effects: Arc::new(
                [
                    ("b".to_owned(), effect(PostStage::AfterTonemap, 1, true)),
                    ("a".to_owned(), effect(PostStage::AfterTonemap, 1, true)),
                    ("c".to_owned(), effect(PostStage::AfterTonemap, 0, true)),
                    ("d".to_owned(), effect(PostStage::AfterTonemap, -1, false)),
                    ("e".to_owned(), effect(PostStage::BeforeUi, 0, true)),
                ]
                .into_iter()
                .collect(),
            ),
        };
        let names: Vec<&str> = effects
            .at(PostStage::AfterTonemap)
            .iter()
            .map(|(name, _)| *name)
            .collect();
        assert_eq!(names, ["c", "a", "b"]);
        assert!(effects.at(PostStage::BeforeTonemap).is_empty());
        assert!(effects.any());
    }
}

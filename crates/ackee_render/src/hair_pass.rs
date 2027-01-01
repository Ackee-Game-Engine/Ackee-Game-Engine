//! The hair passes: expansion, simulation, self-shadow, the strand and card draws, and the
//! resolve that puts them over the frame.
//!
//! Hair is drawn beside the forward pass rather than inside it, and that is the whole shape of
//! this module. A fibre is not a surface: it covers a fraction of a pixel, it has no normal, it
//! is lit by three lobes that a metallic-roughness shader has no term for, and there are a
//! hundred thousand of them with no order worth sorting. Putting any of that into the forward
//! shader would cost a variant on every pass every other draw appears in and would change the
//! frame a scene without hair renders -- which is the one thing this may not do. So hair has its
//! own pipelines, its own uniform, its own targets, and a frame with no hair in it adds no
//! passes at all.
//!
//! In frame order:
//!
//! - **hair simulation** (compute, Full): extended position-based dynamics over the guides.
//! - **hair expansion** (compute, Full): guides and stored child offsets become the points every
//!   later pass draws ribbons over, with last frame's position beside each one.
//! - **hair opacity** (Full): the front-most hair from the main light, then four layers of
//!   coverage accumulated behind it -- deep opacity maps (Yuksel and Keyser, Eurographics 2008).
//! - **hair depth and motion**: the opaque core of the groom into the pre-pass's targets, so the
//!   temporal filter, the depth of field and the ambient occlusion all see hair.
//! - **hair cards**: the far level of detail, and the whole of hair on the Downlevel tier, as a
//!   dithered cutout the temporal filter resolves.
//! - **hair strands** (Full): ribbons into an accumulation and a revealage target, weighted and
//!   blended (McGuire and Bavoil, JCGT 2013).
//! - **hair resolve**: those two over the lit frame, before the temporal filter and the lens.

use std::collections::HashMap;

use crate::shared_pool::PoolSnapshot;
use ackee_core::math::camera::rh::proj::directx::orthographic;
use ackee_core::math::camera::rh::view::look_to_mat4;
use ackee_core::math::{Mat4, Vec3};
use ackee_ecs::Entity;
use bytemuck::{Pod, Zeroable};

use crate::hair::{
    GpuGroom, HAIR_POINTS, HAIR_SEGMENTS, HairRenderer, HairSettings, HairStats, MAX_HAIR_CAPSULES,
};
use crate::post::HDR_FORMAT;

/// The accumulation target's format: colour times alpha times a weight, which overflows eight
/// bits on the first fibre.
const ACCUMULATION_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
/// How much of the frame behind the hair survives. One channel, but a float one: a thousand
/// fibres each taking a hundredth is a product eight bits cannot hold.
const REVEALAGE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R16Float;
/// The front-most hair from the light, in that light's own normalized depth.
const OPACITY_FRONT_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R16Float;
/// Four layers of accumulated coverage behind it.
const OPACITY_LAYERS_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
/// The coverage across a card: one channel, and eight bits is plenty for an alpha.
const STRAND_ALPHA_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R8Unorm;
/// The size of the generated strand-alpha texture.
const STRAND_ALPHA_SIZE: u32 = 64;

/// The depth buffer hair shares with the forward pass.
const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;

/// The shaders the hair passes are built from.
pub(crate) struct HairShaders<'a> {
    pub draw: &'a str,
    pub expand: &'a str,
    pub simulate: &'a str,
    pub resolve: &'a str,
}

/// The frame uniform, as `common/hair.wgsl` declares it.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, Pod, Zeroable)]
struct FrameUniform {
    view_proj: [[f32; 4]; 4],
    motion_view_proj: [[f32; 4]; 4],
    previous_view_proj: [[f32; 4]; 4],
    light_view_proj: [[f32; 4]; 4],
    camera: [f32; 4],
    light: [f32; 4],
    light_colour: [f32; 4],
    ambient: [f32; 4],
    viewport: [f32; 4],
    params: [f32; 4],
}

/// One groom being drawn, as the vertex and fragment stages read it.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, Pod, Zeroable)]
struct InstanceUniform {
    root: [[f32; 4]; 4],
    previous_root: [[f32; 4]; 4],
    root_colour: [f32; 4],
    tip_colour: [f32; 4],
    shading: [f32; 4],
    widths: [f32; 4],
    counts: [f32; 4],
    opacity: [f32; 4],
}

/// What the expansion pass is told.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, Pod, Zeroable)]
struct ExpandUniform {
    root: [[f32; 4]; 4],
    previous_root: [[f32; 4]; 4],
    counts: [f32; 4],
    widths: [f32; 4],
}

/// What the simulation is told, capsules and all.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct SimUniform {
    root: [[f32; 4]; 4],
    gravity: [f32; 4],
    wind: [f32; 4],
    step: [f32; 4],
    solve: [f32; 4],
    gust: [f32; 4],
    capsules: [[f32; 4]; MAX_HAIR_CAPSULES * 2],
    /// The wind volume's window (Phase 53d): zero for none.
    wind_volume: [f32; 4],
}

impl Default for SimUniform {
    fn default() -> Self {
        Self {
            root: Mat4::IDENTITY.to_cols_array_2d(),
            gravity: [0.0; 4],
            wind: [0.0; 4],
            step: [0.0; 4],
            solve: [0.0; 4],
            gust: [0.0; 4],
            capsules: [[0.0; 4]; MAX_HAIR_CAPSULES * 2],
            wind_volume: [0.0; 4],
        }
    }
}

/// Bytes one expanded point takes: `HairPoint` in the shaders.
const POINT_BYTES: u64 = 48;
/// Bytes one guide point takes in the live buffers, which are `vec4` for alignment's sake.
const GUIDE_BYTES: u64 = 16;
/// Bytes one card vertex takes.
const CARD_VERTEX_BYTES: u64 = 32;

/// What one entity's hair owns on the GPU: its expanded points, and the guides something is
/// moving.
///
/// Per entity rather than per groom, because two characters wearing the same bob are two
/// simulations: the geometry they share is the rest shape and the child offsets, which stay in
/// the [`GpuGroom`].
struct HairInstance {
    /// The expanded points every draw of this groom reads. The buffer itself is held by the
    /// bind groups below, which is why it is not kept here as well.
    points_group: wgpu::BindGroup,
    /// Where the guides are now, where they were last frame, and where the solver had them.
    live: wgpu::Buffer,
    live_previous: wgpu::Buffer,
    solver_previous: wgpu::Buffer,
    expand_params: wgpu::Buffer,
    expand_group: wgpu::BindGroup,
    sim_params: wgpu::Buffer,
    sim_group: wgpu::BindGroup,
    /// Cards rebuilt from guides the engine handed in, and whether anything has been written
    /// into them yet. Until something has, the groom's own rest cards are drawn.
    cards: Option<wgpu::Buffer>,
    cards_written: bool,
    strand_capacity: u32,
    guide_capacity: u32,
    card_capacity: u32,
    /// Where the root was last frame, which is where the motion vectors come from for a groom
    /// nothing is simulating.
    previous_root: Mat4,
    /// Whether the buffers hold a pose at all yet.
    started: bool,
    /// How long the simulation has run, for the gust.
    time: f32,
    seen: u64,
}

/// One groom in this frame's draw list.
struct HairDraw {
    entity: Entity,
    groom: ackee_core::Handle<GpuGroom>,
    /// This draw's slot in the instance uniform buffer.
    slot: u32,
    strands: u32,
    guides: u32,
    /// Whether the guides come from a buffer rather than from the root transform alone.
    live: bool,
    /// Whether the renderer's own simulation steps it this frame.
    simulate: bool,
    /// How much of the groom draws as strands and how much as cards, between 0 and 1.
    strand_fade: f32,
    card_fade: f32,
    /// This draw's slot for the card half of a crossover, which needs its own fade.
    card_slot: u32,
    card_indices: u32,
}

/// The camera, the light and the settings one hair frame is drawn with.
pub(crate) struct HairFrameInputs {
    /// What the ribbons are rasterized with, jitter and all.
    pub view_proj: Mat4,
    /// The same without the jitter, and last frame's: what a motion vector is measured between.
    pub motion_view_proj: Mat4,
    pub previous_view_proj: Mat4,
    pub camera_position: Vec3,
    /// How much world one pixel covers a metre from the camera: `2 tan(fov/2) / height`.
    pub pixel_scale: f32,
    /// The direction light travels.
    pub light_direction: Vec3,
    pub light_colour: [f32; 3],
    pub ambient: [f32; 3],
    pub width: u32,
    pub height: u32,
    pub frame: u64,
    pub settings: HairSettings,
    /// The step the simulation advances by, in seconds.
    pub delta: f32,
    /// The wind volume's window (Phase 53d): zero for none.
    pub wind_volume: [f32; 4],
}

/// Everything the renderer hands one groom over as.
pub(crate) struct HairEntry<'w> {
    pub entity: Entity,
    pub hair: &'w HairRenderer,
    /// The groom's root in world space: the entity's transform times whatever
    /// [`HairRoot`](crate::HairRoot) resolved to.
    pub root: Mat4,
    /// The capsules it collides with, already in world space.
    pub capsules: Vec<crate::hair::HairCapsule>,
    /// How big the groom is on screen, in pixels, which is what picks the level of detail.
    pub screen_size: f32,
}

pub(crate) struct HairGpu {
    full: bool,
    frame_layout: wgpu::BindGroupLayout,
    instance_layout: wgpu::BindGroupLayout,
    points_layout: Option<wgpu::BindGroupLayout>,
    expand_layout: Option<wgpu::BindGroupLayout>,
    sim_layout: Option<wgpu::BindGroupLayout>,
    /// The wind volume and its window this frame (Phase 53d).
    wind_volume: (wgpu::TextureView, [f32; 4]),
    resolve_layout: wgpu::BindGroupLayout,

    strand_oit: Option<wgpu::RenderPipeline>,
    strand_front: Option<wgpu::RenderPipeline>,
    strand_layers: Option<wgpu::RenderPipeline>,
    strand_motion: Option<wgpu::RenderPipeline>,
    card_colour: wgpu::RenderPipeline,
    card_motion: wgpu::RenderPipeline,
    resolve: wgpu::RenderPipeline,
    expand: Option<wgpu::ComputePipeline>,
    simulate: Option<wgpu::ComputePipeline>,

    frame_buffer: wgpu::Buffer,
    frame_group: wgpu::BindGroup,
    /// The same group with the opacity maps left out, and the same with only the front depth
    /// in it.
    ///
    /// A colour target is an exclusive use of a texture for the length of a pass, so neither
    /// opacity pass may have the map it is writing bound as well. The depth pass needs
    /// neither (it is deciding what the front is) and the layer pass needs the front and not
    /// the layers, so there are three groups over one uniform rather than one.
    plain_group: wgpu::BindGroup,
    opacity_group: wgpu::BindGroup,
    instances: wgpu::Buffer,
    instance_stride: u64,
    instance_capacity: u32,
    instance_group: wgpu::BindGroup,

    sampler: wgpu::Sampler,
    /// The forty-two indices that stitch one strand's sixteen vertices into its fourteen
    /// triangles. Every strand of every groom is drawn with these, one instance each.
    strand_indices: wgpu::Buffer,
    strand_alpha: wgpu::TextureView,
    /// A one-by-one stand-in for the opacity maps a frame did not build.
    empty: wgpu::TextureView,

    accumulation: Option<wgpu::TextureView>,
    revealage: Option<wgpu::TextureView>,
    resolve_group: Option<wgpu::BindGroup>,
    size: (u32, u32),
    opacity_front: Option<wgpu::TextureView>,
    opacity_layers: Option<wgpu::TextureView>,
    opacity_depth: Option<wgpu::TextureView>,
    shadow_size: u32,
    /// Whether the frame group was built with the opacity maps in it.
    opacity_bound: bool,

    live: HashMap<Entity, HairInstance>,
    draws: Vec<HairDraw>,
    stats: HairStats,
    frame: u64,
    /// The light's own view this frame, so the opacity passes and the shading agree.
    light_view_proj: Mat4,
    deep_opacity: bool,
}

impl std::fmt::Debug for HairGpu {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HairGpu")
            .field("full", &self.full)
            .field("live", &self.live.len())
            .field("stats", &self.stats)
            .finish_non_exhaustive()
    }
}

fn storage_entry(binding: u32, read_only: bool) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only },
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}

fn texture_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

fn target(format: wgpu::TextureFormat, blend: Option<wgpu::BlendState>) -> wgpu::ColorTargetState {
    wgpu::ColorTargetState {
        format,
        blend,
        write_mask: wgpu::ColorWrites::ALL,
    }
}

/// Hair is two-sided and never occludes itself with a depth test of its own: a ribbon facing
/// away is the back of a fibre, which is exactly as visible as the front.
fn primitive() -> wgpu::PrimitiveState {
    wgpu::PrimitiveState {
        cull_mode: None,
        ..Default::default()
    }
}

fn depth_state(write: bool) -> wgpu::DepthStencilState {
    wgpu::DepthStencilState {
        format: DEPTH_FORMAT,
        depth_write_enabled: Some(write),
        depth_compare: Some(wgpu::CompareFunction::LessEqual),
        stencil: Default::default(),
        bias: Default::default(),
    }
}

/// The card mesh's vertex layout, which is `HairCardVertex` in both languages.
fn card_layout() -> wgpu::VertexBufferLayout<'static> {
    const ATTRIBUTES: [wgpu::VertexAttribute; 4] = wgpu::vertex_attr_array![
        0 => Float32x3, 1 => Float32, 2 => Float32x3, 3 => Float32,
    ];
    wgpu::VertexBufferLayout {
        array_stride: CARD_VERTEX_BYTES,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &ATTRIBUTES,
    }
}

impl HairGpu {
    /// The wind volume's view and this frame's window (Phase 53d).
    pub(crate) fn set_wind_volume(&mut self, view: &wgpu::TextureView, window: [f32; 4]) {
        self.wind_volume = (view.clone(), window);
    }

    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        caps: &crate::RenderCaps,
        shaders: &HairShaders<'_>,
        cache: Option<&wgpu::PipelineCache>,
        packed_depth: bool,
    ) -> Self {
        let full = caps.tier == crate::Tier::Full && caps.storage_buffers && caps.compute_shaders;
        let frame_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ackee hair frame layout"),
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
                texture_entry(1),
                texture_entry(2),
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                texture_entry(4),
            ],
        });
        let instance_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ackee hair instance layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: true,
                    min_binding_size: wgpu::BufferSize::new(size_of::<InstanceUniform>() as u64),
                },
                count: None,
            }],
        });
        let points_layout = full.then(|| {
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("ackee hair points layout"),
                entries: &[wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                }],
            })
        });
        let uniform = |binding: u32| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let expand_layout = full.then(|| {
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("ackee hair expansion layout"),
                entries: &[
                    uniform(0),
                    storage_entry(1, true),
                    storage_entry(2, true),
                    storage_entry(3, true),
                    storage_entry(4, true),
                    storage_entry(5, true),
                    storage_entry(6, false),
                ],
            })
        });
        let sim_layout = full.then(|| {
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("ackee hair simulation layout"),
                entries: &[
                    uniform(0),
                    storage_entry(1, true),
                    storage_entry(2, false),
                    storage_entry(3, false),
                    // The wind round the camera (Phase 53d).
                    wgpu::BindGroupLayoutEntry {
                        binding: 4,
                        visibility: wgpu::ShaderStages::COMPUTE,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: false },
                            view_dimension: wgpu::TextureViewDimension::D3,
                            multisampled: false,
                        },
                        count: None,
                    },
                ],
            })
        });
        let resolve_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ackee hair resolve layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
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
        });

        let draw_module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("ackee hair"),
            source: wgpu::ShaderSource::Wgsl(std::borrow::Cow::Borrowed(shaders.draw)),
        });
        let mut draw_groups: Vec<Option<&wgpu::BindGroupLayout>> =
            vec![Some(&frame_layout), Some(&instance_layout)];
        if let Some(points) = points_layout.as_ref() {
            draw_groups.push(Some(points));
        }
        let strand_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("ackee hair strand pipeline layout"),
                bind_group_layouts: &draw_groups,
                immediate_size: 0,
            });
        let card_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ackee hair card pipeline layout"),
            bind_group_layouts: &[Some(&frame_layout), Some(&instance_layout)],
            immediate_size: 0,
        });

        let motion = crate::screen_space::motion_targets(packed_depth);
        let draw = |label: &'static str,
                    vertex: &'static str,
                    fragment: &'static str,
                    buffers: &[Option<wgpu::VertexBufferLayout<'static>>],
                    targets: &[Option<wgpu::ColorTargetState>],
                    depth: Option<wgpu::DepthStencilState>,
                    layout: &wgpu::PipelineLayout| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(layout),
                vertex: wgpu::VertexState {
                    module: &draw_module,
                    entry_point: Some(vertex),
                    compilation_options: Default::default(),
                    buffers,
                },
                primitive: primitive(),
                depth_stencil: depth,
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &draw_module,
                    entry_point: Some(fragment),
                    compilation_options: Default::default(),
                    targets,
                }),
                multiview_mask: None,
                cache,
            })
        };
        let additive = wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
        };
        // Revealage multiplies down: what is left of the frame after this fibre.
        let multiply = wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::Zero,
                dst_factor: wgpu::BlendFactor::OneMinusSrc,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent::REPLACE,
        };
        let card_colour = draw(
            "ackee hair cards",
            "vs_card",
            "fs_card",
            &[Some(card_layout())],
            &[Some(target(HDR_FORMAT, None))],
            Some(depth_state(true)),
            &card_pipeline_layout,
        );
        let card_motion = draw(
            "ackee hair card motion",
            "vs_card",
            "fs_card_motion",
            &[Some(card_layout())],
            &motion,
            Some(depth_state(true)),
            &card_pipeline_layout,
        );
        let strand_oit = full.then(|| {
            draw(
                "ackee hair strands",
                "vs_strand",
                "fs_strand",
                &[],
                &[
                    Some(target(ACCUMULATION_FORMAT, Some(additive))),
                    Some(target(REVEALAGE_FORMAT, Some(multiply))),
                ],
                // Hair tests against the opaque frame and writes nothing: a fibre behind a head
                // is hidden, and two fibres never hide each other.
                Some(depth_state(false)),
                &strand_pipeline_layout,
            )
        });
        let strand_front = full.then(|| {
            draw(
                "ackee hair opacity depth",
                "vs_strand_light",
                "fs_strand_front",
                &[],
                &[Some(target(OPACITY_FRONT_FORMAT, None))],
                Some(depth_state(true)),
                &strand_pipeline_layout,
            )
        });
        let strand_layers = full.then(|| {
            draw(
                "ackee hair opacity layers",
                "vs_strand_light",
                "fs_strand_layers",
                &[],
                &[Some(target(OPACITY_LAYERS_FORMAT, Some(additive)))],
                None,
                &strand_pipeline_layout,
            )
        });
        let strand_motion = full.then(|| {
            draw(
                "ackee hair strand motion",
                "vs_strand_core",
                "fs_strand_motion",
                &[],
                &motion,
                Some(depth_state(true)),
                &strand_pipeline_layout,
            )
        });

        let resolve_module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("ackee hair resolve"),
            source: wgpu::ShaderSource::Wgsl(std::borrow::Cow::Borrowed(shaders.resolve)),
        });
        let resolve_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("ackee hair resolve pipeline layout"),
                bind_group_layouts: &[Some(&resolve_layout)],
                immediate_size: 0,
            });
        let resolve = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("ackee hair resolve"),
            layout: Some(&resolve_pipeline_layout),
            vertex: wgpu::VertexState {
                module: &resolve_module,
                entry_point: Some("vs_resolve"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &resolve_module,
                entry_point: Some("fs_resolve"),
                compilation_options: Default::default(),
                targets: &[Some(target(
                    HDR_FORMAT,
                    Some(wgpu::BlendState {
                        color: wgpu::BlendComponent {
                            src_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                            dst_factor: wgpu::BlendFactor::SrcAlpha,
                            operation: wgpu::BlendOperation::Add,
                        },
                        alpha: wgpu::BlendComponent::REPLACE,
                    }),
                ))],
            }),
            multiview_mask: None,
            cache,
        });

        let compute = |label: &'static str,
                       source: &str,
                       entry: &'static str,
                       layout: &wgpu::BindGroupLayout| {
            let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some(label),
                source: wgpu::ShaderSource::Wgsl(std::borrow::Cow::Borrowed(source)),
            });
            let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(label),
                bind_group_layouts: &[Some(layout)],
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
        let expand = expand_layout
            .as_ref()
            .map(|layout| compute("ackee hair expansion", shaders.expand, "cs_expand", layout));
        let simulate = sim_layout.as_ref().map(|layout| {
            compute(
                "ackee hair simulation",
                shaders.simulate,
                "cs_simulate",
                layout,
            )
        });

        let frame_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ackee hair frame"),
            size: size_of::<FrameUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let alignment = u64::from(device.limits().min_uniform_buffer_offset_alignment);
        let instance_stride = (size_of::<InstanceUniform>() as u64).div_ceil(alignment) * alignment;
        let instances = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ackee hair instances"),
            size: instance_stride,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let instance_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ackee hair instances"),
            layout: &instance_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: &instances,
                    offset: 0,
                    size: wgpu::BufferSize::new(size_of::<InstanceUniform>() as u64),
                }),
            }],
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("ackee hair sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let mut indices: Vec<u32> = Vec::with_capacity(HAIR_SEGMENTS * 6);
        for segment in 0..HAIR_SEGMENTS as u32 {
            let a = segment * 2;
            indices.extend_from_slice(&[a, a + 1, a + 2, a + 1, a + 3, a + 2]);
        }
        let strand_indices = {
            use wgpu::util::DeviceExt;
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("ackee hair strand indices"),
                contents: bytemuck::cast_slice(&indices),
                usage: wgpu::BufferUsages::INDEX,
            })
        };
        let strand_alpha = strand_alpha_texture(device, queue);
        let empty = device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("ackee hair empty"),
                size: wgpu::Extent3d {
                    width: 1,
                    height: 1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: OPACITY_LAYERS_FORMAT,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
            .create_view(&Default::default());
        let plain_group = || {
            frame_bind_group(
                device,
                &frame_layout,
                &frame_buffer,
                &empty,
                &empty,
                &sampler,
                &strand_alpha,
            )
        };
        let frame_group = plain_group();
        let opacity_group = plain_group();
        let plain_group = plain_group();

        Self {
            full,
            frame_layout,
            instance_layout,
            points_layout,
            expand_layout,
            sim_layout,
            wind_volume: (crate::wind_volume::still_air(device), [0.0; 4]),
            resolve_layout,
            strand_oit,
            strand_front,
            strand_layers,
            strand_motion,
            card_colour,
            card_motion,
            resolve,
            expand,
            simulate,
            frame_buffer,
            frame_group,
            plain_group,
            opacity_group,
            instances,
            instance_stride,
            instance_capacity: 1,
            instance_group,
            sampler,
            strand_indices,
            strand_alpha,
            empty,
            accumulation: None,
            revealage: None,
            resolve_group: None,
            size: (0, 0),
            opacity_front: None,
            opacity_layers: None,
            opacity_depth: None,
            shadow_size: 0,
            opacity_bound: false,
            live: HashMap::new(),
            draws: Vec::new(),
            stats: HairStats::default(),
            frame: 0,
            light_view_proj: Mat4::IDENTITY,
            deep_opacity: false,
        }
    }

    pub fn stats(&self) -> HairStats {
        self.stats
    }

    pub fn is_empty(&self) -> bool {
        self.draws.is_empty()
    }

    /// Whether this frame drew any strands, which is the only thing the transparency targets
    /// and their resolve are for.
    pub fn has_strands(&self) -> bool {
        self.draws.iter().any(|draw| draw.strand_fade > 0.0) && self.strand_oit.is_some()
    }

    /// Whether anything is moving a groom's guides, which is what the simulation pass and the
    /// copy that keeps last frame's are for.
    pub fn has_live(&self) -> bool {
        self.draws.iter().any(|draw| draw.live)
    }

    pub fn has_cards(&self) -> bool {
        self.draws.iter().any(|draw| draw.card_fade > 0.0)
    }

    pub fn deep_opacity(&self) -> bool {
        self.deep_opacity
    }

    pub fn accumulation_view(&self) -> Option<&wgpu::TextureView> {
        self.accumulation.as_ref()
    }

    pub fn revealage_view(&self) -> Option<&wgpu::TextureView> {
        self.revealage.as_ref()
    }

    pub fn opacity_front_view(&self) -> Option<&wgpu::TextureView> {
        self.opacity_front.as_ref()
    }

    pub fn opacity_layers_view(&self) -> Option<&wgpu::TextureView> {
        self.opacity_layers.as_ref()
    }

    /// Makes the transparency targets, at the size the scene is rendered at.
    fn ensure_targets(&mut self, device: &wgpu::Device, width: u32, height: u32) {
        if self.size == (width, height) && self.accumulation.is_some() {
            return;
        }
        let make = |label, format| {
            device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some(label),
                    size: wgpu::Extent3d {
                        width,
                        height,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                        | wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                })
                .create_view(&Default::default())
        };
        let accumulation = make("ackee hair accumulation", ACCUMULATION_FORMAT);
        let revealage = make("ackee hair revealage", REVEALAGE_FORMAT);
        self.resolve_group = Some(device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ackee hair resolve"),
            layout: &self.resolve_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&accumulation),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&revealage),
                },
            ],
        }));
        self.accumulation = Some(accumulation);
        self.revealage = Some(revealage);
        self.size = (width, height);
    }

    /// Makes the deep opacity maps at the size the settings ask for.
    fn ensure_opacity(&mut self, device: &wgpu::Device, size: u32) {
        if self.shadow_size == size && self.opacity_front.is_some() {
            return;
        }
        let make = |label, format, usage| {
            device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some(label),
                    size: wgpu::Extent3d {
                        width: size,
                        height: size,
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
        let both = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
        self.opacity_front = Some(make("ackee hair opacity depth", OPACITY_FRONT_FORMAT, both));
        self.opacity_layers = Some(make(
            "ackee hair opacity layers",
            OPACITY_LAYERS_FORMAT,
            both,
        ));
        self.opacity_depth = Some(make(
            "ackee hair opacity z",
            DEPTH_FORMAT,
            wgpu::TextureUsages::RENDER_ATTACHMENT,
        ));
        self.shadow_size = size;
        self.opacity_bound = false;
    }
    /// Reads this frame's grooms and lays out everything the passes will need.
    pub fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        inputs: &HairFrameInputs,
        entries: &[HairEntry<'_>],
        grooms: &PoolSnapshot<GpuGroom>,
    ) {
        self.frame = inputs.frame;
        self.draws.clear();
        self.stats = HairStats::default();
        self.deep_opacity = false;
        if entries.is_empty() {
            // A scene with no grooms in it pays for nothing at all, down to the two
            // full-resolution transparency targets it would otherwise be holding.
            self.retire();
            return;
        }
        self.ensure_targets(device, inputs.width, inputs.height);

        // One slot in the instance uniform for a groom's strands and one for its cards: a
        // groom mid-crossover draws both, at shares of the coverage that add to one.
        let mut uniforms: Vec<InstanceUniform> = Vec::with_capacity(entries.len() * 2);
        let mut bounds: Option<(Vec3, f32)> = None;
        for entry in entries {
            let Some(groom) = grooms.get(entry.hair.groom) else {
                continue;
            };
            if !entry.hair.visible || groom.strand_count == 0 {
                continue;
            }
            let material = &entry.hair.material;
            // Below `lod_cards` it is all cards, above `lod_strands` all strands, and in
            // between both are drawn. Neither is dithered against the other: they are two
            // translucent draws, and adding to one is what a cross-fade of translucency is.
            let span = (material.lod_strands - material.lod_cards).max(1e-3);
            let towards_strands = ((entry.screen_size - material.lod_cards) / span).clamp(0.0, 1.0);
            let strand_fade = match self.full && inputs.settings.strands {
                true => towards_strands,
                false => 0.0,
            };
            let card_fade = 1.0 - strand_fade;
            let supplied = entry.hair.guides.is_some();
            let simulate = self.full
                && entry.hair.simulate
                && !supplied
                && inputs.settings.strands
                && strand_fade > 0.0;
            let live = supplied || simulate;

            let previous_root = self.instance_for(device, entry, groom);
            let root_colour = material.root_colour.unwrap_or(groom.root_colour);
            let tip_colour = material.tip_colour.unwrap_or(groom.tip_colour);
            let shading = [
                material.cuticle_tilt.to_radians(),
                material.longitudinal_roughness.to_radians().max(1e-3),
                material.azimuthal_roughness,
                material.ior,
            ];
            let widths = [
                groom.root_width * material.width_scale,
                groom.tip_width * material.width_scale,
                groom.card_spacing * 2.0 * material.card_width,
                material.scatter_depth,
            ];
            let uniform = |fade: f32| InstanceUniform {
                root: entry.root.to_cols_array_2d(),
                previous_root: previous_root.to_cols_array_2d(),
                root_colour: [
                    root_colour[0],
                    root_colour[1],
                    root_colour[2],
                    material.specular,
                ],
                tip_colour: [
                    tip_colour[0],
                    tip_colour[1],
                    tip_colour[2],
                    material.scatter,
                ],
                shading,
                widths,
                counts: [
                    groom.strand_count as f32,
                    groom.guide_count as f32,
                    material.self_shadow,
                    fade,
                ],
                opacity: [
                    groom.spacing * 2.0 * material.width_scale.max(1.0),
                    groom.clump_coverage,
                    0.0,
                    0.0,
                ],
            };
            let slot = uniforms.len() as u32;
            uniforms.push(uniform(strand_fade));
            let card_slot = uniforms.len() as u32;
            uniforms.push(uniform(card_fade));

            // What this frame's hair occupies, which is what the light's own view is fitted to.
            let centre = entry.root.transform_point3(groom.centre);
            let radius = groom.radius * model_scale(&entry.root);
            bounds = Some(match bounds {
                None => (centre, radius),
                Some((at, held)) => (at, held.max(at.distance(centre) + radius)),
            });

            self.draws.push(HairDraw {
                entity: entry.entity,
                groom: entry.hair.groom,
                slot,
                card_slot,
                strands: groom.strand_count,
                guides: groom.guide_count,
                live,
                simulate,
                strand_fade,
                card_fade,
                card_indices: groom.card_index_count,
            });
            self.stats.grooms += 1;
            if strand_fade > 0.0 {
                self.stats.strands += groom.strand_count;
                self.stats.points += groom.strand_count * HAIR_POINTS as u32;
            }
            if card_fade > 0.0 {
                self.stats.cards += groom.card_index_count / 6;
            }
            if simulate {
                self.stats.simulated += groom.guide_count;
            }
            if supplied {
                self.stats.cpu_guides += 1;
            }
            write_guides(
                queue,
                self.live.get_mut(&entry.entity),
                entry,
                groom,
                inputs,
                GuideWrite {
                    live,
                    simulate,
                    cards: card_fade > 0.0,
                    previous_root,
                },
            );
        }
        self.stats.compute = self.full && self.stats.strands > 0;
        if self.draws.is_empty() {
            self.retire();
            return;
        }
        self.write_uniforms(device, queue, &uniforms);
        self.light_view_proj = self.write_frame(device, queue, inputs, bounds);
        self.retire();
    }

    /// Makes or grows one entity's buffers for the groom it is wearing, and says where its
    /// root was last frame.
    fn instance_for(
        &mut self,
        device: &wgpu::Device,
        entry: &HairEntry<'_>,
        groom: &GpuGroom,
    ) -> Mat4 {
        let entity = entry.entity;
        let stale = self.live.get(&entity).is_some_and(|instance| {
            instance.strand_capacity < groom.strand_count
                || instance.guide_capacity < groom.guide_count
                || instance.card_capacity < groom.card_points.len() as u32
        });
        if stale {
            self.live.remove(&entity);
        }
        if !self.live.contains_key(&entity) {
            let fresh = self.build_instance(device, groom);
            self.live.insert(entity, fresh);
        }
        let frame = self.frame;
        let instance = self.live.get_mut(&entity).expect("inserted above");
        // A groom first met this frame has no motion rather than the wrong motion.
        let previous_root = match instance.started {
            true => instance.previous_root,
            false => entry.root,
        };
        instance.previous_root = entry.root;
        instance.seen = frame;
        previous_root
    }

    fn build_instance(&self, device: &wgpu::Device, groom: &GpuGroom) -> HairInstance {
        let strands = groom.strand_count.max(1);
        let guides = groom.guide_count.max(1);
        let cards = groom.card_points.len() as u32;
        let points = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ackee hair points"),
            size: u64::from(strands) * HAIR_POINTS as u64 * POINT_BYTES,
            usage: wgpu::BufferUsages::STORAGE,
            mapped_at_creation: false,
        });
        let guide_buffer = |label| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: u64::from(guides) * HAIR_POINTS as u64 * GUIDE_BYTES,
                usage: wgpu::BufferUsages::STORAGE
                    | wgpu::BufferUsages::COPY_SRC
                    | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        let live = guide_buffer("ackee hair guides");
        let live_previous = guide_buffer("ackee hair guides (last frame)");
        let solver_previous = guide_buffer("ackee hair guides (solver)");
        let expand_params = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ackee hair expansion parameters"),
            size: size_of::<ExpandUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let sim_params = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ackee hair simulation parameters"),
            size: size_of::<SimUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let points_group = self.points_layout.as_ref().map(|layout| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("ackee hair points"),
                layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: points.as_entire_binding(),
                }],
            })
        });
        let expand_group = self.expand_layout.as_ref().map(|layout| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("ackee hair expansion"),
                layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: expand_params.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: groom.rest.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: groom.offsets.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: groom.strands.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 4,
                        resource: live.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 5,
                        resource: live_previous.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 6,
                        resource: points.as_entire_binding(),
                    },
                ],
            })
        });
        let sim_group = self.sim_layout.as_ref().map(|layout| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("ackee hair simulation"),
                layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: sim_params.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: groom.rest.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: live.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: solver_previous.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 4,
                        resource: wgpu::BindingResource::TextureView(&self.wind_volume.0),
                    },
                ],
            })
        });
        // The Downlevel tier has no compute pass to use these, and a bind group has to be
        // something: the instance uniform's own group stands in and is never bound.
        let placeholder = || {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("ackee hair placeholder"),
                layout: &self.instance_layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &self.instances,
                        offset: 0,
                        size: wgpu::BufferSize::new(size_of::<InstanceUniform>() as u64),
                    }),
                }],
            })
        };
        HairInstance {
            points_group: points_group.unwrap_or_else(placeholder),
            live,
            live_previous,
            solver_previous,
            expand_params,
            expand_group: expand_group.unwrap_or_else(placeholder),
            sim_params,
            sim_group: sim_group.unwrap_or_else(placeholder),
            cards: (cards > 0).then(|| {
                device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("ackee hair cards"),
                    size: u64::from(cards) * CARD_VERTEX_BYTES,
                    usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                })
            }),
            cards_written: false,
            strand_capacity: strands,
            guide_capacity: guides,
            card_capacity: cards,
            previous_root: Mat4::IDENTITY,
            started: false,
            time: 0.0,
            seen: 0,
        }
    }

    /// Grows the instance uniform buffer and writes this frame's grooms into it.
    fn write_uniforms(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        uniforms: &[InstanceUniform],
    ) {
        let needed = uniforms.len() as u32;
        if needed > self.instance_capacity {
            self.instance_capacity = needed.next_power_of_two();
            self.instances = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("ackee hair instances"),
                size: u64::from(self.instance_capacity) * self.instance_stride,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            self.instance_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("ackee hair instances"),
                layout: &self.instance_layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &self.instances,
                        offset: 0,
                        size: wgpu::BufferSize::new(size_of::<InstanceUniform>() as u64),
                    }),
                }],
            });
        }
        for (index, uniform) in uniforms.iter().enumerate() {
            queue.write_buffer(
                &self.instances,
                index as u64 * self.instance_stride,
                bytemuck::bytes_of(uniform),
            );
        }
    }

    /// The frame uniform, and the light's own view the opacity maps are built in.
    fn write_frame(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        inputs: &HairFrameInputs,
        bounds: Option<(Vec3, f32)>,
    ) -> Mat4 {
        let wanted = inputs.settings.self_shadow && self.full && self.stats.strands > 0;
        let (light_view_proj, near, far, opacity_texel) = match (wanted, bounds) {
            (true, Some((centre, radius))) => {
                let size = inputs.settings.shadow_size.clamp(128, 4096);
                self.ensure_opacity(device, size);
                self.deep_opacity = true;
                let radius = radius.max(0.05);
                let (matrix, near, far) = light_projection(centre, radius, inputs.light_direction);
                (matrix, near, far, 2.0 * radius / size as f32)
            }
            _ => (Mat4::IDENTITY, 0.0, 1.0, 1.0),
        };
        self.stats.deep_opacity = self.deep_opacity;
        if self.deep_opacity != self.opacity_bound {
            let (front, layers) = match self.deep_opacity {
                true => (
                    self.opacity_front.as_ref().unwrap_or(&self.empty),
                    self.opacity_layers.as_ref().unwrap_or(&self.empty),
                ),
                false => (&self.empty, &self.empty),
            };
            self.frame_group = frame_bind_group(
                device,
                &self.frame_layout,
                &self.frame_buffer,
                front,
                layers,
                &self.sampler,
                &self.strand_alpha,
            );
            self.opacity_group = frame_bind_group(
                device,
                &self.frame_layout,
                &self.frame_buffer,
                front,
                &self.empty,
                &self.sampler,
                &self.strand_alpha,
            );
            self.opacity_bound = self.deep_opacity;
        }
        let towards_light = (-inputs.light_direction).normalize_or(Vec3::Y);
        let uniform = FrameUniform {
            view_proj: inputs.view_proj.to_cols_array_2d(),
            motion_view_proj: inputs.motion_view_proj.to_cols_array_2d(),
            previous_view_proj: inputs.previous_view_proj.to_cols_array_2d(),
            light_view_proj: light_view_proj.to_cols_array_2d(),
            camera: [
                inputs.camera_position.x,
                inputs.camera_position.y,
                inputs.camera_position.z,
                inputs.pixel_scale,
            ],
            light: [
                towards_light.x,
                towards_light.y,
                towards_light.z,
                f32::from(u8::from(self.deep_opacity)),
            ],
            light_colour: [
                inputs.light_colour[0],
                inputs.light_colour[1],
                inputs.light_colour[2],
                inputs.settings.layer_depth.max(1e-4),
            ],
            ambient: [
                inputs.ambient[0],
                inputs.ambient[1],
                inputs.ambient[2],
                // How much world one texel of the opacity map covers, so a fibre drawn from
                // the light is widened to a texel exactly as it is widened to a pixel.
                opacity_texel,
            ],
            viewport: [
                inputs.width as f32,
                inputs.height as f32,
                1.0 / inputs.width.max(1) as f32,
                1.0 / inputs.height.max(1) as f32,
            ],
            params: [(inputs.frame % 8) as f32, 4.0, near, far],
        };
        queue.write_buffer(&self.frame_buffer, 0, bytemuck::bytes_of(&uniform));
        light_view_proj
    }

    /// Forgets what nothing asked for this frame, so a character that despawns gives its
    /// buffers back.
    fn retire(&mut self) {
        let frame = self.frame;
        self.live.retain(|_, instance| instance.seen + 8 >= frame);
    }

    /// Where one entity's guides are on the GPU, and how many points of them there are.
    ///
    /// The simulation runs in a compute pass and is never read back by a frame, so there is
    /// nothing else that can say whether it agrees with the CPU one. Not built for browsers,
    /// which cannot wait for a buffer to map.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn guide_buffer(&self, entity: Entity) -> Option<(&wgpu::Buffer, u64)> {
        let draw = self.draws.iter().find(|draw| draw.entity == entity)?;
        let instance = self.live.get(&entity)?;
        Some((
            &instance.live,
            u64::from(draw.guides) * HAIR_POINTS as u64 * GUIDE_BYTES,
        ))
    }

    /// The simulation, and the copy that keeps last frame's guides for the motion vectors.
    pub fn record_simulate(&self, encoder: &mut wgpu::CommandEncoder) {
        let Some(pipeline) = self.simulate.as_ref() else {
            return;
        };
        for draw in &self.draws {
            let Some(instance) = self.live.get(&draw.entity) else {
                continue;
            };
            if !draw.live {
                continue;
            }
            // Where the guides were before this step, which is where the motion comes from.
            let bytes = u64::from(draw.guides) * HAIR_POINTS as u64 * GUIDE_BYTES;
            encoder.copy_buffer_to_buffer(&instance.live, 0, &instance.live_previous, 0, bytes);
        }
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("ackee hair simulation"),
            timestamp_writes: crate::gpu_timing::stamp().compute(),
        });
        pass.set_pipeline(pipeline);
        for draw in &self.draws {
            let Some(instance) = self.live.get(&draw.entity).filter(|_| draw.simulate) else {
                continue;
            };
            pass.set_bind_group(0, &instance.sim_group, &[]);
            pass.dispatch_workgroups(draw.guides.div_ceil(64), 1, 1);
        }
    }

    /// Guides and offsets into the points every ribbon is drawn over.
    pub fn record_expand(&self, encoder: &mut wgpu::CommandEncoder) {
        let Some(pipeline) = self.expand.as_ref() else {
            return;
        };
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("ackee hair expansion"),
            timestamp_writes: crate::gpu_timing::stamp().compute(),
        });
        pass.set_pipeline(pipeline);
        for draw in &self.draws {
            let Some(instance) = self
                .live
                .get(&draw.entity)
                .filter(|_| draw.strand_fade > 0.0)
            else {
                continue;
            };
            pass.set_bind_group(0, &instance.expand_group, &[]);
            pass.dispatch_workgroups((draw.strands * HAIR_POINTS as u32).div_ceil(64), 1, 1);
        }
    }

    /// The deep opacity maps: the front-most hair from the light, then the layers behind it.
    ///
    /// Only the guides go in. A clump's opacity is the same whether it is drawn as one strand
    /// or as sixteen around it, the map is a thousand texels across, and drawing the children
    /// as well would cost the whole expansion again for a number that does not change.
    pub fn record_opacity(&self, encoder: &mut wgpu::CommandEncoder) {
        let (Some(front_pipeline), Some(layers_pipeline)) =
            (self.strand_front.as_ref(), self.strand_layers.as_ref())
        else {
            return;
        };
        let (Some(front), Some(layers), Some(depth)) = (
            self.opacity_front.as_ref(),
            self.opacity_layers.as_ref(),
            self.opacity_depth.as_ref(),
        ) else {
            return;
        };
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("ackee hair opacity depth"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: front,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        // Nothing drawn is the far plane, which is behind every fibre.
                        load: wgpu::LoadOp::Clear(wgpu::Color::WHITE),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: depth,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: crate::gpu_timing::stamp().render(),
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(front_pipeline);
            // Without the opacity maps in the group: this pass is writing one of them.
            self.draw_strands(&mut pass, true, &self.plain_group);
        }
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("ackee hair opacity layers"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: layers,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: crate::gpu_timing::stamp().render(),
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(layers_pipeline);
        // The front depth, but not the layers this pass is writing.
        self.draw_strands(&mut pass, true, &self.opacity_group);
    }

    /// Every strand of every groom, or only the guides.
    fn draw_strands(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        guides_only: bool,
        frame: &wgpu::BindGroup,
    ) {
        pass.set_bind_group(0, frame, &[]);
        for draw in &self.draws {
            if draw.strand_fade <= 0.0 {
                continue;
            }
            let Some(instance) = self.live.get(&draw.entity) else {
                continue;
            };
            let strands = match guides_only {
                true => draw.guides,
                false => draw.strands,
            };
            if strands == 0 {
                continue;
            }
            pass.set_bind_group(
                1,
                &self.instance_group,
                &[draw.slot * self.instance_stride as u32],
            );
            pass.set_bind_group(2, &instance.points_group, &[]);
            pass.set_index_buffer(self.strand_indices.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..HAIR_SEGMENTS as u32 * 6, 0, 0..strands);
        }
    }

    /// The cards, or the same cards into the pre-pass.
    fn draw_cards(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        pipeline: &wgpu::RenderPipeline,
        grooms: &PoolSnapshot<GpuGroom>,
    ) {
        let mut set = false;
        for draw in &self.draws {
            if draw.card_fade <= 0.0 || draw.card_indices == 0 {
                continue;
            }
            let Some(groom) = grooms.get(draw.groom) else {
                continue;
            };
            let instance = self.live.get(&draw.entity);
            if !set {
                pass.set_pipeline(pipeline);
                pass.set_bind_group(0, &self.frame_group, &[]);
                set = true;
            }
            pass.set_bind_group(
                1,
                &self.instance_group,
                &[draw.card_slot * self.instance_stride as u32],
            );
            let vertices = instance
                .filter(|instance| instance.cards_written)
                .and_then(|instance| instance.cards.as_ref())
                .unwrap_or(&groom.cards);
            pass.set_vertex_buffer(0, vertices.slice(..));
            pass.set_index_buffer(groom.card_indices.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..draw.card_indices, 0, 0..1);
        }
    }

    /// Hair in the depth and motion pre-pass: the opaque core of the strands, and the cards'
    /// dithered cutout.
    pub fn record_motion(&self, pass: &mut wgpu::RenderPass<'_>, grooms: &PoolSnapshot<GpuGroom>) {
        if let Some(pipeline) = self.strand_motion.as_ref() {
            pass.set_pipeline(pipeline);
            // The guides, each standing for its clump: see `vs_strand_core`.
            self.draw_strands(pass, true, &self.frame_group);
        }
        self.draw_cards(pass, &self.card_motion, grooms);
    }

    /// The cards, into the lit frame.
    pub fn record_cards(&self, pass: &mut wgpu::RenderPass<'_>, grooms: &PoolSnapshot<GpuGroom>) {
        self.draw_cards(pass, &self.card_colour, grooms);
    }

    /// The strands, into the accumulation and revealage targets.
    pub fn record_strands(&self, encoder: &mut wgpu::CommandEncoder, depth: &wgpu::TextureView) {
        let (Some(pipeline), Some(accumulation), Some(revealage)) = (
            self.strand_oit.as_ref(),
            self.accumulation.as_ref(),
            self.revealage.as_ref(),
        ) else {
            return;
        };
        let clear = |view, colour| {
            Some(wgpu::RenderPassColorAttachment {
                view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(colour),
                    store: wgpu::StoreOp::Store,
                },
            })
        };
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("ackee hair strands"),
            color_attachments: &[
                clear(accumulation, wgpu::Color::TRANSPARENT),
                // Nothing covered means everything behind survives.
                clear(revealage, wgpu::Color::WHITE),
            ],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: depth,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: crate::gpu_timing::stamp().render(),
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(pipeline);
        self.draw_strands(&mut pass, false, &self.frame_group);
    }

    /// The transparency targets over the lit frame.
    pub fn record_resolve(&self, encoder: &mut wgpu::CommandEncoder, hdr: &wgpu::TextureView) {
        let Some(group) = self.resolve_group.as_ref() else {
            return;
        };
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("ackee hair resolve"),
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
        pass.set_pipeline(&self.resolve);
        pass.set_bind_group(0, group, &[]);
        pass.draw(0..3, 0..1);
    }
}

fn frame_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    frame: &wgpu::Buffer,
    front: &wgpu::TextureView,
    layers: &wgpu::TextureView,
    sampler: &wgpu::Sampler,
    strand_alpha: &wgpu::TextureView,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("ackee hair frame"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: frame.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(front),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::TextureView(layers),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: wgpu::BindingResource::TextureView(strand_alpha),
            },
        ],
    })
}

/// The coverage across a card: hair, thinning to nothing at the card's two edges.
///
/// A card stands for the clump of strands it replaced, and at the distance a card takes over,
/// that clump is denser than a pixel: what the eye sees is a solid band of hair with a soft
/// edge, not a handful of separate fibres. So the texture is a band that falls off across the
/// card, modulated by fine strands running along it -- which is what keeps a card from reading
/// as a ribbon while still covering what the strands covered.
///
/// Generated rather than authored, deterministically, from the same integer hash the children
/// come from: two runs of the engine produce the same texture, which is one fewer reason two
/// runs could differ.
fn strand_alpha_texture(device: &wgpu::Device, queue: &wgpu::Queue) -> wgpu::TextureView {
    use wgpu::util::DeviceExt;
    /// Fibres drawn along the card, for the fine variation across it.
    const STRANDS: u32 = 9;
    let size = STRAND_ALPHA_SIZE;
    let mut texels = vec![0u8; (size * size) as usize];
    for y in 0..size {
        for x in 0..size {
            // Across the card, -1 at one edge and 1 at the other.
            let across = (x as f32 + 0.5) / size as f32 * 2.0 - 1.0;
            // A rounded band: solid down the middle, gone by the edges, and with no hard step
            // anywhere for the dither to turn into a line.
            let band = (1.0 - across * across).max(0.0).sqrt();
            let mut fibres = 0.0f32;
            for strand in 0..STRANDS {
                let seed = crate::hair::hash_u32(strand + 1);
                let centre = f32::from((seed & 0xffff) as u16) / 65536.0 * 2.0 - 1.0;
                let half = 0.07 + 0.09 * (f32::from(((seed >> 16) & 0xffff) as u16) / 65536.0);
                // A gentle wave, so the fibres are not straight lines down the card.
                let wave =
                    ((y as f32 / size as f32) * std::f32::consts::TAU + strand as f32).sin() * 0.05;
                let distance = (across - centre - wave).abs() / half;
                fibres = fibres.max((1.0 - distance * distance).clamp(0.0, 1.0));
            }
            let alpha = (band * (0.3 + 0.7 * fibres)).clamp(0.0, 1.0);
            texels[(y * size + x) as usize] = (alpha * 255.0) as u8;
        }
    }
    device
        .create_texture_with_data(
            queue,
            &wgpu::TextureDescriptor {
                label: Some("ackee hair strand alpha"),
                size: wgpu::Extent3d {
                    width: size,
                    height: size,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: STRAND_ALPHA_FORMAT,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            },
            wgpu::util::TextureDataOrder::LayerMajor,
            &texels,
        )
        .create_view(&Default::default())
}

/// The orthographic view the deep opacity maps are built in: the whole of the frame's hair,
/// seen from the main light.
fn light_projection(centre: Vec3, radius: f32, direction: Vec3) -> (Mat4, f32, f32) {
    let direction = direction.normalize_or(Vec3::NEG_Y);
    let up = match direction.y.abs() > 0.99 {
        true => Vec3::Z,
        false => Vec3::Y,
    };
    let depth = radius * 4.0;
    let view = look_to_mat4(centre - direction * (radius * 2.0), direction, up);
    let projection = orthographic(-radius, radius, -radius, radius, 0.0, depth);
    (projection * view, 0.0, depth)
}

/// The largest a direction can be stretched by, which is what a radius has to be scaled by for
/// the sphere still to contain what it did.
fn model_scale(model: &Mat4) -> f32 {
    [model.x_axis, model.y_axis, model.z_axis]
        .iter()
        .map(|axis| axis.truncate().length())
        .fold(0.0f32, f32::max)
}

/// What one groom's per-frame writes have to know, beyond the groom itself.
struct GuideWrite {
    /// Whether the guides come from a buffer rather than from the root transform alone.
    live: bool,
    /// Whether the renderer's own simulation steps them this frame.
    simulate: bool,
    /// Whether anything is drawing this groom's cards, which is what a rebuild is for.
    cards: bool,
    previous_root: Mat4,
}

/// A groom's seed as the shaders take it: its low sixteen bits, which a `f32` carries exactly
/// and which is far more than a crowd has heads. Zero stays zero, so a groom that sets no seed
/// gusts and dithers exactly as it always did.
fn groom_seed(seed: u32) -> f32 {
    f32::from(u16::try_from(seed & 0xffff).expect("sixteen bits fit in a u16"))
}

/// Everything one groom's buffers need this frame: the expansion's parameters, the guides
/// themselves where something is moving them, the solver's own numbers, and the card centre
/// lines where the engine's simulation is what moves those.
///
/// A free function rather than a method because it writes one entry of the map while the draw
/// list is being built, and splitting it out is what keeps the two from borrowing each other.
fn write_guides(
    queue: &wgpu::Queue,
    instance: Option<&mut HairInstance>,
    entry: &HairEntry<'_>,
    groom: &GpuGroom,
    inputs: &HairFrameInputs,
    write: GuideWrite,
) {
    let Some(instance) = instance else {
        return;
    };
    let physics = entry.hair.physics;
    let guide_points = groom.guide_count as usize * HAIR_POINTS;
    let expand = ExpandUniform {
        root: entry.root.to_cols_array_2d(),
        previous_root: write.previous_root.to_cols_array_2d(),
        counts: [
            groom.strand_count as f32,
            groom.guide_count as f32,
            f32::from(u8::from(write.live)),
            entry.hair.material.width_scale,
        ],
        widths: [
            groom.root_width,
            groom.tip_width,
            groom_seed(entry.hair.seed) / 65536.0,
            0.0,
        ],
    };
    queue.write_buffer(&instance.expand_params, 0, bytemuck::bytes_of(&expand));

    // Where the groom would be if nothing had moved it: the first pose of a simulation, and
    // what a supplied list falls back to where it is shorter than the groom.
    let groomed = |k: usize| {
        let point = entry.root.transform_point3(groom.rest_points[k]);
        [point.x, point.y, point.z, 0.0]
    };
    match entry.hair.guides.as_ref() {
        Some(supplied) if write.live => {
            // The engine's own simulation, taken as given. Padded or cut to the groom's shape,
            // because a list left over from another groom must not read past a buffer.
            let world: Vec<[f32; 4]> = (0..guide_points)
                .map(|k| match supplied.get(k) {
                    Some(point) if point.is_finite() => [point.x, point.y, point.z, 0.0],
                    _ => groomed(k),
                })
                .collect();
            queue.write_buffer(&instance.live, 0, bytemuck::cast_slice(&world));
            instance.started = true;
        }
        _ if write.simulate => {
            if !instance.started {
                // The first frame starts from the groomed shape rather than from whatever the
                // buffer happened to hold, so nothing falls in from the origin.
                let world: Vec<[f32; 4]> = (0..guide_points).map(groomed).collect();
                queue.write_buffer(&instance.live, 0, bytemuck::cast_slice(&world));
                queue.write_buffer(&instance.solver_previous, 0, bytemuck::cast_slice(&world));
                instance.started = true;
            }
            instance.time += inputs.delta;
            let mut uniform = SimUniform {
                wind_volume: inputs.wind_volume,
                root: entry.root.to_cols_array_2d(),
                gravity: [
                    physics.gravity.x,
                    physics.gravity.y,
                    physics.gravity.z,
                    inputs.delta,
                ],
                wind: [
                    entry.hair.wind.x,
                    entry.hair.wind.y,
                    entry.hair.wind.z,
                    physics.wind,
                ],
                step: [
                    physics.damping,
                    physics.substeps as f32,
                    physics.iterations as f32,
                    physics.shape,
                ],
                solve: [
                    physics.collision_margin,
                    physics.friction,
                    groom.guide_count as f32,
                    entry.capsules.len().min(MAX_HAIR_CAPSULES) as f32,
                ],
                gust: [groom_seed(entry.hair.seed), instance.time, 0.0, 0.0],
                ..Default::default()
            };
            for (slot, capsule) in entry.capsules.iter().take(MAX_HAIR_CAPSULES).enumerate() {
                uniform.capsules[slot * 2] =
                    [capsule.a.x, capsule.a.y, capsule.a.z, capsule.radius];
                uniform.capsules[slot * 2 + 1] = [capsule.b.x, capsule.b.y, capsule.b.z, 0.0];
            }
            queue.write_buffer(&instance.sim_params, 0, bytemuck::bytes_of(&uniform));
        }
        _ => {}
    }

    // Cards follow the guides the engine handed in, when it handed any in: their centre lines
    // are the guides they were built over, brought back into the root's space so that the
    // draw's own root transform still applies to them.
    let (Some(supplied), Some(buffer), true) = (
        entry.hair.guides.as_ref(),
        instance.cards.as_ref(),
        write.cards && !groom.card_guides.is_empty(),
    ) else {
        return;
    };
    let inverse = entry.root.inverse();
    let mut vertices = groom.card_points.clone();
    for (card, &guide) in groom.card_guides.iter().enumerate() {
        let first = guide as usize * HAIR_POINTS;
        let mut points = [Vec3::ZERO; HAIR_POINTS];
        for (k, point) in points.iter_mut().enumerate() {
            *point = match supplied.get(first + k) {
                Some(world) if world.is_finite() => inverse.transform_point3(*world),
                _ => groom.rest_points[first + k],
            };
        }
        for (k, position) in points.iter().enumerate() {
            let tangent = crate::hair::tangent_at(&points, k);
            for side in 0..2 {
                let vertex = &mut vertices[(card * HAIR_POINTS + k) * 2 + side];
                vertex.position = position.to_array();
                vertex.tangent = tangent.to_array();
            }
        }
    }
    queue.write_buffer(buffer, 0, bytemuck::cast_slice(&vertices));
    instance.cards_written = true;
}

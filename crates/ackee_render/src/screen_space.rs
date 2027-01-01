//! Screen-space passes that need the scene's depth: a depth and motion pre-pass, ambient
//! occlusion and temporal anti-aliasing.
//!
//! - **Depth and motion** (`motion.wgsl`): opaque and masked geometry into a sampleable depth
//!   texture, an `Rg16Float` motion-vector texture and an `Rgba8Unorm` normal and roughness
//!   texture (octahedral normal in rg, roughness in b). Previous positions use last frame's model
//!   matrices and joint palettes, kept per entity in [`MotionHistory`]. The normals are what the
//!   ray-traced reflections sample their GGX lobe around; nothing else reads them yet, and they
//!   are written whenever the pre-pass runs so that there is one set of pipelines rather than
//!   two.
//! - **Ambient occlusion** (`ao.wgsl`): half resolution, then a depth-aware blur. Full tier:
//!   GTAO with 2 slices of 4 steps each side. Downlevel tier: a 6-sample SSAO. The forward pass
//!   multiplies its ambient light by the result.
//! - **Reflections** (`ssr.wgsl`): half resolution, before the forward pass. A pixel takes
//!   its position from the depth pre-pass and its normal from the normal one, marches the
//!   depth buffer along the mirror direction - across the screen, a stride of pixels at a
//!   time, with the ray's depth carried perspective-correctly - and reads the *previous*
//!   frame's colour where it hit, reprojected with this frame's motion vectors. The forward shader blends the result into its own specular,
//!   which is the only way a forward renderer can reflect without counting the environment
//!   twice.
//! - **TAA** (`taa.wgsl`): the camera is jittered along an 8-point Halton (2, 3) sequence, and
//!   each frame is blended into its reprojected, YCoCg-clipped history. Where reflections
//!   were traced, a smooth surface's history is looked for where its reflection was as well as
//!   where the surface was. Both tiers resolve the same way.

use std::borrow::Cow;
use std::collections::HashMap;

use ackee_core::math::{Mat4, Vec2, Vec3};
use ackee_ecs::Entity;
use bytemuck::{Pod, Zeroable};

use crate::gpu_scene::{OBJECT_CHUNK, ObjectBuffers};

pub(crate) const VELOCITY_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rg16Float;
/// The pre-pass's third target: rg an octahedral world normal, b the roughness, a unused.
pub(crate) const NORMAL_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
/// The root of the albedo a scattering surface was shaded with, which is what the subsurface
/// blur has to put back (`SCATTER_ALBEDO_FLOOR` in common/material.wgsl says why a root).
pub(crate) const SCATTER_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const AO_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R8Unorm;
/// Reflections keep a colour and how much it is to be believed.
const REFLECTION_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
/// The pre-pass depth as a color target that both tiers can read texel by texel.
const DEPTH_COPY_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R32Float;
/// The same, packed into 24 bits, on GPUs that can't render to 32-bit float textures.
const PACKED_DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

/// The depth and motion pre-pass's four colour targets, in the order it attaches them, and
/// its own depth buffer's format. What a pipeline drawing into it has to be built for.
pub(crate) fn motion_formats(
    packed_depth: bool,
) -> ([wgpu::TextureFormat; 4], wgpu::TextureFormat) {
    (
        [
            VELOCITY_FORMAT,
            depth_copy_format(packed_depth),
            NORMAL_FORMAT,
            SCATTER_FORMAT,
        ],
        DEPTH_FORMAT,
    )
}

fn depth_copy_format(packed: bool) -> wgpu::TextureFormat {
    if packed {
        PACKED_DEPTH_FORMAT
    } else {
        DEPTH_COPY_FORMAT
    }
}
/// How much of the history each TAA frame keeps.
const TAA_FEEDBACK: f32 = 0.9;
/// Jitter positions per cycle for TAA. An upscaler cycles through more
/// ([`ackee_upscale::jitter_phases`]).
pub(crate) const JITTER_PHASES: u32 = 8;

/// The renderer's joint palettes, which the pre-pass binds beside last frame's copy of them:
/// the buffer, the generation it was made in, its size and the window one binding sees
/// (`PaletteLayout` in renderer.rs).
pub(crate) struct MotionSkins<'a> {
    pub buffer: &'a wgpu::Buffer,
    pub generation: u64,
    pub bytes: u64,
    pub window: u64,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct MotionView {
    pub view_proj: [[f32; 4]; 4],
    pub current: [[f32; 4]; 4],
    pub previous: [[f32; 4]; 4],
    /// The frame's wind, as the frame uniform carries it: xy the direction, z the speed,
    /// w the gust.
    pub wind: [f32; 4],
    /// x: this frame's wind time in seconds, y: last frame's. A swaying surface's motion
    /// vector is the difference the two make, which is the only place last frame's is read.
    pub wind_time: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct AoParams {
    inverse_projection: [[f32; 4]; 4],
    settings: [f32; 4],
    texel: [f32; 4],
}

/// How far the contact march reaches, in metres. Half a metre is the range a cascade is worst
/// at and a range the march can walk in a handful of steps.
pub(crate) const CONTACT_DISTANCE: f32 = 0.5;
/// How thick a surface the depth buffer holds is taken to be, in metres. Past this the ray has
/// found a different object seen edge on rather than a blocker between it and the sun.
const CONTACT_THICKNESS: f32 = 0.2;
/// Steps of the march. Sixteen over half a metre is a step every three centimetres.
const CONTACT_STEPS: f32 = 16.0;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct ContactParams {
    inverse_projection: [[f32; 4]; 4],
    projection: [[f32; 4]; 4],
    /// xyz: the direction the light travels, in view space.
    light_direction: [f32; 4],
    /// x: how far the march reaches in metres, y: how thick a surface is, z: steps, w: on
    settings: [f32; 4],
    texel: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct SsrParams {
    inverse_projection: [[f32; 4]; 4],
    projection: [[f32; 4]; 4],
    /// World space to view space, for the pre-pass normals.
    view: [[f32; 4]; 4],
    settings: [f32; 4],
    texel: [f32; 4],
    /// x: the frame counter, which the march's jitter turns with.
    frame: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct TaaParams {
    reprojection: [[f32; 4]; 4],
    settings: [f32; 4],
}

/// Last frame's transforms, for motion vectors.
#[derive(Debug, Default)]
pub(crate) struct MotionHistory {
    pub models: HashMap<Entity, Mat4, crate::rooms::EntityHashing>,
    pub joints: HashMap<Entity, std::sync::Arc<[Mat4]>>,
    /// The eight shapes each vertex-path draw wore, keyed by entity and draw. A face that is
    /// only morphing moves without its matrix or its palette changing at all, so this is the
    /// only record of where its lips were.
    pub morphs: HashMap<(Entity, u32), crate::morphs::MorphPairs>,
    /// The unjittered view-projection.
    pub view_proj: Option<Mat4>,
}

/// The preprocessed shader sources.
pub(crate) struct ScreenShaders<'a> {
    pub motion: &'a str,
    pub ao: &'a str,
    pub contact_shadows: &'a str,
    pub ssr: &'a str,
    pub taa: &'a str,
    /// The shaders pack depth into 8-bit channels (`DEPTH_PACKED`).
    pub packed_depth: bool,
}

/// Vertex layouts the pre-pass reads: the mesh vertex buffer and the skinning buffer.
/// What the pre-pass's own pipelines need to know about the device. `full` picks the object
/// binding (a storage buffer, or uniform chunks on Downlevel) and `mesh_shaders` says whether
/// the meshlet tables are visible to the mesh stage as well as the vertex one; asking for that
/// stage on an adapter without the feature is a validation error.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ScreenCaps {
    pub full: bool,
    pub mesh_shaders: bool,
}

/// How the pre-pass works out where a vertex was last frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MotionPath {
    /// An unskinned mesh: last frame's model matrix times the same vertex.
    Static,
    /// A mesh skinned in the vertex shader: last frame's palette as well.
    Skinned,
    /// A copy the skinning pass posed: last frame's copy, bound as a second vertex buffer.
    /// Neither the matrix nor the palette says where these vertices were — the blendshapes
    /// alone can move them — so the positions themselves are what is kept.
    Posed,
    /// A mesh that shapes itself in the vertex shader (morphs.rs): last frame's eight (slot,
    /// weight) pairs, bound beside this frame's.
    Morphed,
    /// The same, skinned as well: last frame's palette *and* last frame's pairs.
    MorphSkinned,
}

pub(crate) struct MotionVertexLayouts<'a> {
    pub vertex_stride: u64,
    pub position: wgpu::VertexAttribute,
    /// The pre-pass writes the shading normal, so it reads the normal and the tangent too.
    pub normal: wgpu::VertexAttribute,
    pub uv: wgpu::VertexAttribute,
    pub tangent: wgpu::VertexAttribute,
    pub uv1: wgpu::VertexAttribute,
    pub skin: wgpu::VertexBufferLayout<'a>,
}

struct Targets {
    width: u32,
    height: u32,
    depth_buffer: wgpu::TextureView,
    depth: wgpu::TextureView,
    velocity: wgpu::TextureView,
    /// The octahedral shading normal and the roughness at each pixel.
    normal: wgpu::TextureView,
    /// The root of the albedo a scattering surface was shaded with, for the subsurface blur.
    scatter: wgpu::TextureView,
    ao_raw: wgpu::TextureView,
    ao: wgpu::TextureView,
    /// How much of the main light the screen-space march left at each pixel.
    contact: wgpu::TextureView,
    output: wgpu::TextureView,
    history: wgpu::TextureView,
    /// The reflections this frame traced, and the finished colour of the last one they read.
    reflections: wgpu::TextureView,
    previous_colour: wgpu::Texture,
    previous_colour_view: wgpu::TextureView,
    ao_params: wgpu::Buffer,
    contact_params: wgpu::Buffer,
    ssr_params: wgpu::Buffer,
    taa_params: wgpu::Buffer,
    ao_group: wgpu::BindGroup,
    blur_group: wgpu::BindGroup,
    contact_group: wgpu::BindGroup,
    ssr_group: wgpu::BindGroup,
}

/// The four buffers every per-mesh morph group here binds. A morph group is only as good as
/// these are: replace one and every group built over it has to go.
#[derive(Debug, Clone, PartialEq)]
struct MorphSources {
    skin: wgpu::Buffer,
    previous_skin: wgpu::Buffer,
    pairs: wgpu::Buffer,
    previous_pairs: wgpu::Buffer,
}

pub(crate) struct ScreenSpace {
    full: bool,
    packed_depth: bool,
    view_layout: wgpu::BindGroupLayout,
    object_layout: wgpu::BindGroupLayout,
    skin_layout: wgpu::BindGroupLayout,
    /// Bind group 3 for a morphing draw here: `[unskinned, skinned]` (morphs.rs). Wider than
    /// the forward pass's, because the pre-pass reads last frame's palette and pairs too.
    morph_layouts: [wgpu::BindGroupLayout; 2],
    ao_layout: wgpu::BindGroupLayout,
    contact_layout: wgpu::BindGroupLayout,
    blur_layout: wgpu::BindGroupLayout,
    ssr_layout: wgpu::BindGroupLayout,
    taa_layout: wgpu::BindGroupLayout,
    /// `[opaque, masked]` × [`MotionPath`].
    motion: [[wgpu::RenderPipeline; 5]; 2],
    /// The same, built with `RR_GUIDES` into the three targets more DLSS Ray Reconstruction's
    /// guides need ([`crate::ray_reconstruction`]). Made the first time a frame asks for them
    /// ([`ScreenSpace::ensure_guide_pipelines`]) and dropped with the others on a rebuild.
    guide_motion: Option<[[wgpu::RenderPipeline; 5]; 2]>,
    /// The object id pass's pipelines (Phase 81c): `motion.wgsl` built with `OBJECT_IDS`,
    /// into one R32Uint target over the pre-pass's depth. Made the first time an offline
    /// capture asks for ids ([`ScreenSpace::ensure_object_ids`]), dropped on a rebuild.
    object_id_pipelines: Option<[[wgpu::RenderPipeline; 5]; 2]>,
    /// The object id target and its size, made with the pipelines.
    object_id_target: Option<(u32, u32, wgpu::TextureView)>,
    /// The highlight mask's pipelines (highlight.rs, ADR 0153): the pre-pass's vertex stages
    /// into one R8 target, `[through, visible]` × `[opaque, masked]` × [`MotionPath`]. Made
    /// the first frame an entity is highlighted ([`ScreenSpace::ensure_highlight_mask`]),
    /// dropped on a rebuild.
    highlight_pipelines: Option<[[[wgpu::RenderPipeline; 5]; 2]; 2]>,
    /// The highlight mask and its size, made with the pipelines.
    highlight_target: Option<(u32, u32, wgpu::TextureView)>,
    ao: wgpu::RenderPipeline,
    contact: wgpu::RenderPipeline,
    blur: wgpu::RenderPipeline,
    ssr: wgpu::RenderPipeline,
    taa: wgpu::RenderPipeline,
    sampler: wgpu::Sampler,
    view_buffer: wgpu::Buffer,
    pub view_group: wgpu::BindGroup,
    previous_objects: wgpu::Buffer,
    previous_stride: u64,
    /// The pre-pass object bind group, and the object buffer generation it was made for.
    object_group: Option<(u64, wgpu::BindGroup)>,
    /// Last frame's palettes, laid out as this frame's are, with the generation of the
    /// renderer's palette buffer they were made beside and the group over both.
    previous_skins: Option<(u64, wgpu::Buffer, wgpu::BindGroup)>,
    /// How much of a palette buffer one binding sees, which the morph groups bind too.
    skin_window: u64,
    /// The buffers a per-mesh morph group is built over, kept so that a replacement of any of
    /// them can be noticed and the groups dropped.
    morph_sources: Option<MorphSources>,
    /// One group a (mesh, skinned) pair: the palettes, the pairs and the mesh's delta texture.
    morph_groups: HashMap<(u64, bool), wgpu::BindGroup>,
    targets: Option<Targets>,
    /// 1x1 white: the ambient occlusion forward shading sees when it is off.
    white: wgpu::TextureView,
    /// 1x1 transparent black: the reflections forward shading sees when they are off.
    no_reflections: wgpu::TextureView,
    /// Whether the previous frame's colour is there to be read.
    colour_valid: bool,
    /// Bumped when the targets are recreated (the frame bind group holds the AO view).
    pub generation: u64,
    pub history: MotionHistory,
    history_valid: bool,
    frame: u32,
}

impl ScreenSpace {
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        caps: ScreenCaps,
        shaders: &ScreenShaders<'_>,
        material_layout: &wgpu::BindGroupLayout,
        vertex: &MotionVertexLayouts<'_>,
        cache: Option<&wgpu::PipelineCache>,
    ) -> Self {
        let buffer_entry = |binding, ty, dynamic, visibility| wgpu::BindGroupLayoutEntry {
            binding,
            visibility,
            ty: wgpu::BindingType::Buffer {
                ty,
                has_dynamic_offset: dynamic,
                min_binding_size: None,
            },
            count: None,
        };
        let uniform = wgpu::BufferBindingType::Uniform;
        let ScreenCaps { full, mesh_shaders } = caps;
        let object_type = if full {
            wgpu::BufferBindingType::Storage { read_only: true }
        } else {
            uniform
        };
        let vertex_stage = wgpu::ShaderStages::VERTEX;
        let fragment = wgpu::ShaderStages::FRAGMENT;
        // The GPU-driven path's pre-pass draws through a mesh shader where the adapter has
        // one, and it reads the same view and the same objects, so those two entries are
        // visible to that stage as well. The flag is off on an adapter without the feature:
        // asking for the stage there is a validation error.
        let mesh_stage = if mesh_shaders {
            vertex_stage | wgpu::ShaderStages::MESH
        } else {
            vertex_stage
        };
        let view_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ackee motion view layout"),
            entries: &[buffer_entry(0, uniform, false, mesh_stage)],
        });
        let object_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ackee motion object layout"),
            entries: &[
                buffer_entry(0, object_type, !full, mesh_stage),
                buffer_entry(1, object_type, !full, mesh_stage),
            ],
        });
        // This frame's palettes and last frame's, both at the renderer's skin stride. They are
        // storage blocks wherever the objects are, for the same reason: a character's palette
        // is larger than a uniform block a WebGL2-class device promises.
        let skin_type = crate::renderer::skin_binding_type(full);
        let skin_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ackee motion skin layout"),
            entries: &[
                buffer_entry(0, skin_type, true, vertex_stage),
                buffer_entry(1, skin_type, true, vertex_stage),
            ],
        });
        let morph_layouts = [false, true].map(|skinned| {
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("ackee motion morph layout"),
                entries: &crate::morphs::motion_morph_layout_entries(full, skinned),
            })
        });
        let texture = |binding, sample_type| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: fragment,
            ty: wgpu::BindingType::Texture {
                sample_type,
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let float = wgpu::TextureSampleType::Float { filterable: true };
        let depth = wgpu::TextureSampleType::Float { filterable: false };
        let ao_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ackee ao layout"),
            entries: &[buffer_entry(0, uniform, false, fragment), texture(1, depth)],
        });
        let contact_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ackee contact shadows layout"),
            entries: &[buffer_entry(0, uniform, false, fragment), texture(1, depth)],
        });
        let blur_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ackee ao blur layout"),
            entries: &[
                buffer_entry(0, uniform, false, fragment),
                texture(1, depth),
                texture(2, float),
            ],
        });
        let ssr_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ackee reflections layout"),
            entries: &[
                buffer_entry(0, uniform, false, fragment),
                texture(1, depth),
                texture(2, float),
                texture(3, float),
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: fragment,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                // The pre-pass normals and roughness.
                texture(5, float),
            ],
        });
        let taa_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ackee taa layout"),
            entries: &[
                buffer_entry(0, uniform, false, fragment),
                texture(1, float),
                texture(2, float),
                texture(3, float),
                texture(4, depth),
                wgpu::BindGroupLayoutEntry {
                    binding: 5,
                    visibility: fragment,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                // The reflected image's motion, and the normals for their roughness.
                texture(6, float),
                texture(7, float),
            ],
        });
        let view_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ackee motion view"),
            size: size_of::<MotionView>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let view_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ackee motion view"),
            layout: &view_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: view_buffer.as_entire_binding(),
            }],
        });
        let alignment = u64::from(device.limits().min_uniform_buffer_offset_alignment);
        let previous_stride = ((OBJECT_CHUNK * 64) as u64).div_ceil(alignment) * alignment;
        let white = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("ackee no ambient occlusion"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: AO_FORMAT,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        queue.write_texture(
            white.as_image_copy(),
            &[255],
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(1),
                rows_per_image: None,
            },
            wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
        // What the forward shader reads where reflections are off: no colour, no confidence.
        let empty = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("ackee no reflections"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: REFLECTION_FORMAT,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        queue.write_texture(
            empty.as_image_copy(),
            &[0; 8],
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(8),
                rows_per_image: None,
            },
            wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("ackee history sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let pipelines = Pipelines::new(
            device,
            shaders,
            [&view_layout, material_layout, &object_layout, &skin_layout],
            &morph_layouts,
            [
                &ao_layout,
                &contact_layout,
                &blur_layout,
                &ssr_layout,
                &taa_layout,
            ],
            vertex,
            cache,
        );
        Self {
            full,
            packed_depth: shaders.packed_depth,
            // The stand-in until the first pre-pass replaces it. It carries the usage the real
            // one will have, because virtual geometry's motion pass binds whatever is here and
            // a frame with no pre-pass in it never gets as far as replacing this.
            previous_objects: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("ackee previous objects"),
                size: 64,
                usage: if full {
                    wgpu::BufferUsages::STORAGE
                } else {
                    wgpu::BufferUsages::UNIFORM
                } | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            previous_stride,
            view_layout,
            object_layout,
            skin_layout,
            morph_layouts,
            ao_layout,
            contact_layout,
            blur_layout,
            ssr_layout,
            taa_layout,
            motion: pipelines.motion,
            guide_motion: None,
            object_id_pipelines: None,
            object_id_target: None,
            highlight_pipelines: None,
            highlight_target: None,
            ao: pipelines.ao,
            contact: pipelines.contact,
            blur: pipelines.blur,
            ssr: pipelines.ssr,
            taa: pipelines.taa,
            sampler,
            view_buffer,
            view_group,
            object_group: None,
            previous_skins: None,
            skin_window: 0,
            morph_sources: None,
            morph_groups: HashMap::new(),
            targets: None,
            white: white.create_view(&Default::default()),
            no_reflections: empty.create_view(&Default::default()),
            colour_valid: false,
            generation: 0,
            history: MotionHistory::default(),
            history_valid: false,
            frame: 0,
        }
    }

    /// Whether depth is packed into 8-bit channels (see [`ScreenShaders::packed_depth`]).
    pub fn packed_depth(&self) -> bool {
        self.packed_depth
    }

    /// Rebuilds the pipelines from new shaders with the same depth packing.
    pub fn rebuild_pipelines(
        &mut self,
        device: &wgpu::Device,
        shaders: &ScreenShaders<'_>,
        material_layout: &wgpu::BindGroupLayout,
        vertex: &MotionVertexLayouts<'_>,
        cache: Option<&wgpu::PipelineCache>,
    ) {
        let pipelines = Pipelines::new(
            device,
            shaders,
            [
                &self.view_layout,
                material_layout,
                &self.object_layout,
                &self.skin_layout,
            ],
            &self.morph_layouts,
            [
                &self.ao_layout,
                &self.contact_layout,
                &self.blur_layout,
                &self.ssr_layout,
                &self.taa_layout,
            ],
            vertex,
            cache,
        );
        self.motion = pipelines.motion;
        // Built from the old shaders; the next frame that wants them builds them from these.
        self.guide_motion = None;
        self.object_id_pipelines = None;
        self.highlight_pipelines = None;
        self.ao = pipelines.ao;
        self.blur = pipelines.blur;
        self.taa = pipelines.taa;
    }

    /// The clip-space offset for this frame's jitter: a Halton (2, 3) point within the pixel.
    /// The frame counter the temporal effects seed themselves from. It advances once a frame
    /// and is reset with the history, so a replay of the same frames repeats.
    pub fn frame_counter(&self) -> u32 {
        self.frame
    }

    pub fn jitter(&self, width: u32, height: u32) -> Vec2 {
        self.jitter_in(width, height, JITTER_PHASES)
    }

    /// The same, from a Halton sequence `phases` long: an upscaler drawing below the output
    /// needs more positions than TAA's eight to cover each output pixel.
    pub fn jitter_in(&self, width: u32, height: u32, phases: u32) -> Vec2 {
        let index = self.frame % phases.max(1) + 1;
        let offset = Vec2::new(halton(index, 2), halton(index, 3)) - Vec2::splat(0.5);
        offset * Vec2::new(2.0 / width as f32, 2.0 / height as f32)
    }

    /// After an upscaled frame: the jitter advances, and TAA's own history is left as it was,
    /// since TAA did not run.
    pub fn advance_frame(&mut self) {
        self.frame = self.frame.wrapping_add(1);
    }

    /// The motion vectors as a texture, for the upscaler.
    pub fn velocity_texture(&self) -> &wgpu::Texture {
        self.velocity_view().texture()
    }

    /// The pre-pass depth as a texture, for the upscaler.
    pub fn depth_texture(&self) -> &wgpu::Texture {
        self.depth_view().texture()
    }

    /// Forgets the history (after a cut, a tier change or turning TAA on).
    pub fn reset_history(&mut self) {
        self.history = MotionHistory::default();
        self.history_valid = false;
    }

    /// Creates the size-dependent textures. Returns whether they changed.
    pub fn ensure_targets(&mut self, device: &wgpu::Device, width: u32, height: u32) -> bool {
        if self
            .targets
            .as_ref()
            .is_some_and(|t| (t.width, t.height) == (width, height))
        {
            return false;
        }
        let texture = |label, width: u32, height: u32, format, usage| {
            device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some(label),
                    size: wgpu::Extent3d {
                        width: width.max(1),
                        height: height.max(1),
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
        use wgpu::TextureUsages as U;
        // Every target allows copies, so the frame debugger can show it as a pass left it
        // (Phase 47c); a copy usage changes nothing a pass draws.
        let (half_width, half_height) = (width.div_ceil(2), height.div_ceil(2));
        // Sampled too: a frame whose forward pass tests against it hands it on as the frame's
        // depth (`Renderer::set_depth_reuse`), which the fog's beams read.
        let depth_buffer = texture(
            "ackee pre-pass depth buffer",
            width,
            height,
            DEPTH_FORMAT,
            U::RENDER_ATTACHMENT | U::TEXTURE_BINDING | U::COPY_SRC,
        );
        // Both are copied into the upscaler's pool while dynamic resolution runs.
        let depth = texture(
            "ackee scene depth",
            width,
            height,
            depth_copy_format(self.packed_depth),
            U::RENDER_ATTACHMENT | U::TEXTURE_BINDING | U::COPY_SRC,
        );
        let velocity = texture(
            "ackee motion vectors",
            width,
            height,
            VELOCITY_FORMAT,
            U::RENDER_ATTACHMENT | U::TEXTURE_BINDING | U::COPY_SRC,
        );
        let normal = texture(
            "ackee normals and roughness",
            width,
            height,
            NORMAL_FORMAT,
            U::RENDER_ATTACHMENT | U::TEXTURE_BINDING | U::COPY_SRC,
        );
        let scatter = texture(
            "ackee scatter albedo",
            width,
            height,
            SCATTER_FORMAT,
            U::RENDER_ATTACHMENT | U::TEXTURE_BINDING | U::COPY_SRC,
        );
        let ao_raw = texture(
            "ackee ambient occlusion (noisy)",
            half_width,
            half_height,
            AO_FORMAT,
            U::RENDER_ATTACHMENT | U::TEXTURE_BINDING | U::COPY_SRC,
        );
        let ao = texture(
            "ackee ambient occlusion",
            half_width,
            half_height,
            AO_FORMAT,
            U::RENDER_ATTACHMENT | U::TEXTURE_BINDING | U::COPY_SRC,
        );
        let contact = texture(
            "ackee contact shadows",
            width,
            height,
            AO_FORMAT,
            U::RENDER_ATTACHMENT | U::TEXTURE_BINDING | U::COPY_SRC,
        );
        let output = texture(
            "ackee taa output",
            width,
            height,
            crate::post::HDR_FORMAT,
            U::RENDER_ATTACHMENT | U::COPY_SRC,
        );
        let history = texture(
            "ackee taa history",
            width,
            height,
            crate::post::HDR_FORMAT,
            U::TEXTURE_BINDING | U::COPY_DST,
        );
        let uniform = |label, size| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        let reflections = texture(
            "ackee reflections",
            half_width,
            half_height,
            REFLECTION_FORMAT,
            U::RENDER_ATTACHMENT | U::TEXTURE_BINDING | U::COPY_SRC,
        );
        // The finished colour of the previous frame, which the reflections read: a forward
        // renderer has nothing else to reflect.
        let previous_colour = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("ackee previous colour"),
            size: wgpu::Extent3d {
                width: width.max(1),
                height: height.max(1),
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: crate::post::HDR_FORMAT,
            usage: U::TEXTURE_BINDING | U::COPY_DST,
            view_formats: &[],
        });
        let ao_params = uniform("ackee ao params", size_of::<AoParams>() as u64);
        let contact_params = uniform(
            "ackee contact shadow params",
            size_of::<ContactParams>() as u64,
        );
        let ssr_params = uniform("ackee reflection params", size_of::<SsrParams>() as u64);
        let taa_params = uniform("ackee taa params", size_of::<TaaParams>() as u64);
        let previous_colour_view = previous_colour.create_view(&Default::default());
        let ssr_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ackee reflections"),
            layout: &self.ssr_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: ssr_params.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&depth),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&previous_colour_view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&velocity),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::TextureView(&normal),
                },
            ],
        });
        let ao_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ackee ao"),
            layout: &self.ao_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: ao_params.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&depth),
                },
            ],
        });
        let contact_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ackee contact shadows"),
            layout: &self.contact_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: contact_params.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&depth),
                },
            ],
        });
        let blur_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ackee ao blur"),
            layout: &self.blur_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: ao_params.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&depth),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&ao_raw),
                },
            ],
        });
        self.targets = Some(Targets {
            width,
            height,
            depth_buffer,
            depth,
            velocity,
            normal,
            scatter,
            ao_raw,
            ao,
            contact,
            output,
            history,
            reflections,
            previous_colour,
            previous_colour_view,
            ao_params,
            contact_params,
            ssr_params,
            taa_params,
            ao_group,
            blur_group,
            contact_group,
            ssr_group,
        });
        self.history_valid = false;
        self.colour_valid = false;
        self.generation += 1;
        true
    }

    /// The reflections the forward pass blends into its specular; nothing when they are off.
    pub fn reflection_view(&self, enabled: bool) -> &wgpu::TextureView {
        match (&self.targets, enabled) {
            (Some(targets), true) => &targets.reflections,
            _ => &self.no_reflections,
        }
    }

    /// Writes the reflection parameters, and says whether the pass is worth running: it reads
    /// the previous frame, so the first frame after a resize has nothing to read.
    pub fn prepare_reflections(
        &self,
        queue: &wgpu::Queue,
        projection: &Mat4,
        view_proj: &Mat4,
        settings: crate::post::Reflections,
    ) {
        let targets = self.targets.as_ref().expect("targets are created first");
        let params = SsrParams {
            inverse_projection: projection.inverse().to_cols_array_2d(),
            projection: projection.to_cols_array_2d(),
            // The view alone: what the projection did to it, undone.
            view: (projection.inverse() * *view_proj).to_cols_array_2d(),
            frame: [self.frame as f32, 0.0, 0.0, 0.0],
            settings: [
                settings.steps.clamp(8, 256) as f32,
                settings.thickness.max(0.01),
                settings.reach.max(0.1),
                f32::from(u8::from(self.colour_valid)),
            ],
            texel: [
                1.0 / targets.width.div_ceil(2) as f32,
                1.0 / targets.height.div_ceil(2) as f32,
                targets.width as f32,
                targets.height as f32,
            ],
        };
        queue.write_buffer(&targets.ssr_params, 0, bytemuck::bytes_of(&params));
    }

    /// Traces the reflections from the depth pre-pass and the previous frame's colour.
    pub fn run_reflections(&self, encoder: &mut wgpu::CommandEncoder) {
        let targets = self.targets.as_ref().expect("targets are created first");
        fullscreen(encoder, &targets.reflections, &self.ssr, &targets.ssr_group);
    }

    /// The copy of the previous frame the reflections read, which the frame graph imports so
    /// that the pass filling it counts as work.
    pub fn previous_colour_view(&self) -> &wgpu::TextureView {
        match &self.targets {
            Some(targets) => &targets.previous_colour_view,
            None => &self.no_reflections,
        }
    }

    /// Whether the previous frame's colour has been kept, so reflections can read it.
    pub fn set_colour_valid(&mut self) {
        self.colour_valid = self.targets.is_some();
    }

    /// Keeps the lit frame for the next one's reflections to read. Call `set_colour_valid`
    /// once the commands are submitted.
    pub fn keep_colour(&self, encoder: &mut wgpu::CommandEncoder, hdr: &wgpu::Texture) {
        let Some(targets) = self.targets.as_ref() else {
            return;
        };
        encoder.copy_texture_to_texture(
            hdr.as_image_copy(),
            targets.previous_colour.as_image_copy(),
            wgpu::Extent3d {
                width: targets.width,
                height: targets.height,
                depth_or_array_layers: 1,
            },
        );
    }

    /// The ambient occlusion the forward pass multiplies ambient light by.
    pub fn ao_view(&self, enabled: bool) -> &wgpu::TextureView {
        match (&self.targets, enabled) {
            (Some(targets), true) => &targets.ao,
            _ => &self.white,
        }
    }

    /// The main light's contact shadows, or white where they are off.
    pub fn contact_view(&self, enabled: bool) -> &wgpu::TextureView {
        match (&self.targets, enabled) {
            (Some(targets), true) => &targets.contact,
            _ => &self.white,
        }
    }

    /// The pre-pass depth as a readable float texture.
    pub fn depth_view(&self) -> &wgpu::TextureView {
        &self
            .targets
            .as_ref()
            .expect("targets are created first")
            .depth
    }

    /// The size the pre-pass's targets were made at, once they are.
    pub fn target_size(&self) -> Option<(u32, u32)> {
        self.targets.as_ref().map(|t| (t.width, t.height))
    }

    pub fn depth_buffer_view(&self) -> &wgpu::TextureView {
        &self
            .targets
            .as_ref()
            .expect("targets are created first")
            .depth_buffer
    }

    pub fn velocity_view(&self) -> &wgpu::TextureView {
        &self
            .targets
            .as_ref()
            .expect("targets are created first")
            .velocity
    }

    /// The pre-pass's octahedral normal and roughness.
    pub fn normal_view(&self) -> &wgpu::TextureView {
        &self
            .targets
            .as_ref()
            .expect("targets are created first")
            .normal
    }

    /// The pre-pass's scatter albedo: the root of what a scattering surface was shaded with.
    pub fn scatter_view(&self) -> &wgpu::TextureView {
        &self
            .targets
            .as_ref()
            .expect("targets are created first")
            .scatter
    }

    pub fn ao_target(&self) -> &wgpu::TextureView {
        &self.targets.as_ref().expect("targets are created first").ao
    }

    /// The layout of [`Self::view_group`].
    /// The pre-pass object group's layout: this frame's objects and last frame's models,
    /// which is what a motion vector is the difference of. The meshlet path's own pre-pass
    /// pipelines bind the same group, so they need the same layout.
    pub fn object_layout(&self) -> &wgpu::BindGroupLayout {
        &self.object_layout
    }

    pub fn view_layout(&self) -> &wgpu::BindGroupLayout {
        &self.view_layout
    }

    /// The pre-pass depth copy's format.
    pub fn depth_copy_format(&self) -> wgpu::TextureFormat {
        depth_copy_format(self.packed_depth)
    }

    pub fn motion_pipeline(&self, masked: bool, path: MotionPath) -> &wgpu::RenderPipeline {
        &self.motion[usize::from(masked)][path as usize]
    }

    /// One of a material graph's pre-pass pipelines (Phase 74): `module` is its own copy of
    /// `motion.wgsl`, built with `MATERIAL_GRAPH`, against the pre-pass's own layouts.
    pub(crate) fn graph_motion_pipeline(
        &self,
        device: &wgpu::Device,
        module: &wgpu::ShaderModule,
        material_layout: &wgpu::BindGroupLayout,
        cache: Option<&wgpu::PipelineCache>,
        masked: bool,
        path: MotionPath,
    ) -> wgpu::RenderPipeline {
        let vertex = crate::renderer::motion_vertex_layouts();
        motion_pipeline_set(
            device,
            module,
            [
                &self.view_layout,
                material_layout,
                &self.object_layout,
                &self.skin_layout,
            ],
            &self.morph_layouts,
            &vertex,
            &motion_targets(self.packed_depth),
            MotionPipelineKind::Motion,
            cache,
            &[(masked, path)],
        )
        .pop()
        .expect("one pipeline")
    }

    /// Builds the pre-pass pipelines that also write DLSS Ray Reconstruction's guides, unless
    /// they are built. `source` is `motion.wgsl` preprocessed with `RR_GUIDES` beside the
    /// tier's defines.
    pub fn ensure_guide_pipelines(
        &mut self,
        device: &wgpu::Device,
        source: &str,
        material_layout: &wgpu::BindGroupLayout,
        vertex: &MotionVertexLayouts<'_>,
        cache: Option<&wgpu::PipelineCache>,
    ) {
        if self.guide_motion.is_some() {
            return;
        }
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("ackee motion shader with ray reconstruction guides"),
            source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(source)),
        });
        let targets = guide_motion_targets(self.packed_depth);
        self.guide_motion = Some(motion_pipelines(
            device,
            &module,
            [
                &self.view_layout,
                material_layout,
                &self.object_layout,
                &self.skin_layout,
            ],
            &self.morph_layouts,
            vertex,
            &targets,
            cache,
        ));
    }

    /// The pre-pass pipeline that also writes Ray Reconstruction's guides, once
    /// [`ScreenSpace::ensure_guide_pipelines`] has built it.
    pub fn guide_motion_pipeline(
        &self,
        masked: bool,
        path: MotionPath,
    ) -> Option<&wgpu::RenderPipeline> {
        self.guide_motion
            .as_ref()
            .map(|pipelines| &pipelines[usize::from(masked)][path as usize])
    }

    /// Builds the object id pass's pipelines from `source` (`motion.wgsl` with `OBJECT_IDS`)
    /// and its target at the pre-pass's size, unless they are already there (Phase 81c).
    pub fn ensure_object_ids(
        &mut self,
        device: &wgpu::Device,
        source: &str,
        material_layout: &wgpu::BindGroupLayout,
        vertex: &MotionVertexLayouts<'_>,
        cache: Option<&wgpu::PipelineCache>,
    ) {
        if self.object_id_pipelines.is_none() {
            let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("ackee object id shader"),
                source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(source)),
            });
            let targets = [Some(wgpu::ColorTargetState {
                format: OBJECT_ID_FORMAT,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })];
            self.object_id_pipelines = Some(motion_like_pipelines(
                device,
                &module,
                [
                    &self.view_layout,
                    material_layout,
                    &self.object_layout,
                    &self.skin_layout,
                ],
                &self.morph_layouts,
                vertex,
                &targets,
                MotionPipelineKind::ObjectIds,
                cache,
            ));
        }
        let Some((width, height)) = self.target_size() else {
            return;
        };
        if self
            .object_id_target
            .as_ref()
            .is_some_and(|(w, h, _)| (*w, *h) == (width, height))
        {
            return;
        }
        let view = device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("ackee object ids"),
                size: wgpu::Extent3d {
                    width: width.max(1),
                    height: height.max(1),
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: OBJECT_ID_FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            })
            .create_view(&Default::default());
        self.object_id_target = Some((width, height, view));
    }

    /// Builds the highlight mask's pipelines from `source` (`motion.wgsl` as the pre-pass has
    /// it) and its target at the pre-pass's size, unless they are already there. Says whether
    /// the target is a new one, which the pass that reads it has to be told.
    pub fn ensure_highlight_mask(
        &mut self,
        device: &wgpu::Device,
        source: &str,
        material_layout: &wgpu::BindGroupLayout,
        vertex: &MotionVertexLayouts<'_>,
        cache: Option<&wgpu::PipelineCache>,
    ) -> bool {
        if self.highlight_pipelines.is_none() {
            let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("ackee highlight mask shader"),
                source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(source)),
            });
            // The fragment stage writes one; what lands in the mask is the blend constant,
            // which the pass sets to each draw's code.
            let constant = wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::Constant,
                dst_factor: wgpu::BlendFactor::Zero,
                operation: wgpu::BlendOperation::Add,
            };
            let targets = [Some(wgpu::ColorTargetState {
                format: crate::highlight::HIGHLIGHT_MASK_FORMAT,
                blend: Some(wgpu::BlendState {
                    color: constant,
                    alpha: constant,
                }),
                write_mask: wgpu::ColorWrites::ALL,
            })];
            let layouts = [
                &self.view_layout,
                material_layout,
                &self.object_layout,
                &self.skin_layout,
            ];
            let build = |kind| {
                motion_like_pipelines(
                    device,
                    &module,
                    layouts,
                    &self.morph_layouts,
                    vertex,
                    &targets,
                    kind,
                    cache,
                )
            };
            self.highlight_pipelines = Some([
                build(MotionPipelineKind::HighlightThrough),
                build(MotionPipelineKind::HighlightVisible),
            ]);
        }
        let Some((width, height)) = self.target_size() else {
            return false;
        };
        if self
            .highlight_target
            .as_ref()
            .is_some_and(|(w, h, _)| (*w, *h) == (width, height))
        {
            return false;
        }
        let view = device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("ackee highlight mask"),
                size: wgpu::Extent3d {
                    width: width.max(1),
                    height: height.max(1),
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: crate::highlight::HIGHLIGHT_MASK_FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
            .create_view(&Default::default());
        self.highlight_target = Some((width, height, view));
        true
    }

    /// The highlight mask's pipeline for a draw: the one with no depth test, or (`visible`)
    /// the one over the pre-pass's depth. Once [`ScreenSpace::ensure_highlight_mask`] has
    /// built them.
    pub fn highlight_pipeline(
        &self,
        visible: bool,
        masked: bool,
        path: MotionPath,
    ) -> Option<&wgpu::RenderPipeline> {
        self.highlight_pipelines
            .as_ref()
            .map(|pipelines| &pipelines[usize::from(visible)][usize::from(masked)][path as usize])
    }

    /// The highlight mask, where it is made at the pre-pass's size.
    pub fn highlight_mask_view(&self) -> Option<&wgpu::TextureView> {
        let (width, height, view) = self.highlight_target.as_ref()?;
        (self.target_size() == Some((*width, *height))).then_some(view)
    }

    /// The object id pass's pipeline for a draw, once [`ScreenSpace::ensure_object_ids`] has
    /// built it.
    pub fn object_id_pipeline(
        &self,
        masked: bool,
        path: MotionPath,
    ) -> Option<&wgpu::RenderPipeline> {
        self.object_id_pipelines
            .as_ref()
            .map(|pipelines| &pipelines[usize::from(masked)][path as usize])
    }

    /// The object id target, where it is made at the pre-pass's size.
    pub fn object_id_view(&self) -> Option<&wgpu::TextureView> {
        let (width, height, view) = self.object_id_target.as_ref()?;
        (self.target_size() == Some((*width, *height))).then_some(view)
    }

    /// Whether the guide pipelines exist, for the test that nothing of Ray Reconstruction is
    /// made in a frame without it.
    pub fn has_guide_pipelines(&self) -> bool {
        self.guide_motion.is_some()
    }

    /// Uploads the frame's pre-pass data: the view, last frame's model matrices (indexed like
    /// the objects) and joint palettes (at the skin stride).
    #[allow(
        clippy::too_many_arguments,
        reason = "the pre-pass shares the renderer's buffers"
    )]
    pub fn prepare_motion(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        view: &MotionView,
        objects: &ObjectBuffers,
        previous_models: &[Mat4],
        skin: MotionSkins<'_>,
        previous_joints: &[u8],
        // This frame's morph pairs and last frame's, which the morphing paths subtract.
        morph_pairs: (&wgpu::Buffer, &wgpu::Buffer),
    ) {
        queue.write_buffer(&self.view_buffer, 0, bytemuck::bytes_of(view));

        // Last frame's model matrices, laid out like the objects: one array (Full) or chunks.
        let size = if self.full {
            (objects.capacity() * 64) as u64
        } else {
            objects.capacity().div_ceil(OBJECT_CHUNK) as u64 * self.previous_stride
        };
        let stale = self
            .object_group
            .as_ref()
            .is_none_or(|(generation, _)| *generation != objects.generation());
        if stale || self.previous_objects.size() < size {
            use wgpu::BufferUsages as U;
            self.previous_objects = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("ackee previous objects"),
                size: size.max(64),
                usage: if self.full { U::STORAGE } else { U::UNIFORM } | U::COPY_DST,
                mapped_at_creation: false,
            });
            let chunk =
                |bytes: u64| (!self.full).then(|| wgpu::BufferSize::new(bytes).expect("non-zero"));
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("ackee motion objects"),
                layout: &self.object_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                            buffer: objects.buffer(),
                            offset: 0,
                            size: chunk(objects.chunk_bytes()),
                        }),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                            buffer: &self.previous_objects,
                            offset: 0,
                            size: chunk((OBJECT_CHUNK * 64) as u64),
                        }),
                    },
                ],
            });
            self.object_group = Some((objects.generation(), group));
        }
        if !previous_models.is_empty() {
            let mut bytes = if self.full {
                vec![0u8; previous_models.len() * 64]
            } else {
                vec![
                    0u8;
                    previous_models.len().div_ceil(OBJECT_CHUNK) * self.previous_stride as usize
                ]
            };
            for (i, model) in previous_models.iter().enumerate() {
                let at = if self.full {
                    i * 64
                } else {
                    i / OBJECT_CHUNK * self.previous_stride as usize + i % OBJECT_CHUNK * 64
                };
                bytes[at..at + 64].copy_from_slice(bytemuck::bytes_of(&model.to_cols_array()));
            }
            queue.write_buffer(&self.previous_objects, 0, &bytes);
        }

        let skin_buffer = skin.buffer;
        if self
            .previous_skins
            .as_ref()
            .is_none_or(|(generation, ..)| *generation != skin.generation)
        {
            let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("ackee previous skins"),
                size: skin.bytes,
                usage: crate::renderer::skin_buffer_usage(self.full),
                mapped_at_creation: false,
            });
            let palette = wgpu::BufferSize::new(skin.window);
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("ackee motion skins"),
                layout: &self.skin_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                            buffer: skin_buffer,
                            offset: 0,
                            size: palette,
                        }),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                            buffer: &buffer,
                            offset: 0,
                            size: palette,
                        }),
                    },
                ],
            });
            self.previous_skins = Some((skin.generation, buffer, group));
            self.skin_window = skin.window;
        }
        if !previous_joints.is_empty() {
            let (_, buffer, _) = self.previous_skins.as_ref().expect("created above");
            queue.write_buffer(buffer, 0, previous_joints);
        }

        // A morphing draw's group here holds all four buffers at once, so replacing any one of
        // them takes every group with it. Comparing them is cheaper than threading a flag
        // through from wherever each of them was regrown.
        let (_, previous_skin, _) = self.previous_skins.as_ref().expect("created above");
        let sources = MorphSources {
            skin: skin_buffer.clone(),
            previous_skin: previous_skin.clone(),
            pairs: morph_pairs.0.clone(),
            previous_pairs: morph_pairs.1.clone(),
        };
        if self.morph_sources.as_ref() != Some(&sources) {
            self.morph_sources = Some(sources);
            self.morph_groups.clear();
        }
    }

    /// Builds the pre-pass's bind group 3 for one morphing mesh, unless it is cached.
    ///
    /// The renderer calls this for every morphing draw of the frame before it records, because
    /// recording holds the pools these are looked up beside.
    pub fn ensure_morph_group(
        &mut self,
        device: &wgpu::Device,
        mesh: u64,
        skinned: bool,
        deltas: &wgpu::TextureView,
    ) {
        let key = (mesh, skinned);
        if self.morph_groups.contains_key(&key) {
            return;
        }
        let Some(sources) = self.morph_sources.as_ref() else {
            return;
        };
        let palette = wgpu::BufferSize::new(self.skin_window);
        let pairs = wgpu::BufferSize::new(crate::morphs::MORPH_PAIRS_BYTES);
        let block = |binding, buffer, size| wgpu::BindGroupEntry {
            binding,
            resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                buffer,
                offset: 0,
                size,
            }),
        };
        let mut entries = Vec::with_capacity(5);
        if skinned {
            entries.push(block(0, &sources.skin, palette));
            entries.push(block(1, &sources.previous_skin, palette));
        }
        entries.push(block(2, &sources.pairs, pairs));
        entries.push(block(3, &sources.previous_pairs, pairs));
        entries.push(wgpu::BindGroupEntry {
            binding: 4,
            resource: wgpu::BindingResource::TextureView(deltas),
        });
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ackee motion morph group"),
            layout: &self.morph_layouts[usize::from(skinned)],
            entries: &entries,
        });
        self.morph_groups.insert(key, group);
    }

    /// The pre-pass's group 3 for a morphing draw, where one was built for it.
    pub fn morph_group(&self, mesh: u64, skinned: bool) -> Option<&wgpu::BindGroup> {
        self.morph_groups.get(&(mesh, skinned))
    }

    /// Forgets one mesh's morph groups, for a mesh replaced in place: the group holds the delta
    /// texture of the shapes the mesh used to have.
    pub fn invalidate_morph_mesh(&mut self, mesh: u64) {
        self.morph_groups.retain(|(held, _), _| *held != mesh);
    }

    /// The pre-pass object bind group and the dynamic offsets for an object's chunk.
    pub fn object_group(
        &self,
        objects: &ObjectBuffers,
        object: u32,
    ) -> (&wgpu::BindGroup, Vec<u32>, u32) {
        let (offset, instance) = objects.locate(object);
        let offsets = match offset {
            Some(offset) => {
                let chunk = u64::from(object) / OBJECT_CHUNK as u64;
                vec![offset, (chunk * self.previous_stride) as u32]
            }
            None => Vec::new(),
        };
        let (_, group) = self.object_group.as_ref().expect("prepared first");
        (group, offsets, instance)
    }

    /// Last frame's model matrices, and the object generation they were made for.
    ///
    /// Virtual geometry's motion pass binds them in a group of its own: it is a full-screen
    /// pass over the visibility buffer, and the pre-pass's own object group is visible to the
    /// vertex stage alone.
    pub fn previous_models(&self) -> (&wgpu::Buffer, u64) {
        (
            &self.previous_objects,
            self.object_group.as_ref().map_or(0, |(g, _)| *g),
        )
    }

    pub fn skin_group(&self) -> &wgpu::BindGroup {
        &self.previous_skins.as_ref().expect("prepared first").2
    }

    /// Writes the ambient occlusion parameters for this frame's projection.
    pub fn prepare_ao(
        &self,
        queue: &wgpu::Queue,
        projection: &Mat4,
        settings: crate::post::AmbientOcclusion,
    ) {
        let targets = self.targets.as_ref().expect("targets are created first");
        let half_height = targets.height.div_ceil(2) as f32;
        let params = AoParams {
            inverse_projection: projection.inverse().to_cols_array_2d(),
            settings: [
                // Pixels per unit at 1 m: the projection scale times half the target height.
                projection.y_axis.y * half_height * 0.5,
                settings.radius.max(0.01),
                settings.intensity.max(0.0),
                0.0,
            ],
            texel: [
                1.0 / targets.width.div_ceil(2) as f32,
                1.0 / half_height,
                targets.width as f32,
                targets.height as f32,
            ],
        };
        queue.write_buffer(&targets.ao_params, 0, bytemuck::bytes_of(&params));
    }

    /// Ambient occlusion from the depth pre-pass, then the blur.
    pub fn run_ao(&self, encoder: &mut wgpu::CommandEncoder) {
        let targets = self.targets.as_ref().expect("targets are created first");
        fullscreen(encoder, &targets.ao_raw, &self.ao, &targets.ao_group);
        fullscreen(encoder, &targets.ao, &self.blur, &targets.blur_group);
    }

    /// Writes the contact march's parameters: where the light is in view space, and how far
    /// and how finely to walk towards it.
    pub fn prepare_contact(
        &self,
        queue: &wgpu::Queue,
        projection: &Mat4,
        view: &Mat4,
        light_direction: Vec3,
        settings: crate::shadows::ShadowSettings,
    ) {
        let targets = self.targets.as_ref().expect("targets are created first");
        // The light travels a direction, not a position, so the view's rotation is all of it.
        let in_view = view.transform_vector3(light_direction).normalize_or_zero();
        let params = ContactParams {
            inverse_projection: projection.inverse().to_cols_array_2d(),
            projection: projection.to_cols_array_2d(),
            light_direction: in_view.extend(0.0).to_array(),
            settings: [
                CONTACT_DISTANCE,
                CONTACT_THICKNESS,
                CONTACT_STEPS,
                f32::from(u8::from(settings.contact)),
            ],
            texel: [
                1.0 / targets.width as f32,
                1.0 / targets.height as f32,
                targets.width as f32,
                targets.height as f32,
            ],
        };
        queue.write_buffer(&targets.contact_params, 0, bytemuck::bytes_of(&params));
    }

    /// The contact march, over the whole frame.
    pub fn run_contact(&self, encoder: &mut wgpu::CommandEncoder) {
        let targets = self.targets.as_ref().expect("targets are created first");
        fullscreen(
            encoder,
            &targets.contact,
            &self.contact,
            &targets.contact_group,
        );
    }

    /// Writes the TAA parameters: the camera's reprojection and whether history exists.
    ///
    /// `mirror_roughness` is the roughness below which a surface shows a traced reflection, or
    /// zero when nothing is tracing them: under it, the resolve looks for a pixel's history
    /// where the reflection in it was as well as where the surface was.
    pub fn prepare_taa(&self, queue: &wgpu::Queue, current: &Mat4, mirror_roughness: f32) {
        let targets = self.targets.as_ref().expect("targets are created first");
        let previous = self.history.view_proj.unwrap_or(*current);
        let params = TaaParams {
            reprojection: (previous * current.inverse()).to_cols_array_2d(),
            settings: [
                f32::from(u8::from(self.history_valid)),
                TAA_FEEDBACK,
                mirror_roughness.max(0.0),
                0.0,
            ],
        };
        queue.write_buffer(&targets.taa_params, 0, bytemuck::bytes_of(&params));
    }

    /// Resolves `hdr` against the history and writes the result back into `hdr` and the history.
    ///
    /// `reflection_motion` is how the image in each traced reflection moved since last frame
    /// (`ray_reflections.rs`), where reflections were traced this frame.
    pub fn run_taa(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        hdr: &wgpu::TextureView,
        reflection_motion: Option<&wgpu::TextureView>,
    ) {
        let targets = self.targets.as_ref().expect("targets are created first");
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ackee taa"),
            layout: &self.taa_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: targets.taa_params.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(hdr),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&targets.history),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&targets.velocity),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(&targets.depth),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: wgpu::BindingResource::TextureView(
                        reflection_motion.unwrap_or(&self.no_reflections),
                    ),
                },
                wgpu::BindGroupEntry {
                    binding: 7,
                    resource: wgpu::BindingResource::TextureView(&targets.normal),
                },
            ],
        });
        fullscreen(encoder, &targets.output, &self.taa, &group);
        let size = wgpu::Extent3d {
            width: targets.width,
            height: targets.height,
            depth_or_array_layers: 1,
        };
        let source = targets.output.texture().as_image_copy();
        encoder.copy_texture_to_texture(source, hdr.texture().as_image_copy(), size);
        encoder.copy_texture_to_texture(source, targets.history.texture().as_image_copy(), size);
    }

    /// After a TAA frame: the history is valid and the jitter advances.
    pub fn finish_taa_frame(&mut self) {
        self.history_valid = true;
        self.frame = self.frame.wrapping_add(1);
    }
}

struct Pipelines {
    motion: [[wgpu::RenderPipeline; 5]; 2],
    ao: wgpu::RenderPipeline,
    contact: wgpu::RenderPipeline,
    blur: wgpu::RenderPipeline,
    ssr: wgpu::RenderPipeline,
    taa: wgpu::RenderPipeline,
}

impl Pipelines {
    fn new(
        device: &wgpu::Device,
        shaders: &ScreenShaders<'_>,
        [view, material, object, skin]: [&wgpu::BindGroupLayout; 4],
        morph: &[wgpu::BindGroupLayout; 2],
        [
            ao_layout,
            contact_layout,
            blur_layout,
            ssr_layout,
            taa_layout,
        ]: [&wgpu::BindGroupLayout; 5],
        vertex: &MotionVertexLayouts<'_>,
        cache: Option<&wgpu::PipelineCache>,
    ) -> Self {
        let module = |label, source: &str| {
            device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some(label),
                source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(source)),
            })
        };
        let motion_shader = module("ackee motion shader", shaders.motion);
        let motion = motion_pipelines(
            device,
            &motion_shader,
            [view, material, object, skin],
            morph,
            vertex,
            &motion_targets(shaders.packed_depth),
            cache,
        );
        let ao_shader = module("ackee ao shader", shaders.ao);
        let contact_shader = module("ackee contact shadow shader", shaders.contact_shadows);
        let ssr_shader = module("ackee reflections shader", shaders.ssr);
        let taa_shader = module("ackee taa shader", shaders.taa);
        let fullscreen_pipeline =
            |label, shader: &wgpu::ShaderModule, layout: &wgpu::BindGroupLayout, entry, format| {
                let pipeline_layout =
                    device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                        label: Some(label),
                        bind_group_layouts: &[Some(layout)],
                        immediate_size: 0,
                    });
                device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: Some(label),
                    layout: Some(&pipeline_layout),
                    vertex: wgpu::VertexState {
                        module: shader,
                        entry_point: Some("vs_fullscreen"),
                        compilation_options: Default::default(),
                        buffers: &[],
                    },
                    primitive: Default::default(),
                    depth_stencil: None,
                    multisample: Default::default(),
                    fragment: Some(wgpu::FragmentState {
                        module: shader,
                        entry_point: Some(entry),
                        compilation_options: Default::default(),
                        targets: &[Some(wgpu::ColorTargetState {
                            format,
                            blend: None,
                            write_mask: wgpu::ColorWrites::ALL,
                        })],
                    }),
                    multiview_mask: None,
                    cache,
                })
            };
        Self {
            motion,
            ao: fullscreen_pipeline("ackee ao", &ao_shader, ao_layout, "fs_ao", AO_FORMAT),
            contact: fullscreen_pipeline(
                "ackee contact shadows",
                &contact_shader,
                contact_layout,
                "fs_contact",
                AO_FORMAT,
            ),
            blur: fullscreen_pipeline(
                "ackee ao blur",
                &ao_shader,
                blur_layout,
                "fs_blur",
                AO_FORMAT,
            ),
            ssr: fullscreen_pipeline(
                "ackee reflections",
                &ssr_shader,
                ssr_layout,
                "fs_reflect",
                REFLECTION_FORMAT,
            ),
            taa: fullscreen_pipeline(
                "ackee taa",
                &taa_shader,
                taa_layout,
                "fs_resolve",
                crate::post::HDR_FORMAT,
            ),
        }
    }
}

/// The pre-pass's pipelines, `[opaque, masked]` × [`MotionPath`], from `module` (`motion.wgsl`
/// built for the tier, or with `RR_GUIDES` as well) into the colour `targets` it writes.
#[allow(
    clippy::too_many_arguments,
    reason = "the layouts, vertex formats and targets the pre-pass is built against"
)]
fn motion_pipelines(
    device: &wgpu::Device,
    motion_shader: &wgpu::ShaderModule,
    layouts: [&wgpu::BindGroupLayout; 4],
    morph: &[wgpu::BindGroupLayout; 2],
    vertex: &MotionVertexLayouts<'_>,
    targets: &[Option<wgpu::ColorTargetState>],
    cache: Option<&wgpu::PipelineCache>,
) -> [[wgpu::RenderPipeline; 5]; 2] {
    motion_like_pipelines(
        device,
        motion_shader,
        layouts,
        morph,
        vertex,
        targets,
        MotionPipelineKind::Motion,
        cache,
    )
}

/// The object id target's format (Phase 81c).
pub(crate) const OBJECT_ID_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R32Uint;

/// Which pipelines [`motion_like_pipelines`] builds from the pre-pass's vertex stages.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum MotionPipelineKind {
    /// The pre-pass: its fragment stages, writing the depth.
    Motion,
    /// The object id pass (Phase 81c): its own fragment stages, over the pre-pass's depth
    /// without writing it.
    ObjectIds,
    /// The highlight mask where a highlighted mesh is at all (highlight.rs): no depth test.
    HighlightThrough,
    /// The highlight mask where it is the nearest surface: over the pre-pass's depth, without
    /// writing it.
    HighlightVisible,
}

#[allow(
    clippy::too_many_arguments,
    reason = "the layouts, vertex formats and targets the pre-pass is built against"
)]
fn motion_like_pipelines(
    device: &wgpu::Device,
    motion_shader: &wgpu::ShaderModule,
    [view, material, object, skin]: [&wgpu::BindGroupLayout; 4],
    morph: &[wgpu::BindGroupLayout; 2],
    vertex: &MotionVertexLayouts<'_>,
    targets: &[Option<wgpu::ColorTargetState>],
    kind: MotionPipelineKind,
    cache: Option<&wgpu::PipelineCache>,
) -> [[wgpu::RenderPipeline; 5]; 2] {
    let paths = [
        MotionPath::Static,
        MotionPath::Skinned,
        MotionPath::Posed,
        MotionPath::Morphed,
        MotionPath::MorphSkinned,
    ];
    let wanted: Vec<(bool, MotionPath)> = [false, true]
        .into_iter()
        .flat_map(|masked| paths.map(|path| (masked, path)))
        .collect();
    let mut built = motion_pipeline_set(
        device,
        motion_shader,
        [view, material, object, skin],
        morph,
        vertex,
        targets,
        kind,
        cache,
        &wanted,
    )
    .into_iter();
    [false, true].map(|_| std::array::from_fn(|_| built.next().expect("ten pipelines")))
}

/// The pre-pass's pipelines for the `(masked, path)` pairs `wanted`, in that order: what
/// [`motion_pipelines`] builds all ten of, and a material graph (Phase 74) the few it draws.
#[allow(
    clippy::too_many_arguments,
    reason = "the layouts, vertex formats and targets the pre-pass is built against"
)]
pub(crate) fn motion_pipeline_set(
    device: &wgpu::Device,
    motion_shader: &wgpu::ShaderModule,
    [view, material, object, skin]: [&wgpu::BindGroupLayout; 4],
    morph: &[wgpu::BindGroupLayout; 2],
    vertex: &MotionVertexLayouts<'_>,
    targets: &[Option<wgpu::ColorTargetState>],
    kind: MotionPipelineKind,
    cache: Option<&wgpu::PipelineCache>,
    wanted: &[(bool, MotionPath)],
) -> Vec<wgpu::RenderPipeline> {
    let attributes = [
        vertex.position,
        vertex.normal,
        vertex.uv,
        vertex.tangent,
        vertex.uv1,
    ];
    // A posed copy reads last frame's positions from the copy the skinning pass did not
    // write this frame, as a second vertex buffer: an ordinary unskinned draw's previous
    // position is its model matrix times the same vertex, and a character's is not.
    let previous_position = [wgpu::VertexAttribute {
        format: wgpu::VertexFormat::Float32x3,
        offset: 0,
        shader_location: 9,
    }];
    let motion_pipeline = |masked: bool, path: MotionPath| {
        let skinned = matches!(path, MotionPath::Skinned | MotionPath::MorphSkinned);
        let morphing = matches!(path, MotionPath::Morphed | MotionPath::MorphSkinned);
        // A morphing draw's group is the wider one: the delta texture has nowhere else to
        // go on a device with four bind groups, so it rides with the palettes.
        let group_three = match morphing {
            true => Some(&morph[usize::from(skinned)]),
            false => skinned.then_some(skin),
        };
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ackee motion layout"),
            // The material is bound for every draw now, not only masked ones: the normal
            // and roughness target reads its normal and metallic-roughness maps.
            bind_group_layouts: &[Some(view), Some(material), Some(object), group_three],
            immediate_size: 0,
        });
        let rows = crate::morphs::row_vertex_layout();
        let buffers = [
            Some(wgpu::VertexBufferLayout {
                array_stride: vertex.vertex_stride,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &attributes,
            }),
            Some(match path {
                MotionPath::Posed => wgpu::VertexBufferLayout {
                    array_stride: crate::skinning::POSITION_STRIDE,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &previous_position,
                },
                MotionPath::Morphed => rows.clone(),
                _ => vertex.skin.clone(),
            }),
            Some(rows),
        ];
        let buffer_count = match path {
            MotionPath::Static => 1,
            MotionPath::MorphSkinned => 3,
            _ => 2,
        };
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("ackee motion pipeline"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: motion_shader,
                entry_point: Some(match path {
                    MotionPath::Static => "vs_motion",
                    MotionPath::Skinned => "vs_motion_skinned",
                    MotionPath::Posed => "vs_motion_posed",
                    MotionPath::Morphed => "vs_motion_morphed",
                    MotionPath::MorphSkinned => "vs_motion_skinned_morphed",
                }),
                compilation_options: Default::default(),
                buffers: &buffers[..buffer_count],
            },
            // Double-sided surfaces must reach the depth buffer from both sides.
            primitive: wgpu::PrimitiveState {
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(kind == MotionPipelineKind::Motion),
                depth_compare: Some(match kind {
                    MotionPipelineKind::Motion => wgpu::CompareFunction::Less,
                    MotionPipelineKind::ObjectIds | MotionPipelineKind::HighlightVisible => {
                        wgpu::CompareFunction::LessEqual
                    }
                    MotionPipelineKind::HighlightThrough => wgpu::CompareFunction::Always,
                }),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: motion_shader,
                entry_point: Some(match (kind, masked) {
                    (MotionPipelineKind::Motion, true) => "fs_motion_masked",
                    (MotionPipelineKind::Motion, false) => "fs_motion",
                    (MotionPipelineKind::ObjectIds, true) => "fs_object_id_masked",
                    (MotionPipelineKind::ObjectIds, false) => "fs_object_id",
                    (
                        MotionPipelineKind::HighlightThrough | MotionPipelineKind::HighlightVisible,
                        true,
                    ) => "fs_highlight_masked",
                    (
                        MotionPipelineKind::HighlightThrough | MotionPipelineKind::HighlightVisible,
                        false,
                    ) => "fs_highlight",
                }),
                compilation_options: Default::default(),
                targets,
            }),
            multiview_mask: None,
            cache,
        })
    };
    wanted
        .iter()
        .map(|&(masked, path)| motion_pipeline(masked, path))
        .collect()
}

/// The pre-pass's seven colour targets where it also writes DLSS Ray Reconstruction's guides:
/// its usual four, then [`crate::ray_reconstruction::guide_targets`].
pub(crate) fn guide_motion_targets(packed_depth: bool) -> Vec<Option<wgpu::ColorTargetState>> {
    let mut targets = motion_targets(packed_depth).to_vec();
    targets.extend(crate::ray_reconstruction::guide_targets());
    targets
}

/// The pre-pass's four colour targets, in the order `motion.wgsl` writes them.
pub(crate) fn motion_targets(packed_depth: bool) -> [Option<wgpu::ColorTargetState>; 4] {
    let target = |format| {
        Some(wgpu::ColorTargetState {
            format,
            blend: None,
            write_mask: wgpu::ColorWrites::ALL,
        })
    };
    [
        target(VELOCITY_FORMAT),
        target(depth_copy_format(packed_depth)),
        target(NORMAL_FORMAT),
        target(SCATTER_FORMAT),
    ]
}

fn fullscreen(
    encoder: &mut wgpu::CommandEncoder,
    target: &wgpu::TextureView,
    pipeline: &wgpu::RenderPipeline,
    group: &wgpu::BindGroup,
) {
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("ackee screen-space pass"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: target,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color::WHITE),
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

/// The Halton sequence's `index`-th value in `base`.
fn halton(mut index: u32, base: u32) -> f32 {
    let mut result = 0.0;
    let mut fraction = 1.0 / base as f32;
    while index > 0 {
        result += fraction * (index % base) as f32;
        index /= base;
        fraction /= base as f32;
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn halton_points_cover_the_pixel() {
        assert_eq!(halton(1, 2), 0.5);
        assert_eq!(halton(2, 2), 0.25);
        assert_eq!(halton(3, 3), 1.0 / 9.0);
        let points: Vec<(f32, f32)> = (1..=JITTER_PHASES)
            .map(|i| (halton(i, 2), halton(i, 3)))
            .collect();
        for (x, y) in &points {
            assert!((0.0..1.0).contains(x) && (0.0..1.0).contains(y));
        }
        let mean_x = points.iter().map(|p| p.0).sum::<f32>() / JITTER_PHASES as f32;
        let mean_y = points.iter().map(|p| p.1).sum::<f32>() / JITTER_PHASES as f32;
        assert!((mean_x - 0.5).abs() < 0.1 && (mean_y - 0.5).abs() < 0.1);
    }
}

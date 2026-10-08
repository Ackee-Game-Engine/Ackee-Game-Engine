//! GPU device, render targets, resources, and the frame graph of shadow, forward,
//! post-processing and UI passes.

use std::borrow::Cow;

use ackee_asset::{ColorSpace, CookedTexture, ImageData, MeshData, TextureData, TextureEncoding};
use ackee_core::Handle;
use ackee_core::math::{Mat4, Vec2, Vec3};

use crate::shared_pool::{PoolSnapshot, SharedPool};
use ackee_ecs::{Entity, World};
use ackee_scene::hierarchy::render_transform;
use ackee_scene::{GlobalTransform, Interpolated, Transform};
use bytemuck::{Pod, Zeroable};
use wgpu::util::DeviceExt;

use crate::caps::{RenderCaps, Tier};

mod texture_residency;
use crate::clustered::gpu::{ClusterData, ClusterShaders, FrameResources, frame_layout};
use crate::clustered::{BoundsInputs, CLUSTER_DIMS, CullLight, LightClusters};
use crate::components::{
    Camera, Camera2d, DirectionalLight, DiscLight, MAX_DIRECTIONAL_LIGHTS, MAX_JOINTS_DOWNLEVEL,
    MeshPart, MeshParts, MeshRenderer, PointLight, RectLight, SkinnedMeshRenderer, SpotLight,
    Sprite, VirtualMeshRenderer,
};
use crate::ddgi::{ProbeSettings, ProbeShaders, ProbeSnapshot, ProbeVolumes};
use crate::error::RenderError;
use crate::geometry::GeometryArena;
use crate::gpu_scene::{
    Aabb, Batch, DrawItem, Frustum, OBJECT_CHUNK, ObjectBuffers, ObjectUniform, RenderStats, batch,
};
use crate::graph::{RecordingGroup, RenderGraph, TextureDesc, TexturePool};
use crate::hair::{GpuGroom, GroomData, HairRenderer, HairRoot, HairSettings};
use crate::hair_pass::{HairEntry, HairFrameInputs};
use crate::meshlets::{MeshletDraw, MeshletFrame, MeshletMesh, MeshletRenderer, MeshletView};
use crate::overlay::{Overlay, OverlayTexture, ViewUniform};
use crate::particles::{ParticleCompute, ParticleEmitter};
use crate::post::AntiAliasing;
use crate::precipitation::PrecipitationFrame;
use crate::ray_scene::{RayInstance, RayScene};
use crate::reflection_probes::{PlacedProbe, ReflectionProbes, ReflectionShaders};
use crate::screen_space::{MotionVertexLayouts, MotionView, ScreenShaders, ScreenSpace};
use crate::shader::{ShaderError, ShaderSources};
use crate::shadows::{
    LOCAL_SHADOW_LAYERS_PER_LIGHT, LOCAL_SHADOW_SIZE, MAX_SHADOW_VIEWS, ShadowMaps,
};
use crate::virtual_cull::{VirtualCuller, VirtualDraw, VirtualFrame, VirtualView};
use crate::virtual_geometry::{
    StreamingSettings, VirtualGeometryRenderer, VirtualMesh, VirtualSettings,
};
use crate::virtual_raster::{MotionMatrices, RasterFrame, RasterShaders, VirtualRasterer};
use crate::virtual_software::{SoftwareFrame, SoftwareShaders, VirtualSoftware};
use crate::voxel::{
    VoxelClipmap, VoxelGround, VoxelObject, VoxelPipelineLayouts, VoxelSettings, VoxelShaders,
    VoxelSnapshot, VoxelView,
};
pub use ackee_scene::format::MaterialTemplate;
pub use texture_residency::TextureStreamingStats;

pub(crate) const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
const OFFSCREEN_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;
/// How much coarser a shadow cascade's cluster cut is than the camera's. A shadow edge is a
/// few texels of blur wide, so detail finer than that is triangles nothing can see.
const SHADOW_ERROR: f32 = 4.0;
/// The shadowed area of orthographic cameras is centered this far in front of them.
const SHADOW_FOCUS_DISTANCE: f32 = 10.0;

/// What the meshes' geometry takes on the GPU ([`Renderer::geometry_memory_report`]).
#[doc(hidden)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct GeometryMemoryReport {
    /// Every region of the geometry arena, as allocated (held or not); 0 without an arena.
    pub arena_bytes: u64,
    /// What the arena's regions hold of that: the rest is room each region grew into (they
    /// double) and has not filled.
    pub arena_held_bytes: u64,
    /// Meshes past the arena's ceiling, given buffers of their own by the frame, and their
    /// bytes.
    pub overflow_meshes: u32,
    pub overflow_bytes: u64,
    /// Vertex and index buffers meshes hold of their own: every mesh's on a device without an
    /// arena, and only Downlevel skin sections' and garments' on one with it.
    pub mesh_buffer_bytes: u64,
}

impl GeometryMemoryReport {
    /// Everything above together.
    pub fn total(&self) -> u64 {
        self.arena_bytes + self.overflow_bytes + self.mesh_buffer_bytes
    }
}

/// Mesh uploaded to the GPU.
#[derive(Debug, Clone)]
pub struct GpuMesh {
    /// Its own vertex buffer, where it has one: on a device without the geometry arena, for a
    /// Downlevel skin section, and for a garment's per-frame copy. `None` where the arena is
    /// the only copy of its vertices (Phase 33a): [`GpuMesh::buffers`] finds them there, or in
    /// the arena's overflow past its ceiling.
    vertex_buffer: Option<wgpu::Buffer>,
    /// Its own index buffer, where it has one; `None` where the arena holds its indices.
    index_buffer: Option<wgpu::Buffer>,
    /// The mesh whose place in the arena holds what this one has no buffer of its own for:
    /// `None` for itself, or the mesh a Downlevel section was folded from or a garment's copy
    /// was made of, which share its vertices or its triangles.
    geometry_source: Option<Handle<GpuMesh>>,
    vertex_count: u32,
    index_count: u32,
    /// Joint indices and weights, for skinned meshes.
    skin_buffer: Option<wgpu::Buffer>,
    /// Local-space bounds, for frustum culling.
    bounds: Aabb,
    /// The mesh's blendshapes, turned inside out for a shader that has a vertex and wants its
    /// deltas. `None` for a mesh with no targets, and on a tier with no compute pass to read
    /// them with.
    morphs: Option<crate::skinning::MorphTable>,
    /// The same shapes again, as a texture a vertex shader can read (morphs.rs). Built on every
    /// tier, because the vertex path is the Downlevel tier's only one *and* the Full tier's
    /// fallback: a device with no compute pass has nowhere else to apply a blendshape, and a
    /// frame that could not allocate a posed copy has nowhere else either.
    vertex_morphs: Option<crate::morphs::VertexMorphs>,
    /// Per joint, the sphere of the vertices it moves in the bind pose, for the bounds a posed
    /// draw is culled by. Empty for an unskinned mesh.
    joint_spheres: Vec<Option<crate::skinning::JointSphere>>,
    /// The furthest any one blendshape moves a vertex, which those bounds grow by.
    morph_displacement: f32,
    /// The cloth this mesh is, where its vertices carry paint: the welded particles, the
    /// constraints and the colours both simulations work through. `None` for everything else,
    /// which is almost every mesh.
    cloth: Option<crate::cloth_pass::ClothMesh>,
    /// What the Downlevel tier draws instead of this mesh, where it cannot draw the mesh as it
    /// is: one skinned to joints past a uniform palette (a draw per skin section), or one bound
    /// to more than eight joints a vertex (one draw, its influences folded to eight). Empty for
    /// every other mesh, which draws on Downlevel exactly as it did. Built at upload whatever
    /// the tier, because the tier can move under a running renderer and the mesh data is not
    /// kept to build them from later.
    downlevel: Vec<DownlevelSection>,
}

/// One Downlevel draw of a mesh the tier cannot draw whole (see [`GpuMesh::downlevel`]).
#[derive(Debug, Clone)]
struct DownlevelSection {
    /// The section as a mesh of its own in the pool: its vertices, with joint indices local to
    /// the section and influences folded to eight.
    mesh: Handle<GpuMesh>,
    /// The skeleton joints the section's local indices name, in order: its palette block is
    /// these joints' matrices. Empty where the mesh was only folded, not split, and draws with
    /// its character's own palette.
    joints: Vec<u16>,
}

impl GpuMesh {
    /// The joint indices and weights, for skinned meshes. The ray scene reads them as a
    /// storage buffer to pose its own copy of the mesh.
    pub(crate) fn skin_buffer(&self) -> Option<&wgpu::Buffer> {
        self.skin_buffer.as_ref()
    }

    /// The mesh's blendshapes, where it has any and the tier can read them.
    pub(crate) fn morphs(&self) -> Option<&crate::skinning::MorphTable> {
        self.morphs.as_ref()
    }

    /// The mesh's blendshapes as the vertex path reads them: a delta texture and a row a
    /// vertex. `None` for a mesh with no targets, and for one whose table will not fit a
    /// texture this device can make.
    pub(crate) fn vertex_morphs(&self) -> Option<&crate::morphs::VertexMorphs> {
        self.vertex_morphs.as_ref()
    }

    /// Per joint, what it moves in the bind pose, and how far a blendshape may push a vertex:
    /// what a posed draw's bounds are worked out from each frame.
    pub(crate) fn pose_bounds_inputs(&self) -> (&[Option<crate::skinning::JointSphere>], f32) {
        (&self.joint_spheres, self.morph_displacement)
    }

    /// Where a draw of `handle` (this mesh) finds its vertices and indices: its own buffers,
    /// or its place in the arena (Phase 33a) -- its own, or its source's where it shares one.
    /// `None` only for a mesh the arena has not been given, which nothing draws.
    pub(crate) fn buffers<'a>(
        &'a self,
        handle: Handle<GpuMesh>,
        arena: Option<&'a GeometryArena>,
    ) -> Option<crate::geometry::MeshBuffers<'a>> {
        let shared = || arena?.buffers(self.geometry_source.unwrap_or(handle));
        let (vertices, first_vertex, vertex_count) = match &self.vertex_buffer {
            Some(buffer) => (buffer, 0, self.vertex_count),
            None => {
                let shared = shared()?;
                (shared.vertices, shared.first_vertex, shared.vertex_count)
            }
        };
        let (indices, first_index, index_count) = match &self.index_buffer {
            Some(buffer) => (buffer, 0, self.index_count),
            None => {
                let shared = shared()?;
                (shared.indices, shared.first_index, shared.index_count)
            }
        };
        Some(crate::geometry::MeshBuffers {
            vertices,
            first_vertex,
            vertex_count,
            indices,
            first_index,
            index_count,
        })
    }

    /// The bytes of the vertex and index buffers this mesh holds of its own: none where the
    /// arena is its only copy.
    pub fn own_buffer_bytes(&self) -> u64 {
        self.vertex_buffer.as_ref().map_or(0, wgpu::Buffer::size)
            + self.index_buffer.as_ref().map_or(0, wgpu::Buffer::size)
    }

    pub(crate) fn index_count(&self) -> u32 {
        self.index_count
    }

    /// Local-space bounds.
    pub fn bounds(&self) -> Aabb {
        self.bounds
    }

    /// The cloth this mesh is, where anything painted it.
    pub(crate) fn cloth(&self) -> Option<&crate::cloth_pass::ClothMesh> {
        self.cloth.as_ref()
    }
}

/// Texture uploaded to the GPU.
#[derive(Debug, Clone)]
pub struct GpuTexture {
    _texture: wgpu::Texture,
    view: wgpu::TextureView,
    options: TextureOptions,
    /// What its levels take on the GPU ([`Renderer::texture_bytes`]).
    bytes: u64,
    /// A streamed texture (Phase 28i): its slot in the streamer and the level of the whole
    /// chain this texture's first level is.
    stream: Option<(crate::texture_streaming::Slot, u32)>,
}

impl GpuTexture {
    pub(crate) fn view(&self) -> &wgpu::TextureView {
        &self.view
    }

    /// Its size at level 0 and its number of levels, as uploaded.
    pub(crate) fn extent(&self) -> (u32, u32, u32) {
        (
            self._texture.width(),
            self._texture.height(),
            self._texture.mip_level_count(),
        )
    }
}

/// How [`Renderer::upload_texture_with`] stores an image.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TextureOptions {
    /// sRGB color, or linear data.
    pub color_space: ColorSpace,
    /// Upload a full mip chain, built on the CPU (the same on both tiers).
    pub mipmaps: bool,
}

impl TextureOptions {
    /// Base color and emissive maps: sRGB with mipmaps.
    pub const COLOR: Self = Self {
        color_space: ColorSpace::Srgb,
        mipmaps: true,
    };
    /// Normal, metallic-roughness and occlusion maps: linear with mipmaps.
    pub const DATA: Self = Self {
        color_space: ColorSpace::Linear,
        mipmaps: true,
    };
    /// Sprites and UI images: sRGB, one level (what [`Renderer::upload_texture`] uses).
    pub const SPRITE: Self = Self {
        color_space: ColorSpace::Srgb,
        mipmaps: false,
    };
    /// A measured table -- a photometric profile, a lookup -- rather than a picture: linear,
    /// and one level, because a mip chain would blur the shape it measured away.
    pub const TABLE: Self = Self {
        color_space: ColorSpace::Linear,
        mipmaps: false,
    };
}

/// A texture a material samples, and the UV set it uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MaterialTexture {
    pub texture: Handle<GpuTexture>,
    /// 0 for the mesh's first UV set, 1 for its second.
    pub uv_set: u32,
}

impl From<Handle<GpuTexture>> for MaterialTexture {
    fn from(texture: Handle<GpuTexture>) -> Self {
        Self { texture, uv_set: 0 }
    }
}

/// A material instance ready to bind.
#[derive(Debug, Clone)]
pub struct Material {
    bind_group: wgpu::BindGroup,
    uniform: wgpu::Buffer,
    desc: MaterialDesc,
    /// Skin only: which morph slot drives each wrinkle map, resolved from the names the
    /// material gave when the model's own were known.
    wrinkles: [crate::faces::ResolvedWrinkle; crate::faces::WRINKLE_MAPS],
    /// The uniform's per-frame words as it was built with them: the wrinkle weights and the
    /// pupil before any frame has driven them. What a frame writes over them afterwards is the
    /// frame's ([`CharacterUniforms`]), not the material's.
    built_wrinkles: [f32; 4],
    built_pupil: [f32; 4],
}

impl Material {
    pub(crate) fn bind_group(&self) -> &wgpu::BindGroup {
        &self.bind_group
    }

    pub(crate) fn desc(&self) -> &MaterialDesc {
        &self.desc
    }
}

/// The per-frame words of the character materials' uniforms -- the wrinkle weights a face
/// drives and the pupil the light opens or closes -- as the frame last wrote them (Phase 23,
/// step 2).
///
/// They are frame data: the draw works them out and writes them, and the material, which is an
/// asset, keeps only what it was built with. Keeping the last values here is what lets a frame
/// in which nothing moved write nothing (a face holds still for most of a conversation) without
/// the draw reaching into the material pool to change it. An entry belongs to one uniform
/// buffer: a material rebuilt by [`Renderer::update_material`] has a new one, and its entry
/// starts again from what that was built with, exactly as a rebuilt material used to.
#[derive(Debug, Default)]
struct CharacterUniforms {
    written: std::collections::HashMap<Handle<Material>, CharacterWords>,
}

#[derive(Debug)]
struct CharacterWords {
    /// The buffer these words were written into.
    uniform: wgpu::Buffer,
    wrinkles: [f32; 4],
    pupil: [f32; 4],
}

impl CharacterUniforms {
    /// The words last written into `material`'s uniform.
    fn words(&mut self, handle: Handle<Material>, material: &Material) -> &mut CharacterWords {
        let entry = self
            .written
            .entry(handle)
            .or_insert_with(|| CharacterWords {
                uniform: material.uniform.clone(),
                wrinkles: material.built_wrinkles,
                pupil: material.built_pupil,
            });
        if entry.uniform != material.uniform {
            *entry = CharacterWords {
                uniform: material.uniform.clone(),
                wrinkles: material.built_wrinkles,
                pupil: material.built_pupil,
            };
        }
        entry
    }

    /// Forgets the words of materials that are gone or were rebuilt.
    fn retain_live(&mut self, materials: &PoolSnapshot<Material>) {
        self.written.retain(|handle, words| {
            materials
                .get(*handle)
                .is_some_and(|material| material.uniform == words.uniform)
        });
    }
}

impl CharacterWords {
    /// This frame's wrinkle weights, from the entity's morph weights. Returns whether anything
    /// moved, so an unchanged face costs no write.
    fn set_wrinkle_weights(
        &mut self,
        drives: &[crate::faces::ResolvedWrinkle; crate::faces::WRINKLE_MAPS],
        weights: &[f32],
    ) -> bool {
        let mut next = self.wrinkles;
        for (slot, drive) in next.iter_mut().zip(drives) {
            *slot = drive
                .slot
                .and_then(|s| weights.get(s as usize).copied())
                .unwrap_or(0.0)
                .clamp(0.0, 1.0)
                * drive.gain;
        }
        let changed = next[..3] != self.wrinkles[..3];
        self.wrinkles = next;
        changed
    }

    /// This frame's pupil radius, as a fraction of the iris radius.
    fn set_pupil(&mut self, radius: f32) -> bool {
        let changed = (self.pupil[2] - radius).abs() > 1e-6;
        self.pupil[2] = radius;
        changed
    }
}

/// Parameters for [`Renderer::create_material`]: metallic-roughness PBR with the glTF
/// texture maps. Each factor multiplies its map; a missing map counts as white (or flat, for
/// normals).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MaterialDesc {
    /// Lit, unlit, masked (alpha-tested) or transparent (alpha-blended).
    pub template: MaterialTemplate,
    /// Masked materials cut out texels whose alpha is below this.
    pub alpha_cutoff: f32,
    /// Draws back faces too, shaded with the normal flipped.
    pub double_sided: bool,
    /// Whether this material goes into the shadow views: the main light's cascades, the rain
    /// occlusion map and the coloured-shadow layer.
    ///
    /// True for everything, which is what every material was before the flag existed and is
    /// why a scene that says nothing renders byte for byte what it rendered. False is for a
    /// surface that is a *light source* rather than a thing light falls on -- a lightning
    /// bolt, a neon tube, a muzzle flash: an emissive mesh in a cascade is a hole in the
    /// daylight the shape of the lamp, which is the opposite of what it is there for.
    ///
    /// A material that turns it off takes the classic vertex path even where its mesh carries
    /// meshlets, for the same reason [`MaterialDesc::sway`] does: the GPU-driven cull picks
    /// its casters from the arena and has no material to ask. Virtual geometry has no such
    /// escape and casts whatever this says, which is a limit worth knowing rather than a bug
    /// -- nothing anyone has wanted a shadowless emissive out of is a cluster DAG.
    pub cast_shadows: bool,
    /// The surface leans along the wind, further the higher it is above its object's own
    /// origin: flags, banners, bunting, a sapling. Nothing at or below the origin moves, so a
    /// mesh meant to sway is one whose origin sits where it is anchored.
    ///
    /// The vertex stage does it, in the forward, shadow and pre-pass paths alike, so a banner
    /// waves, its shadow waves with it and its motion vector is the waving. The amplitude is
    /// `SWAY_AMPLITUDE` scaled by the frame's wind ([`Renderer::set_wind`]); what a scene
    /// chooses is which surfaces move, not how far.
    ///
    /// Only the unskinned, unmorphed paths sway: a character's cloak is already being moved by
    /// the cloth simulation and a skeleton, and bending it again in the vertex shader would
    /// fight both. The GPU-driven meshlet and virtual-geometry paths do not sway either, so a
    /// swaying mesh is drawn the classic way (`MeshRenderer`).
    pub sway: bool,
    /// A first-person view model: the gun and the hands a camera carries, drawn in front of
    /// the world whatever the world has between them and the eye.
    ///
    /// The vertex stage squeezes the surface's depth into the first [`VIEW_MODEL_DEPTH`] of
    /// the depth range, so it wins the depth test against everything the world draws (which
    /// is only ever further than the near plane) and still tests against itself, so a
    /// magazine stays behind the hand that holds it. The pre-pass writes the surface's *true*
    /// depth into the depth texture the screen-space passes read: ambient occlusion, contact
    /// shadows, reflections, the ink outline, the temporal filter and the rain all see the
    /// gun where it is, half a metre from the eye, and not squashed against the near plane.
    ///
    /// A view model is also kept out of everything that would treat it as part of the world:
    /// it casts no shadow into any shadow view (whatever [`MaterialDesc::cast_shadows`]
    /// says), is not in the rain occlusion map, the voxel clipmap or the ray-traced scene,
    /// takes no decals and no weather. It is lit, toon-shaded, outlined and fogged by where
    /// it really is. Like a swaying material it takes the classic vertex path (the GPU-driven
    /// cull has no material to ask); virtual geometry ignores the flag.
    pub view_model: bool,
    /// Linear RGBA multiplier for the base color texture.
    pub base_color: [f32; 4],
    /// sRGB color.
    pub base_color_texture: Option<MaterialTexture>,
    /// 0 = dielectric, 1 = metal.
    pub metallic: f32,
    /// 0 = mirror-like, 1 = fully rough.
    pub roughness: f32,
    /// Linear: roughness in G, metallic in B.
    pub metallic_roughness_texture: Option<MaterialTexture>,
    /// Linear tangent-space normals (glTF: +Y along the bitangent). Without one, surfaces
    /// shade with their vertex normals.
    pub normal_texture: Option<MaterialTexture>,
    /// Scales the normal map's X and Y.
    pub normal_scale: f32,
    /// Linear: ambient occlusion in R. Darkens ambient light only.
    pub occlusion_texture: Option<MaterialTexture>,
    /// Linear: height in R, from 0 at the deepest point to 1 at the surface. Parallax walks
    /// this to find where the eye really lands on a bumpy surface, which is the difference
    /// between a normal map and something with depth in it.
    pub height_texture: Option<MaterialTexture>,
    /// How deep the height map goes, in UV units. A twentieth is a brick course; past a tenth
    /// the silhouette gives the flat surface away.
    pub height_scale: f32,
    /// Tangent-space normals tiled over the surface at `detail_scale`, for the grain a base
    /// normal map has no resolution for: pores, concrete, brushed metal.
    pub detail_normal_texture: Option<MaterialTexture>,
    /// How many times the detail normal tiles across the base UVs, and how strongly it counts.
    pub detail_scale: f32,
    pub detail_strength: f32,
    /// Whether the weather touches this surface at all ([`Renderer::set_surface_state`]): rain
    /// wets it, water pools on it and snow settles on it.
    ///
    /// True by default, because most of a scene is outdoors and the surface grid is zero
    /// wherever there is no weather. False is what an interior sets — a floor under a roof the
    /// cook did not see, a prop in a cellar — and it is also what every material that is not
    /// `Lit` gets whatever it says: skin, an eye, teeth and hair are shaded as what they are
    /// and not as a wet pavement.
    pub weather: bool,
    /// How much darker this surface goes when it is wet, 0 to 1: the light that gets into the
    /// pores and does not come back out.
    ///
    /// Half — the default — is stone, brick, concrete, soil and cloth. Zero is glass, a
    /// polished stone and painted metal, which take the gloss of a wet surface without the
    /// darkening, because there is nowhere for the water to go. Ignored where `weather` is
    /// false.
    pub porosity: f32,
    /// Whether the scene's toon shading ([`Renderer::set_toon`]) draws this surface. True by
    /// default, which follows the scene; false keeps it physically shaded in a toon scene.
    /// Skin, eyes and teeth are shaded as what they are either way.
    pub toon: bool,
    /// 0 ignores the occlusion map, 1 applies it fully.
    pub occlusion_strength: f32,
    /// Linear RGB light emitted by the surface.
    pub emissive: [f32; 3],
    /// sRGB; multiplies `emissive`.
    pub emissive_texture: Option<MaterialTexture>,
    /// A global material parameter slot ([`Renderer::material_parameter_slot`]) whose rgba
    /// multiplies the base colour, so one value can tint or darken every material that names
    /// it without any of them being rebuilt.
    pub base_color_parameter: Option<u32>,
    /// A slot whose x multiplies the roughness factor.
    pub roughness_parameter: Option<u32>,
    /// A slot whose rgb multiplies the emissive factor.
    pub emissive_parameter: Option<u32>,
    /// The glTF material extensions: the layers over the base slab. All at their defaults is
    /// a plain metallic-roughness material, which takes the path it always took.
    pub extensions: ackee_asset::MaterialExtensions,
    /// Linear: clearcoat in R, its roughness in G.
    pub clearcoat_texture: Option<MaterialTexture>,
    /// sRGB sheen colour, linear sheen roughness in A.
    pub sheen_texture: Option<MaterialTexture>,
    /// Linear: transmission in R, volume thickness in G, iridescence thickness in B,
    /// anisotropy strength in A.
    pub layer_texture: Option<MaterialTexture>,
    /// `KHR_texture_transform` on every map of this material.
    pub texture_transform: ackee_asset::TextureTransform,
    /// How light scatters inside this surface. `None` is a surface light bounces off rather
    /// than a volume it enters, which is what every material was before there were profiles.
    pub subsurface: Option<crate::subsurface::DiffusionProfile>,
    /// What this material is a surface *of*: skin, an eye, teeth, or -- as every material
    /// written before this was -- none of them. See [`crate::faces`] for what each one does
    /// with the three slots below.
    pub surface_kind: crate::faces::SurfaceKind,
    /// Skin's own parameters. Read only where `surface_kind` is
    /// [`SurfaceKind::Skin`](crate::faces::SurfaceKind::Skin).
    pub skin: crate::faces::SkinParams,
    /// The eye's, shared by the eye, the tearline and the occlusion shell.
    pub eye: crate::faces::EyeParams,
    /// Teeth's.
    pub teeth: crate::faces::TeethParams,
    /// The slot the emissive map would have taken. Skin: the region mask, a region per
    /// channel. Eye: the iris, sampled where the refracted view lands on it. Teeth and the
    /// standard material: nothing.
    pub region_texture: Option<MaterialTexture>,
    /// The slot the clearcoat map would have taken. Skin: the tiling pore normal (X and Y).
    /// Eye: the vein map, in red.
    pub micro_texture: Option<MaterialTexture>,
    /// The slot the sheen map would have taken. Skin: the wrinkle normals, stacked one above
    /// another in [`WRINKLE_MAPS`](crate::faces::WRINKLE_MAPS) rows -- X and Y of each row are
    /// its normal and the blue is its region mask, so three maps and three masks cost one
    /// binding.
    pub wrinkle_texture: Option<MaterialTexture>,
}

impl Default for MaterialDesc {
    fn default() -> Self {
        Self {
            template: MaterialTemplate::Lit,
            alpha_cutoff: 0.5,
            double_sided: false,
            cast_shadows: true,
            sway: false,
            view_model: false,
            base_color: [1.0; 4],
            base_color_texture: None,
            metallic: 0.0,
            roughness: 0.6,
            metallic_roughness_texture: None,
            normal_texture: None,
            normal_scale: 1.0,
            occlusion_texture: None,
            occlusion_strength: 1.0,
            height_texture: None,
            height_scale: 0.05,
            detail_normal_texture: None,
            detail_scale: 8.0,
            detail_strength: 0.0,
            weather: true,
            porosity: 0.5,
            toon: true,
            emissive: [0.0; 3],
            emissive_texture: None,
            base_color_parameter: None,
            roughness_parameter: None,
            emissive_parameter: None,
            extensions: Default::default(),
            clearcoat_texture: None,
            sheen_texture: None,
            layer_texture: None,
            texture_transform: Default::default(),
            subsurface: None,
            surface_kind: Default::default(),
            skin: Default::default(),
            eye: Default::default(),
            teeth: Default::default(),
            region_texture: None,
            micro_texture: None,
            wrinkle_texture: None,
        }
    }
}

impl MaterialDesc {
    /// The maps in bind order: the five core ones, then clearcoat, sheen, the packed layer
    /// map, the height map parallax steps through and the detail normal over it.
    ///
    /// A face takes over three of those slots rather than adding to them, because the Downlevel
    /// tier has none to add: the emissive slot carries the region mask or the iris, the
    /// clearcoat slot the pores or the veins, and the sheen slot the wrinkles. A skin material
    /// therefore has no emissive, no clearcoat and no sheen map, which is a limit worth stating
    /// and not one worth a binding.
    pub(crate) fn maps(&self) -> [Option<MaterialTexture>; MATERIAL_MAPS] {
        let character = self.surface_kind.repurposes_slots();
        let pick = |repurposed: Option<MaterialTexture>, standard: Option<MaterialTexture>| {
            if character { repurposed } else { standard }
        };
        [
            self.base_color_texture,
            self.normal_texture,
            self.metallic_roughness_texture,
            self.occlusion_texture,
            pick(self.region_texture, self.emissive_texture),
            pick(self.micro_texture, self.clearcoat_texture),
            pick(self.wrinkle_texture, self.sheen_texture),
            self.layer_texture,
            self.height_texture,
            self.detail_normal_texture,
        ]
    }

    /// Whether any map samples `texture`.
    pub fn uses_texture(&self, texture: Handle<GpuTexture>) -> bool {
        self.maps()
            .iter()
            .any(|map| map.is_some_and(|m| m.texture == texture))
    }
}

/// Information about the GPU in use.
#[derive(Debug, Clone)]
pub struct RendererInfo {
    pub adapter_name: String,
    pub backend: String,
    pub device_type: String,
    /// The capability tier features render for.
    pub tier: Tier,
    /// Whether shaders on this device can trace acceleration structures. The status bar and
    /// `RenderStats` report it; features check [`RenderCaps::ray_query`].
    pub ray_query: bool,
    /// Whether NVIDIA DLSS can draw here ([`RenderCaps::dlss`]); asking for it without draws
    /// with the portable FSR.
    pub dlss: bool,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Vertex {
    position: [f32; 3],
    normal: [f32; 3],
    uv: [f32; 2],
    tangent: [f32; 4],
    uv1: [f32; 2],
}

const VERTEX_ATTRIBUTES: [wgpu::VertexAttribute; 5] = wgpu::vertex_attr_array![
    0 => Float32x3, 1 => Float32x3, 2 => Float32x2, 5 => Float32x4, 6 => Float32x2
];

/// What a skinned vertex is bound to: up to twelve joints, in three sets of four.
///
/// A body needs four; a shoulder, a jaw or a hand that closes needs more, and glTF says so with
/// a second pair of attributes, and a film or MetaHuman-class rig with a third. A set is zeros
/// for a mesh that has none, and a zero weight on joint zero adds nothing, so a four-influence
/// mesh deforms to exactly the sum it always did. The third set is read on the Full tier only
/// (and added only where it carries weight); the Downlevel tier draws a mesh that has one from
/// a copy folded to eight ([`GpuMesh::downlevel`]).
#[repr(C)]
#[derive(Clone, Copy, Default, Pod, Zeroable)]
struct SkinVertex {
    joints: [u16; 4],
    weights: [f32; 4],
    joints1: [u16; 4],
    weights1: [f32; 4],
    joints2: [u16; 4],
    weights2: [f32; 4],
}

/// The wind speed a sway amplitude is quoted at, in meters a second.
///
/// At this speed with no gust a foliage layer's `wind_strength`, and a swaying material's own
/// amplitude, are exactly the meters per meter of height their tops move -- which is what a
/// strength meant when the wind was a constant and had no speed to scale it by.
pub const WIND_REFERENCE_SPEED: f32 = 10.0;

/// How much harder than [`WIND_REFERENCE_SPEED`] the wind is allowed to push. Past twice it,
/// grass and banners stop bending further: a blade folded double is not more folded.
pub const WIND_MAX_SCALE: f32 = 2.0;

/// How far a [`MaterialDesc::sway`] surface leans at [`WIND_REFERENCE_SPEED`]: meters along
/// the wind per meter of height above the object's own origin.
///
/// A flag is a flag and not a slider because the amplitude that reads as cloth is narrow --
/// a tenth of the height at ten meters a second is a banner pulling at its pole, and twice
/// that is a banner made of rubber. What varies between two flags is the wind they stand in,
/// not this. It reaches the shaders in the object's own data, not as a shader constant, so a
/// later milestone that wants a slider has somewhere to put one.
pub const SWAY_AMPLITUDE: f32 = 0.1;

/// The share of the depth range a [`MaterialDesc::view_model`] surface is squeezed into,
/// nearest the camera.
///
/// With the depth running 0 at the near plane to 1 at the far one, the world at a distance `d`
/// sits at about `1 - near / d`, so anything more than a ninth of the near distance past the
/// near plane is already deeper than a tenth -- behind every view model. A tenth of a 24-bit
/// depth buffer is still over a million steps for the gun to order its own parts in. Must
/// match `common/object.wgsl`.
pub const VIEW_MODEL_DEPTH: f32 = 0.1;

/// The wind a frame is drawn in: what foliage, swaying materials and particles all follow.
///
/// One wind for the whole scene, given to the renderer once a frame with
/// [`Renderer::set_wind`]. It reaches the shaders twice over: as the frame uniform's `wind`
/// (and the shadow and pre-pass views' own copies of it), which is what the vertex stages bend
/// by, and as the global material parameter [`WIND_PARAMETER`](crate::WIND_PARAMETER), which is
/// what a material or a graph reads by name.
///
/// [`WindFrame::default`] is the wind every scene was drawn in before there was weather: the
/// direction foliage swayed in when that was a constant, at the speed that leaves every
/// amplitude meaning what it has always meant. A scene that never sets a wind therefore
/// renders exactly as it did.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WindFrame {
    /// Which way the wind blows. Horizontal and unit length; [`Renderer::set_wind`] makes it
    /// so, flattening and normalizing whatever it is given.
    pub direction: Vec3,
    /// How fast, in meters a second.
    pub speed: f32,
    /// How strong the gust on top of it is now, 0 to 1. A gust bends foliage and swaying
    /// materials further without turning them, which is over and above whatever the gust has
    /// already added to `speed`.
    pub gust: f32,
    /// The time the sway is sampled at, in seconds, rising every frame.
    pub seconds: f32,
}

impl Default for WindFrame {
    fn default() -> Self {
        Self {
            // The direction foliage swayed in when that was a constant; already unit length.
            direction: Vec3::new(0.8, 0.0, 0.6),
            speed: WIND_REFERENCE_SPEED,
            gust: 0.0,
            seconds: 0.0,
        }
    }
}

impl WindFrame {
    /// How far this wind bends something, as a multiple of the amplitude that thing is quoted
    /// at: linear in the speed up to [`WIND_MAX_SCALE`], with the gust adding its own share on
    /// top. One for the default wind, which is what keeps a weatherless scene unchanged.
    pub fn sway_scale(&self) -> f32 {
        (self.speed / WIND_REFERENCE_SPEED).clamp(0.0, WIND_MAX_SCALE) * (1.0 + self.gust)
    }

    /// The four numbers the frame uniform and the `wind` material parameter both carry: the
    /// direction's x and z (it is horizontal, so y is always zero), the speed and the gust.
    pub fn packed(&self) -> [f32; 4] {
        [self.direction.x, self.direction.z, self.speed, self.gust]
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct FrameUniform {
    view_proj: [[f32; 4]; 4],
    camera_position: [f32; 4],
    light_direction: [f32; 4],
    light_color: [f32; 4],
    ambient_color: [f32; 4],
    /// The main light's shadow cascades (unused ones are zero).
    cascade_view_proj: [[[f32; 4]; 4]; 4],
    /// Per cascade: x where it ends (view depth), y world-space texel size, z depth range
    cascade_params: [[f32; 4]; 4],
    /// x: shadows on, y: cascades, z: 1 / cascade map size, w: 1 / spot and point map size
    shadow_params: [f32; 4],
    /// xyz: the camera's forward direction
    camera_forward: [f32; 4],
    /// x: near distance, y: depth slices per unit of ln(depth / near), z: tiles per pixel
    /// across, w: tiles per pixel down
    cluster_params: [f32; 4],
    /// x: extra directional lights, y: local (point and spot) lights, z: decals
    light_counts: [u32; 4],
    /// Directional lights after the main one: direction they travel...
    extra_directions: [[f32; 4]; MAX_DIRECTIONAL_LIGHTS - 1],
    /// ...and color times intensity.
    extra_colors: [[f32; 4]; MAX_DIRECTIONAL_LIGHTS - 1],
    /// The environment's irradiance as L2 spherical harmonics (rgb), divided by π.
    sh: [[f32; 4]; 9],
    /// x: sky intensity (0 without an environment), y: the specular cube map's last mip
    environment: [f32; 4],
    /// The light probe volume's first probe (w: 1 when there is a volume)...
    probe_min: [f32; 4],
    /// ...the distance between probes...
    probe_cell: [f32; 4],
    /// ...and the probes along each axis.
    probe_counts: [u32; 4],
    /// x: 1 / width, y: 1 / height, z: 1 when screen-space ambient occlusion is on,
    /// w: the roughness past which screen-space reflections stop counting (0 when off)
    screen: [f32; 4],
    /// x: the roughness past which the ray-traced reflections stop counting (0 when they are
    /// off), y and z: one over the traced width and height, in pixels of the frame
    reflections: [f32; 4],
    /// x: the debug view
    debug: [u32; 4],
    /// x: how wide the sun's penumbra grows per metre between a surface and what shadows it
    /// (0 for hard shadows), y: 1 when a local light's radius softens its shadow, z: how far
    /// the contact shadows march in metres (0 when off), w: the near plane of a local light's
    /// shadow projection
    soft_shadows: [f32; 4],
    /// x: 1 when a procedural sky lights the scene (0 leaves the cube map to it), y: how far
    /// the aerial-perspective froxels reach, in world units, z: the mip of the sky-view table
    /// the ambient light reads, w: the last mip there is
    atmosphere: [f32; 4],
    /// x: the fog's density, y: the height it is quoted at, z: how fast it thins going up,
    /// w: how forward it scatters
    fog: [f32; 4],
    /// rgb: what the fog scatters, w: how far the froxels reach in world units (0: no fog)
    fog_albedo: [f32; 4],
    /// x and y: which way the wind blows (horizontal and unit length), z: how fast, in meters
    /// a second, w: how strong the gust on top of it is now
    wind: [f32; 4],
    /// x: this frame's wind time in seconds, y: last frame's, which is the time the pre-pass
    /// sways at so that a banner's motion vector is its movement and not the whole frame
    wind_time: [f32; 4],
    /// The surface-state window ([`crate::surface_state`]): x and y the (-X, -Z) corner in
    /// world space, z metres a texel, w texels across. All zero with no surface state, and w
    /// is what every shader tests before it reads a texel.
    surface: [f32; 4],
    /// x: the seconds the puddles ripple at, y: how hard it is raining, 0 to 1, z: 1 while
    /// snow is falling
    surface_weather: [f32; 4],
    /// The cloud deck ([`crate::clouds`]), as `common/clouds.wgsl` unpacks it: the slab, the
    /// weather map and the detail frequencies. All zero with no clouds, and the fourth
    /// component of the first is the switch every shader that reads them tests.
    cloud_slab: [f32; 4],
    cloud_weather: [f32; 4],
    cloud_detail: [f32; 4],
    /// The cloud shadow map's window: x and y the (-X, -Z) corner in world space, z how wide
    /// it is in metres, w 1 while the deck throws a shadow at all.
    cloud_shadow: [f32; 4],
    /// Toon shading ([`crate::toon`]): x the bands (0 when it is off), y the softness of an
    /// edge, z the shadow floor, w the rim's strength...
    toon: [f32; 4],
    /// ...rgb the shadow tint, w the highlight's strength...
    toon_shadow: [f32; 4],
    /// ...and rgb the rim's colour, w the highlight's size.
    toon_rim: [f32; 4],
}

/// A shadow view's uniform (`shadow.wgsl`): the light's view-projection, and the wind beside
/// it, because a caster that sways has to bend in the cascade by exactly as much as it bends
/// in the forward pass or a banner waves while its shadow stands still.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct ShadowViewUniform {
    view_proj: [[f32; 4]; 4],
    /// As the frame uniform's.
    wind: [f32; 4],
    /// x: this frame's wind time in seconds (the cascade never needs last frame's), y: the
    /// appearance override's dither phase.
    wind_time: [f32; 4],
}

/// How bright the star field is at its brightest, in the same units the sky-view table is in.
///
/// Small: a star is a point of light against a sky that is not quite black, and the exposure
/// the rest of the frame is metered at is what decides how many of them a player sees.
const STAR_INTENSITY: f32 = 0.06;

/// How much of the night a sun pointing this way is: 1 once it is properly down, 0 once it is
/// properly up, and a smooth ramp over the couple of degrees between, which is twilight.
fn night(to_sun: Vec3) -> f32 {
    let t = ((to_sun.y + 0.14) / 0.16).clamp(0.0, 1.0);
    1.0 - t * t * (3.0 - 2.0 * t)
}

/// Whether the frame's main light is the moon standing in for a sun the scene does not have.
///
/// The main light is the `sun` where a scene has one; without one it is the first light with
/// shadows, and a scene that lights its night by a `moon` with shadows makes that the moon.
/// It then takes the cascades and shades as the key light does, and only the sky is told it
/// is the moon.
fn moon_is_key(light: &DirectionalLight) -> bool {
    light.moon && !light.sun
}

/// What the scene view shows instead of the lit scene, to inspect how a frame is built.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum DebugView {
    /// The lit scene.
    #[default]
    None,
    /// Base color (textures times factors), unlit.
    Albedo,
    /// World-space shading normals (after normal maps) as colors.
    Normals,
    /// How many point and spot lights shade each pixel's cluster: blue for none, green, then
    /// red at 16, white beyond.
    LightClusters,
    /// Which of the main light's shadow cascades each surface uses: red, green, blue, yellow.
    Cascades,
    /// How many times each pixel is drawn, brighter for more.
    Overdraw,
    /// The voxel clipmap the dynamic global illumination traces, marched a ray per pixel and
    /// tinted by the cascade each voxel came from. Needs the Full tier; without it the scene
    /// is drawn as usual.
    Voxels,
    /// The dynamic probes as balls shaded with the light they hold, over a dim view of the
    /// voxels they traced. Probes that gave up (inside geometry) are dark grey. Needs the
    /// Full tier and the probes turned on.
    Probes,
    /// The denoised ray-traced reflections on their own, without the surface's own colour or
    /// the split-sum BRDF: what the rays found. Black where none were traced. Needs a GPU with
    /// ray queries and reflections turned on.
    Reflections,
    /// How far each reflection ray travelled, from white at the surface to black at the ray
    /// distance. Black also where nothing was traced, which the [`DebugView::Reflections`]
    /// view tells apart.
    ReflectionRays,
    /// A colour per meshlet, so the clusters the GPU culls and draws are visible as clusters.
    /// Anything still on the vertex path — foliage, terrain, skinned and transparent meshes —
    /// keeps its own colour, which is what makes the two tell apart. Needs the Full tier.
    Meshlets,
    /// What the depth pyramid culled: only the meshlets it found hidden are drawn, so the
    /// scene shows the work the occlusion test saved. Needs the Full tier and a frame with a
    /// depth pre-pass, which is what the pyramid is built from.
    Occlusion,
    /// A colour per cluster of a virtual model, so the cut the traversal picked is visible as
    /// the patches it is. Everything else keeps its own colour, which is what makes a virtual
    /// model tell apart from a mesh beside it.
    Clusters,
    /// Which level of the DAG each cluster came from: green at the source triangles, through
    /// yellow, to red at the root. A model that is all one colour is a cut that never moved.
    ClusterLevel,
    /// A colour per resident page, so a fly-through shows what is streaming: patches that
    /// change colour are pages arriving, and patches that keep changing are page thrash.
    Pages,
    /// How far each pixel is from the exposure, in stops: grey at middle grey, warm above it,
    /// cool below, white where the highlights clip and black where the shadows crush. The one
    /// debug view that is exposed and tonemapped, because it is about the exposure.
    Exposure,
    /// The lens's circle of confusion: warm behind the focus plane, cool in front of it, black
    /// at it, brighter the further out of focus. Needs a perspective camera.
    CircleOfConfusion,
    /// This frame's motion vectors: direction in red and green, length in brightness, black
    /// where nothing moved.
    Velocity,
    /// The volumetric fog's in-scattered light on its own, with nothing of the surfaces in it:
    /// the shafts through a window and the glow round a lamp, and nothing else.
    Fog,
    /// How much the fog has taken out of what is behind it: black where it has taken
    /// everything, white where there is no fog. This is the froxel grid, so its slices and its
    /// jitter show here if they show anywhere.
    Froxels,
    /// The rain occlusion map: the world around the camera seen from straight above, white
    /// high and black low, deep blue where the map found nothing to land on. What the
    /// precipitation pass reads to keep drops out from under a roof, and nothing else, so a
    /// roof missing from here is a roof rain will fall through. Blank without precipitation,
    /// which is when the map is not drawn at all.
    RainOcclusion,
    /// The cooked sky-exposure map the surface grid is using: white under open sky, black
    /// under a solid roof, and deep blue outside the grid's window, where nothing is known and
    /// open sky is assumed. What decides where the rain wets the ground and the snow settles,
    /// so a barn floor that goes wet is a barn missing from here.
    SkyExposure,
    /// The surface state: wetness in red, the snow lying over it in green and white, and the
    /// standing water the hollows have filled to in blue — with the same noise on them that
    /// the shading uses, so what is shown is what is shaded. Deep blue outside the window,
    /// black in a scene with no surface grid.
    Wetness,
    /// The cloud shadow map: what the deck overhead leaves of the sun over each square of
    /// ground around the camera, white in open sun and black under a cloud, north up and east
    /// right. Four kilometres across at eight metres a texel, which is wider than any shadow
    /// cascade. Deep blue in a scene with no clouds, which is not the same picture as a sky
    /// that lets everything through.
    CloudShadow,
    /// Only the light: every surface a plain mid grey, lit as usual, with its mesh's own
    /// normals (normal maps left out), so the lighting shows without the materials over it.
    LightingOnly,
    /// The same with the normal maps: the light as the surface detail catches it.
    DetailLighting,
    /// The motion vectors an upscaler or TAA reprojects by: the direction in red (right) and
    /// green (down), brighter the longer, full at eight render pixels a frame, and black where
    /// nothing moved. The sky shows the camera's own motion. Drawn in any anti-aliasing mode,
    /// since it turns the pre-pass on.
    MotionVectors,
    /// The reactive mask an upscaler is handed, in grey, with the transparency mask in blue
    /// where it reaches past it: where particles, rain, hair strands and transparent surfaces
    /// tell the upscaler to trust this frame over its history. Black when no upscaler draws.
    ReactiveMask,
    /// DLSS Ray Reconstruction's guide buffers in quadrants: the diffuse albedo top left, the
    /// specular albedo top right, and the reflection rays' hit distance bottom left (white at
    /// the surface, black by 50 metres and where nothing was traced). Turns the traced
    /// reflections on for the frame, like the reflection views; black wherever Ray
    /// Reconstruction does not draw the frame.
    GuideBuffers,
}

impl DebugView {
    pub const ALL: [Self; 29] = [
        Self::None,
        Self::Albedo,
        Self::Normals,
        Self::LightClusters,
        Self::Cascades,
        Self::Overdraw,
        Self::Voxels,
        Self::Probes,
        Self::Reflections,
        Self::ReflectionRays,
        Self::Meshlets,
        Self::Occlusion,
        Self::Clusters,
        Self::ClusterLevel,
        Self::Pages,
        Self::Exposure,
        Self::CircleOfConfusion,
        Self::Velocity,
        Self::Fog,
        Self::Froxels,
        Self::RainOcclusion,
        Self::SkyExposure,
        Self::Wetness,
        Self::CloudShadow,
        Self::LightingOnly,
        Self::DetailLighting,
        Self::MotionVectors,
        Self::ReactiveMask,
        Self::GuideBuffers,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::None => "Lit",
            Self::Albedo => "Albedo",
            Self::Normals => "Normals",
            Self::LightClusters => "Light clusters",
            Self::Cascades => "Shadow cascades",
            Self::Overdraw => "Overdraw",
            Self::Voxels => "Voxels",
            Self::Probes => "Probes",
            Self::Reflections => "Traced reflections",
            Self::ReflectionRays => "Reflection ray distance",
            Self::Meshlets => "Meshlets",
            Self::Occlusion => "Occlusion culled",
            Self::Clusters => "Clusters",
            Self::ClusterLevel => "Cluster level",
            Self::Pages => "Cluster pages",
            Self::Exposure => "Exposure",
            Self::CircleOfConfusion => "Circle of confusion",
            Self::Velocity => "Velocity",
            Self::Fog => "Fog",
            Self::Froxels => "Fog froxels",
            Self::RainOcclusion => "Rain occlusion",
            Self::SkyExposure => "Sky exposure",
            Self::Wetness => "Wetness",
            Self::CloudShadow => "Cloud shadow",
            Self::LightingOnly => "Lighting only",
            Self::DetailLighting => "Detail lighting",
            Self::MotionVectors => "Motion vectors",
            Self::ReactiveMask => "Reactive mask",
            Self::GuideBuffers => "Guide buffers",
        }
    }

    /// Whether the view is the scene lit as usual on grey surfaces, which keeps the post chain
    /// (exposure, bloom, tone mapping) the lit view has.
    pub fn is_lighting(self) -> bool {
        matches!(self, Self::LightingOnly | Self::DetailLighting)
    }

    /// The shader's code for this view. The voxel view is a pass of its own over the finished
    /// scene, so the forward shader draws that frame normally.
    fn code(self) -> u32 {
        match self {
            // These are passes of their own over the finished scene (or, for the exposure,
            // part of the composite), so the forward shader draws the frame normally.
            Self::Voxels
            | Self::Probes
            | Self::Exposure
            | Self::CircleOfConfusion
            | Self::Velocity
            | Self::RainOcclusion
            | Self::CloudShadow
            | Self::MotionVectors
            | Self::ReactiveMask
            | Self::GuideBuffers => 0,
            other => other as u32,
        }
    }

    /// Whether this view shows the traced reflections, which asks for them to be traced even
    /// where a surface would have skipped them.
    fn shows_reflections(self) -> bool {
        matches!(
            self,
            Self::Reflections | Self::ReflectionRays | Self::GuideBuffers
        )
    }
}

/// Photometric profiles a renderer can hold: distinct IES files, one layer each of an array
/// texture that every spot light reads through the layer it names.
///
/// Eight until Phase 25. One room needs a few; a level's lighting is a few dozen fixture
/// types -- downlights, wall washers, sconces, street lamps, each with its own file -- and a
/// layer is a 128 x 64 table in half floats, sixteen kilobytes, so sixty-four of them is a
/// megabyte. Past it [`Renderer::photometric_profile`] returns `None`, says so, and a light
/// that asked keeps its plain cone. The layers are never given back: a profile keeps its layer
/// for the life of the renderer, so it is sixty-four distinct profiles over every scene the
/// renderer loads, not each one.
pub const MAX_PHOTOMETRIC_PROFILES: usize = 64;

/// Every photometric profile a spot light has asked for, in one array texture.
///
/// A clustered forward renderer shades hundreds of lights in one pass and cannot bind a
/// texture per light, so the profiles live in an array and a light carries the layer it uses.
struct PhotometricAtlas {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    /// The profiles in layer order, so the same one asked for twice takes one layer.
    profiles: Vec<ackee_asset::ies::IesProfile>,
}

impl PhotometricAtlas {
    fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("ackee photometric profiles"),
            size: wgpu::Extent3d {
                width: ackee_asset::ies::IES_WIDTH as u32,
                height: ackee_asset::ies::IES_HEIGHT as u32,
                depth_or_array_layers: MAX_PHOTOMETRIC_PROFILES as u32,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R16Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        // Every layer starts at one, so a light pointing at a layer nothing wrote is the
        // plain cone rather than darkness.
        let texels = ackee_asset::ies::IES_WIDTH * ackee_asset::ies::IES_HEIGHT;
        let white = vec![crate::environment::half(1.0); texels];
        for layer in 0..MAX_PHOTOMETRIC_PROFILES {
            write_profile_layer(queue, &texture, layer, &white);
        }
        let view = texture.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            ..Default::default()
        });
        Self {
            texture,
            view,
            profiles: Vec::new(),
        }
    }

    /// The layer a profile has, uploading it if the scene has not used it yet. The frame binds
    /// the array, so the layer's texels wait for it
    /// ([`GpuWrites`](crate::asset_changes::GpuWrites)).
    fn layer(
        &mut self,
        writes: &mut crate::asset_changes::GpuWrites,
        profile: &ackee_asset::ies::IesProfile,
    ) -> Option<u32> {
        if let Some(index) = self.profiles.iter().position(|p| p == profile) {
            return Some(index as u32);
        }
        if self.profiles.len() == MAX_PHOTOMETRIC_PROFILES {
            ackee_core::log::warn!(
                limit = MAX_PHOTOMETRIC_PROFILES,
                "too many photometric profiles; this light keeps its plain cone"
            );
            return None;
        }
        let texels: Vec<u16> = profile
            .samples
            .iter()
            .map(|value| crate::environment::half(*value))
            .collect();
        let layer = self.profiles.len();
        let (destination, layout, size) = profile_layer(&self.texture, layer);
        writes.write_texture(destination, bytemuck::cast_slice(&texels), layout, size);
        self.profiles.push(profile.clone());
        Some(layer as u32)
    }
}

/// Fills a layer of the atlas, when it is made and before any frame binds it.
fn write_profile_layer(queue: &wgpu::Queue, texture: &wgpu::Texture, layer: usize, texels: &[u16]) {
    let (destination, layout, size) = profile_layer(texture, layer);
    queue.write_texture(destination, bytemuck::cast_slice(texels), layout, size);
}

/// Where a layer of the atlas is, how its texels are laid out, and how many there are.
fn profile_layer(
    texture: &wgpu::Texture,
    layer: usize,
) -> (
    wgpu::TexelCopyTextureInfo<'_>,
    wgpu::TexelCopyBufferLayout,
    wgpu::Extent3d,
) {
    let width = ackee_asset::ies::IES_WIDTH as u32;
    let height = ackee_asset::ies::IES_HEIGHT as u32;
    (
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin: wgpu::Origin3d {
                x: 0,
                y: 0,
                z: layer as u32,
            },
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(width * 2),
            rows_per_image: Some(height),
        },
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    )
}

/// A light's colour times the colour of its temperature.
///
/// A light that says 6500 K -- which is what every light says unless it says otherwise -- is
/// tinted by white and comes out exactly the colour it was.
fn tinted(color: [f32; 3], temperature: f32) -> [f32; 3] {
    let tint = crate::grading::color_from_temperature(temperature);
    std::array::from_fn(|i| color[i] * tint[i])
}

/// The renderer's light unit is the kilolux; lumens and candela convert with this.
const LUX_PER_LIGHT_UNIT: f32 = 1000.0;

/// Rec. 709's luminance weights, for the one place the CPU has to reduce a colour to how
/// bright it is: the light an eye's pupil is adapting to.
const LUMINANCE_WEIGHTS: [f32; 3] = [0.2126, 0.7152, 0.0722];

/// A point or spot light as the shaders see it.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct LocalLightUniform {
    /// xyz: world position, w: range
    position_range: [f32; 4],
    /// rgb: color times intensity in candela / 1000, w: the kind ([`LightKind`])
    color: [f32; 4],
    /// xyz: spot direction (where it points), w: the source radius in meters
    direction: [f32; 4],
    /// x: angle scale, y: angle offset (spot lights), z: first shadow layer + 1 (0: no
    /// shadow), w: shadow texel size at 1 m
    spot: [f32; 4],
    /// Area lights: xyz the rectangle's local X axis in world space, w its half width (or,
    /// for a disc, its radius)
    axis_x: [f32; 4],
    /// Area lights: xyz the local Y axis, w the half height; the sign of w is -1 when the
    /// light shines from both sides
    axis_y: [f32; 4],
}

/// What shape a local light is, as `color.w`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LightKind {
    Point = 0,
    Spot = 1,
    Rect = 2,
    Disc = 3,
}

/// A point, spot or area light gathered from the world.
#[derive(Debug, Clone, Copy)]
struct LocalLight {
    kind: LightKind,
    position: Vec3,
    direction: Vec3,
    color: [f32; 3],
    /// Candela.
    intensity: f32,
    range: f32,
    /// Spot lights: cosines of the inner and outer half-angles.
    cone: Option<(f32, f32)>,
    /// Spot lights: the outer half-angle.
    outer_angle: f32,
    shadows: bool,
    /// How big the source is: a bulb's radius, or an area light's half extents.
    radius: f32,
    /// Area lights: the light's own X and Y axes in world space, and their half extents.
    axis_x: Vec3,
    axis_y: Vec3,
    half_size: [f32; 2],
    two_sided: bool,
    /// Spot lights: the photometric profile's layer.
    profile: Option<u32>,
    /// Spot lights: the multiplier on the shaft the fog draws for it.
    volumetric: f32,
}

impl Default for LocalLight {
    fn default() -> Self {
        Self {
            kind: LightKind::Point,
            position: Vec3::ZERO,
            direction: Vec3::NEG_Z,
            color: [1.0; 3],
            intensity: 0.0,
            range: 1.0,
            cone: None,
            outer_angle: 0.0,
            shadows: false,
            radius: 0.0,
            axis_x: Vec3::X,
            axis_y: Vec3::Y,
            half_size: [0.0; 2],
            two_sided: false,
            profile: None,
            volumetric: 1.0,
        }
    }
}

/// The brightest a light's strongest channel can be and still be a light that is off: a
/// ten-thousandth of a candela (or, for an area light, of a candela a square metre), which no
/// exposure the engine offers lifts off black. See [`LocalLight::is_dark`].
const DARK_LIGHT: f32 = 1.0e-4;

impl LocalLight {
    /// Whether the light is off: its intensity or its colour is zero, or so near it that it
    /// could not light anything a camera would show. A dark light is left out of the frame
    /// before anything else sees it -- the light budget, the clusters, the shadow slots, the fog's
    /// beams, the characters' lighting -- so a game can switch lights off by intensity (a
    /// generator's circuit, a fungus that has not glowed yet) and pay nothing for them. A
    /// number that is not one is dark too, rather than a NaN in every cluster it touches.
    fn is_dark(&self) -> bool {
        let peak = self.color[0].max(self.color[1]).max(self.color[2]) * self.intensity;
        !(peak > DARK_LIGHT && peak.is_finite())
    }

    fn uniform(&self) -> LocalLightUniform {
        let scale = self.intensity / LUX_PER_LIGHT_UNIT;
        let (angle_scale, angle_offset) = match self.cone {
            // Filament's smooth angular falloff.
            Some((cos_inner, cos_outer)) => {
                let angle_scale = 1.0 / (cos_inner - cos_outer).max(1e-4);
                (angle_scale, -cos_outer * angle_scale)
            }
            None => (0.0, 0.0),
        };
        let sided = if self.two_sided { -1.0 } else { 1.0 };
        LocalLightUniform {
            position_range: self.position.extend(self.range.max(1e-3)).to_array(),
            color: [
                self.color[0] * scale,
                self.color[1] * scale,
                self.color[2] * scale,
                self.kind as u32 as f32,
            ],
            direction: self.direction.extend(self.radius.max(0.0)).to_array(),
            spot: [angle_scale, angle_offset, 0.0, 0.0],
            // A spot light has no area axes, so the first one carries its photometric
            // profile's layer plus one (0: the plain cone).
            axis_x: self
                .axis_x
                .extend(match self.kind {
                    LightKind::Spot => self.profile.map_or(0.0, |layer| layer as f32 + 1.0),
                    _ => self.half_size[0],
                })
                .to_array(),
            axis_y: self.axis_y.extend(self.half_size[1] * sided).to_array(),
        }
    }

    /// How far the light reaches from its position, for the cluster cull.
    ///
    /// An area light's own extent counts: a two-metre panel lights a surface two metres
    /// beyond where a point at its centre would.
    fn cull_radius(&self) -> f32 {
        let extent = match self.kind {
            LightKind::Rect => (self.half_size[0].powi(2) + self.half_size[1].powi(2)).sqrt(),
            LightKind::Disc => self.half_size[0],
            _ => self.radius,
        };
        self.range + extent
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct MaterialUniform {
    base_color: [f32; 4],
    /// x: metallic, y: roughness, z: normal scale, w: occlusion strength
    params: [f32; 4],
    /// rgb: emissive
    emissive: [f32; 4],
    /// x: 1 with a normal map; y: a bit per map (in [`MaterialDesc::maps`] order) that uses
    /// the second UV set
    maps: [u32; 4],
    /// x: alpha cutoff, y: 1 for a first-person view model ([`MaterialDesc::view_model`])
    alpha: [f32; 4],
    /// The global material parameters this material multiplies by, as slot + 1 (0: none):
    /// x base colour, y roughness, z emissive.
    parameters: [u32; 4],
    /// x: clearcoat, y: clearcoat roughness, z: sheen roughness, w: specular
    layers: [f32; 4],
    /// rgb: sheen colour, w: the dielectric F0 the index of refraction gives
    sheen: [f32; 4],
    /// rgb: specular colour, w: emissive strength
    specular: [f32; 4],
    /// x: anisotropy, y: its rotation, z: transmission, w: volume thickness
    anisotropy: [f32; 4],
    /// rgb: the Beer-Lambert coefficient per meter, w: 1 when the volume attenuates
    volume: [f32; 4],
    /// x: iridescence, y: its index of refraction, z and w: the film's thickness in
    /// nanometers where its map is black and where it is white
    iridescence: [f32; 4],
    /// xy: the texture transform's scale, zw: its offset
    transform: [f32; 4],
    /// x: sin of the transform's rotation, y: cos, z: a bit per layer that is present
    transform_extra: [f32; 4],
    /// rgb: what tints light that goes all the way through a thin part, w: the thickness
    /// scale. Both come from the material's diffusion profile.
    subsurface: [f32; 4],
    /// x: how deep the height map goes in UV units (0: no parallax), y: how many times the
    /// detail normal tiles, z: how strongly it counts
    surface: [f32; 4],
    /// Skin: x the second specular lobe's roughness as a fraction of the first's, y how much
    /// of the specular it is, z how many times the pore normal tiles, w how strongly it counts
    skin_lobes: [f32; 4],
    /// Skin: x cavity strength, y specular occlusion, z peach fuzz, w how tightly the fuzz is
    /// held to grazing angles
    skin_detail: [f32; 4],
    /// Skin: what each channel of the region mask multiplies the roughness by
    skin_regions: [f32; 4],
    /// Skin: xyz this frame's three wrinkle weights, already driven by the morphs that own
    /// them, w how strongly the wrinkle normals count
    skin_wrinkles: [f32; 4],
    /// Eye: x how far behind the cornea the iris sits in UV units, y the cornea's index of
    /// refraction, z the iris radius in UV units, w the limbus band's width
    eye_iris: [f32; 4],
    /// Eye: xy where the iris sits in the mesh's UVs, z this frame's pupil radius as a
    /// fraction of the iris radius, w how bright the caustic on the far side of the iris is
    eye_pupil: [f32; 4],
    /// x: which surface this is ([`crate::faces::SurfaceKind::code`]), y: the metres at which
    /// the pores have faded out, z: the vein strength, w: how much darker the back of the
    /// mouth is (teeth) or how much the occlusion shell darkens what is behind it
    character: [f32; 4],
    /// x and y: where along the second UV the teeth's darkening begins and is complete,
    /// z: the pupil radius the iris texture was painted with, as a fraction of the iris radius
    character_extra: [f32; 4],
    /// Texture streaming (Phase 28i): per map in [`MaterialDesc::maps`] order, 0 for a map
    /// that does not stream, else `(slot + 1) << 5 | top`, where `top` is the level of the
    /// whole chain the bound texture's first level is. What `texture_feedback_map` reads.
    streams: [[u32; 4]; 3],
}

/// Maps a material binds: the five core ones plus clearcoat, sheen and the packed layer map.
pub(crate) const MATERIAL_MAPS: usize = 10;

/// The bits of `transform_extra.z`: which layers this material has. The shader branches on
/// them so a plain material pays for none of it.
const LAYER_CLEARCOAT: u32 = 1;
const LAYER_SHEEN: u32 = 2;
const LAYER_ANISOTROPY: u32 = 4;
const LAYER_TRANSMISSION: u32 = 8;
const LAYER_IRIDESCENCE: u32 = 16;
const LAYER_TRANSFORM: u32 = 32;
/// Skin's second specular lobe. A flag like the rest of them, because the lobe is a layer of
/// the shading in exactly the sense the others are -- and because the layered path is what has
/// to run for it to exist at all.
const LAYER_DUAL_LOBE: u32 = 64;

/// How rough skin's peach-fuzz lobe is. Vellus hair is soft and unaligned, so the lobe it
/// makes is wide; a fabric's sheen is much tighter and is where the extension's own roughness
/// still applies.
const FUZZ_ROUGHNESS: f32 = 0.6;

/// Where `MaterialUniform::skin_wrinkles` begins, for the per-frame write that drives it.
const WRINKLE_OFFSET: u64 = std::mem::offset_of!(MaterialUniform, skin_wrinkles) as u64;
/// Where `MaterialUniform::eye_pupil` begins, likewise.
const PUPIL_OFFSET: u64 = std::mem::offset_of!(MaterialUniform, eye_pupil) as u64;

/// Which forward pipeline draws a mesh.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct PipelineKey {
    template: MaterialTemplate,
    skinned: bool,
    double_sided: bool,
    /// Whether the vertex shader applies the mesh's blendshapes itself (morphs.rs). A mesh with
    /// no targets is never this, which is what keeps every pipeline it has ever used exactly
    /// the pipeline it used before there was a vertex morph path at all.
    morphing: bool,
}

impl PipelineKey {
    /// Every key built when the renderer starts. The morphing half is not here: those
    /// pipelines are built the first frame a morphing mesh takes the vertex path, which on the
    /// Full tier with a geometry arena is never.
    fn all() -> impl Iterator<Item = Self> {
        [
            MaterialTemplate::Lit,
            MaterialTemplate::Unlit,
            MaterialTemplate::Masked,
            MaterialTemplate::Transparent,
        ]
        .into_iter()
        .flat_map(|template| {
            [(false, false), (false, true), (true, false), (true, true)].map(
                |(skinned, double_sided)| Self {
                    template,
                    skinned,
                    double_sided,
                    morphing: false,
                },
            )
        })
    }

    /// The key whose depth-reuse pipeline draws this one ([`Renderer::set_depth_reuse`]), or
    /// `None` where there is none: a transparent or morphing draw. Those pipelines draw both
    /// faces, so a single- and a double-sided key come to the double-sided one.
    fn reuse_key(self) -> Option<Self> {
        if self.morphing || self.template == MaterialTemplate::Transparent {
            return None;
        }
        Some(Self {
            template: match self.template {
                MaterialTemplate::Unlit | MaterialTemplate::Masked => self.template,
                _ => MaterialTemplate::Lit,
            },
            skinned: self.skinned,
            double_sided: true,
            morphing: false,
        })
    }

    /// Opaque draws are sorted by this.
    fn order(self) -> (u8, bool, bool, bool) {
        (
            self.template as u8,
            self.skinned,
            self.morphing,
            self.double_sided,
        )
    }

    /// Whether the GPU-driven path can draw this key. Skinned meshes are posed rather than
    /// fetched, morphing ones carry a vertex buffer the arena knows nothing about, and
    /// transparent ones have to be drawn back to front.
    fn takes_meshlets(self) -> bool {
        !self.skinned
            && !self.morphing
            && matches!(
                self.template,
                MaterialTemplate::Lit | MaterialTemplate::Unlit | MaterialTemplate::Masked
            )
    }
}

/// One mesh to draw: its resources, placement and joint palette.
#[derive(Debug, Clone, Copy)]
struct Draw {
    /// For motion vectors: last frame's transform is looked up by entity.
    entity: Option<Entity>,
    mesh: Handle<GpuMesh>,
    material: Handle<Material>,
    key: PipelineKey,
    model: Mat4,
    /// Skinned meshes on the vertex path: the joint palette's offset.
    skin_offset: Option<u32>,
    /// Meshes the skinning pass posed into the arena: where the copy sits. The draw then binds
    /// the arena as its vertex buffer and is in every other way an unskinned one.
    posed: Option<crate::skinning::PosedRange>,
    /// Meshes morphed in the vertex shader: the dynamic offset of this draw's eight (slot,
    /// weight) pairs. `None` for everything else, including a morphing mesh drawn from a posed
    /// copy, whose shapes are already in its vertices.
    morph: Option<u32>,
    /// Which draw of the model this is, which with the entity names its posed copy.
    slot: u32,
    /// How much of this draw's dither survives: 1 for everything but a model crossing between
    /// two levels of detail, where the two share the pixels between them.
    fade: f32,
    /// Whether the material leans in the wind ([`MaterialDesc::sway`]).
    sway: bool,
    /// Whether this draw goes into the shadow views at all ([`MaterialDesc::cast_shadows`]).
    cast_shadows: bool,
    /// Whether this is a first-person view model ([`MaterialDesc::view_model`]).
    view_model: bool,
    /// Whether rooms culled it ([`crate::rooms`]): it is drawn into the sun's views only.
    behind: bool,
    /// Whether the GPU-driven path culls and draws it (its mesh's meshlets), decided once where
    /// the draw is made rather than again by every list that asks.
    driven: bool,
    /// The entity's appearance override ([`crate::Appearance`]) as the object buffer carries
    /// it: zero for none.
    appearance: crate::appearance::ObjectAppearance,
}

/// A static mesh's draw as extraction leaves it: entity, model, renderer, fade, and whether
/// the rooms culled it.
type MeshEntry = (Option<Entity>, Mat4, MeshRenderer, f32, bool);

/// Static meshes a task of extraction's walk takes on the worker pool.
const EXTRACT_CHUNK: usize = 256;

impl Draw {
    /// Whether the material asks for something only the classic vertex path does: a sway, a
    /// mesh left out of the shadow views, or a view model's squeezed depth -- or the entity
    /// has an appearance override, whose dither the shadow views need a fragment stage for.
    /// The GPU-driven path emits its vertices and picks its casters without a material to ask.
    fn needs_vertex_path(&self) -> bool {
        self.sway
            || !self.cast_shadows
            || self.view_model
            || self.appearance != crate::appearance::ObjectAppearance::default()
    }

    /// Which shadow pipeline the draw casts with: 0 opaque (depth only), 1 masked (the
    /// material's cutoff, and an override's dither), 2 an opaque material under an override's
    /// opacity (the dither alone).
    fn shadow_mode(&self) -> u8 {
        match (
            self.key.template == MaterialTemplate::Masked,
            self.appearance.dithered(),
        ) {
            (true, _) => 1,
            (false, true) => 2,
            (false, false) => 0,
        }
    }
}

/// What forward draws must share to be one instanced draw.
type ForwardBatchKey = (
    PipelineKey,
    Handle<Material>,
    Handle<GpuMesh>,
    Option<u32>,
    // The posed copy's first vertex in the arena. Two characters sharing a mesh are different
    // geometry once they are posed, so this is part of what a batch must share: without it
    // they would batch into one instanced draw over one of the two poses.
    Option<u32>,
    // The morph pairs' dynamic offset, for the same reason: two faces sharing a head mesh wear
    // different expressions, and an instanced draw would give them one.
    Option<u32>,
);
/// One draw of the frame before it becomes a [`Draw`]: where it is, what it draws with, what
/// poses it, how much of its dither survives, and which draw of its model it is.
///
/// The fifth element is what makes it a skinned draw: the entity's index among the frame's
/// palettes, the slot the draw occupies in its model, and how its joints carry a vertex.
type SceneEntry = (
    Option<Entity>,
    Mat4,
    Handle<GpuMesh>,
    Handle<Material>,
    Option<(usize, u32, crate::skinning::SkinningMode)>,
    f32,
    u32,
    // Whether rooms culled it: then it goes only into the sun's views, the ray scene and the
    // clipmap (ADR 0064).
    bool,
);

/// What shadow draws must share: masked, skinned, morphing, the material (masked only), mesh,
/// palette, posed copy and morph pairs.
type ShadowBatchKey = (
    u8,
    bool,
    bool,
    Option<Handle<Material>>,
    Handle<GpuMesh>,
    Option<u32>,
    Option<u32>,
    Option<u32>,
);

/// The camera values a frame is drawn with.
pub(crate) struct FrameCamera {
    view_proj: Mat4,
    projection: Mat4,
    near: f32,
    far: f32,
    /// Orthographic (2D) cameras get no point or spot lights.
    perspective: bool,
    position: Vec3,
    forward: Vec3,
    right: Vec3,
    up: Vec3,
    clear_color: [f64; 4],
}

/// Everything one frame draws, read out of the world by [`Renderer::extract`] and handed to
/// [`Renderer::draw`].
///
/// Splitting the frame in two at this line is what lets the draw run somewhere other than
/// where the world was read: `extract` touches the world and no GPU state, `draw` touches GPU
/// state and never the world.
///
/// The packet owns everything in it (Phase 23): it borrows nothing from the world, so it can
/// be sent to another thread and outlive the frame it was read in. What it took from
/// components it copied, except a skinned model's pose, which it shares (see [`SkinnedPose`]).
pub(crate) struct FramePacket {
    pub(crate) camera: FrameCamera,
    /// The light that casts the shadows and gives the ambient light.
    pub(crate) light_transform: Transform,
    pub(crate) light: DirectionalLight,
    pub(crate) content: FrameContent,
    pub(crate) settings: FrameSettings,
    /// The asset pools as they stood when the world was read.
    pub(crate) pools: FramePools,
    /// What the assets half changed since the last packet: the meshes for the arena, and the
    /// changes the frame's own state is built from ([`crate::asset_changes`]).
    pub(crate) changes: crate::asset_changes::AssetChanges,
}

/// The asset pools a frame draws from: snapshots of the renderer's own
/// ([`crate::shared_pool`]), taken when its world was read (Phase 23, step 1).
///
/// The draw reads whole pools -- the ray scene's material table walks every material and
/// texture, and skinning, cloth, virtual geometry, the clipmap, terrain, foliage and hair look
/// their assets up as they go -- so the packet carries all of them. Taking them copies nothing;
/// a pool is copied (its slots, never its values) only when the assets half changes it while a
/// frame still holds a snapshot of it, which on one thread never happens, since the draw lets
/// go of its snapshots before the next frame's schedule runs.
#[derive(Debug, Clone, Default)]
pub(crate) struct FramePools {
    meshes: PoolSnapshot<GpuMesh>,
    virtual_meshes: PoolSnapshot<VirtualMesh>,
    textures: PoolSnapshot<GpuTexture>,
    materials: PoolSnapshot<Material>,
    terrains: PoolSnapshot<crate::terrain::GpuTerrain>,
    foliage_sets: PoolSnapshot<crate::foliage::GpuFoliage>,
    grooms: PoolSnapshot<GpuGroom>,
}

/// What the schedule set for a frame, rather than what the world holds.
///
/// The renderer keeps one as the main thread's own copy of every setting ([`Renderer`]'s
/// `settings`, Phase 23, step 3): the setters write it and the getters read it back, so what a
/// script or a menu reads is what it wrote whatever the frame half has got to. Each frame is
/// read with a copy of it, and the draw brings the frame half up to that copy
/// ([`Renderer::apply_frame_settings`]), doing on a change what a change needs -- a resize, a
/// new shadow atlas, a rebuilt bind group, a reconfigured surface, an upload -- and nothing
/// where nothing changed. A synchronous renderer also applies each setting to its frame half
/// the moment it is set, so what only the frame half knows (the render size above all) reads
/// back at once, as it always has, and the draw finds nothing left to do; a render thread would
/// apply them with the packet instead. The colour grading and the surface-state image travel as
/// `Arc`s held until they are set again, so a frame carries them without copying a lookup table
/// or an image, and they upload with the frame that first draws them.
#[derive(Debug, Clone)]
pub(crate) struct FrameSettings {
    post: crate::post::PostSettings,
    fog: crate::fog::FogSettings,
    shadows: crate::shadows::ShadowSettings,
    toon: Option<crate::toon::ToonSettings>,
    outline: Option<crate::toon::OutlineSettings>,
    atmosphere: Option<crate::atmosphere::AtmosphereSettings>,
    environment_intensity: f32,
    wind: WindFrame,
    previous_wind_seconds: f32,
    /// How each foliage set sways ([`Renderer::set_foliage_wind`]).
    foliage_sway: crate::foliage::FoliageSways,
    /// The material parameters' values; their slots stay with their names.
    parameters: crate::parameters::MaterialParameterValues,
    precipitation: Option<PrecipitationFrame>,
    clouds: Option<crate::clouds::CloudsFrame>,
    /// The grade, shared with the renderer's own until the schedule sets another.
    grading: std::sync::Arc<crate::grading::ColorGrading>,
    /// The surface-state image, likewise shared.
    surface: Option<std::sync::Arc<crate::surface_state::SurfaceStateImage>>,
    /// Whether a material or texture changed since the last frame took the flag, so the ray
    /// scene's material table is rebuilt from this frame's pools.
    material_table_stale: bool,
    capture_jitter: Option<Vec2>,
    hair: HairSettings,
    virtual_geometry: VirtualSettings,
    /// The lines drawn this frame, taken from the renderer's queue.
    debug_lines: Vec<crate::DebugLine>,
    /// What fixed ticks asked hair and cloth to advance by, taken from the accumulators.
    hair_step: Option<f32>,
    cloth_step: Option<f32>,
    /// The world's step, which is what everything that adapts over time adapts by.
    frame_delta: f32,
    /// The frame's real step, which the pause and the time scale leave alone (Phase 32a): what
    /// auto-exposure and the upscalers go by.
    frame_real_delta: f32,
    physical_camera: Option<crate::exposure::PhysicalCamera>,
    /// The profiler's frame when the world was read, which is the frame the GPU's timings
    /// are filed under.
    profiler_frame: Option<u64>,
    /// The render scales asked for ([`Renderer::set_render_scale`], and the quality mode's).
    render_scale: RenderScale,
    /// DLSS switched on over the device's capability, and the model it runs.
    dlss: bool,
    dlss_model: ackee_upscale::dlss::DlssModel,
    /// Frame generation, V-Sync and dynamic resolution as asked for.
    frame_generation: bool,
    vsync: crate::VsyncMode,
    dynamic: DynamicRequest,
    debug_view: DebugView,
    /// The pupil's override, and whether it was handed back to the light since the last frame
    /// (which starts the adaptation over).
    pupil: Option<f32>,
    pupil_reset: bool,
    voxels: VoxelSettings,
    probes: ProbeSettings,
    gpu_driven: bool,
    ray_tracing: bool,
    deterministic_streaming: bool,
    display_brightness: crate::grading::DisplayBrightness,
    scene_lists_clustered: bool,
    /// Whether virtual models trace through their clusters where the device can
    /// ([`Renderer::set_mega_geometry`]).
    mega_geometry: bool,
    /// Whether masked meshes trace through their opacity micromaps where the device can
    /// ([`Renderer::set_opacity_micromaps`]).
    opacity_micromaps: bool,
    /// Whether the forward pass tests against the pre-pass's depth ([`Renderer::set_depth_reuse`]).
    depth_reuse: bool,
    /// The scalability settings ([`Renderer::set_scalability`]): read by extraction (the level
    /// of detail bias) and by the draw (foliage, the light list, the fog shafts).
    scalability: crate::scalability::Scalability,
    /// Texture streaming's feedback this frame writes (Phase 28i): the frame's number, which
    /// its readback is taken by, and the words in use. `None` while nothing streams.
    texture_feedback: Option<(u64, u32)>,
}

/// The render scales a renderer is asked to draw at: `scale` without an upscaler, `upscale`
/// while one draws, and whether `upscale` was set by name since the quality mode chose it
/// (see [`Renderer::set_render_scale`]).
#[derive(Debug, Clone, Copy, PartialEq)]
struct RenderScale {
    scale: f32,
    upscale: f32,
    upscale_by_name: bool,
}

/// Dynamic resolution as asked for: whether it runs, its budget and bounds, and whether it is
/// held (see [`Renderer::set_dynamic_resolution`]).
#[derive(Debug, Clone, Copy, PartialEq)]
struct DynamicRequest {
    enabled: bool,
    settings: crate::DynamicResolution,
    held: bool,
}

/// The packet can go to another thread, which is what it is owned for. Not on the web, where
/// wgpu's handles are not `Send` and there is no render thread to send it to.
#[cfg(not(target_arch = "wasm32"))]
const _: () = {
    const fn owned_and_sendable<T: Send + 'static>() {}
    owned_and_sendable::<FramePacket>();
};

/// A skinned model's renderer as a frame saw it: its first mesh and material, and its pose.
///
/// The pose is copied out of the component once, into an `Arc`, and that one copy is what the
/// draw packs into the palette and then keeps as the next frame's previous pose for motion
/// vectors, where it used to clone the component's joints. So owning the packet costs the
/// frames that keep a history nothing more than borrowing it did.
#[derive(Debug, Clone)]
pub(crate) struct SkinnedPose {
    mesh: Handle<GpuMesh>,
    material: Handle<Material>,
    joints: std::sync::Arc<[Mat4]>,
}

impl SkinnedPose {
    fn new(renderer: &SkinnedMeshRenderer) -> Self {
        Self {
            mesh: renderer.mesh,
            material: renderer.material,
            joints: std::sync::Arc::from(renderer.joints.as_slice()),
        }
    }
}

/// One skinned entity as a frame sees it: where it is, the renderer that holds its palette and
/// its first mesh, and the rest of the model's primitives, which draw at the same transform
/// with the same joints.
type SkinnedEntry = (
    Option<Entity>,
    Mat4,
    SkinnedPose,
    Vec<MeshPart>,
    // How its vertices are carried by its joints.
    crate::skinning::SkinningMode,
    // The levels of detail to draw the model's own mesh at, and how much of each one's dither
    // survives: one entry at a level, two while it crosses between two. Its other primitives
    // draw at every level, as a static model's do -- unless its levels carry their own
    // ([`crate::components::MeshLods::level_parts`]), which are then each level's last field
    // and the entry's parts are empty.
    Vec<SkinnedLevel>,
);

/// One level of detail a skinned model draws at: which, its mesh and material, its fade, and
/// the further primitives that level carries of its own.
type SkinnedLevel = (usize, Handle<GpuMesh>, Handle<Material>, f32, Vec<MeshPart>);

/// A groom as a frame sees it: whose it is, where, the groom, and the pose of what it is
/// rooted to (see [`FrameContent::hair`]).
type WornHair = (Entity, Mat4, HairRenderer, Option<std::sync::Arc<[Mat4]>>);

/// Everything drawn in a frame, gathered from the world.
#[derive(Default)]
pub(crate) struct FrameContent {
    /// Each mesh, where it is, and how much of its dither survives: 1 for a model at one
    /// level of detail, and a pair of fractions for one crossing between two. Last, whether
    /// rooms culled it ([`crate::rooms`]): such a mesh is in no view of the camera's or of a
    /// local light's, and stays only for the sun's views, the ray scene and the clipmap.
    meshes: Vec<(Option<Entity>, Mat4, MeshRenderer, f32, bool)>,
    /// Virtual geometry instances: the DAG each one names, and where it is.
    virtual_meshes: Vec<(Option<Entity>, Mat4, VirtualMeshRenderer)>,
    /// Virtual models rooms culled, kept only for the ray scene, which traces their proxies.
    virtual_room_culled: Vec<(Option<Entity>, Mat4, VirtualMeshRenderer)>,
    skinned: Vec<SkinnedEntry>,
    sprites: Vec<(Mat4, Sprite)>,
    /// The emitters with anything alive, copied: an empty one draws nothing and counts nothing.
    particles: Vec<ParticleEmitter>,
    /// The UI's commands, copied before the canvas is cleared for the next frame.
    ui: Option<ackee_scene::ui::UiCanvas>,
    /// The images the UI names, resolved to their views while the texture pool was at hand.
    ui_images: std::collections::HashMap<String, wgpu::TextureView>,
    /// The fonts the UI's text is drawn in (Hack alone where the world has none of its own).
    ui_fonts: crate::text::UiFonts,
    /// Directional lights besides the main one.
    extra_directional: Vec<(Transform, DirectionalLight)>,
    local_lights: Vec<LocalLight>,
    /// Terrains and where their entities are.
    terrains: Vec<(Vec3, Handle<crate::terrain::GpuTerrain>)>,
    foliage: Vec<Handle<crate::foliage::GpuFoliage>>,
    /// Reflection probes, at the positions their entities give them.
    reflection_probes: Vec<PlacedProbe>,
    /// Boxes and spheres of thicker air, where their entities put them.
    fog_volumes: Vec<crate::fog::PlacedFogVolume>,
    /// Decals, where their entities put them.
    decals: Vec<crate::decals::PlacedDecal>,
    /// Blendshape weights by entity, in the world's order, for every entity that drives any.
    /// One set drives every primitive of the model, skinned or not.
    morphs: Vec<(Entity, crate::components::MorphWeights)>,
    /// Hair, where it is, and the palette of whatever it is rooted to.
    ///
    /// The palette rather than a matrix, because [`HairRoot::Joint`](crate::HairRoot) is the
    /// self-contained way to say where a groom's root is: the renderer already has a
    /// character's skinning matrices, and a skinning matrix is exactly what carries a groom
    /// from the character's space to where the joint has taken it, with nothing pushed in per
    /// frame. This entry's own palette; [`HairRoot::JointOf`](crate::HairRoot) reaches another
    /// entity's, out of `skinned`.
    hair: Vec<WornHair>,
    /// Cloth, and where the entity wearing it is.
    cloth: Vec<(Entity, Mat4, crate::cloth::ClothRenderer)>,
    /// The appearance overrides, resolved down the hierarchy ([`crate::appearance::resolved`]):
    /// every entity drawn with one. Shared with the assets half, which makes it again only
    /// when an override or the hierarchy changes.
    appearances: std::sync::Arc<std::collections::HashMap<Entity, crate::Appearance>>,
}

enum Target {
    Surface {
        /// Shared with the thread that presents frame generation's real frames (Phase 23).
        surface: std::sync::Arc<wgpu::Surface<'static>>,
        config: wgpu::SurfaceConfiguration,
    },
    Offscreen {
        texture: wgpu::Texture,
        view: wgpu::TextureView,
    },
    /// A stand-in for a window that tests present to ([`Renderer::recording`]): every frame
    /// acquires a texture of its own, and presenting one reads it back and keeps it.
    Recording {
        width: u32,
        height: u32,
        images: Vec<crate::frame_generation::PresentedImage>,
    },
}

/// A texture acquired to present: the window's, or a recording renderer's.
enum Acquired {
    Surface(wgpu::SurfaceTexture),
    Recording(wgpu::Texture),
}

impl Acquired {
    fn texture(&self) -> &wgpu::Texture {
        match self {
            Self::Surface(frame) => &frame.texture,
            Self::Recording(texture) => texture,
        }
    }
}

/// What the frame bind group's screen-space and traced textures were made for: rebuilt when
/// any of it changes, since the group holds views rather than looking them up.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct FrameTextures {
    ambient_occlusion: bool,
    /// Whether the contact march's mask is bound rather than the 1x1 white one.
    contact_shadows: bool,
    /// Whether the screen-space reflections' target is bound rather than the 1x1 empty one.
    reflections: bool,
    /// The screen-space targets' generation.
    screen_generation: u64,
    traced_reflections: bool,
    /// The traced reflections' targets' generation.
    ray_generation: u64,
}

/// What an upscaled frame was drawn with. A frame that differs from the last in any of it
/// starts the upscaler's history over.
#[derive(Debug, Clone, Copy, PartialEq)]
struct UpscaleKey {
    mode: AntiAliasing,
    quality: ackee_upscale::Quality,
    render_size: (u32, u32),
    output_size: (u32, u32),
}

/// This frame's numbers for the upscaler ([`ackee_upscale::UpscaleInputs`]), worked out before
/// the frame graph borrows the renderer.
#[derive(Debug, Clone, Copy)]
struct UpscaleFrame {
    render_size: [u32; 2],
    output_size: [u32; 2],
    /// In render pixels, +y up.
    jitter: [f32; 2],
    jitter_phases: u32,
    reset: bool,
    sharpness: f32,
    near: f32,
    far: f32,
    vertical_fov: f32,
    exposure: f32,
}

/// The colour targets the pre-pass draws into when it also writes Ray Reconstruction's guides:
/// its usual four and three more.
const GUIDE_PRE_PASS_TARGETS: u32 = 7;
/// And the bytes a sample they take, as WebGPU counts them: four each for the motion and the
/// depth copy, eight for each `Rgba8Unorm` (four of them) and four for the guide depth.
const GUIDE_PRE_PASS_BYTES: u32 = 44;

/// What NGX's recommended render size is asked for: the output size and the quality mode.
type DlssSizeKey = ([u32; 2], ackee_upscale::Quality);

/// The upscaler drawing the frames. DLSS is kept as itself rather than behind the trait, since
/// the render size is NGX's to recommend and its quality mode is set on it.
enum ActiveUpscaler {
    Dlss(Box<ackee_upscale::dlss::Dlss>),
    Other(Box<dyn ackee_upscale::Upscaler>),
    /// The bilinear stretch standing in after the upscaler made for the mode failed. It stays
    /// until the mode changes, rather than the failing one being made again every frame.
    Failed(Box<dyn ackee_upscale::Upscaler>),
}

impl ActiveUpscaler {
    fn upscaler(&mut self) -> &mut dyn ackee_upscale::Upscaler {
        match self {
            Self::Dlss(dlss) => dlss.as_mut(),
            Self::Other(other) | Self::Failed(other) => other.as_mut(),
        }
    }

    fn name(&self) -> &'static str {
        use ackee_upscale::Upscaler as _;
        match self {
            Self::Dlss(dlss) => dlss.name(),
            Self::Other(other) | Self::Failed(other) => other.name(),
        }
    }

    /// Whether recording submits the encoder it is handed ([`ackee_upscale::Upscaler::submits`]):
    /// DLSS's older path only.
    fn submits(&self) -> bool {
        use ackee_upscale::Upscaler as _;
        match self {
            Self::Dlss(dlss) => dlss.submits(),
            Self::Other(other) | Self::Failed(other) => other.submits(),
        }
    }
}

/// Owns the GPU device and all GPU resources, and draws the scene.
///
/// It is two halves (Phase 23, step 3). `RenderAssets` stays with the world: the uploads,
/// the handle pools, the main thread's copy of every setting, and what extraction reads.
/// `RenderFrame` draws: the target, the pipelines and passes, the per-frame targets, the GPU
/// timer, and the caches it builds from assets (the ray scene's structures, the bindless
/// table, the morph groups, the posed and cloth copies, hair and cloth state, the virtual
/// geometry streamer, the geometry arena), which hear about asset changes by message
/// (`crate::asset_changes`). Both hold the device and the queue, which are shared handles.
/// This type owns both and is synchronous: a frame is read and drawn in one call, and a
/// setting reaches the frame half as it is set.
pub struct Renderer {
    /// The half that stays with the world.
    assets: RenderAssets,
    /// The half that draws, reached through what each reach becomes with a render thread.
    frame: FrameHalf,
}

/// The frame half as the [`Renderer`]'s own methods reach it (Phase 23, steps 4 and 5).
///
/// On a synchronous renderer the frame half is always here, and a frame is read and drawn in
/// one call. With a render thread ([`Renderer::set_pipelined`]) the frame half goes to the
/// thread with each packet and comes back when the next frame is read, so while the schedule
/// runs it is usually away, drawing the frame before. Every reach into it from a `Renderer`
/// method goes through one of these, and says by which one what it does while it is away:
///
/// - [`eager`](Self::eager): a setting applied to the frame half as it is set, so that what only
///   the frame half knows reads back at once. The main thread has already put the setting in its
///   own copy (`RenderAssets::settings`), which every packet carries and
///   `RenderFrame::apply_frame_settings` brings the frame half up to; while it is away the
///   eager apply is skipped (`None`) and the packet does it.
/// - [`command`](Self::command): what is not a setting -- a shader reload, a tier switch, a
///   resize -- as a [`FrameCommand`]. Run at once while the frame half is here; while it is
///   away, carried with the next packet and run on the render thread before it draws.
/// - [`published`](Self::published): what only the frame half knows (the render size, the
///   upscaler, frame generation's log, dynamic resolution), as [`FramePublished`]. While it is
///   here, read from it as it is now; while it is away, the copy made when it was handed the
///   packet it is drawing -- what the frame before that one left, a frame staler.
/// - [`sync`](Self::sync) and [`sync_mut`](Self::sync_mut): the frame half itself, here and now:
///   the renderer being built, GPU read-backs, and the switches tests and tools turn.
///   `sync_mut` takes it back from the render thread first, waiting for the draw it is doing;
///   `sync` needs it here, which the tests, the tools and the editor, all synchronous, always
///   have it (a pipelined renderer is taken back with [`Renderer::finish_drawing`]).
///
/// Nothing else reaches it, which the compiler holds to: the field is this type, not a
/// `RenderFrame`.
struct FrameHalf {
    /// The frame half, while it is here: always on a synchronous renderer; with a render thread,
    /// from the moment a frame is read (or a `sync_mut` takes it back) until the packet is
    /// handed over.
    here: Option<Box<RenderFrame>>,
    /// What [`published`](Self::published) reads: made from the frame half on the first read
    /// after it last changed while it is here, and the copy it left with while it is away.
    published: std::sync::OnceLock<FramePublished>,
    /// Commands asked for while the frame half is away, which go with the next packet.
    commands: Vec<FrameCommand>,
    /// The render thread, while the renderer is pipelined.
    #[cfg(not(target_arch = "wasm32"))]
    thread: Option<RenderThread>,
    /// Whether the packet the render thread has will have its virtual geometry pages finished
    /// after it is drawn (`deterministic_streaming`), so that finishing them here is done.
    streaming_finished_there: bool,
    /// A draw on the render thread that failed, until the next frame reports it.
    failed: Option<RenderError>,
}

impl FrameHalf {
    fn new(frame: RenderFrame) -> Self {
        Self {
            here: Some(Box::new(frame)),
            published: std::sync::OnceLock::new(),
            commands: Vec::new(),
            #[cfg(not(target_arch = "wasm32"))]
            thread: None,
            streaming_finished_there: false,
            failed: None,
        }
    }

    /// Whether the frame half is here rather than on the render thread.
    fn is_here(&self) -> bool {
        self.here.is_some()
    }

    /// The frame half, to apply a setting the packet also carries; `None` while the render
    /// thread has it, and the packet applies the setting there.
    fn eager(&mut self) -> Option<&mut RenderFrame> {
        let frame = self.here.as_deref_mut()?;
        self.published.take();
        Some(frame)
    }

    /// Runs a command on the frame half, or queues it for the next packet while it is away (a
    /// queued command's error is logged on the render thread, not returned).
    fn command(&mut self, command: FrameCommand) -> Result<(), String> {
        match self.here.as_deref_mut() {
            Some(frame) => {
                self.published.take();
                frame.run(command)
            }
            None => {
                self.commands.push(command);
                Ok(())
            }
        }
    }

    /// What the frame half alone knows: as it is, while it is here; the copy it left with,
    /// while it is away.
    fn published(&self) -> &FramePublished {
        self.published.get_or_init(|| {
            FramePublished::of(
                self.here
                    .as_deref()
                    .expect("a frame half that is away left a copy of what it publishes"),
            )
        })
    }

    /// The frame half, here and now, to read. It must be here: the render thread's is taken
    /// back with [`Renderer::finish_drawing`].
    fn sync(&self) -> &RenderFrame {
        self.here.as_deref().expect(
            "this reads the frame half, which the render thread has: \
             call Renderer::finish_drawing first",
        )
    }

    /// The frame half, here and now, to draw or change: taken back from the render thread
    /// first, once it has drawn what it has.
    fn sync_mut(&mut self) -> &mut RenderFrame {
        self.take_back();
        self.published.take();
        self.here
            .as_deref_mut()
            .expect("the frame half is here once it is taken back")
    }

    /// Waits for the render thread to draw the packet it has and takes the frame half back;
    /// nothing where the frame half is here.
    fn take_back(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        if self.here.is_none()
            && let Some(thread) = self.thread.as_mut()
        {
            let (frame, drawn) = thread.take_back();
            if let Err(error) = drawn {
                self.failed.get_or_insert(error);
            }
            self.here = Some(frame);
            self.published.take();
            self.streaming_finished_there = false;
        }
    }

    /// Draws a packet: here, at once, on a synchronous renderer; with a render thread, takes
    /// the frame half back from the draw before (the packet was read while that one was being
    /// drawn), hands it over with the packet and the commands asked for since, and returns what
    /// the draw before came to.
    fn draw(&mut self, packet: FramePacket) -> Result<(), RenderError> {
        #[cfg(not(target_arch = "wasm32"))]
        if self.thread.is_some() {
            self.take_back();
        }
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(thread) = self.thread.as_mut() {
            let frame = self
                .here
                .take()
                .expect("the frame half is here once it is taken back");
            // What the main thread reads while the frame half is away.
            self.published.take();
            let _ = self.published.set(FramePublished::of(&frame));
            self.streaming_finished_there = packet.settings.deterministic_streaming;
            thread.hand_over(RenderJob {
                frame,
                packet,
                commands: std::mem::take(&mut self.commands),
            });
            return self.failed.take().map_or(Ok(()), Err);
        }
        self.published.take();
        let drawn = self
            .here
            .as_deref_mut()
            .expect("a synchronous renderer always has its frame half")
            .draw(packet);
        match self.failed.take() {
            Some(error) => Err(error),
            None => drawn,
        }
    }

    /// Whether virtual geometry's pages are finished on the render thread after the packet it
    /// has, which makes finishing them here unnecessary.
    fn streaming_finished_there(&self) -> bool {
        !self.is_here() && self.streaming_finished_there
    }

    /// Starts a render thread, or stops it and takes the frame half back. Returns what the
    /// last draw on it came to.
    #[cfg(not(target_arch = "wasm32"))]
    fn set_pipelined(&mut self, pipelined: bool) -> Result<(), RenderError> {
        match (pipelined, self.thread.is_some()) {
            (true, false) => self.thread = Some(RenderThread::spawn()),
            (false, true) => {
                self.take_back();
                if let Some(thread) = self.thread.take() {
                    thread.join();
                }
                // Commands can only be queued while the frame half is away, and it is here.
                debug_assert!(self.commands.is_empty());
            }
            _ => {}
        }
        if let Some(frame) = self.here.as_deref_mut() {
            frame.pipelined = pipelined;
            if !pipelined {
                // The last real frame goes out, and the presenting thread with it.
                frame.flush_real_present();
                frame.real_presenter = None;
            }
        }
        self.published.take();
        self.failed.take().map_or(Ok(()), Err)
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn pipelined(&self) -> bool {
        self.thread.is_some()
    }
}

/// What only the frame half knows and the main thread reads back (Phase 23, step 5): the
/// render size and scale, the upscaler, frame generation's log and whether it can run, dynamic
/// resolution, the present mode, the caps as the frame half found them. See
/// [`FrameHalf::published`] for when each copy is made.
#[derive(Debug, Clone)]
struct FramePublished {
    info: RendererInfo,
    caps: RenderCaps,
    detected_caps: RenderCaps,
    width: u32,
    height: u32,
    output_width: u32,
    color_format: wgpu::TextureFormat,
    gpu_timing_supported: bool,
    /// Whether the frame half has a voxel clipmap and a probe grid at all (the Full tier's).
    voxels_built: bool,
    probes_built: bool,
    has_probes: bool,
    has_voxel_clipmap: bool,
    stats: RenderStats,
    render_scale: f32,
    upscaling: bool,
    spatial_upscaling: bool,
    /// Whether DLSS draws where it is asked for ([`Renderer::upscaler_available`]).
    dlss_available: bool,
    active_upscaler: Option<&'static str>,
    dlss_model_active: Option<ackee_upscale::dlss::DlssModel>,
    ray_reconstruction_available: bool,
    ray_reconstructed: bool,
    /// Whether the last frame's graph submitted part of the frame early ([`Recorded::submitted_early`](crate::graph::Recorded::submitted_early)).
    submitted_early: bool,
    mip_bias: f32,
    target_generation: u64,
    frame_generation_available: bool,
    frame_generator: Option<&'static str>,
    presented_frames: u64,
    generated_frames: u64,
    pending_present: bool,
    /// The last presents ([`FramePublished::RECENT_PRESENTS`] of them), oldest first.
    recent_presents: std::collections::VecDeque<crate::PresentRecord>,
    present_mode: Option<wgpu::PresentMode>,
    present_modes: Vec<wgpu::PresentMode>,
    dynamic_running: bool,
    dynamic_changes: u64,
    dynamic_timing: Option<crate::FrameTiming>,
    frame_time_ms: Option<f32>,
    upscaler_resets: u64,
    display: crate::grading::DisplayOutput,
}

impl FramePublished {
    /// How many recent presents a copy keeps: enough for pacing, which looks at the last few.
    const RECENT_PRESENTS: usize = 64;

    fn of(frame: &RenderFrame) -> Self {
        let upscaling = frame.upscaling();
        let (active_upscaler, dlss_model_active) = {
            let slot = frame
                .upscaler
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            match (upscaling, slot.as_ref()) {
                (true, Some((_, active))) => (
                    Some(active.name()),
                    match active {
                        ActiveUpscaler::Dlss(dlss) => dlss.active_model(),
                        _ => None,
                    },
                ),
                _ => (None, None),
            }
        };
        let log = frame.frame_generation.log();
        let recent = log.recent();
        Self {
            info: frame.info.clone(),
            caps: frame.caps,
            detected_caps: frame.detected_caps,
            width: frame.width,
            height: frame.height,
            output_width: frame.output_width,
            color_format: frame.color_format,
            gpu_timing_supported: frame.gpu_timer.is_some(),
            voxels_built: frame.voxels.is_some(),
            probes_built: frame.probes.is_some(),
            has_probes: frame.has_probes(),
            has_voxel_clipmap: frame.has_voxel_clipmap(),
            stats: frame.stats,
            render_scale: frame.render_scale(),
            upscaling,
            spatial_upscaling: frame.spatial_upscaling(),
            dlss_available: frame.upscaler_available(AntiAliasing::Dlss),
            active_upscaler,
            dlss_model_active,
            ray_reconstruction_available: frame.ray_reconstruction_available(),
            ray_reconstructed: frame.ray_reconstructed,
            submitted_early: frame.submitted_early,
            mip_bias: frame.parameters.mip_bias(),
            target_generation: frame.target_generation,
            frame_generation_available: frame.frame_generation_available(),
            frame_generator: frame.frame_generation.generator_name(),
            presented_frames: log.presented(),
            generated_frames: log.generated(),
            pending_present: frame.frame_generation.pending(),
            recent_presents: recent
                .iter()
                .skip(recent.len().saturating_sub(Self::RECENT_PRESENTS))
                .copied()
                .collect(),
            present_mode: match &frame.target {
                Target::Surface { config, .. } => Some(config.present_mode),
                Target::Offscreen { .. } | Target::Recording { .. } => None,
            },
            present_modes: frame.present_modes.clone(),
            dynamic_running: frame.dynamic.controller.is_some(),
            dynamic_changes: frame
                .dynamic
                .controller
                .as_ref()
                .map_or(0, crate::ResolutionController::changes),
            dynamic_timing: frame.dynamic.timing(),
            frame_time_ms: frame.dynamic.last_ms,
            upscaler_resets: frame.upscaler_resets,
            display: frame.post.display,
        }
    }

    /// See [`RenderFrame::upscaler_available`].
    fn upscaler_available(&self, mode: AntiAliasing) -> bool {
        match mode {
            AntiAliasing::Dlss => self.dlss_available,
            AntiAliasing::None | AntiAliasing::Fxaa | AntiAliasing::Taa | AntiAliasing::Fsr => true,
        }
    }
}

/// What the main thread asks of the frame half that is not a setting (Phase 23, step 4): each
/// rebuilds or reconfigures something the frame half owns, so none can be done by writing a
/// value into the next packet. A synchronous renderer runs one the moment it is asked
/// ([`FrameHalf::command`]); a render thread takes them with the next packet, in order, before
/// it draws.
#[derive(Debug, Clone)]
pub(crate) enum FrameCommand {
    /// [`Renderer::set_tier`].
    SetTier(Tier),
    /// [`Renderer::set_float_render_targets`].
    SetFloatRenderTargets(bool),
    /// [`Renderer::set_compressed_textures`].
    SetCompressedTextures(bool),
    /// [`Renderer::set_shader_sources`]: the pipelines are built again from the new sources.
    SetShaderSources(ShaderSources),
    /// [`Renderer::reload_shaders`]: shader hot reload.
    ReloadShaders,
    /// [`Renderer::resize`]: the window or the offscreen target has a new size.
    Resize { width: u32, height: u32 },
    /// The material shaders are built with texture streaming's feedback, or without it
    /// (Phase 28i): every pipeline is built again.
    SetTextureFeedback(bool),
}

/// A command can go to another thread with the packet (not on the web, where there is no
/// render thread).
#[cfg(not(target_arch = "wasm32"))]
const _: () = {
    const fn sendable<T: Send + 'static>() {}
    sendable::<FrameCommand>();
};

// ----- The render thread (Phase 23, step 5) ------------------------------------------------

/// A packet for the render thread, with the frame half that draws it and the commands asked
/// for since the last one.
#[cfg(not(target_arch = "wasm32"))]
struct RenderJob {
    frame: Box<RenderFrame>,
    packet: FramePacket,
    commands: Vec<FrameCommand>,
}

/// What the render thread hands back: the frame half, and what the draw came to.
#[cfg(not(target_arch = "wasm32"))]
struct RenderDone {
    frame: Box<RenderFrame>,
    drawn: Result<(), RenderError>,
}

/// The thread a pipelined renderer draws on.
///
/// The frame half travels with each packet and comes back when the thread has drawn it, so
/// there is one slot: the main thread cannot hand over the next packet before it has the frame
/// half back, and the simulation runs at most one frame ahead of the draw.
#[cfg(not(target_arch = "wasm32"))]
struct RenderThread {
    jobs: std::sync::mpsc::SyncSender<RenderJob>,
    /// Behind a lock only so that the renderer stays `Sync`: one thread ever receives.
    done: std::sync::Mutex<std::sync::mpsc::Receiver<RenderDone>>,
    /// Set while the main thread waits for the frame half, which ends a hold of frame
    /// generation's real frame at once ([`RenderFrame::present_real_frame`]).
    waiting: std::sync::Arc<std::sync::atomic::AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

#[cfg(not(target_arch = "wasm32"))]
impl RenderThread {
    fn spawn() -> Self {
        let (jobs, received) = std::sync::mpsc::sync_channel(1);
        let (finished, done) = std::sync::mpsc::sync_channel(1);
        let waiting = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let handle = std::thread::Builder::new()
            .name("ackee-render".into())
            .spawn({
                let waiting = std::sync::Arc::clone(&waiting);
                move || render_thread(&received, &finished, &waiting)
            })
            .expect("the render thread starts");
        Self {
            jobs,
            done: std::sync::Mutex::new(done),
            waiting,
            handle: Some(handle),
        }
    }

    /// Hands the thread a packet to draw.
    fn hand_over(&mut self, job: RenderJob) {
        self.waiting
            .store(false, std::sync::atomic::Ordering::Release);
        if self.jobs.send(job).is_err() {
            self.stopped();
        }
    }

    /// Waits for the packet the thread has to be drawn, and takes the frame half back.
    fn take_back(&mut self) -> (Box<RenderFrame>, Result<(), RenderError>) {
        ackee_core::profile_scope!("wait for the render thread");
        self.waiting
            .store(true, std::sync::atomic::Ordering::Release);
        let received = self
            .done
            .get_mut()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .recv();
        match received {
            Ok(RenderDone { frame, drawn }) => (frame, drawn),
            Err(_) => self.stopped(),
        }
    }

    /// Stops the thread, which has nothing of the frame half's: it is here.
    fn join(self) {
        let Self { jobs, handle, .. } = self;
        drop(jobs);
        if let Some(Err(payload)) = handle.map(std::thread::JoinHandle::join) {
            std::panic::resume_unwind(payload);
        }
    }

    /// The thread went away with the frame half, which only a panic does: that panic, here.
    fn stopped(&mut self) -> ! {
        match self.handle.take().map(std::thread::JoinHandle::join) {
            Some(Err(payload)) => std::panic::resume_unwind(payload),
            _ => panic!("the render thread stopped with the frame half"),
        }
    }
}

/// The render thread: draws each packet it is handed with the frame half that comes with it,
/// and hands the frame half back. Its profiler scopes are filed under the frame each packet
/// was read in, on a track of their own (`ackee-render`).
#[cfg(not(target_arch = "wasm32"))]
fn render_thread(
    jobs: &std::sync::mpsc::Receiver<RenderJob>,
    done: &std::sync::mpsc::SyncSender<RenderDone>,
    waiting: &std::sync::atomic::AtomicBool,
) {
    ackee_core::profile::name_thread("ackee-render");
    let mut pacer = crate::presentation::RealFramePacer::default();
    while let Ok(RenderJob {
        mut frame,
        packet,
        commands,
    }) = jobs.recv()
    {
        ackee_core::profile::file_thread_under(packet.settings.profiler_frame);
        let finish_streaming = packet.settings.deterministic_streaming;
        let drawn = {
            ackee_core::profile_scope!("render thread");
            for command in commands {
                if let Err(error) = frame.run(command) {
                    tracing::error!(%error, "the frame half could not do what was asked of it");
                }
            }
            let drawn = frame.draw(packet);
            // A run that must reproduce itself finishes its cluster pages after each draw,
            // as the main thread does after a draw of its own (`App::frame`).
            if finish_streaming {
                frame.finish_virtual_streaming();
            }
            drawn.and_then(|()| frame.present_real_frame(&mut pacer, waiting))
        };
        ackee_core::profile::file_thread_under(None);
        if done.send(RenderDone { frame, drawn }).is_err() {
            return;
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl RenderFrame {
    /// Presents the real frame a generating frame left waiting, on the render thread: at once
    /// where the display paces presents (V-Sync) or the main thread is waiting for the frame
    /// half, and otherwise halfway to the next generated frame
    /// ([`crate::presentation::RealFramePacer`]).
    fn present_real_frame(
        &mut self,
        pacer: &mut crate::presentation::RealFramePacer,
        waiting: &std::sync::atomic::AtomicBool,
    ) -> Result<(), RenderError> {
        if !self.frame_generation.pending() {
            return Ok(());
        }
        ackee_core::profile_scope!("frame generation present");
        let display_paced = match &self.target {
            Target::Surface { config, .. } => {
                crate::presentation::waits_for_display(config.present_mode)
            }
            Target::Offscreen { .. } | Target::Recording { .. } => false,
        };
        if !display_paced
            && let Some(due) = pacer.due(self.frame_generation.log().recent().iter().copied())
        {
            pacer.wait(due, || waiting.load(std::sync::atomic::Ordering::Acquire));
        }
        self.present_pending().map(|_| ())
    }
}

// ----- Frame generation's frames, presented while the next frame is drawn (Phase 23) -----

/// Where one of the presenter's copies stands, for a render thread's submit to decide whether
/// it must wait for it.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, Clone, Copy)]
enum CopyDue {
    /// Submitted, or given up.
    Done,
    /// Due at this time on the profiler's clock (`None`: at once).
    Due(Option<std::time::Duration>),
    /// The presenter has not got to it yet.
    Unknown,
}

/// A copy the presenter has been handed, which the render thread's own submits must not hold
/// up on the GPU's queue: its number among the presenter's copies (from 1), and where the
/// copies go by place, before which of the next frame's command buffers the render thread
/// lets it go (by time, the presenter says when it is due).
#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, Clone, Copy)]
struct PendingCopy {
    count: u64,
    place: Option<usize>,
}

/// A render thread's generating window's submits, scheduled around the copies the presenter
/// makes into the window (Phase 23).
///
/// The GPU runs one queue in order, so a copy the presenter submits at its time waits behind
/// whatever the render thread submitted before it: a real frame due while the next frame's
/// forward pass runs is shown when the pass ends. The copies go one of two ways.
///
/// **By time**, where the GPU has room: the presenter submits each at its time, and the render
/// thread submits a frame's command buffers one at a time while a copy is pending, asking
/// before each whether it would still be running when the copy is due. If so, what is batched
/// goes first and the command buffer waits for the copy: all of it where the GPU has nothing
/// else to do (waiting costs nothing), and where the GPU is behind (waiting leaves it idle)
/// only if the copy is due in the command buffer's first half.
///
/// **By place**, where a frame's own work spans half the interval or more (the GPU sets the
/// pace, or nearly: waiting would leave it idle for want of room): a copy can only go where one
/// command buffer ends and the next begins, so the render thread chooses, among the next
/// frame's command buffers, a place for the generated frame's copy and one for the real
/// frame's whose GPU times are nearest half the interval apart
/// ([`CopySchedule::placing`]), and lets each go when its submits get there. The generated
/// frame is then shown a little later than its generation pass allows, which is what puts the
/// real frame half-way.
///
/// How long each command buffer takes comes from timestamps between them
/// ([`crate::present_timing::ChunkTimer`]), with work submitted some other way between them
/// (DLSS's own submits) counted in; when the GPU is free, from those and the generation pass's
/// own timestamps.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Default)]
struct CopySchedule {
    /// The presenter's copies so far.
    handed: u64,
    /// Those that may still have to go before the render thread's next submits.
    pending: std::collections::VecDeque<PendingCopy>,
    /// When the GPU will have finished what was submitted so far, as well as the render
    /// thread can tell, on the profiler's clock.
    free_at: std::time::Duration,
    timer: Option<crate::present_timing::ChunkTimer>,
    frame: Option<crate::present_timing::ChunkFrame>,
    /// The command buffers of this frame submitted or batched so far, and those batched.
    index: usize,
    batch: Vec<wgpu::CommandBuffer>,
    /// Whether the render thread held a batch back since the last was submitted.
    waited: bool,
    /// Smoothed GPU times, in seconds: a frame's command buffers by their place in it, the
    /// work the GPU does before each that went to it some other way, and the generation pass.
    lasting: Vec<Option<f64>>,
    before: Vec<Option<f64>>,
    generation: Option<f64>,
    /// The generation passes' timestamps not back yet (start and end keys).
    generation_pending: std::collections::VecDeque<(u64, u64)>,
    /// The end of the last generation pass on the GPU, once known (its end key, and time).
    generation_end: Option<(u64, Option<std::time::Duration>)>,
    /// Where the copies go by place: the places last chosen, the GPU time asked for between
    /// the generated and the real frame, and how much longer the GPU has made it, smoothed
    /// (seconds).
    placed: Option<(usize, usize)>,
    placed_gap: Option<f64>,
    gap_bias: f64,
    /// When a generating draw last ended, how long the frame half has waited for the next
    /// frame since, smoothed, and the interval between generated frames (seconds).
    drawn_at: Option<std::time::Duration>,
    waited_for_frames: f64,
    interval: Option<f64>,
}

#[cfg(not(target_arch = "wasm32"))]
impl CopySchedule {
    /// How much of each new time the smoothed ones take.
    const SMOOTHING: f64 = 0.125;
    /// What a copy into the window takes on the GPU, about.
    const COPY: std::time::Duration = std::time::Duration::from_micros(50);

    /// A new presenter: its copies count from nothing.
    fn presenter_started(&mut self) {
        self.handed = 0;
        self.pending.clear();
    }

    /// Where a frame's copies go among the next frame's command buffers, if by place: before
    /// the `.0`th for the generated frame's and the `.1`th for the real frame's (a place past
    /// the last is before the next generation pass). `None` where they go by time: the frame's
    /// own work spans less than half the interval, or no two places come near enough half the
    /// interval apart, or nothing is known yet.
    ///
    /// The generated frame's place is the first that leaves another nearly half the interval
    /// further on (it is shown no later than it must be); the places chosen before stay while
    /// they still do nearly as well as the best, so that the noise in the times does not move
    /// the copies about. What the GPU has added to the gap asked for (the copies' own submits,
    /// the render thread letting them go) is learnt, and taken off the target.
    fn placing(&mut self, interval: Option<std::time::Duration>) -> Option<(usize, usize)> {
        self.interval = interval.map(|interval| interval.as_secs_f64());
        self.drawn_at = Some(ackee_core::profile::now());
        let chosen = interval.and_then(|interval| self.choose_places(interval.as_secs_f64()));
        let places = chosen.map(|(places, _)| places);
        // What the GPU added to one pair of places' gap is not another's.
        if places != self.placed {
            self.gap_bias = 0.0;
        }
        self.placed = places;
        self.placed_gap = chosen.map(|(_, gap)| gap);
        self.placed
    }

    fn choose_places(&self, interval: f64) -> Option<((usize, usize), f64)> {
        let copy = Self::COPY.as_secs_f64();
        let generation = self.generation?;
        // When the GPU reaches each place: the end of the command buffer before it, and the
        // work submitted some other way before the next (DLSS's own submits, made while the
        // frame records, so before the copy can be let go there).
        let mut ends = vec![0.0];
        let mut places = Vec::new();
        let mut longest: f64 = 0.0;
        for (lasting, before) in self.lasting.iter().zip(&self.before) {
            let (lasting, before) = (lasting.unwrap_or_default(), before.unwrap_or_default());
            let end = ends.last().copied().unwrap_or_default();
            places.push(end + before);
            ends.push(end + before + lasting);
            longest = longest.max(before + lasting);
        }
        let span = ends.last().copied().unwrap_or_default();
        places.push(span);
        // A copy by time waits at worst for a command buffer that would run past it, leaving
        // the GPU idle as long: where the interval has room for that, the copies go by time.
        // (Once placing, a little more room is asked for before going back, so that a frame
        // with about that much does not go back and forth.)
        let room = interval - (span + generation + 2.0 * copy);
        let enough = match self.placed {
            Some(_) => longest * 1.5,
            None => longest,
        };
        if room >= enough {
            return None;
        }
        let target = interval / 2.0 - self.gap_bias;
        let gap = |(j, k): (usize, usize)| places[k] - places[j] + copy;
        let count = places.len();
        let nearest = |j: usize| {
            (j..count)
                .map(|k| (j, k))
                .min_by(|a, b| {
                    (gap(*a) - target)
                        .abs()
                        .total_cmp(&(gap(*b) - target).abs())
                })
                .unwrap_or((j, j))
        };
        let miss = |places: (usize, usize)| (gap(places) - target).abs();
        let best = (0..count)
            .map(nearest)
            .find(|places| miss(*places) <= interval * 0.02)
            .or_else(|| {
                (0..count)
                    .map(nearest)
                    .min_by(|a, b| miss(*a).total_cmp(&miss(*b)))
            })?;
        // The places chosen before stay while they miss by little (the real frame within 3.5 %
        // of half-way, of the 5 % it may be off), or by little more than the best do.
        let chosen = match self.placed {
            Some(kept)
                if kept.1 < count
                    && miss(kept) <= (miss(best) + interval * 0.02).max(interval * 0.035) =>
            {
                kept
            }
            _ => best,
        };
        // No two places near enough: the copies go by time after all.
        (miss(chosen) <= interval * 0.05).then(|| (chosen, gap(chosen)))
    }

    /// Where the copies go by place, whether they do.
    fn by_place(&self) -> bool {
        self.placed.is_some()
    }

    /// A draw begins: how long the frame half waited for it since the last one ended.
    fn draw_began(&mut self) {
        if let Some(drawn) = self.drawn_at.take() {
            let waited = ackee_core::profile::now()
                .saturating_sub(drawn)
                .as_secs_f64();
            self.waited_for_frames += (waited - self.waited_for_frames) * Self::SMOOTHING;
        }
    }

    /// Whether the frames come as the CPU hands them over rather than as fast as the frame half
    /// draws them: it waits for them for a tenth of the interval or more (a frame rate limit,
    /// or a simulation slower than the draw).
    fn fed_by_the_cpu(&self) -> bool {
        self.interval
            .is_some_and(|interval| self.waited_for_frames >= interval * 0.1)
    }

    /// A generated frame and its real frame came `gap` apart on the GPU: where they were
    /// placed, what the GPU added to the gap asked for is learnt.
    fn observed_gap(&mut self, gap: std::time::Duration) {
        if let Some(asked) = self.placed_gap {
            let added = gap.as_secs_f64() - asked;
            self.gap_bias += (added - self.gap_bias) * Self::SMOOTHING;
        }
    }

    /// The copies of a frame just handed to the presenter: the generated frame's where there
    /// is one, and the real frame's, by place or by time. With the display pacing presents
    /// (V-Sync) nothing waits for them.
    fn handed(&mut self, generated: bool, pacing: &HeldPacing) {
        let first = self.handed + 1;
        self.handed += u64::from(generated) + 1;
        if pacing.display_paced {
            self.pending.clear();
            return;
        }
        let (generated_place, real_place) = match pacing.places {
            Some((generated, real)) => (Some(generated), Some(real)),
            None => (None, None),
        };
        if generated {
            self.pending.push_back(PendingCopy {
                count: first,
                place: generated_place,
            });
        }
        self.pending.push_back(PendingCopy {
            count: self.handed,
            place: real_place,
        });
    }

    /// Learns from the timestamps that have come back.
    fn learn(&mut self, clock: &crate::present_timing::ReadyClock) {
        let smooth = |smoothed: &mut Option<f64>, seconds: f64| {
            *smoothed = Some(match *smoothed {
                Some(smoothed) => smoothed + (seconds - smoothed) * Self::SMOOTHING,
                None => seconds,
            });
        };
        if let Some(timer) = self.timer.as_mut() {
            for frame in timer.collect() {
                // Each command buffer ran from the mark before it to the mark after it; between
                // a command buffer's end and the next batch's start, the GPU did work submitted
                // some other way, which counts as the next command buffer's -- unless the batch
                // was held back, when the GPU may have idled too, and the gap says nothing.
                let mut previous: Option<std::time::Duration> = None;
                let mut gap = None;
                for (mark, at) in frame {
                    let since =
                        previous.map_or(0.0, |previous| at.saturating_sub(previous).as_secs_f64());
                    match mark {
                        crate::present_timing::Mark::Batch { waited } => {
                            gap = (!waited && previous.is_some()).then_some(since);
                        }
                        crate::present_timing::Mark::After(index) => {
                            if self.lasting.len() <= index {
                                self.lasting.resize(index + 1, None);
                                self.before.resize(index + 1, None);
                            }
                            smooth(&mut self.lasting[index], since);
                            if let Some(gap) = gap {
                                smooth(&mut self.before[index], gap);
                            }
                            gap = Some(0.0);
                        }
                    }
                    previous = Some(at);
                }
            }
        }
        while let Some(&(began, ended)) = self.generation_pending.front() {
            let (Some(began), Some(ended)) = (clock.ready(began), clock.ready(ended)) else {
                break;
            };
            self.generation_pending.pop_front();
            smooth(
                &mut self.generation,
                ended.saturating_sub(began).as_secs_f64(),
            );
        }
        // When the last generation pass ended, on the CPU's clock, once its timestamp is back.
        if let Some((key, None)) = self.generation_end {
            let ended = clock.ready(key).and_then(|ended| clock.to_cpu(ended));
            self.generation_end = Some((key, ended));
        }
    }

    /// Starts a frame's submits; `scheduled`: whether they go around a presenter's copies.
    fn begin_frame(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, scheduled: bool) {
        self.index = 0;
        self.frame = None;
        self.waited = false;
        if !scheduled {
            return;
        }
        if self.timer.is_none() {
            self.timer = crate::present_timing::ChunkTimer::new(device, queue);
        }
        self.frame = self
            .timer
            .as_mut()
            .and_then(crate::present_timing::ChunkTimer::begin);
        // What the GPU has been seen to finish puts the guess of when it is free right.
        if let Some((_, Some(ended))) = self.generation_end {
            self.free_at = ended;
        }
    }

    /// Submits a frame's command buffers in order, around the presenter's pending copies
    /// (straight away without a presenter).
    fn submit(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        presenter: Option<&FramePresenter>,
        commands: Vec<wgpu::CommandBuffer>,
    ) {
        let Some(presenter) = presenter else {
            queue.submit(commands);
            return;
        };
        for commands in commands {
            let index = self.index;
            self.index += 1;
            let seconds = |times: &[Option<f64>]| times.get(index).copied().flatten();
            let lasting = std::time::Duration::from_secs_f64(
                seconds(&self.lasting).unwrap_or_default()
                    + seconds(&self.before).unwrap_or_default(),
            );
            // The copies pending are the frame before's (its generation pass waited for the
            // ones before them), all by place or all by time.
            self.let_go(queue, presenter, index);
            self.hold_for_copies(queue, presenter, lasting);
            if self.batch.is_empty() {
                let waited = std::mem::take(&mut self.waited);
                self.mark(device, crate::present_timing::Mark::Batch { waited });
            }
            self.batch.push(commands);
            self.mark(device, crate::present_timing::Mark::After(index));
            self.free_at = self.free_at.max(ackee_core::profile::now()) + lasting;
        }
        self.flush(queue);
        // What goes to the GPU next some other way (DLSS's own submits, as the rest of the
        // frame records) must not hold up a copy by time either.
        if let Some(upcoming) = self.before.get(self.index).copied().flatten()
            && upcoming > 0.0
        {
            let upcoming = std::time::Duration::from_secs_f64(upcoming);
            self.hold_for_copies(queue, presenter, upcoming);
            self.free_at = self.free_at.max(ackee_core::profile::now()) + upcoming;
        }
    }

    /// Before a frame's generation pass: the frame before's copies go first, whenever they
    /// are due. The generated frame this pass makes is shown half an interval after the real
    /// frame before it, and the pass itself runs up to that: a real frame due while it runs
    /// would be shown late, and one due after it, after the generated frame it should precede.
    /// So the interval is at least twice the pass, and a frame rate that would make it shorter
    /// is held to that ([`crate::presentation::ReadyPacer`]).
    fn before_generation(&mut self, queue: &wgpu::Queue, presenter: Option<&FramePresenter>) {
        if let Some(presenter) = presenter {
            while !self.pending.is_empty() {
                self.let_go(queue, presenter, usize::MAX);
                self.hold_for_copies(queue, presenter, std::time::Duration::MAX / 4);
            }
        }
    }

    /// After a frame's generation pass is submitted, with its timestamps' keys where it has
    /// them.
    fn generation_submitted(&mut self, keys: Option<(u64, u64)>) {
        let lasting = self.generation.map_or(
            std::time::Duration::ZERO,
            std::time::Duration::from_secs_f64,
        );
        self.free_at = self.free_at.max(ackee_core::profile::now()) + lasting;
        if let Some(keys) = keys {
            if self.generation_pending.len() == 8 {
                self.generation_pending.pop_front();
            }
            self.generation_pending.push_back(keys);
            self.generation_end = Some((keys.1, None));
        }
    }

    /// Lets the copies placed before the frame's command buffer `index` go, and waits for
    /// them, submitting what is batched first.
    fn let_go(&mut self, queue: &wgpu::Queue, presenter: &FramePresenter, index: usize) {
        while let Some(&PendingCopy {
            count,
            place: Some(place),
            ..
        }) = self.pending.front()
        {
            if place > index {
                break;
            }
            self.flush(queue);
            presenter.let_go(count);
            presenter.wait_copy(count);
            self.waited = true;
            self.pending.pop_front();
        }
    }

    /// Waits for the copies going by time that work taking `lasting`, submitted now, would
    /// hold up on the GPU's queue, submitting what is batched first.
    fn hold_for_copies(
        &mut self,
        queue: &wgpu::Queue,
        presenter: &FramePresenter,
        lasting: std::time::Duration,
    ) {
        while let Some(&PendingCopy {
            count, place: None, ..
        }) = self.pending.front()
        {
            let due = match presenter.copy_state(count) {
                CopyDue::Done => {
                    self.pending.pop_front();
                    continue;
                }
                CopyDue::Due(due) => due,
                // The presenter says as soon as the GPU has finished the generated frame.
                CopyDue::Unknown => {
                    self.flush(queue);
                    presenter.wait_known(count);
                    continue;
                }
            };
            let now = ackee_core::profile::now();
            // Where the GPU has nothing to do, waiting for a copy costs nothing and the work
            // waits for any copy due before it would end; where the GPU is behind, waiting
            // leaves it idle, and the work waits only for a copy due in its first half.
            let start = self.free_at.max(now);
            let reach = match self.free_at <= now {
                true => lasting,
                false => lasting / 2,
            };
            if due.is_some_and(|due| due >= start + reach) {
                break;
            }
            self.flush(queue);
            presenter.wait_copy(count);
            self.waited = true;
            self.pending.pop_front();
            self.free_at = self.free_at.max(ackee_core::profile::now()) + Self::COPY;
        }
    }

    fn mark(&mut self, device: &wgpu::Device, mark: crate::present_timing::Mark) {
        if let (Some(timer), Some(frame)) = (self.timer.as_ref(), self.frame.as_mut())
            && let Some(commands) = timer.mark(device, frame, mark)
        {
            self.batch.push(commands);
        }
    }

    fn flush(&mut self, queue: &wgpu::Queue) {
        if !self.batch.is_empty() {
            queue.submit(std::mem::take(&mut self.batch));
        }
    }

    /// After the frame's last submit: its timestamps are read out.
    fn finish_frame(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        self.flush(queue);
        if let (Some(timer), Some(frame)) = (self.timer.as_mut(), self.frame.take())
            && let Some((commands, token)) = timer.finish(device, frame)
        {
            queue.submit([commands]);
            timer.submitted(token);
        }
    }
}

/// On the web there is no render thread, and no presenter to schedule around.
#[cfg(target_arch = "wasm32")]
#[derive(Default)]
struct CopySchedule;

#[cfg(target_arch = "wasm32")]
type FramePresenter = std::convert::Infallible;

#[cfg(target_arch = "wasm32")]
impl CopySchedule {
    fn by_place(&self) -> bool {
        false
    }
    fn draw_began(&mut self) {}
    fn observed_gap(&mut self, _: std::time::Duration) {}
    fn learn(&mut self, _: &crate::present_timing::ReadyClock) {}
    fn begin_frame(&mut self, _: &wgpu::Device, _: &wgpu::Queue, _: bool) {}
    fn submit(
        &mut self,
        _: &wgpu::Device,
        queue: &wgpu::Queue,
        _: Option<&FramePresenter>,
        commands: Vec<wgpu::CommandBuffer>,
    ) {
        queue.submit(commands);
    }
    fn before_generation(&mut self, _: &wgpu::Queue, _: Option<&FramePresenter>) {}
    fn generation_submitted(&mut self, _: Option<(u64, u64)>) {}
    fn finish_frame(&mut self, _: &wgpu::Device, _: &wgpu::Queue) {}
}

/// How the presenter paces one generating frame's two images.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, Clone, Copy)]
struct HeldPacing {
    /// The display paces presents (V-Sync): each image goes as soon as it can.
    display_paced: bool,
    /// Where the copies go by place, the places among the next frame's command buffers
    /// ([`CopySchedule::placing`]): the presenter submits each when the render thread lets it
    /// go. Otherwise they go by time, as below.
    places: Option<(usize, usize)>,
    /// The generated frame goes no sooner than this after the one before went
    /// ([`crate::presentation::ReadyPacer::floor`]).
    floor: Option<std::time::Duration>,
    /// The real frame goes this long after its generated frame
    /// ([`crate::presentation::ReadyPacer::hold`], or the CPU's reckoning,
    /// [`crate::presentation::RealFramePacer::hold_after`], where the GPU keeps no time).
    hold: Option<std::time::Duration>,
}

/// A render thread's generating frame's images, for the presenter: its generated frame (unless
/// the generator started over, when the real frame goes alone and at once) and its real frame,
/// each held in a texture of its own.
#[cfg(not(target_arch = "wasm32"))]
struct HeldFrame {
    surface: std::sync::Arc<wgpu::Surface<'static>>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    /// The copy into the window's texture, and its inputs.
    pipeline: wgpu::RenderPipeline,
    generated: Option<wgpu::BindGroup>,
    real: wgpu::BindGroup,
    profiler_frame: Option<u64>,
    /// Where the GPU keeps time ([`crate::present_timing`]).
    clock: Option<std::sync::Arc<crate::present_timing::ReadyClock>>,
    pacing: HeldPacing,
}

/// What the presenter did with a frame's images.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, Default)]
struct Shown {
    /// Each image presented, in order: when, whether it was the generated frame, and the key
    /// of the timestamp after its copy.
    presents: Vec<(std::time::Duration, bool, Option<u64>)>,
    /// The window's surface is out of date, lost or no longer optimal, and wants configuring.
    reconfigure: bool,
}

/// Presents a render thread's generating frames from a thread of its own (`ackee-present`),
/// each image at its time or its place, while the render thread draws the next frame.
///
/// A render thread's window draws a generating frame's generated frame and its real frame into
/// textures of its own ([`crate::frame_generation::FrameGeneration::held`]), two frames' worth,
/// and hands them here. This thread copies each into the window's next texture and presents
/// it. By time: the generated frame as soon as the GPU has finished it, but no sooner than the
/// pacer's floor after the one before, and the real frame half the interval between generated
/// frames after the GPU finished the generated one, both on the GPU's own timestamps
/// ([`crate::present_timing`], [`crate::presentation::ReadyPacer`]). By place: each when the
/// render thread lets it go ([`CopySchedule`]). Neither the main thread nor the render thread
/// spends the hold, and the frame-generation pass runs on the GPU while the real frame before
/// is held. With V-Sync the display spaces them and both go at once.
#[cfg(not(target_arch = "wasm32"))]
struct FramePresenter {
    requests: Option<std::sync::mpsc::Sender<HeldFrame>>,
    /// Behind a lock only so that the renderer stays `Sync`: one thread ever receives.
    done: std::sync::Mutex<std::sync::mpsc::Receiver<Shown>>,
    /// Present what is held at once rather than at its time.
    now: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// Frames handed over and not yet reported on.
    in_flight: usize,
    /// Its copies into the window: submitted, let go, and when the next is due.
    copies: std::sync::Arc<CopyGate>,
    handle: Option<std::thread::JoinHandle<()>>,
}

/// The copies into the window the presenter has submitted or given up on, those the render
/// thread has let go (by place), when its next one is due (by time), and a condition to wait
/// on them with.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Default)]
struct CopyGate {
    state: std::sync::Mutex<CopyState>,
    changed: std::sync::Condvar,
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Default)]
struct CopyState {
    /// How many copies are submitted or given up on.
    done: u64,
    /// How many the render thread has let go.
    let_go: u64,
    /// The next copy's number (counting from 1) and when it is due on the profiler's clock
    /// (`None`: at once), once the presenter knows.
    next: Option<(u64, Option<std::time::Duration>)>,
}

#[cfg(not(target_arch = "wasm32"))]
impl CopyGate {
    fn lock(&self) -> std::sync::MutexGuard<'_, CopyState> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn change(&self, change: impl FnOnce(&mut CopyState)) {
        change(&mut self.lock());
        self.changed.notify_all();
    }

    /// Waits on the state until `until` holds of it, or `stop`.
    fn wait(&self, until: impl Fn(&CopyState) -> bool, stop: impl Fn() -> bool) {
        let mut state = self.lock();
        while !until(&state) && !stop() {
            state = self
                .changed
                .wait_timeout(state, std::time::Duration::from_millis(1))
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .0;
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl FramePresenter {
    fn spawn() -> Self {
        let (requests, received) = std::sync::mpsc::channel();
        let (finished, done) = std::sync::mpsc::channel();
        let now = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let copies = std::sync::Arc::new(CopyGate::default());
        let handle = std::thread::Builder::new()
            .name("ackee-present".into())
            .spawn({
                let (now, copies) = (std::sync::Arc::clone(&now), std::sync::Arc::clone(&copies));
                move || present_held(&received, &finished, &now, &copies)
            })
            .expect("the presenting thread starts");
        Self {
            requests: Some(requests),
            done: std::sync::Mutex::new(done),
            now,
            in_flight: 0,
            copies,
            handle: Some(handle),
        }
    }

    /// Where the presenter's copy number `count` (counting from 1) stands.
    fn copy_state(&self, count: u64) -> CopyDue {
        let state = self.copies.lock();
        match state.next {
            _ if state.done >= count || !self.alive() => CopyDue::Done,
            Some((next, due)) if next == count => CopyDue::Due(due),
            _ => CopyDue::Unknown,
        }
    }

    /// Waits until the presenter knows when its copy number `count` is due (or has submitted
    /// it).
    fn wait_known(&self, count: u64) {
        ackee_core::profile_scope!("wait for the presenter");
        self.copies.wait(
            |state| state.done >= count || state.next.is_some_and(|(next, _)| next == count),
            || !self.alive(),
        );
    }

    /// Lets the presenter's copy number `count` go, where the copies go by place.
    fn let_go(&self, count: u64) {
        self.copies
            .change(|state| state.let_go = state.let_go.max(count));
    }

    /// Waits until the presenter has submitted its copy number `count` (or given it up).
    fn wait_copy(&self, count: u64) {
        if self.copies.lock().done >= count {
            return;
        }
        ackee_core::profile_scope!("wait for the presenter");
        self.copies
            .wait(|state| state.done >= count, || !self.alive());
    }

    fn alive(&self) -> bool {
        self.handle
            .as_ref()
            .is_some_and(|handle| !handle.is_finished())
    }

    /// Hands over a frame's images to present at their times.
    fn hand(&mut self, held: HeldFrame) {
        self.now.store(false, std::sync::atomic::Ordering::Release);
        if self
            .requests
            .as_ref()
            .is_some_and(|requests| requests.send(held).is_ok())
        {
            self.in_flight += 1;
        }
    }

    /// What the presenter has shown since the last call: without waiting, and then waiting
    /// until at most `keep` frames are left with it -- at once (`now`), or at their times.
    fn collect(&mut self, keep: usize, now: bool) -> Vec<Shown> {
        let done = self
            .done
            .get_mut()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut shown = Vec::new();
        while let Ok(frame) = done.try_recv() {
            self.in_flight = self.in_flight.saturating_sub(1);
            shown.push(frame);
        }
        if self.in_flight > keep && now {
            self.now.store(true, std::sync::atomic::Ordering::Release);
            self.copies.change(|_| {});
        }
        while self.in_flight > keep {
            match done.recv() {
                Ok(frame) => {
                    self.in_flight -= 1;
                    shown.push(frame);
                }
                // The thread is gone (a panic there): nothing more will be shown.
                Err(_) => self.in_flight = 0,
            }
        }
        shown
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Drop for FramePresenter {
    fn drop(&mut self) {
        drop(self.requests.take());
        self.now.store(true, std::sync::atomic::Ordering::Release);
        self.copies.change(|_| {});
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

/// The presenting thread: for each generating frame, presents the generated frame and the
/// real one, each at its time or when let go (or at once, when told to go now).
#[cfg(not(target_arch = "wasm32"))]
fn present_held(
    requests: &std::sync::mpsc::Receiver<HeldFrame>,
    done: &std::sync::mpsc::Sender<Shown>,
    now: &std::sync::atomic::AtomicBool,
    copies: &CopyGate,
) {
    ackee_core::profile::name_thread("ackee-present");
    let mut margin = crate::presentation::SleepMargin::default();
    // When the last generated frame was finished on the GPU, on the profiler's clock.
    let mut last_generated: Option<std::time::Duration> = None;
    // The copies submitted or given up on.
    let mut count = 0;
    while let Ok(held) = requests.recv() {
        ackee_core::profile::file_thread_under(held.profiler_frame);
        let stop = || now.load(std::sync::atomic::Ordering::Acquire);
        let mut shown = Shown::default();
        let by_time = !held.pacing.display_paced && held.pacing.places.is_none();
        let mut real_due = None;
        if let Some(generated) = held.generated.as_ref() {
            count += 1;
            // By time, as soon as the GPU has finished the frame -- the copy follows the
            // frame-generation pass on the GPU's queue, so it can be submitted before then --
            // but no sooner than the floor after the generated frame before.
            let when = match (by_time, held.pacing.places) {
                (true, _) => When::At(
                    last_generated
                        .zip(held.pacing.floor)
                        .map(|(last, floor)| last + floor)
                        .filter(|due| *due > ackee_core::profile::now()),
                ),
                (false, Some(_)) => When::LetGo(count),
                (false, None) => When::At(None),
            };
            if let When::At(due) = when {
                copies.change(|state| state.next = Some((count, due)));
            }
            let presented = present_held_image(
                &held,
                generated,
                when,
                true,
                (&mut margin, copies),
                stop,
                &mut shown,
            );
            copies.change(|state| {
                state.done = count;
                state.next = None;
            });
            if let Some((at, key)) = presented {
                // When the GPU finished it, which is when it could be shown: the real frame
                // is held from there.
                let ready = match (&held.clock, key, by_time) {
                    (Some(clock), Some(key), true) => wait_for_gpu(clock, &held.device, key, stop),
                    _ => None,
                };
                last_generated = Some(ready.unwrap_or(at));
                real_due = held
                    .pacing
                    .hold
                    .filter(|_| by_time)
                    .map(|hold| ready.unwrap_or(at) + hold);
            }
        }
        count += 1;
        let when = match held.pacing.places {
            Some(_) if !held.pacing.display_paced => When::LetGo(count),
            _ => When::At(real_due),
        };
        if let When::At(due) = when {
            copies.change(|state| state.next = Some((count, due)));
        }
        present_held_image(
            &held,
            &held.real,
            when,
            false,
            (&mut margin, copies),
            stop,
            &mut shown,
        );
        copies.change(|state| {
            state.done = count;
            state.next = None;
        });
        ackee_core::profile::file_thread_under(None);
        if done.send(shown).is_err() {
            return;
        }
    }
}

/// When the presenter submits a copy.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, Clone, Copy)]
enum When {
    /// At this time on the profiler's clock, or at once.
    At(Option<std::time::Duration>),
    /// When the render thread has let copy number this go.
    LetGo(u64),
}

/// When the GPU finished what was stamped under `key`, on the profiler's clock: looked for
/// every quarter of a millisecond until it comes back, or until `stop`, or for a tenth of a
/// second (a readback that failed never comes). `None` where it did not come, or the clock
/// cannot yet say where the GPU's time falls on the CPU's.
#[cfg(not(target_arch = "wasm32"))]
fn wait_for_gpu(
    clock: &crate::present_timing::ReadyClock,
    device: &wgpu::Device,
    key: u64,
    stop: impl Fn() -> bool,
) -> Option<std::time::Duration> {
    ackee_core::profile_scope!("wait for the GPU");
    let given_up = ackee_core::profile::now() + std::time::Duration::from_millis(100);
    loop {
        clock.poll(device);
        if let Some(ready) = clock.ready(key) {
            return clock.to_cpu(ready);
        }
        if stop() || ackee_core::profile::now() > given_up {
            return None;
        }
        std::thread::sleep(std::time::Duration::from_micros(250));
    }
}

/// Copies one held image into the window's next texture and presents it `when` (at once when
/// `stop` says so), and notes it in `shown`. Returns when it was presented and the key of the
/// timestamp after its copy, or `None` where the window had no texture to give.
#[cfg(not(target_arch = "wasm32"))]
fn present_held_image(
    held: &HeldFrame,
    image: &wgpu::BindGroup,
    when: When,
    generated: bool,
    (margin, copies): (&mut crate::presentation::SleepMargin, &CopyGate),
    stop: impl Fn() -> bool,
    shown: &mut Shown,
) -> Option<(std::time::Duration, Option<u64>)> {
    let texture = {
        ackee_core::profile_scope!("acquire");
        match held.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(texture) => Some(texture),
            wgpu::CurrentSurfaceTexture::Suboptimal(texture) => {
                shown.reconfigure = true;
                Some(texture)
            }
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                // The render thread configures the window again before its next frame.
                shown.reconfigure = true;
                None
            }
            // Hidden, or timed out: this image is not shown.
            _ => None,
        }
    }?;
    // The copy is recorded before the wait, so that what is left at the image's time is the
    // submit and the present.
    let view = texture.texture.create_view(&Default::default());
    let mut encoder = held
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("ackee frame generation held frame"),
        });
    {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("ackee frame generation held frame"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&held.pipeline);
        pass.set_bind_group(0, image, &[]);
        pass.draw(0..3, 0..1);
    }
    let stamp = held.clock.as_ref().and_then(|clock| {
        let key = clock.next_key();
        clock.stamp(&held.device, &mut encoder, key, true)
    });
    let commands = encoder.finish();
    drop(view);
    match when {
        When::At(Some(due)) => {
            crate::presentation::wait_until_or(due, margin, &stop);
        }
        When::At(None) => {}
        When::LetGo(count) => {
            ackee_core::profile_scope!("wait to be let go");
            copies.wait(|state| state.let_go >= count, &stop);
        }
    }
    // A real frame's present is inside this scope, a generated frame's is not: what the traces
    // tell them apart by.
    let _scope = (!generated).then(|| ackee_core::profile::scope("frame generation present"));
    let submitted = ackee_core::profile::now();
    held.queue.submit([commands]);
    let key = match (held.clock.as_ref(), stamp) {
        (Some(clock), Some(stamp)) => Some(clock.submitted(stamp, submitted)),
        _ => None,
    };
    {
        ackee_core::profile_scope!("present");
        held.queue.present(texture);
    }
    let at = ackee_core::profile::now();
    shown.presents.push((at, generated, key));
    Some((at, key))
}

impl RenderFrame {
    /// Whether this frame's images are shown by the presenter ([`FramePresenter`]): a render
    /// thread's window, generating.
    fn late_generation(&self) -> bool {
        !cfg!(target_arch = "wasm32")
            && self.pipelined
            && matches!(self.target, Target::Surface { .. })
            && self.frame_generation.enabled()
            && self.frame_generation_available()
    }

    /// The clock a render thread's generating window times its presents on the GPU with, made
    /// the first time it is asked for; `None` where the device writes no timestamps inside
    /// encoders.
    fn ready_clock(&mut self) -> Option<std::sync::Arc<crate::present_timing::ReadyClock>> {
        let (device, queue) = (&self.device, &self.queue);
        self.ready_clock
            .get_or_insert_with(|| crate::present_timing::ReadyClock::new(device, queue))
            .clone()
    }

    /// Notes when the GPU finished the presents it has reported on since the last call, and
    /// what that says of the real frames' place so far.
    fn collect_ready_times(&mut self) {
        let Some(Some(clock)) = self.ready_clock.as_ref() else {
            return;
        };
        clock.poll(&self.device);
        self.copy_schedule.learn(clock);
        let log = self.frame_generation.log_mut();
        for (key, ready) in clock.take_arrived() {
            log.set_ready(key, ready);
        }
        let recent = log.recent();
        let skip = recent.len().saturating_sub(64);
        let first = log.presented() - recent.len() as u64 + skip as u64;
        // Where the copies go by place, the real frames' misses are the places' and not the
        // hold's to correct.
        let correcting = !self.copy_schedule.by_place();
        self.ready_pacer
            .observe(first, recent.iter().skip(skip), correcting);
        // The newest generated and real frames the GPU has timed: how far apart they came.
        let newest = recent
            .iter()
            .rev()
            .collect::<Vec<_>>()
            .windows(2)
            .find_map(|pair| match (pair[1], pair[0]) {
                (g, r) if g.generated && !r.generated => r.ready.zip(g.ready),
                _ => None,
            });
        if let Some((r, g)) = newest
            && let Some(gap) = r.checked_sub(g)
            && self.observed_key != Some(r)
        {
            self.observed_key = Some(r);
            self.copy_schedule.observed_gap(gap);
        }
    }

    /// Notes what the presenter has shown, leaving at most `keep` frames with it, and
    /// configures the window again where it said to.
    fn note_shown(&mut self, keep: usize, now: bool) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let Some(presenter) = self.real_presenter.as_mut() else {
                return;
            };
            let mut shown = presenter.collect(keep, now);
            // The window is configured again with nothing of the presenter's in flight, since
            // it may be holding the window's texture.
            let reconfigure = shown.iter().any(|shown| shown.reconfigure);
            if reconfigure {
                shown.extend(presenter.collect(0, true));
            }
            for shown in shown {
                for (at, generated, key) in shown.presents {
                    self.frame_generation
                        .log_mut()
                        .record_timed(at, generated, key);
                }
            }
            if reconfigure && let Target::Surface { surface, config } = &self.target {
                surface.configure(&self.device, config);
            }
        }
        #[cfg(target_arch = "wasm32")]
        let _ = (keep, now);
    }

    /// Lets the presenter show everything it holds, at once, and notes it: before anything
    /// else acquires or reconfigures the window's surface.
    fn flush_real_present(&mut self) {
        self.note_shown(0, true);
    }

    /// A render thread's generating frame, after the frame is submitted: draws the generated
    /// frame and puts the real frame together into held textures, and hands both to the
    /// presenter, which shows them while the next frame is drawn. `motion`: whether the frame
    /// drew the depth and motion the generator reads.
    fn present_generated_late(
        &mut self,
        frame: crate::frame_generation::GenerationFrame,
        motion: bool,
    ) -> Result<(), RenderError> {
        // What the presenter showed since the frame before, and room for this frame's images:
        // it holds at most the frame before's.
        self.note_shown(crate::frame_generation::HELD_SLOTS - 1, false);
        // The frame before's copies go to the GPU before this frame's generation pass (DLSS's
        // submits as it records).
        self.copy_schedule
            .before_generation(&self.queue, self.real_presenter.as_ref());
        let Some(slot) = self.frame_generation.next_held(&self.device) else {
            let _ = self.frame_generation.finish_frame();
            self.frame_generation.skip_frame();
            return Ok(());
        };
        // The generator splices DLSS's evaluation in (28e) rather than submitting it ahead.
        use ackee_upscale::FrameCommands as _;
        let mut commands =
            ackee_upscale::CommandSequence::new(&self.device, "ackee frame generation");
        let clock = self.ready_clock();
        let generation_began = clock.as_ref().and_then(|clock| {
            let key = clock.next_key();
            clock.stamp(&self.device, commands.encoder(), key, false)
        });
        // Before anything is recorded: DLSS's generator on its older path submits what it is
        // handed as it records, and a timestamp's clock is only learnt from if it was submitted
        // no sooner than said ([`crate::present_timing::ReadyClock`]).
        let submitted = ackee_core::profile::now();
        if motion && let Some(output) = self.frame_generation.held_generated(slot).cloned() {
            ackee_core::profile_scope!("frame generation");
            self.frame_generation.record(
                &self.device,
                &self.queue,
                &mut commands,
                &frame,
                self.screen_space.depth_texture(),
                self.screen_space.velocity_texture(),
                &output,
            );
        }
        // As a synchronous window's: a generator that started over or failed shows the real
        // frame alone, at once.
        let drew = self.frame_generation.finish_frame();
        let present_generated = drew && !frame.reset;
        self.frame_generation
            .record_real_held(commands.encoder(), slot);
        let generation_ended = clock.as_ref().and_then(|clock| {
            let key = clock.next_key();
            clock.stamp(&self.device, commands.encoder(), key, false)
        });
        self.queue.submit(commands.finish());
        let keys = match (clock.as_ref(), generation_began, generation_ended) {
            (Some(clock), Some(began), Some(ended)) => Some((
                clock.submitted(began, submitted),
                clock.submitted(ended, submitted),
            )),
            _ => None,
        };
        self.copy_schedule.generation_submitted(keys);
        #[cfg(not(target_arch = "wasm32"))]
        if let (Target::Surface { surface, config }, Some((pipeline, generated, real))) =
            (&self.target, self.frame_generation.held(slot))
        {
            let display_paced = crate::presentation::waits_for_display(config.present_mode);
            if self.real_presenter.is_none() {
                self.real_presenter = Some(FramePresenter::spawn());
                self.copy_schedule.presenter_started();
            }
            let places = match display_paced {
                true => None,
                false => self.copy_schedule.placing(self.ready_pacer.interval()),
            };
            let log = self.frame_generation.log();
            let pacing = HeldPacing {
                display_paced,
                places,
                floor: self.ready_pacer.floor(self.copy_schedule.fed_by_the_cpu()),
                hold: self.ready_pacer.hold().or_else(|| {
                    self.real_pacer
                        .hold_after(log.recent().iter().rev().take(8).copied())
                }),
            };
            // The copies this frame's images take, which the next frame's submits must not
            // hold up on the GPU's queue. With V-Sync the display holds them, not the queue.
            self.copy_schedule.handed(present_generated, &pacing);
            let held = HeldFrame {
                surface: std::sync::Arc::clone(surface),
                device: self.device.clone(),
                queue: self.queue.clone(),
                pipeline,
                generated: present_generated.then_some(generated),
                real,
                profiler_frame: self.profiler_frame,
                clock,
                pacing,
            };
            if let Some(presenter) = self.real_presenter.as_mut() {
                presenter.hand(held);
            }
        }
        #[cfg(target_arch = "wasm32")]
        let _ = (clock, present_generated);
        Ok(())
    }
}

impl RenderFrame {
    /// Runs a [`FrameCommand`]. An error leaves the frame half as it was.
    fn run(&mut self, command: FrameCommand) -> Result<(), String> {
        match command {
            FrameCommand::SetTier(tier) => self.set_tier(tier),
            FrameCommand::SetFloatRenderTargets(enabled) => self.set_float_render_targets(enabled),
            FrameCommand::SetCompressedTextures(enabled) => self.set_compressed_textures(enabled),
            FrameCommand::SetShaderSources(sources) => self.set_shader_sources(sources),
            FrameCommand::ReloadShaders => self.reload_shaders(),
            FrameCommand::Resize { width, height } => {
                self.resize(width, height);
                Ok(())
            }
            FrameCommand::SetTextureFeedback(on) => self.set_texture_feedback(on),
        }
    }
}

/// The half of the renderer that stays with the world (see [`Renderer`]).
pub(crate) struct RenderAssets {
    /// The adapter, the device and the queue, which the frame half holds as well: the handles
    /// are shared, so both halves make and write resources on the one device.
    adapter: wgpu::Adapter,
    device: wgpu::Device,
    queue: wgpu::Queue,
    /// Whether the device is still usable, as its lost and error callbacks report
    /// (`device_health.rs`); shared by every renderer on the device.
    health: std::sync::Arc<crate::device_health::DeviceHealth>,
    /// What the GPU can do: this half's copy, which what an upload makes is decided by. The
    /// frame half's is the one [`Renderer::caps`] reads, since the frame is where DLSS and Ray
    /// Reconstruction find out that they cannot run after all; a tier switch moves both.
    caps: RenderCaps,
    /// What the adapter supports, before any [`Renderer::set_tier`].
    detected_caps: RenderCaps,
    /// How the renderer came to be on its backend ([`Renderer::backend_outcome`]).
    backend_outcome: crate::backend::BackendOutcome,
    /// Why masked meshes trace without opacity micromaps here, where they do
    /// ([`Renderer::why_no_opacity_micromaps`]).
    why_no_opacity_micromaps: Option<String>,
    /// The layout every material's bind group is made against, which the frame half's
    /// pipelines bind: one layout, held by both.
    material_layout: wgpu::BindGroupLayout,
    /// Whether [`Self::material_layout`] has the packed layer map, the height map and the
    /// detail normal in it -- the three the Downlevel tier has no sampled-texture slots for.
    ///
    /// Decided once, when the layout is built, and never read from `caps` again.
    /// `set_tier(Downlevel)` on a device that detected Full moves the tier and leaves the
    /// layout where it was, so a bind group that followed the tier would be built with ten
    /// entries against a layout of thirteen and the device would refuse it.
    material_surface_maps: bool,
    /// The global material parameters' names, by slot, which the values in
    /// [`FrameSettings`] are indexed by.
    parameter_slots: crate::parameters::MaterialParameterSlots,
    /// Every setting as the main thread last set it, which is what the getters read and what
    /// each frame is read with (see [`FrameSettings`]).
    settings: FrameSettings,
    /// Every photometric profile a spot light has asked for, as one array texture.
    photometric_profiles: PhotometricAtlas,
    /// Trilinear, anisotropic, repeating: material textures.
    sampler: wgpu::Sampler,

    meshes: SharedPool<GpuMesh>,
    /// Loaded virtual geometry assets: a cluster DAG each, whose descriptors are resident
    /// and whose pages stream.
    virtual_meshes: SharedPool<VirtualMesh>,
    textures: SharedPool<GpuTexture>,
    materials: SharedPool<Material>,
    /// A 1x1 white: the map of materials without one, and what overlays draw untextured.
    white_texture: Handle<GpuTexture>,
    /// A 1x1 linear (0.5, 0.5, 1): the normal map of materials without one.
    flat_normal_texture: Handle<GpuTexture>,
    /// The frame rate limit and the display's refresh rate, which only the windowed runner
    /// reads ([`Renderer::set_frame_rate_limit`], [`Renderer::set_display_refresh_rate`]).
    frame_rate_limit: f32,
    display_refresh_rate: f32,
    /// Whether an environment was set, and whether a probe volume was, as the assets half
    /// knows at once; the frame's own state follows by message.
    environment_present: bool,
    light_probes_present: bool,
    /// The diffusion profiles materials have been given indices for, as the assets half
    /// hands them out; the subsurface pass's table follows by message.
    diffusion_profiles: crate::subsurface::DiffusionProfiles,
    /// Entities left out of this frame: what an editor has hidden in its scene view, and
    /// what the world has switched off ([`crate::Visibility`]).
    hidden: std::collections::HashSet<Entity>,
    /// What the editor hid ([`Renderer::set_hidden`]), which the switched-off entities are
    /// added to each frame.
    editor_hidden: std::collections::HashSet<Entity>,
    /// Whether `hidden` holds switched-off entities, and so must be made again next frame
    /// even if nothing is switched off then.
    hidden_switched: bool,
    /// The world's change tick when `hidden` was last made; `None` makes it again.
    hidden_tick: Option<u64>,
    /// The shadow settings the scene asked for, under the scalability overrides
    /// ([`Renderer::set_shadow_settings`], [`Renderer::set_scalability`]).
    scene_shadows: crate::shadows::ShadowSettings,
    /// The appearance overrides as the last frame resolved them ([`crate::Appearance`]).
    appearances: std::sync::Arc<std::collections::HashMap<Entity, crate::Appearance>>,
    /// The world's change tick when `appearances` was last made; `None` makes it again.
    appearance_tick: Option<u64>,
    /// Whether rooms and portals cull what their walls hide ([`Renderer::set_room_culling`]).
    room_culling: bool,
    /// What the last frame's room culling came to ([`Renderer::room_report`]). Behind a lock
    /// because the extraction that writes it only reads the renderer.
    room_report: std::sync::Mutex<crate::rooms::RoomReport>,
    /// The rooms and portals as last joined, kept while none of them moves.
    room_graph: std::sync::Mutex<Option<crate::rooms::RoomGraph>>,
    /// Where each mesh stands among them, kept while it and they stay put.
    room_members: std::sync::Mutex<crate::rooms::Memberships>,
    /// Draw a 3D camera orthographically, this many metres above and below its centre: an
    /// editor's Top, Front and Side views.
    orthographic: Option<f32>,
    /// The soft round dot particles draw with.
    soft_dot: Handle<GpuTexture>,
    terrains: SharedPool<crate::terrain::GpuTerrain>,
    foliage_sets: SharedPool<crate::foliage::GpuFoliage>,
    /// Whether mesh buffers are bound as storage buffers (the voxelizer reads them there).
    mesh_storage: bool,
    /// What the assets half changed since the last frame was read, for the next packet to
    /// carry: the meshes to place in the arena (ADR 0065), the uploads' side of the arena and
    /// the only part of it they touch, and the changes the frame's own state is built from.
    pending: crate::asset_changes::AssetChanges,
    /// Every groom uploaded, with its rest guides, child offsets and generated cards.
    grooms: SharedPool<GpuGroom>,
    /// Whether the device has the geometry arena, the skinning pass that poses into it, and a
    /// cloth solve that simulates in it: what an upload asks to decide which copies to make.
    arena: bool,
    skinning_pass: bool,
    cloth_simulates: bool,
    /// The buffer the material parameters are uploaded into, which every material binds.
    parameter_buffer: wgpu::Buffer,
    /// What a terrain's own resources are made with.
    terrain_factory: crate::terrain::TerrainFactory,
    /// The decals' image arrays, which uploads write a layer of. `None` on the Downlevel tier.
    decal_images: Option<crate::decals::DecalImages>,
    /// The size of the window or offscreen target, as the main thread knows it.
    output_size: (u32, u32),
    /// Whether the frame half has a virtual geometry streamer, and where the next virtual
    /// mesh's descriptors go in its arrays.
    virtual_streamer: bool,
    virtual_placer: crate::virtual_geometry::VirtualPlacer,
    /// Where shaders come from, as the main thread last set them, and the newest modification
    /// in that directory when it last looked: watching the directory is the main thread's, and
    /// a change it sees is a reload command to the frame half (Phase 23, step 4).
    shader_sources: ShaderSources,
    shader_stamp: Option<std::time::SystemTime>,
    /// Texture streaming (Phase 28i): the streamer, which texture each slot is, the materials
    /// each texture is sampled by, and the feedback ring the frame half fills.
    streaming: texture_residency::TextureStreaming,
}

/// The half of the renderer that draws (see [`Renderer`]).
pub(crate) struct RenderFrame {
    /// The same adapter, device and queue as the assets half's.
    adapter: wgpu::Adapter,
    device: wgpu::Device,
    queue: wgpu::Queue,
    info: RendererInfo,
    target: Target,
    /// Incremented whenever the offscreen target texture is recreated.
    target_generation: u64,
    color_format: wgpu::TextureFormat,
    /// The size the scene is rendered at: the output's size times `render_scale`. Everything
    /// up to the composite works at this size.
    width: u32,
    height: u32,
    /// The size of the window or offscreen target. The composite scales the scene to it, and
    /// the UI is drawn at it, so text stays sharp at any render scale.
    output_width: u32,
    output_height: u32,
    /// Render size over output size, along each axis. 1 renders at the output's own size.
    /// The scale in force without an upscaler; [`Renderer::upscale_scale`] is the one with.
    render_scale: f32,
    /// The render scale while an upscaler draws: what the quality mode asked for, or what was
    /// set by name after it, never above 1. Kept apart from `render_scale` so turning the
    /// upscaler off gives back the scale the game had before it.
    upscale_scale: f32,
    /// Whether `upscale_scale` was set by name ([`Renderer::set_render_scale`]) since the mode
    /// or the quality last chose it. DLSS draws at NGX's recommended size only while it was not.
    upscale_scale_by_name: bool,
    /// Whether the render size is the one NGX recommended, rather than the output's times a
    /// scale.
    dlss_sized: bool,
    /// NGX's last recommendation: for which output and mode, and the size (`None` where NGX
    /// has none). Asked again only when either changes, or the upscaler is made again.
    dlss_recommended: Option<(DlssSizeKey, Option<[u32; 2]>)>,
    /// The switch on top of [`RenderCaps::dlss`] ([`Renderer::set_dlss`]).
    dlss_enabled: bool,
    /// The network DLSS Super Resolution runs ([`Renderer::set_dlss_model`]).
    dlss_model: ackee_upscale::dlss::DlssModel,
    /// The upscaler was made since the last upscaled frame, which starts its history over.
    upscaler_fresh: bool,
    /// What the GPU can do, as the tier features render for: the copy [`Renderer::caps`]
    /// reads, which DLSS and Ray Reconstruction turn off in when they cannot start.
    caps: RenderCaps,
    /// What the adapter supports, before any [`Renderer::set_tier`].
    detected_caps: RenderCaps,
    /// Transient textures for the frame graph (the depth buffer).
    graph_pool: TexturePool,
    shader_sources: ShaderSources,
    /// The game's time step in seconds, for what moves with the world (the pupils, hair and
    /// cloth without a fixed step of their own). Read from the world's `Time`, so a fixed-step
    /// replay adapts in fixed steps, and zero while the game is paused.
    frame_delta: f32,
    /// The frame's real time step in seconds (`Time::real_delta`), which a pause or a time scale
    /// leaves alone: what auto-exposure adapts by, so a paused frame does not darken, and what
    /// the upscalers are told. The game's step unpaused at scale 1.
    frame_real_delta: f32,
    /// Where every pupil in the scene is, and how it got there. One adaptation for the frame
    /// rather than one per eye: two characters in a room are looking at the same light.
    pupil: crate::faces::PupilAdaptation,
    /// A fixed pupil for a shot that wants one.
    pupil_override: Option<f32>,
    /// The openness the last frame settled on, which is what `pupil()` reports.
    pupil_radius: f32,
    /// The wrinkle and pupil words the frame last wrote into character materials' uniforms.
    character_uniforms: CharacterUniforms,
    /// The active camera's photographic settings this frame, for a physical exposure.
    frame_camera_physical: Option<crate::exposure::PhysicalCamera>,
    /// The profiler's frame the frame being drawn was read in (see [`FrameSettings`]).
    profiler_frame: Option<u64>,

    scene: ScenePipelines,
    /// The frame bind group layout per tier (Full only where the GPU has it).
    frame_layout_full: Option<wgpu::BindGroupLayout>,
    frame_layout_downlevel: wgpu::BindGroupLayout,
    shadow_sampler: wgpu::Sampler,
    /// Lights and cluster lists for the current tier.
    clusters: ClusterData,
    /// The last frame's cluster inputs, for [`Renderer::light_clusters_cpu`].
    last_cluster_inputs: Option<(BoundsInputs, Vec<CullLight>)>,
    /// Whether decals and fog volumes are binned into the clusters
    /// ([`Renderer::set_scene_lists_clustered`]).
    scene_lists_clustered: bool,
    /// RTX Mega Geometry's CLAS, cluster BLAS and raw TLAS build (ADR 0063). `None` unless the
    /// device has the cluster extension ([`RenderCaps::mega_geometry`]).
    cluster_rays: Option<crate::mega_geometry::ClusterRays>,
    /// Whether this frame may trace virtual models through their clusters
    /// ([`Renderer::set_mega_geometry`]).
    mega_geometry_on: bool,
    /// Whether this frame may trace masked meshes through their opacity micromaps
    /// ([`Renderer::set_opacity_micromaps`]).
    opacity_micromaps_on: bool,
    /// Whether the forward pass may test against the pre-pass's depth
    /// ([`Renderer::set_depth_reuse`]).
    depth_reuse_on: bool,
    /// The scalability settings the frame draws with ([`Renderer::set_scalability`]).
    scalability: crate::scalability::Scalability,
    shadow_light_layout: wgpu::BindGroupLayout,
    /// The materials' layout, which the pipelines bind (the assets half's own).
    material_layout: wgpu::BindGroupLayout,
    /// Named values every material shader reads, in one uniform every material points at: the
    /// values the frame last drew with and their buffer.
    parameters: crate::parameters::MaterialParameterTable,
    /// Depth of field and motion blur.
    camera_effects: crate::camera_effects::CameraEffectsGpu,
    /// The diffusion profiles a scene uses, and the blur that scatters by them.
    subsurface: crate::subsurface::SubsurfaceGpu,
    /// The decals a scene paints with, and the images they paint. `None` on the Downlevel
    /// tier, whose frame group has neither the storage buffer nor the texture budget.
    decals: Option<crate::decals::DecalGpu>,
    /// The volumetric fog's froxel volume. `None` on the Downlevel tier, which has no
    /// compute to fill one and falls back to analytic height fog in the shading.
    fog: Option<crate::fog::FogGpu>,
    /// What the scene says the fog is. The volumes of thicker air in it come with the frame,
    /// like every other placed thing.
    fog_settings: crate::fog::FogSettings,
    /// Toon shading, scene-wide. `None` is the physical shading every scene had before.
    toon: Option<crate::toon::ToonSettings>,
    /// Ink outlines. `None` keeps their pass out of the frame graph.
    outline: Option<crate::toon::OutlineSettings>,
    /// The outline pass, built the first frame that draws outlines and dropped whenever the
    /// shaders are rebuilt, so a renderer that never draws one never compiles it.
    outline_gpu: Option<crate::toon::OutlineGpu>,
    /// The procedural sky's tables, and whether a scene has asked for them.
    atmosphere: crate::atmosphere::AtmosphereGpu,
    /// What the scene says the air is made of. `None` leaves the cube-map sky alone.
    atmosphere_settings: Option<crate::atmosphere::AtmosphereSettings>,
    /// Downlevel: a chunk of objects in a uniform buffer, bound with a dynamic offset.
    object_chunk_layout: wgpu::BindGroupLayout,
    /// Full: every object in a storage buffer (only where storage buffers work).
    object_storage_layout: Option<wgpu::BindGroupLayout>,
    objects: ObjectBuffers,
    /// Indirect draw arguments for the forward pass (Full tier).
    indirect_buffer: wgpu::Buffer,
    indirect_capacity: usize,
    stats: RenderStats,
    frame_buffer: wgpu::Buffer,
    frame_bind_group: wgpu::BindGroup,
    /// The built-in white and soft-dot textures, by the assets half's handles: what a stale
    /// texture falls back on and what particles draw with.
    white_texture: Handle<GpuTexture>,

    post: crate::post::PostProcess,
    /// What an upscaler takes besides the frame -- the sky's motion, the reactive and
    /// transparency masks -- and the texture it writes (Phase 22).
    upscale: crate::upscaling::UpscaleGpu,
    /// The upscaler drawing the frame and the mode it was made for, from the first frame one
    /// is asked for. Behind a lock because the frame graph holds the renderer by shared
    /// reference and the renderer must stay `Sync`; it is taken once a frame.
    upscaler: std::sync::Mutex<Option<(AntiAliasing, ActiveUpscaler)>>,
    /// DLSS Ray Reconstruction, made the first time a frame can use it
    /// ([`crate::ray_reconstruction`]). A context of its own beside Super Resolution's, which
    /// draws every frame it does not. Behind a lock for the reason the upscaler is.
    ray_reconstruction: std::sync::Mutex<Option<Box<ackee_upscale::dlss::DlssRayReconstruction>>>,
    /// Set by the upscale pass when Ray Reconstruction fails a frame: the next frame turns it
    /// off for good and Super Resolution with the engine's denoiser draws from then on.
    ray_reconstruction_failed: std::sync::atomic::AtomicBool,
    /// Ray Reconstruction's guide pass and targets, made with it.
    ray_reconstruction_guides: Option<crate::ray_reconstruction::RayReconstructionGuides>,
    /// Whether the last frame was denoised by Ray Reconstruction. A frame that switches either
    /// way starts the upscaler's history over, since the other one drew the frames between.
    ray_reconstructed: bool,
    /// Whether the last frame's graph submitted the part before a submitting group early
    /// (DLSS's older path; 28e spliced it away).
    submitted_early: bool,
    /// What the last upscaled frame was drawn with; a change throws the history away.
    upscale_key: Option<UpscaleKey>,
    /// Which fallbacks have been said in the log (DLSS to FSR, an upscaler to TAA), so each
    /// is said once rather than once a frame.
    upscale_fallbacks_logged: [bool; 2],
    /// Frame generation: the setting, the generator, the HUD-less frame and UI layer it
    /// reads, the real frame waiting to be presented, and what was presented
    /// ([`crate::frame_generation`]).
    frame_generation: crate::frame_generation::FrameGeneration,
    /// With a render thread, the thread that presents frame generation's images and when it
    /// does (Phase 23; [`FramePresenter`]). Never one on the web.
    real_presenter: Option<FramePresenter>,
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    real_pacer: crate::presentation::RealFramePacer,
    /// Where the GPU says when presents were finished, when a render thread's real frames go
    /// ([`crate::presentation::ReadyPacer`]).
    ready_pacer: crate::presentation::ReadyPacer,
    /// A render thread's generating window's submits, around the presenter's copies, and the
    /// last real frame whose gap after its generated frame it has learnt from.
    copy_schedule: CopySchedule,
    observed_key: Option<std::time::Duration>,
    /// When a render thread's generating window's presents were finished on the GPU, where the
    /// device can say ([`crate::present_timing`]): made with the first such present.
    ready_clock: Option<Option<std::sync::Arc<crate::present_timing::ReadyClock>>>,
    /// Whether this frame half draws on a render thread ([`Renderer::set_pipelined`]).
    pipelined: bool,
    /// Dynamic resolution: the setting, and the controller and frame timer while it runs
    /// ([`crate::dynamic_resolution`]).
    dynamic: crate::dynamic_resolution::DynamicResolutionState,
    /// Presentation (ADR 0058): the V-Sync mode asked for, the present modes the window's
    /// surface offers (empty for any other target), the frame rate limit, and the display's
    /// refresh rate as the window last said. Only the window acts on the last two.
    vsync_mode: crate::presentation::VsyncMode,
    present_modes: Vec<wgpu::PresentMode>,
    /// How many upscaled frames started the upscaler's history over.
    upscaler_resets: u64,
    /// Cascade and spot/point shadow maps for the current tier.
    shadow_maps: ShadowMaps,
    /// How far the shadows reach, how finely they are sampled and how soft they are.
    shadow_settings: crate::shadows::ShadowSettings,
    /// Where inside its pixel an offline capture is placing this sub-frame, in clip space.
    /// `None` leaves the jitter to the temporal filter, which is what a game wants.
    capture_jitter: Option<Vec2>,
    /// Every shadow view's matrix, at [`Renderer::shadow_view_stride`] (dynamic offsets).
    shadow_bind_group: wgpu::BindGroup,
    shadow_light_buffer: wgpu::Buffer,
    shadow_view_stride: u64,
    /// The wind this frame is drawn in ([`Renderer::set_wind`]).
    wind: WindFrame,
    /// The wind time of the frame before it, which is what the pre-pass sways at to turn a
    /// swaying surface's movement into a motion vector.
    previous_wind_seconds: f32,
    /// The spot and point shadow layers' matrices, for the forward shader.
    local_shadow_matrices: wgpu::Buffer,
    /// Image-based lighting and the skybox.
    environment: crate::environment::EnvironmentGpu,
    /// Baked indirect light.
    light_probes: crate::probes::LightProbesGpu,
    /// The depth and motion pre-pass, ambient occlusion and TAA.
    screen_space: ScreenSpace,
    /// What the frame bind group's screen-space and traced textures were last made for.
    frame_textures: FrameTextures,

    skin_layout: wgpu::BindGroupLayout,
    skin_buffer: wgpu::Buffer,
    skin_bind_group: wgpu::BindGroup,
    /// Bytes the palette buffer holds, and how many of them one binding sees (PaletteLayout).
    skin_bytes: u64,
    skin_window: u64,
    /// The alignment a palette's offset keeps.
    skin_alignment: u64,
    /// Counts the palette buffers made, so that the pre-pass knows when its groups over this
    /// one are stale.
    skin_generation: u64,
    /// Whether the palettes above are a storage buffer, which the Full tier's are. The layout
    /// and the buffer's usage follow the tier, so this is what [`Renderer::reload_shaders`]
    /// compares against to know they have to be made again.
    skin_storage: bool,

    /// Bind group 3 for a morphing draw on the vertex path: `[unskinned, skinned]` (morphs.rs).
    morph_layouts: [wgpu::BindGroupLayout; 2],
    /// The eight (slot, weight) pairs each morphing draw is shaped by, one block a draw at a
    /// dynamic offset.
    morph_pairs: crate::morphs::MorphPairBuffer,
    /// Last frame's eight, laid out at the same offsets, which is what the pre-pass subtracts.
    previous_morph_pairs: crate::morphs::MorphPairBuffer,
    /// The per-mesh morph groups, keyed by mesh and whether the draw is skinned. Cached because
    /// a group holds a texture that never changes, and dropped whole whenever the palette
    /// buffer or the pair buffer underneath them is replaced.
    morph_groups: std::collections::HashMap<(u64, bool), wgpu::BindGroup>,

    overlay: Overlay,
    /// The Full tier's particle simulation.
    particle_compute: Option<ParticleCompute>,
    /// Rain and snow, and the occlusion map that keeps them out from under a roof.
    precipitation: crate::precipitation::Precipitation,
    /// The cloud deck overhead, and the shadow it throws on the ground.
    clouds: crate::clouds::Clouds,
    /// Timestamp queries per graph pass, where the device supports them.
    gpu_timer: Option<crate::gpu_timing::GpuTimer>,
    /// Compiled pipelines kept between runs (Vulkan, when a directory is set).
    pipeline_cache: Option<crate::pipeline_cache::PipelineCacheFile>,
    debug_view: DebugView,
    ui: crate::ui::UiRenderer,
    debug_lines: crate::debug_lines::DebugLinesGpu,
    /// Lines for the next frame (see [`Renderer::draw_debug_lines`]).
    queued_debug_lines: Vec<crate::DebugLine>,
    soft_dot: Handle<GpuTexture>,
    terrain: crate::terrain::TerrainGpu,
    /// The surface state around the camera: how wet the ground is, how deep the snow lies on
    /// it and what has walked through it. Allocated with the renderer and zero until a scene
    /// feeds it ([`Renderer::set_surface_state`]).
    surface_state: crate::surface_state::SurfaceStateGpu,
    /// The grade the frame last drew with, by identity, so an unchanged one costs no
    /// comparison of its lookup table.
    drawn_grading: std::sync::Arc<crate::grading::ColorGrading>,
    foliage: crate::foliage::FoliageGpu,
    /// The sets' per-frame buffers, which are the frame's.
    foliage_layers: crate::foliage::FoliageLayers,
    /// How each set sways this frame ([`Renderer::set_foliage_wind`]).
    foliage_sway: crate::foliage::FoliageSways,
    /// The scene as voxels around the camera, for dynamic global illumination. `None` where
    /// the GPU has no compute shaders or storage buffers, whatever tier is set.
    voxels: Option<VoxelClipmap>,
    /// Whether mesh buffers are bound as storage buffers (the voxelizer reads them there).
    mesh_storage: bool,
    /// The probes that trace the clipmap for dynamic indirect light. `None` wherever the
    /// clipmap is.
    probes: Option<ProbeVolumes>,
    /// The reflection probes' cube maps, traced from the same clipmap.
    reflection_probes: Option<ReflectionProbes>,
    /// The passes that trace and denoise the reflections. `None` wherever the ray scene is.
    ray_reflections: Option<crate::ray_reflections::RayReflections>,
    /// Whether frames trace, on a device that can (see [`Renderer::set_ray_tracing`]).
    ray_tracing: bool,
    /// Whether static meshes take the GPU-driven meshlet path, on a device that can
    /// (see [`Renderer::set_gpu_driven`]).
    gpu_driven: bool,
    /// Counts frames, for ageing what the ray scene keeps between them.
    frame_number: u64,
    /// Every mesh's vertices, indices and meshlets, for the passes that have no draw to bind
    /// them through: the ray scene and the meshlet culling. `None` where the device neither
    /// traces nor drives itself. Like the clipmap it follows the adapter rather than the tier,
    /// so toggling the tier doesn't have to refill it.
    geometry: Option<GeometryArena>,
    /// The frame's one skinning pass: blendshapes and joints into the arena, once, for every
    /// view that reads them. `None` without an arena to pose into, which is the Downlevel
    /// tier, where a vertex shader skins as it always did.
    skinning: Option<crate::skinning::SkinningPass>,
    /// Per-entity morph weights, one block of [`MORPH_WEIGHT_SLOTS`] floats each, as the
    /// skinning pass reads them.
    ///
    /// [`MORPH_WEIGHT_SLOTS`]: crate::skinning::MORPH_WEIGHT_SLOTS
    morph_weights: wgpu::Buffer,
    morph_weight_capacity: usize,
    /// Whether posed copies are drawn from, rather than only made for the ray scene.
    /// `ACKEE_GPU_SKINNING=off` turns it off, which is how the two paths are compared.
    gpu_skinning: bool,
    /// The material table and the acceleration structures over the arena. `None` where the
    /// device has no ray queries, whatever tier is set.
    ray_scene: Option<RayScene>,
    /// The GPU-driven meshlet path: the culling passes and the buffers they fill. `None` where
    /// the device cannot drive itself, which is every Downlevel one.
    meshlets: Option<MeshletRenderer>,
    /// Virtual geometry's resident clusters and its page streamer. `None` where the device
    /// cannot drive itself, which is where a virtual model falls back to the vertex path.
    virtual_geometry: Option<VirtualGeometryRenderer>,
    /// The traversal that picks each frame's cut of them.
    virtual_culler: Option<VirtualCuller>,
    /// The rasterizer that draws the cut into a visibility buffer and shades it.
    virtual_rasterer: Option<VirtualRasterer>,
    /// The compute rasterizer that takes the cut's small clusters off it.
    virtual_software: Option<VirtualSoftware>,
    /// What the rasterizer came to this frame, and the materials its resolve shades.
    virtual_raster_frame: RasterFrame,
    /// What the compute rasterizer came to this frame.
    virtual_software_frame: SoftwareFrame,
    virtual_buckets: Vec<Handle<Material>>,
    /// What the traversal came to this frame, from the preparation to the recording.
    virtual_frame: VirtualFrame,
    /// How virtual geometry picks its cut and how many pages it keeps, from the scene.
    virtual_settings: VirtualSettings,
    /// What the meshlet path came to this frame, from the extraction to the draw.
    meshlet_frame: MeshletFrame,
    /// The buckets this frame's meshlet draws were grouped into, in draw order.
    meshlet_buckets: Vec<(PipelineKey, Handle<Material>)>,
    /// The meshlet path's pre-pass and shadow pipelines. `None` without the arena.
    meshlet_views: Option<MeshletViewPipelines>,
    /// Whether the material table is behind the pools (a material or texture changed).
    material_table_dirty: bool,
    /// Hair: the passes that expand, simulate, shadow and draw grooms.
    hair: crate::hair_pass::HairGpu,
    /// The frame's cloth solve, and the engine-stepped path beside it.
    cloth: crate::cloth_pass::ClothGpu,
    cloth_cpu: crate::cloth_pass::ClothCpu,
    cloth_scratch: crate::cloth_pass::ClothCpuScratch,
    /// The copies those garments are drawn from, which are the frame's rather than the mesh
    /// pool's ([`crate::frame_meshes`]).
    cloth_meshes: crate::frame_meshes::FrameMeshes,
    /// The asset pools the frame being drawn reads: its packet's snapshots, held only while
    /// it draws ([`Renderer::draw`]).
    drawn: FramePools,
    /// What [`Renderer::step_cloth`] has been told to advance by, if anything.
    cloth_step: Option<f32>,
    hair_settings: HairSettings,
    /// The step the hair simulation advances by, where a caller has said
    /// (see [`Renderer::step_hair`]). `None` takes the frame's own step.
    hair_step: Option<f32>,
    /// The photometric profiles' array, which the assets half writes a layer of per profile.
    photometric_view: wgpu::TextureView,
    /// Texture streaming's feedback buffer and readback ring (Phase 28i), on the tier whose
    /// material layout binds it.
    texture_feedback: Option<std::sync::Arc<crate::texture_feedback::FeedbackRing>>,
    /// The frame number and the words of feedback this frame writes, where it asked for any.
    texture_feedback_frame: Option<(u64, u32)>,
}

impl Drop for Renderer {
    fn drop(&mut self) {
        // The render thread is stopped first, which gives the frame half back.
        #[cfg(not(target_arch = "wasm32"))]
        if let Err(error) = self.frame.set_pipelined(false) {
            tracing::warn!(%error, "the last frame drawn on the render thread failed");
        }
        if let Some(file) = &self.frame.sync_mut().pipeline_cache
            && let Err(error) = file.save()
        {
            tracing::warn!(%error, path = %file.path().display(), "cannot save the pipeline cache");
        }
    }
}

impl std::fmt::Debug for Renderer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Renderer")
            .field("info", &self.frame.published().info)
            .field(
                "size",
                &(self.frame.published().width, self.frame.published().height),
            )
            .field("color_format", &self.frame.published().color_format)
            .field("meshes", &self.assets.meshes.len())
            .field("materials", &self.assets.materials.len())
            .finish_non_exhaustive()
    }
}

impl Renderer {
    /// Creates a renderer that presents to a window.
    ///
    /// The window renders on the backend [`crate::backend::prefer_backend`] chose (`[window]
    /// backend`, Phase 28c), falling back to the other and then to GL where its device will not
    /// come up; `WGPU_BACKEND` overrides the choice. [`Renderer::backend_outcome`] says what
    /// happened. `target` is cloned for each backend tried.
    pub async fn with_surface(
        target: impl Into<wgpu::SurfaceTarget<'static>> + Clone,
        width: u32,
        height: u32,
        vsync: bool,
    ) -> Result<Self, RenderError> {
        Self::with_surface_hdr(target, width, height, vsync, false).await
    }

    /// [`Renderer::with_surface`], taking an HDR surface where the display offers one.
    ///
    /// `hdr` is what `[window] hdr` in `ackee.toml` asks for. A display that has no HDR
    /// format gets the sRGB one it always had, because a game must render either way.
    pub async fn with_surface_hdr(
        target: impl Into<wgpu::SurfaceTarget<'static>> + Clone,
        width: u32,
        height: u32,
        vsync: bool,
        hdr: bool,
    ) -> Result<Self, RenderError> {
        let choice = crate::backend::preferred_backend();
        let attempts = crate::backend::window_attempts(choice);
        let ((surface, adapter, device, queue), fell_back) =
            crate::backend::first_that_comes_up(&attempts, async |backends, last| {
                let instance = Self::create_instance_on(backends);
                let surface = instance
                    .create_surface(target.clone())
                    .map_err(RenderError::CreateSurface)?;
                let adapter = match last {
                    true => request_adapter(&instance, Some(&surface)).await?,
                    false => {
                        crate::backend::request_hardware_adapter(&instance, Some(&surface)).await?
                    }
                };
                let (device, queue) = request_device(&adapter).await?;
                Ok((surface, adapter, device, queue))
            })
            .await?;
        let backend_outcome = crate::backend::BackendOutcome {
            chosen: Some(choice),
            from_environment: std::env::var_os("WGPU_BACKEND").is_some(),
            active: adapter.get_info().backend,
            fell_back,
        };
        tracing::info!(
            asked = choice.name(),
            backend = %backend_outcome.describe(),
            "the window renders on"
        );

        let caps = surface.get_capabilities(&adapter);
        let format = crate::grading::surface_format(&caps.formats, hdr);
        let mut config = surface
            .get_default_config(&adapter, width.max(1), height.max(1))
            .ok_or(RenderError::SurfaceUnsupported)?;
        config.format = format.ok_or(RenderError::SurfaceUnsupported)?;
        // `vsync` is where the window starts; `vsync` and `vsync_mode` by name change it later.
        let vsync_mode = match vsync {
            true => crate::VsyncMode::On,
            false => crate::VsyncMode::Off,
        };
        config.present_mode = vsync_mode.choose(&caps.present_modes);
        tracing::info!(
            present_mode = ?config.present_mode,
            offered = ?caps.present_modes,
            "presenting"
        );
        // Two frames in flight, which is wgpu's default, said here because frame generation
        // relies on it: a generating frame acquires and presents twice, and the second acquire
        // must not wait for the first present to reach the display.
        config.desired_maximum_frame_latency = 2;
        surface.configure(&device, &config);

        let color_format = config.format;
        let health = crate::device_health::DeviceHealth::watch(&device);
        let mut renderer = Self::build(
            adapter,
            device,
            queue,
            health,
            Target::Surface {
                surface: std::sync::Arc::new(surface),
                config,
            },
            color_format,
            width.max(1),
            height.max(1),
        );
        renderer.frame.sync_mut().vsync_mode = vsync_mode;
        renderer.assets.settings.vsync = vsync_mode;
        renderer.frame.sync_mut().present_modes = caps.present_modes;
        renderer.assets.backend_outcome = backend_outcome;
        Ok(renderer)
    }

    /// Creates a renderer that draws into an offscreen texture (tests, screenshots, CI).
    pub async fn headless(width: u32, height: u32) -> Result<Self, RenderError> {
        let instance = Self::create_instance();
        Self::offscreen(&instance, None, width, height).await
    }

    /// An offscreen renderer made as a window's is (Phase 28c): on the backend `choice` names,
    /// falling back to the other and then to GL, with `WGPU_BACKEND` overriding; for tests of
    /// the choice and for tools that measure what a window would run on.
    pub async fn headless_on_choice(
        choice: crate::backend::BackendChoice,
        width: u32,
        height: u32,
    ) -> Result<Self, RenderError> {
        let attempts = crate::backend::window_attempts(choice);
        let (mut renderer, fell_back) =
            crate::backend::first_that_comes_up(&attempts, async |backends, last| {
                let instance = Self::create_instance_on(backends);
                if !last {
                    // A software adapter is worth less than the next backend's hardware.
                    crate::backend::request_hardware_adapter(&instance, None).await?;
                }
                Self::offscreen(&instance, None, width, height).await
            })
            .await?;
        renderer.assets.backend_outcome = crate::backend::BackendOutcome {
            chosen: Some(choice),
            from_environment: std::env::var_os("WGPU_BACKEND").is_some(),
            active: renderer.assets.adapter.get_info().backend,
            fell_back,
        };
        Ok(renderer)
    }

    /// How this renderer came to be on its backend: what was asked for, and what did not come
    /// up first (Phase 28c).
    pub fn backend_outcome(&self) -> &crate::backend::BackendOutcome {
        &self.assets.backend_outcome
    }

    /// Creates a renderer that draws into an offscreen texture on an adapter that can also
    /// present to `surface`. The caller owns the surface and can draw its own UI into it with
    /// [`Renderer::device`], showing the scene via [`Renderer::target_view`] (the editor
    /// does this).
    pub async fn offscreen(
        instance: &wgpu::Instance,
        compatible_surface: Option<&wgpu::Surface<'_>>,
        width: u32,
        height: u32,
    ) -> Result<Self, RenderError> {
        let adapter = request_adapter(instance, compatible_surface).await?;
        let (device, queue) = request_device(&adapter).await?;
        let health = crate::device_health::DeviceHealth::watch(&device);
        let (width, height) = (width.max(1), height.max(1));
        let (texture, view) = create_offscreen_target(&device, width, height);
        Ok(Self::build(
            adapter,
            device,
            queue,
            health,
            Target::Offscreen { texture, view },
            OFFSCREEN_FORMAT,
            width,
            height,
        ))
    }

    /// Another offscreen renderer on this renderer's GPU device and queue, so its target can
    /// be shown beside this one's (the editor's client viewports). It has resources of its
    /// own: meshes, textures and pipelines are made for it separately.
    pub fn offscreen_sharing(&self, width: u32, height: u32) -> Self {
        let (width, height) = (width.max(1), height.max(1));
        let (texture, view) = create_offscreen_target(&self.assets.device, width, height);
        Self::build(
            self.assets.adapter.clone(),
            self.assets.device.clone(),
            self.assets.queue.clone(),
            std::sync::Arc::clone(&self.assets.health),
            Target::Offscreen { texture, view },
            OFFSCREEN_FORMAT,
            width,
            height,
        )
    }

    /// Creates a renderer that presents as a window does, but into offscreen images it keeps
    /// ([`Renderer::take_presented_images`]): for tests and tools that need to see what a
    /// window would show, frame generation included. Every frame acquires a texture of its own
    /// and presenting it reads it back, so it is slow; the images are sRGB RGBA8, like an
    /// offscreen renderer's.
    pub async fn recording(
        instance: &wgpu::Instance,
        width: u32,
        height: u32,
    ) -> Result<Self, RenderError> {
        let adapter = request_adapter(instance, None).await?;
        let (device, queue) = request_device(&adapter).await?;
        let health = crate::device_health::DeviceHealth::watch(&device);
        let (width, height) = (width.max(1), height.max(1));
        Ok(Self::build(
            adapter,
            device,
            queue,
            health,
            Target::Recording {
                width,
                height,
                images: Vec::new(),
            },
            OFFSCREEN_FORMAT,
            width,
            height,
        ))
    }

    /// A wgpu instance configured from the environment (`WGPU_BACKEND` and friends).
    ///
    /// Where DLSS was asked for ([`crate::allow_dlss`] or `ACKEE_DLSS=on`) and can run through
    /// Vulkan -- an NVIDIA GPU picked on Vulkan, the `ackee_ngx` shim beside the executable --
    /// the instance carries the Vulkan extensions NGX needs, which can only be enabled here.
    /// Everywhere else it is the plain instance, created exactly as without DLSS.
    ///
    /// D3D12 is given DXC by path and the Agility SDK where one is beside the executable
    /// ([`crate::backend`], Phase 28b), rather than wgpu's default compiler, which quietly
    /// takes FXC.
    pub fn create_instance() -> wgpu::Instance {
        crate::dlss_device::create_instance(crate::backend::instance_descriptor)
    }

    /// [`Renderer::create_instance`] on `backends` alone, whatever `WGPU_BACKEND` says; the
    /// other options still come from the environment. For tools and tests that want a backend
    /// without changing the process's environment.
    pub fn create_instance_on(backends: wgpu::Backends) -> wgpu::Instance {
        crate::dlss_device::create_instance(move || {
            let mut descriptor = wgpu::InstanceDescriptor {
                backends,
                ..wgpu::InstanceDescriptor::new_without_display_handle_from_env()
            };
            crate::backend::equip_d3d12(&mut descriptor);
            descriptor
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn build(
        adapter: wgpu::Adapter,
        device: wgpu::Device,
        queue: wgpu::Queue,
        health: std::sync::Arc<crate::device_health::DeviceHealth>,
        target: Target,
        color_format: wgpu::TextureFormat,
        width: u32,
        height: u32,
    ) -> Self {
        // How long the renderer takes to build, most of which is its pipelines (Phase 33b).
        let started = std::time::Instant::now();
        let adapter_info = adapter.get_info();
        let adapter_backend = adapter_info.backend;
        let mut caps = RenderCaps::detect(&adapter);
        // The adapter says what it could do; the device says what was asked for. A renderer
        // sharing another's device (the editor's client viewports) inherits that answer.
        let device_features = device.features();
        caps.ray_query &= device_features.contains(RenderCaps::RAY_QUERY_FEATURES);
        caps.bindless_materials &= device_features.contains(RenderCaps::BINDLESS_FEATURES);
        caps.mesh_shaders &= device_features.contains(RenderCaps::MESH_SHADER_FEATURES);
        // The cull's eight storage buffers are a *limit*, not a feature, which is why this one
        // is easy to miss: every other axis here narrows to a feature the device was given.
        caps.gpu_driven &= RenderCaps::gpu_driven_limits(&device.limits());
        caps.mesh_shaders &= caps.gpu_driven;
        // DLSS as the adapter allows it, narrowed to what the device was created with: the
        // questions `detect` asked of the adapter, then, on Vulkan, whether the instance and
        // device carry NGX's extensions (`dlss_device`).
        let why_no_dlss = RenderCaps::why_no_dlss(&adapter, &device, caps.tier);
        caps.dlss &= why_no_dlss.is_none();
        // Ray Reconstruction on top of DLSS and ray queries as the device has them; the shim
        // is only asked where DLSS already runs.
        let why_no_ray_reconstruction = RenderCaps::why_no_ray_reconstruction(&adapter, &caps);
        caps.ray_reconstruction = why_no_ray_reconstruction.is_none();
        // RTX Mega Geometry where the device was made with the cluster extension (only ever
        // where it was asked for) and the ray scene and virtual geometry are both there: its
        // pool is made now, before the shaders, which are built for it or not.
        let cluster_rays = (caps.ray_query
            && caps.bindless_materials
            && caps.gpu_driven
            && crate::mega_geometry::enabled(&device).clusters)
            .then(|| crate::mega_geometry::ClusterRays::new(&device))
            .and_then(|made| {
                made.map_err(|error| {
                    tracing::warn!(%error, "RTX Mega Geometry is off; virtual models trace their proxies");
                })
                .ok()
            });
        caps.mega_geometry = cluster_rays.is_some();
        // Opacity micromaps where they were asked for and the device builds them (Phase 28h):
        // the builder is made now and handed to the ray scene below.
        let mut why_no_opacity_micromaps = RenderCaps::why_no_opacity_micromaps(&device, &caps);
        let micromaps = match why_no_opacity_micromaps {
            None => crate::opacity_micromap::Micromaps::new(&device)
                .inspect_err(|error| why_no_opacity_micromaps = Some(error.clone()))
                .ok(),
            Some(_) => None,
        };
        caps.opacity_micromaps = micromaps.is_some();
        if let Some(reason) = why_no_opacity_micromaps
            .as_deref()
            .filter(|_| crate::opacity_micromap::asked_for() && caps.ray_query)
        {
            tracing::info!(%reason, "masked meshes trace without opacity micromaps");
        }
        // The hardware's own tiers, asked once of the device underneath (Phase 28d);
        // descriptive only.
        caps.native = crate::native_caps::query(&adapter, &device);
        // What a crash report says about the GPU (Phase 29).
        ackee_report::set_gpu(ackee_report::GpuInfo {
            adapter: adapter_info.name.clone(),
            backend: format!("{:?}", adapter_info.backend),
            device_type: format!("{:?}", adapter_info.device_type),
            driver: adapter_info.driver.clone(),
            driver_info: adapter_info.driver_info.clone(),
            tier: caps.tier.name().to_owned(),
        });
        let info = RendererInfo {
            adapter_name: adapter_info.name,
            backend: format!("{:?}", adapter_info.backend),
            device_type: format!("{:?}", adapter_info.device_type),
            tier: caps.tier,
            ray_query: caps.ray_query,
            dlss: caps.dlss,
        };
        tracing::info!(
            adapter = %info.adapter_name,
            backend = %info.backend,
            tier = caps.tier.name(),
            ray_query = caps.ray_query,
            dlss = caps.dlss,
            native = %caps.native.summary(adapter_info.backend),
            "renderer initialized"
        );
        // Like ray tracing, DLSS says why it is off on a Full-tier device that asked for it: the
        // answer is usually a file next to the binary, or a vendor. Not asking is the default
        // and says nothing.
        if let Some(reason) =
            why_no_dlss.filter(|_| caps.tier == Tier::Full && crate::dlss_device::dlss_asked_for())
        {
            tracing::info!(
                reason,
                "DLSS is off; asking for it draws with the portable FSR"
            );
        } else if let Some(reason) = why_no_ray_reconstruction.filter(|_| caps.dlss) {
            tracing::info!(
                reason,
                "DLSS Ray Reconstruction is off; traced reflections keep the engine's denoiser"
            );
        }
        // Say why, on a Full-tier card that ought to trace. A missing DXC looks exactly like a
        // backend that cannot do it at all, and the difference is a file next to the binary.
        if let Some(reason) =
            RenderCaps::why_no_ray_query(&adapter).filter(|_| caps.tier == Tier::Full)
        {
            tracing::info!(
                reason,
                "ray tracing is off; reflections take the screen-space path"
            );
        }
        // On D3D12 mesh shaders hang on the same compiler, and say so too (Phase 28b).
        crate::backend::report(adapter_info.backend);
        if let Some(reason) = RenderCaps::why_no_mesh_shaders(&adapter)
            .filter(|_| caps.gpu_driven && adapter_info.backend == wgpu::Backend::Dx12)
        {
            tracing::info!(
                reason,
                "mesh shaders are off; meshlets take the compute cull"
            );
        }
        let shader_sources = ShaderSources::Builtin;
        let shaders =
            BuiltShaders::build(&shader_sources, &caps).expect("the built-in shaders preprocess");

        let uniform_entry = |binding, visibility, dynamic| wgpu::BindGroupLayoutEntry {
            binding,
            visibility,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: dynamic,
                min_binding_size: None,
            },
            count: None,
        };
        let frame_layout_full = (caps.tier == Tier::Full)
            .then(|| frame_layout(&device, true, caps.ray_query, caps.mesh_shaders));
        let frame_layout_downlevel = frame_layout(&device, false, false, false);
        let frame_layout = frame_layout_full
            .as_ref()
            .unwrap_or(&frame_layout_downlevel);
        let parameters = crate::parameters::MaterialParameterTable::new(&device);
        let material_surface_maps = caps.tier == Tier::Full;
        // Texture streaming's feedback buffer is one more storage buffer in the fragment stage
        // of every material pass, which the visibility resolve has eight of already: only where
        // the device binds more than eight (every Full desktop GPU).
        let texture_feedback = material_surface_maps
            && device.limits().max_storage_buffers_per_shader_stage
                > RenderCaps::FULL_STORAGE_BUFFERS;
        let material_entries = material_layout_entries(material_surface_maps, texture_feedback);
        let material_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ackee material layout"),
            entries: &material_entries,
        });
        // Texture streaming's feedback words (Phase 28i), which every material of the layout
        // that has binding 13 binds, whether or not anything ever streams.
        let feedback_ring = texture_feedback.then(|| {
            crate::texture_feedback::FeedbackRing::new(
                &device,
                crate::texture_streaming::MAX_STREAMED_TEXTURES,
            )
        });
        // What a mesh shader reads is visible to that stage as well, where the adapter has
        // one: the GPU-driven path emits its vertices there rather than in a vertex shader,
        // and reads the same objects, the same shadow view and the same frame. The chunked
        // object layout is the Downlevel tier's, where mesh shaders never are.
        let mesh_stage = if caps.mesh_shaders {
            wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::MESH
        } else {
            wgpu::ShaderStages::VERTEX
        };
        let object_chunk_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("ackee object chunk layout"),
                entries: &[uniform_entry(0, wgpu::ShaderStages::VERTEX, true)],
            });
        let object_storage_layout = caps.storage_buffers.then(|| {
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("ackee object storage layout"),
                entries: &[wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: mesh_stage,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                }],
            })
        });
        let object_layout = match (&object_storage_layout, caps.tier) {
            (Some(storage), Tier::Full) => storage,
            _ => &object_chunk_layout,
        };

        let shadow_settings = crate::shadows::ShadowSettings::default();
        let shadow_maps = ShadowMaps::new(&device, caps.tier == Tier::Full, &shadow_settings);
        let shadow_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("ackee shadow sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            compare: Some(wgpu::CompareFunction::LessEqual),
            ..Default::default()
        });
        let shadow_light_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("ackee shadow light layout"),
                entries: &[uniform_entry(0, mesh_stage, true)],
            });
        let shadow_view_stride =
            (size_of::<ShadowViewUniform>() as u64).div_ceil(u64::from(
                device.limits().min_uniform_buffer_offset_alignment,
            )) * u64::from(device.limits().min_uniform_buffer_offset_alignment);
        let shadow_light_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ackee shadow views"),
            size: MAX_SHADOW_VIEWS as u64 * shadow_view_stride,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let shadow_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ackee shadow view bind group"),
            layout: &shadow_light_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: &shadow_light_buffer,
                    offset: 0,
                    size: wgpu::BufferSize::new(size_of::<ShadowViewUniform>() as u64),
                }),
            }],
        });
        let local_shadow_matrices = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ackee spot and point shadow matrices"),
            size: (crate::shadows::FULL_LOCAL_SHADOWS * LOCAL_SHADOW_LAYERS_PER_LIGHT * 64) as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let skin_layout = create_skin_layout(&device, caps.tier == Tier::Full);
        let morph_layouts = create_morph_layouts(&device, caps.tier == Tier::Full);
        let morph_pairs = crate::morphs::MorphPairBuffer::new(&device);
        let previous_morph_pairs = crate::morphs::MorphPairBuffer::new(&device);
        let pipeline_cache =
            crate::pipeline_cache::PipelineCacheFile::open(&device, &adapter.get_info());
        let cache = pipeline_cache.as_ref().map(|file| &file.cache);
        let camera_effects = crate::camera_effects::CameraEffectsGpu::new(
            &device,
            &shaders.camera_effects,
            caps.tier == Tier::Full,
            !caps.float_render_targets,
            cache,
        );
        let subsurface = crate::subsurface::SubsurfaceGpu::new(&device, &shaders.subsurface, cache);
        let upscale = crate::upscaling::UpscaleGpu::new(&device, &shaders.upscale_inputs, cache);
        let photometric_profiles = PhotometricAtlas::new(&device, &queue);
        let (decals, decal_images) = (caps.tier == Tier::Full)
            .then(|| crate::decals::DecalGpu::new(&device, &queue))
            .unzip();
        // Before the sky, which samples it: the background is where a shaft of light shows.
        let fog = (caps.tier == Tier::Full)
            .then(|| crate::fog::FogGpu::new(&device, frame_layout, &shaders.fog, cache));
        let empty_fog = crate::environment::empty_3d_texture(&device, &queue);
        let fog_view = match fog.as_ref() {
            Some(fog) => fog.view(),
            None => &empty_fog,
        };
        // Before the sky, which composites it: the noise volumes are generated here, once, and
        // waited for -- eight megabytes of Perlin-Worley on the GPU at startup rather than a
        // cooked file on disk.
        let clouds = crate::clouds::Clouds::new(&device, &queue, &caps, &shaders.clouds(), cache);
        let atmosphere = crate::atmosphere::AtmosphereGpu::new(
            &device,
            &queue,
            fog_view,
            clouds.targets(),
            &shaders.atmosphere(),
            cache,
        );
        // Before the pipelines: the meshlet draws bind its tables as group 3, so their layout
        // has to exist before a pipeline layout can name it.
        let meshlet_modules = |device: &wgpu::Device| {
            let module = |label, source: &Option<String>| {
                source.as_ref().map(|source| {
                    device.create_shader_module(wgpu::ShaderModuleDescriptor {
                        label: Some(label),
                        source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(source)),
                    })
                })
            };
            let cull = module("ackee meshlet cull shader", &shaders.meshlet_cull);
            let hzb = module("ackee depth pyramid shader", &shaders.meshlet_hzb);
            cull.zip(hzb)
        };
        // The rasterizer's pipelines want the frame, material and object layouts, which is why
        // it is built here rather than beside the traversal: the Full tier's layouts have just
        // been made and nothing has bound them yet.
        let build_rasterer = || match (shaders.virtual_raster.as_ref(), frame_layout_full.as_ref())
        {
            (Some(source), Some(frame_layout)) => {
                let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                    label: Some("ackee virtual raster shader"),
                    source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(source)),
                });
                let mesh_module = shaders.virtual_mesh.as_ref().map(|source| {
                    device.create_shader_module(wgpu::ShaderModuleDescriptor {
                        label: Some("ackee virtual mesh shader"),
                        source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(source)),
                    })
                });
                let (motion_formats, motion_depth_format) =
                    crate::screen_space::motion_formats(shaders.packed_depth);
                Some(VirtualRasterer::new(
                    &device,
                    &RasterShaders {
                        module: &module,
                        frame_layout,
                        material_layout: &material_layout,
                        hdr_format: crate::post::HDR_FORMAT,
                        depth_format: DEPTH_FORMAT,
                        shadow_format: DEPTH_FORMAT,
                        motion_formats,
                        motion_depth_format,
                        mesh_module: mesh_module.as_ref(),
                    },
                    cache,
                ))
            }
            _ => None,
        };
        // The compute rasterizer wants no scene layouts at all — it reads the pages and writes
        // a buffer — so it only needs the two formats its merge pass has to match.
        let build_software = || {
            shaders.virtual_software.as_ref().map(|source| {
                let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                    label: Some("ackee virtual software shader"),
                    source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(source)),
                });
                VirtualSoftware::new(
                    &device,
                    &SoftwareShaders {
                        module: &module,
                        visibility_format: crate::virtual_raster::VISIBILITY_FORMAT,
                        depth_format: DEPTH_FORMAT,
                    },
                    cache,
                )
            })
        };
        // Built side by side, as the scene's pipelines and the groups below are (Phase 33b).
        let (virtual_rasterer, virtual_software) = build_both(build_rasterer, build_software);
        let meshlet_shaders = meshlet_modules(&device);
        // Virtual geometry needs compute, storage buffers and indirect draws, which is what
        // `gpu_driven` is. Built up front and left empty: a scene without a virtual model
        // pays a few kilobytes of descriptors and nothing else.
        let mut virtual_geometry = caps
            .gpu_driven
            .then(|| VirtualGeometryRenderer::new(&device, StreamingSettings::default()));
        // RTX Mega Geometry: the page buffer made an acceleration-structure input, so the CLAS
        // read pages where they lie. Only where the device was made with the extension; every
        // other renderer's page buffer is as it was.
        if let (Some(_), Some(virtual_geometry)) =
            (cluster_rays.as_ref(), virtual_geometry.as_mut())
        {
            virtual_geometry.enable_cluster_input(&device, &queue);
            tracing::info!("RTX Mega Geometry: virtual models trace their full-detail clusters");
        }
        let virtual_culler = shaders.virtual_cull.as_ref().map(|source| {
            let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("ackee virtual cull shader"),
                source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(source)),
            });
            VirtualCuller::new(&device, &module, cache)
        });
        let meshlets = meshlet_shaders.as_ref().map(|(cull, hzb)| {
            MeshletRenderer::new(
                &device,
                &crate::meshlets::MeshletShaders { cull, hzb },
                caps.mesh_shaders,
                cache,
            )
        });
        let build_scene = || {
            create_scene_pipelines(
                &device,
                &SceneLayouts {
                    frame: frame_layout,
                    material: &material_layout,
                    object: object_layout,
                    shadow_light: &shadow_light_layout,
                    skin: &skin_layout,
                    morph: &morph_layouts,
                    meshlet: meshlets.as_ref().map(MeshletRenderer::draw_layout),
                    mesh_shaders: caps.mesh_shaders,
                    coloured_shadows: caps.tier == Tier::Full,
                },
                &shaders,
                cache,
            )
        };
        // The scene's pipelines (themselves built on the worker pool) beside the overlay, the
        // UI, the debug lines and the particles, each of which builds a few of its own.
        let build_overlays = || {
            let overlay = Overlay::new(
                &device,
                crate::post::HDR_FORMAT,
                DEPTH_FORMAT,
                &shaders.overlay,
                &shaders.lit_particles,
                frame_layout,
                cache,
            );
            let ui = crate::ui::UiRenderer::new(&device, color_format, &shaders.ui, cache);
            let debug_lines = crate::debug_lines::DebugLinesGpu::new(
                &device,
                color_format,
                DEPTH_FORMAT,
                &shaders.debug_lines,
                cache,
            );
            let particle_compute = caps
                .compute_shaders
                .then(|| ParticleCompute::new(&device, &shaders.particles, cache));
            let precipitation = crate::precipitation::Precipitation::new(
                &device,
                &caps,
                &crate::precipitation::PrecipitationShaders {
                    simulate: shaders.precipitation_sim.as_deref(),
                    draw: shaders.precipitation.as_deref(),
                    debug: &shaders.precipitation_debug,
                },
                frame_layout,
                cache,
            );
            (overlay, ui, debug_lines, particle_compute, precipitation)
        };
        let (scene, (overlay, ui, debug_lines, particle_compute, precipitation)) =
            build_both(build_scene, build_overlays);
        // The clipmap follows the adapter, not the tier, so that forcing the Downlevel tier
        // and back doesn't have to rebuild it (or the mesh buffers it reads).
        let mesh_storage = caps.compute_shaders && caps.storage_buffers;
        let gpu_timer = crate::gpu_timing::GpuTimer::new(&device, &queue);

        let frame_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ackee frame uniforms"),
            size: size_of::<FrameUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let clusters =
            ClusterData::new(&device, caps.tier == Tier::Full, &shaders.clusters(), cache);
        let environment =
            crate::environment::EnvironmentGpu::new(&device, &queue, fog_view, &shaders.sky, cache);
        let light_probes = crate::probes::LightProbesGpu::new(&device, &queue);
        let screen_space = ScreenSpace::new(
            &device,
            &queue,
            crate::screen_space::ScreenCaps {
                full: caps.tier == Tier::Full,
                mesh_shaders: caps.mesh_shaders,
            },
            &shaders.screen(),
            &material_layout,
            &motion_vertex_layouts(),
            cache,
        );
        let meshlet_views = create_meshlet_view_pipelines(
            &device,
            &shaders,
            &MeshletViewLayouts {
                material: &material_layout,
                shadow_light: &shadow_light_layout,
                object: object_layout,
                meshlet: meshlets.as_ref().map(MeshletRenderer::draw_layout),
            },
            &screen_space,
            caps.mesh_shaders,
            cache,
        );
        let surface_state = crate::surface_state::SurfaceStateGpu::new(&device, &queue);
        let mut terrain = crate::terrain::TerrainGpu::new(
            &device,
            mesh_storage,
            parameters.buffer(),
            surface_state.view(),
        );
        // The ray scene follows the device, not the tier, like the clipmap below it: forcing
        // the Downlevel tier and back must not have to refill the arena. It is built before the
        // probes, which trace it wherever they can.
        // The arena serves both the ray scene and the meshlet culling, so it exists for
        // either. A device with neither keeps its meshes in their own buffers and nothing else.
        let traces = caps.ray_query && caps.bindless_materials;
        let geometry = (traces || caps.gpu_driven).then(|| GeometryArena::new(&device, traces));
        // The skinning pass poses into the arena, so it exists wherever the arena does. It
        // follows the device rather than the tier for the same reason the arena does: forcing
        // the Downlevel tier and back must not have to rebuild it.
        let skinning = geometry
            .is_some()
            .then(|| crate::skinning::SkinningPass::new(&device, &shaders.skin, cache));
        let hair = crate::hair_pass::HairGpu::new(
            &device,
            &queue,
            &caps,
            &shaders.hair(),
            cache,
            !caps.float_render_targets,
        );
        // Cloth solves into the arena's posed copies, so like the skinning pass it exists
        // wherever the arena does and follows the device rather than the tier.
        let cloth = crate::cloth_pass::ClothGpu::new(
            &device,
            shaders.cloth.as_deref().unwrap_or(""),
            geometry.is_some() && shaders.cloth.is_some(),
            cache,
        );
        let morph_weights = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ackee morph weights"),
            size: (crate::skinning::MORPH_WEIGHT_SLOTS * 4) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let ray_scene = traces.then(|| {
            let mut scene = RayScene::new(
                &device,
                &shaders.ray_scene(),
                &terrain.factory.layout,
                cache,
                caps.mega_geometry,
            );
            scene.set_micromap_builder(micromaps);
            scene
        });
        // After the terrain renderer: the clipmap's ground pass reads height samples through
        // a terrain's own bind group.
        let voxels = mesh_storage.then(|| {
            VoxelClipmap::new(
                &device,
                &shaders.voxels(),
                VoxelPipelineLayouts {
                    frame: frame_layout_full.as_ref(),
                    terrain: Some(&terrain.factory.layout),
                },
                cache,
            )
        });
        let build_probes = || {
            voxels
                .as_ref()
                .zip(frame_layout_full.as_ref())
                .map(|(clipmap, frame_layout)| {
                    ProbeVolumes::new(
                        &device,
                        &shaders.probes(),
                        frame_layout,
                        ray_scene.as_ref().map(RayScene::layout),
                        clipmap.textures(),
                        clipmap.frame_buffer(),
                        cache,
                    )
                })
        };
        let build_reflections = || {
            ray_scene.as_ref().map(|scene| {
                crate::ray_reflections::RayReflections::new(
                    &device,
                    &queue,
                    &shaders.ray(),
                    frame_layout_full
                        .as_ref()
                        .expect("ray queries need the Full tier"),
                    scene.layout(),
                    shaders.packed_depth,
                    cache,
                )
            })
        };
        // The reflection probes trace the same clipmap, so they follow the same gate.
        let probes_built = voxels.is_some() && frame_layout_full.is_some();
        let build_reflection_probes = || {
            voxels.as_ref().filter(|_| probes_built).map(|clipmap| {
                ReflectionProbes::new(
                    &device,
                    &shaders.reflection_probes(),
                    clipmap.textures(),
                    clipmap.frame_buffer(),
                    cache,
                )
            })
        };
        let mut foliage = crate::foliage::FoliageGpu::new(&device, foliage_compute(&caps));
        let build_terrain = || {
            terrain.build_pipelines(
                &device,
                &terrain_inputs(
                    &shaders,
                    frame_layout,
                    &shadow_light_layout,
                    &screen_space,
                    cache,
                ),
            )
        };
        let build_foliage = || {
            foliage.build_pipelines(
                &device,
                &foliage_inputs(
                    &shaders,
                    frame_layout,
                    &material_layout,
                    &shadow_light_layout,
                    &screen_space,
                    cache,
                ),
            )
        };
        // Side by side (Phase 33b): none of these reads another.
        let (
            (probes, (ray_reflections, reflection_probes)),
            (terrain_pipelines, foliage_pipelines),
        ) = build_both(
            || {
                build_both(build_probes, || {
                    build_both(build_reflections, build_reflection_probes)
                })
            },
            || build_both(build_terrain, build_foliage),
        );
        terrain.set_pipelines(terrain_pipelines);
        foliage.set_pipelines(foliage_pipelines);
        let frame_textures = FrameTextures::default();
        let frame_bind_group = clusters.frame_bind_group(
            &device,
            frame_layout,
            FrameResources {
                frame: &frame_buffer,
                probes: probes.as_ref().map(ProbeVolumes::frame_resources),
                reflection_probes: reflection_probes
                    .as_ref()
                    .map(ReflectionProbes::frame_resources),
                shadows: &shadow_maps,
                shadow_sampler: &shadow_sampler,
                local_shadow_matrices: &local_shadow_matrices,
                environment: &environment,
                light_probes: &light_probes.view,
                ambient_occlusion: screen_space.ao_view(frame_textures.ambient_occlusion),
                reflections: screen_space.reflection_view(frame_textures.reflections),
                traced_reflections: ray_reflections
                    .as_ref()
                    .map(|traced| traced.resolved_view(frame_textures.traced_reflections)),
                scene_colour: (caps.tier == Tier::Full)
                    .then(|| screen_space.previous_colour_view()),
                photometric_profiles: (caps.tier == Tier::Full)
                    .then_some(&photometric_profiles.view),
                // Nothing has marched yet, and nothing has tinted: white on both counts.
                contact_shadows: (caps.tier == Tier::Full)
                    .then(|| screen_space.contact_view(false)),
                shadow_tint: shadow_maps.tint_array.as_ref(),
                sky_view: atmosphere.sky_view(),
                aerial_perspective: (caps.tier == Tier::Full).then(|| atmosphere.aerial()),
                sky_sampler: atmosphere.sampler(),
                // Nothing has been filled yet, and the Downlevel tier never will be.
                fog: fog.as_ref().map(crate::fog::FogGpu::view),
                decals: decals
                    .as_ref()
                    .map(|decals| (decals.albedo(), decals.normal())),
                surface_state: surface_state.view(),
                cloud_shadow: (caps.tier == Tier::Full).then(|| clouds.shadow_map()),
            },
        );

        let objects = ObjectBuffers::new(&device, object_layout, caps.tier == Tier::Full, 64);
        let indirect_capacity = 64;
        let indirect_buffer = create_indirect_buffer(&device, indirect_capacity);
        let skin_alignment = palette_alignment(&device);
        let skin_storage = caps.tier == Tier::Full;
        let skin_window = PaletteLayout::new(skin_storage, skin_alignment, 0, []).window;
        let skin_bytes = 4 * skin_window;
        let (skin_buffer, skin_bind_group) =
            create_skin_buffer(&device, &skin_layout, skin_storage, skin_bytes, skin_window);

        // wgpu lowers the anisotropy to 1 where the GPU doesn't support it.
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("ackee material sampler"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            anisotropy_clamp: 16,
            ..Default::default()
        });

        let post = crate::post::PostProcess::new(
            &device,
            &queue,
            width,
            height,
            crate::post::PostInputs {
                output_format: color_format,
                post: &shaders.post,
                exposure: &shaders.exposure,
                compute: caps.compute_shaders,
                cache,
            },
        );

        tracing::info!(
            ms = format!("{:.1}", started.elapsed().as_secs_f64() * 1e3),
            parallel = parallel_pipelines(),
            threads = ackee_core::tasks::thread_count(),
            "renderer built"
        );
        let dynamic = crate::dynamic_resolution::DynamicResolutionState::default();
        let frame_generation = crate::frame_generation::FrameGeneration::new();
        // The main thread's copy of every setting starts where the frame half does.
        let settings = FrameSettings {
            post: post.settings,
            fog: crate::fog::FogSettings::default(),
            shadows: shadow_settings,
            toon: None,
            outline: None,
            atmosphere: None,
            environment_intensity: environment.intensity,
            wind: WindFrame::default(),
            previous_wind_seconds: 0.0,
            foliage_sway: Default::default(),
            parameters: crate::parameters::UNSET_PARAMETERS,
            precipitation: precipitation.frame(),
            clouds: clouds.frame(),
            grading: Default::default(),
            surface: None,
            material_table_stale: false,
            capture_jitter: None,
            hair: HairSettings::default(),
            virtual_geometry: VirtualSettings::default(),
            debug_lines: Vec::new(),
            hair_step: None,
            cloth_step: None,
            frame_delta: 1.0 / 60.0,
            frame_real_delta: 1.0 / 60.0,
            physical_camera: None,
            profiler_frame: None,
            render_scale: RenderScale {
                scale: 1.0,
                upscale: 1.0,
                upscale_by_name: false,
            },
            dlss: true,
            dlss_model: ackee_upscale::dlss::DlssModel::Auto,
            frame_generation: frame_generation.enabled(),
            vsync: Default::default(),
            dynamic: DynamicRequest {
                enabled: dynamic.enabled,
                settings: dynamic.settings,
                held: dynamic.held,
            },
            debug_view: DebugView::None,
            pupil: None,
            pupil_reset: false,
            voxels: voxels
                .as_ref()
                .map_or_else(VoxelSettings::default, VoxelClipmap::settings),
            probes: probes
                .as_ref()
                .map_or_else(ProbeSettings::default, ProbeVolumes::settings),
            gpu_driven: caps.gpu_driven,
            ray_tracing: caps.ray_query,
            deterministic_streaming: false,
            display_brightness: post.brightness,
            scene_lists_clustered: true,
            mega_geometry: true,
            opacity_micromaps: true,
            depth_reuse: false,
            scalability: Default::default(),
            texture_feedback: None,
        };
        let photometric_view = photometric_profiles.view.clone();
        let mut renderer = Self {
            assets: RenderAssets {
                frame_rate_limit: 0.0,
                display_refresh_rate: 0.0,
                caps,
                detected_caps: caps,
                backend_outcome: crate::backend::BackendOutcome::told(adapter_backend),
                why_no_opacity_micromaps,
                environment_present: false,
                light_probes_present: false,
                diffusion_profiles: Default::default(),
                adapter: adapter.clone(),
                device: device.clone(),
                health,
                queue: queue.clone(),
                material_layout: material_layout.clone(),
                material_surface_maps,
                parameter_slots: Default::default(),
                settings,
                photometric_profiles,
                sampler,
                meshes: SharedPool::new(),
                virtual_meshes: SharedPool::new(),
                textures: SharedPool::new(),
                materials: SharedPool::new(),
                white_texture: Handle::from_raw_parts(u32::MAX, 0),
                flat_normal_texture: Handle::from_raw_parts(u32::MAX, 0),
                hidden: std::collections::HashSet::new(),
                editor_hidden: std::collections::HashSet::new(),
                hidden_switched: false,
                hidden_tick: None,
                appearances: std::sync::Arc::default(),
                appearance_tick: None,
                scene_shadows: shadow_settings,
                room_culling: true,
                room_report: std::sync::Mutex::default(),
                room_graph: std::sync::Mutex::default(),
                room_members: std::sync::Mutex::default(),
                orthographic: None,
                soft_dot: Handle::from_raw_parts(u32::MAX, 0),
                terrains: SharedPool::new(),
                foliage_sets: SharedPool::new(),
                mesh_storage,
                pending: Default::default(),
                grooms: SharedPool::new(),
                arena: geometry.is_some(),
                skinning_pass: skinning.is_some(),
                cloth_simulates: cloth.simulates() && geometry.is_some(),
                parameter_buffer: parameters.buffer().clone(),
                terrain_factory: terrain.factory.clone(),
                decal_images,
                output_size: (width, height),
                virtual_streamer: virtual_geometry.is_some(),
                virtual_placer: Default::default(),
                shader_sources: ShaderSources::Builtin,
                shader_stamp: None,
                streaming: texture_residency::TextureStreaming::new(feedback_ring.clone()),
            },
            frame: FrameHalf::new(RenderFrame {
                post,
                upscale,
                upscaler: std::sync::Mutex::new(None),
                ray_reconstruction: std::sync::Mutex::new(None),
                ray_reconstruction_failed: std::sync::atomic::AtomicBool::new(false),
                ray_reconstruction_guides: None,
                ray_reconstructed: false,
                submitted_early: false,
                upscale_key: None,
                upscale_fallbacks_logged: [false; 2],
                frame_generation,
                real_presenter: None,
                real_pacer: crate::presentation::RealFramePacer::default(),
                ready_clock: None,
                ready_pacer: Default::default(),
                copy_schedule: CopySchedule::default(),
                observed_key: None,
                pipelined: false,
                dynamic,
                vsync_mode: Default::default(),
                present_modes: Vec::new(),
                upscaler_resets: 0,
                caps,
                detected_caps: caps,
                graph_pool: TexturePool::new(),
                shader_sources,
                frame_delta: 1.0 / 60.0,
                frame_real_delta: 1.0 / 60.0,
                pupil: Default::default(),
                pupil_override: None,
                pupil_radius: 1.0,
                character_uniforms: CharacterUniforms::default(),
                frame_camera_physical: None,
                profiler_frame: None,
                frame_layout_full,
                frame_layout_downlevel,
                shadow_sampler,
                clusters,
                last_cluster_inputs: None,
                scene_lists_clustered: true,
                cluster_rays,
                mega_geometry_on: true,
                opacity_micromaps_on: true,
                depth_reuse_on: false,
                scalability: Default::default(),
                shadow_light_layout,
                shadow_maps,
                shadow_settings,
                capture_jitter: None,
                shadow_bind_group,
                shadow_light_buffer,
                shadow_view_stride,
                wind: WindFrame::default(),
                previous_wind_seconds: 0.0,
                local_shadow_matrices,
                environment,
                light_probes,
                screen_space,
                frame_textures,
                adapter,
                device,
                queue,
                info,
                target,
                target_generation: 0,
                color_format,
                width,
                height,
                output_width: width,
                output_height: height,
                render_scale: 1.0,
                upscale_scale: 1.0,
                upscale_scale_by_name: false,
                dlss_sized: false,
                dlss_recommended: None,
                dlss_enabled: true,
                dlss_model: ackee_upscale::dlss::DlssModel::Auto,
                upscaler_fresh: false,
                scene,
                material_layout,
                parameters,
                camera_effects,
                subsurface,
                decals,
                fog,
                fog_settings: crate::fog::FogSettings::default(),
                toon: None,
                outline: None,
                outline_gpu: None,
                atmosphere,
                atmosphere_settings: None,
                objects,
                object_chunk_layout,
                object_storage_layout,
                indirect_buffer,
                indirect_capacity,
                stats: RenderStats::default(),
                frame_buffer,
                frame_bind_group,
                white_texture: Handle::from_raw_parts(u32::MAX, 0),
                skin_layout,
                skin_buffer,
                skin_bind_group,
                skin_bytes,
                skin_window,
                skin_alignment,
                skin_generation: 0,
                skin_storage,
                morph_layouts,
                morph_pairs,
                previous_morph_pairs,
                morph_groups: std::collections::HashMap::new(),
                overlay,
                particle_compute,
                precipitation,
                clouds,
                gpu_timer,
                pipeline_cache,
                gpu_driven: caps.gpu_driven,
                debug_view: DebugView::None,
                ui,
                debug_lines,
                queued_debug_lines: Vec::new(),
                soft_dot: Handle::from_raw_parts(u32::MAX, 0),
                terrain,
                surface_state,
                drawn_grading: Default::default(),
                foliage,
                foliage_layers: Default::default(),
                foliage_sway: Default::default(),
                voxels,
                mesh_storage,
                probes,
                reflection_probes,
                geometry,
                skinning,
                morph_weights,
                morph_weight_capacity: 1,
                // Off draws every skinned mesh through the vertex shader, which is what the
                // Downlevel tier does and what the two paths are compared against.
                gpu_skinning: !matches!(
                    std::env::var("ACKEE_GPU_SKINNING").as_deref(),
                    Ok("off" | "0")
                ),
                ray_scene,
                meshlets,
                virtual_geometry,
                virtual_culler,
                virtual_rasterer,
                virtual_software,
                virtual_raster_frame: RasterFrame::default(),
                virtual_software_frame: SoftwareFrame::default(),
                virtual_buckets: Vec::new(),
                virtual_frame: VirtualFrame::default(),
                virtual_settings: VirtualSettings::default(),
                meshlet_frame: MeshletFrame::default(),
                meshlet_buckets: Vec::new(),
                meshlet_views,
                ray_reflections,
                ray_tracing: caps.ray_query,
                frame_number: 0,
                material_table_dirty: true,
                hair,
                hair_settings: HairSettings::default(),
                hair_step: None,
                cloth,
                cloth_cpu: Default::default(),
                cloth_scratch: Default::default(),
                cloth_meshes: Default::default(),
                drawn: FramePools::default(),
                cloth_step: None,
                photometric_view,
                texture_feedback: feedback_ring,
                texture_feedback_frame: None,
            }),
        };
        renderer.assets.white_texture = renderer.upload_texture(&ImageData {
            width: 1,
            height: 1,
            rgba8: vec![255, 255, 255, 255],
        });
        renderer.assets.flat_normal_texture = renderer.upload_texture_with(
            &ImageData {
                width: 1,
                height: 1,
                rgba8: vec![128, 128, 255, 255],
            },
            TextureOptions::DATA,
        );
        renderer.assets.soft_dot = renderer.upload_texture(&crate::overlay::soft_dot_image());
        // The frame draws with the built-in textures too, and they never change.
        renderer.frame.sync_mut().white_texture = renderer.assets.white_texture;
        renderer.frame.sync_mut().soft_dot = renderer.assets.soft_dot;
        renderer
    }

    pub fn info(&self) -> &RendererInfo {
        &self.frame.published().info
    }

    /// What the GPU can do, as the tier features render for.
    pub fn caps(&self) -> &RenderCaps {
        &self.frame.published().caps
    }

    /// The GPU features this renderer draws without, each with why (Phase 28k): what the
    /// editor's Problems panel lists, so a card that looks as if it should trace or draw with
    /// mesh shaders says what stopped it -- most often a missing DXC on D3D12. Asks the device
    /// and, where DLSS was asked for, the NGX shim, so it is for a panel to ask once, not a
    /// frame to ask every time. Empty on the Downlevel tier, whose limits are the tier's.
    pub fn features_off(&self) -> Vec<(&'static str, String)> {
        let caps = *self.caps();
        if caps.tier != Tier::Full {
            return Vec::new();
        }
        let adapter = self.adapter();
        let mut off = Vec::new();
        if adapter.get_info().backend == wgpu::Backend::Dx12 {
            let equipment = crate::backend::d3d12_equipment();
            if let Some(why) = equipment.why_no_dxc() {
                off.push(("Shader Model 6.5 on D3D12", why.to_owned()));
            }
            if let Some(why) = &equipment.agility_problem {
                off.push(("The Agility SDK", why.clone()));
            }
        }
        if !caps.ray_query
            && let Some(why) = RenderCaps::why_no_ray_query(adapter)
        {
            off.push(("Ray tracing", why.to_owned()));
        }
        if !caps.mesh_shaders
            && let Some(why) = RenderCaps::why_no_mesh_shaders(adapter)
        {
            off.push(("Mesh shaders", why.to_owned()));
        }
        if caps.ray_query
            && !caps.opacity_micromaps
            && crate::opacity_micromap::asked_for()
            && let Some(why) = RenderCaps::why_no_opacity_micromaps(self.device(), &caps)
        {
            off.push(("Opacity micromaps", why));
        }
        if crate::dlss_device::dlss_asked_for() {
            if !caps.dlss {
                if let Some(why) = RenderCaps::why_no_dlss(adapter, self.device(), caps.tier) {
                    off.push(("DLSS", why));
                }
            } else if !caps.ray_reconstruction
                && let Some(why) = RenderCaps::why_no_ray_reconstruction(adapter, &caps)
            {
                off.push(("DLSS Ray Reconstruction", why));
            }
        }
        off
    }

    /// Transient textures the frame graph holds (for tests and profiling).
    pub fn pooled_textures(&self) -> usize {
        self.frame.sync().graph_pool.len()
    }

    /// Renders for another tier: Downlevel on any GPU (to test what WebGL2-class devices
    /// see), Full only where the adapter supports it. Rebuilds the shaders.
    pub fn set_tier(&mut self, tier: Tier) -> Result<(), String> {
        // What an upload makes follows the tier, so the main thread works the caps out as the
        // frame half does rather than wait to read them back.
        let mut caps = tier_caps(self.assets.detected_caps, tier)?;
        caps.texture_feedback = self.assets.caps.texture_feedback;
        self.frame.command(FrameCommand::SetTier(tier))?;
        // A frame half that is here has switched, and its caps are what it found it can do.
        let caps = match self.frame.is_here() {
            true => self.frame.published().caps,
            false => caps,
        };
        self.assets.settings.gpu_driven = caps.gpu_driven;
        self.assets.caps = caps;
        Ok(())
    }
}

impl RenderFrame {
    /// See [`Renderer::set_tier`].
    fn set_tier(&mut self, tier: Tier) -> Result<(), String> {
        let previous = self.caps;
        self.caps = tier_caps(self.detected_caps, tier)?;
        // Not a capability: whether something streams, which a tier does not change.
        self.caps.texture_feedback = previous.texture_feedback;
        if let Err(error) = self.reload_shaders() {
            self.caps = previous;
            return Err(error);
        }
        self.info.tier = tier;
        // The switch against the caps from before the switch, which is what
        // `Renderer::ray_tracing` read here when this was the renderer's own method.
        self.info.ray_query = self.ray_tracing && previous.ray_query;
        self.info.dlss = self.dlss();
        self.gpu_driven = self.caps.gpu_driven;
        // An upscaler draws on one tier and not the other, and the scale it draws at goes
        // with it.
        if self.post.settings.anti_aliasing.upscales() {
            self.log_upscale_fallback(self.post.settings.anti_aliasing);
            self.apply_render_size();
        }
        Ok(())
    }
}

/// The caps a tier switch leaves: the device's own on the Full tier, and what the Downlevel
/// tier does without on the Downlevel one. Worked out on both threads
/// ([`Renderer::set_tier`]).
fn tier_caps(detected: RenderCaps, tier: Tier) -> Result<RenderCaps, String> {
    if tier == Tier::Full && detected.tier != Tier::Full {
        return Err("this GPU only supports the downlevel tier".into());
    }
    Ok(match tier {
        Tier::Full => detected,
        Tier::Downlevel => RenderCaps {
            tier,
            compute_shaders: false,
            storage_buffers: false,
            indirect_draws: false,
            // Ray queries and the GPU-driven path sit on top of Full, so the Downlevel
            // tier never has them.
            ray_query: false,
            bindless_materials: false,
            gpu_driven: false,
            mesh_shaders: false,
            dlss: false,
            ray_reconstruction: false,
            mega_geometry: false,
            ..detected
        },
    })
}

impl Renderer {
    /// Culls and draws static meshes per meshlet on the GPU (`true`), or draws them the way a
    /// GPU that cannot does (`false`).
    ///
    /// The two draw the same frame — that is what
    /// `crates/ackee_render/tests/meshlets.rs` checks — so this is how a frame that looks wrong
    /// is narrowed down to which of the two drew it, and how the tests that are about the CPU's
    /// own batching and culling ask for the path that does them. `ACKEE_GPU_DRIVEN=off` starts
    /// a renderer with it off. A device that cannot drive itself refuses to turn it on.
    pub fn set_gpu_driven(&mut self, enabled: bool) -> Result<(), String> {
        if enabled && !self.frame.published().caps.gpu_driven {
            return Err("this GPU cannot drive its own culling".into());
        }
        self.assets.settings.gpu_driven = enabled;
        if let Some(frame) = self.frame.eager() {
            frame.gpu_driven = enabled;
        }
        Ok(())
    }

    /// Whether frames take the GPU-driven meshlet path.
    pub fn gpu_driven(&self) -> bool {
        self.assets.settings.gpu_driven && self.assets.caps.gpu_driven
    }
}

impl RenderFrame {
    /// See [`Renderer::gpu_driven`].
    pub fn gpu_driven(&self) -> bool {
        self.gpu_driven && self.caps.gpu_driven
    }
}

impl Renderer {
    /// Traces reflections and probe rays against the acceleration structures (`true`), or falls
    /// back to the screen-space and voxel paths as a GPU without ray queries does (`false`).
    /// `ACKEE_RAY_TRACING=off` starts a renderer with it off, and a device that was created
    /// without the features refuses to turn it on — the features are asked for at device
    /// creation, so this cannot conjure them afterwards.
    pub fn set_ray_tracing(&mut self, enabled: bool) -> Result<(), String> {
        if enabled && !self.frame.published().detected_caps.ray_query {
            return Err("this GPU has no ray queries".into());
        }
        // The capability itself does not move: the bind group layouts and the shaders were
        // built for a device that traces, and go on holding the bindings whether or not a
        // frame uses them. What moves is whether frames trace.
        self.assets.settings.ray_tracing = enabled;
        if let Some(frame) = self.frame.eager() {
            frame.ray_tracing = enabled;
            frame.info.ray_query = enabled;
        }
        Ok(())
    }

    /// Whether frames trace the acceleration structures. The device's own capability is
    /// [`RenderCaps::ray_query`]; this is the switch on top of it.
    pub fn ray_tracing(&self) -> bool {
        self.assets.settings.ray_tracing && self.assets.caps.ray_query
    }
}

impl RenderFrame {
    /// See [`Renderer::ray_tracing`].
    pub fn ray_tracing(&self) -> bool {
        self.ray_tracing && self.caps.ray_query
    }
}

impl Renderer {
    /// The most instances a frame's TLAS holds on this device, `None` where it does not trace.
    /// Past it the ones nearest the camera are kept and the rest are left out of reflections,
    /// with a warning the first time.
    pub fn ray_instance_limit(&self) -> Option<u32> {
        self.frame
            .sync()
            .ray_scene
            .as_ref()
            .map(RayScene::instance_limit)
    }

    /// The most textures the ray-traced materials can reach on this device, `None` where it
    /// does not trace: the bindless table grows toward it as a scene's textures need.
    pub fn ray_texture_limit(&self) -> Option<u32> {
        self.frame
            .sync()
            .ray_scene
            .as_ref()
            .map(|scene| scene.materials().texture_limit())
    }

    /// The materials whose textures did not fit the bindless table the last time a frame
    /// traced, in slot order. Their ray-traced hits shade with the material's base colour and
    /// factors instead of any of its maps, so a reflection shows the material plain rather than
    /// half-textured; each was warned about once in the log, and the editor's Problems panel
    /// lists them. Empty where nothing is past the device's limit, which on a desktop GPU takes
    /// a scene of well over a hundred thousand textures.
    pub fn ray_materials_without_maps(&self) -> &[Handle<Material>] {
        self.frame
            .sync()
            .ray_scene
            .as_ref()
            .map_or(&[], |scene| scene.materials().dropped())
    }

    /// Narrows [`Renderer::ray_instance_limit`] to `limit` (`None` gives the device's back),
    /// so a test reaches the nearest-first selection without millions of instances.
    #[doc(hidden)]
    pub fn set_ray_instance_limit(&mut self, limit: Option<u32>) {
        if let Some(scene) = self.frame.sync_mut().ray_scene.as_mut() {
            scene.force_instance_limit(limit);
        }
    }

    /// Narrows [`Renderer::ray_texture_limit`] to `limit` (`None` gives the device's back), so
    /// a test reaches the fallback without a hundred thousand textures. The table is written
    /// again by the next frame that traces.
    #[doc(hidden)]
    pub fn set_ray_texture_limit(&mut self, limit: Option<u32>) {
        if let Some(scene) = self.frame.sync_mut().ray_scene.as_mut() {
            scene.materials_mut().force_texture_limit(limit);
            self.frame.sync_mut().material_table_dirty = true;
        }
    }
}

impl RenderFrame {
    /// Builds the pipelines that bind the ray scene again, after its bindless texture array
    /// grew and its layout with it: the traced reflections and the probes' traced update. The
    /// reflections keep their shader module and rebuild from it; the probes are built from the
    /// shader sources, and from the built-in ones if the current sources no longer compile —
    /// a traced pipeline left on the old layout is a validation error at the next bind, where
    /// a shader edit that is not picked up is only the edit waiting for the next reload.
    ///
    /// An associated function over the fields it needs rather than a method, because the frame
    /// that grows the array is halfway through `render` and holds borrows of others.
    fn rebuild_ray_scene_pipelines(device: &wgpu::Device, parts: RayScenePipelines<'_>) {
        let RayScenePipelines {
            caps,
            shader_sources,
            cache,
            frame_layout,
            scene,
            reflections,
            probes,
        } = parts;
        let (Some(scene), Some(frame_layout)) = (scene, frame_layout) else {
            return;
        };
        if let Some(reflections) = reflections {
            reflections.rebuild_trace(device, frame_layout, scene.layout(), cache);
        }
        if let Some(probes) = probes {
            let shaders = BuiltShaders::build(shader_sources, caps)
                .or_else(|_| BuiltShaders::build(&ShaderSources::Builtin, caps));
            match shaders {
                Ok(shaders) => probes.rebuild_pipelines(
                    device,
                    &shaders.probes(),
                    frame_layout,
                    Some(scene.layout()),
                    cache,
                ),
                Err(error) => tracing::error!(
                    %error,
                    "the probes' pipelines could not follow the ray scene's new layout"
                ),
            }
        }
        tracing::info!(
            textures = scene.materials().texture_capacity(),
            "the bindless texture table grew; the traced pipelines were rebuilt for it"
        );
    }
}

impl Renderer {
    /// Lets [`AntiAliasing::Dlss`] draw with DLSS where the device can (`true`, the default), or
    /// makes it draw with the portable FSR as a machine without DLSS does (`false`) -- what
    /// `ACKEE_DLSS=off` does from the start, for one renderer rather than the process. The
    /// instance and device stay as they were created. A device that cannot run DLSS refuses to
    /// turn it on.
    pub fn set_dlss(&mut self, enabled: bool) -> Result<(), String> {
        if enabled && !self.frame.published().detected_caps.dlss {
            return Err("this device cannot run DLSS".into());
        }
        if enabled == self.assets.settings.dlss {
            return Ok(());
        }
        self.assets.settings.dlss = enabled;
        if let Some(frame) = self.frame.eager() {
            frame.info.dlss = enabled && frame.caps.dlss;
        }
        self.apply_sizing();
        Ok(())
    }

    /// Whether [`AntiAliasing::Dlss`] draws with DLSS: the device's [`RenderCaps::dlss`] and
    /// the switch on top of it ([`Renderer::set_dlss`]).
    pub fn dlss(&self) -> bool {
        self.assets.settings.dlss && self.frame.published().caps.dlss
    }
}

impl RenderFrame {
    /// See [`Renderer::dlss`].
    pub fn dlss(&self) -> bool {
        self.dlss_enabled && self.caps.dlss
    }
}

impl Renderer {
    /// Chooses the network DLSS Super Resolution runs: NGX's default for each quality mode
    /// ([`DlssModel::Auto`](ackee_upscale::dlss::DlssModel::Auto), the default), the
    /// Transformer model, or the CNN model NVIDIA has deprecated. Kept on any machine, so a
    /// game's options menu reads back what it wrote; acted on while DLSS draws, from the next
    /// frame, by creating NGX's feature again -- one frame, with the upscaler's history reset,
    /// as a new quality mode does. Ray Reconstruction has no CNN model: while it draws, the
    /// choice waits for Super Resolution.
    pub fn set_dlss_model(&mut self, model: ackee_upscale::dlss::DlssModel) {
        self.assets.settings.dlss_model = model;
        if let Some(frame) = self.frame.eager() {
            frame.dlss_model = model;
        }
    }

    /// The DLSS model asked for ([`Renderer::set_dlss_model`]).
    pub fn dlss_model(&self) -> ackee_upscale::dlss::DlssModel {
        self.assets.settings.dlss_model
    }

    /// The model DLSS Super Resolution runs: `Transformer` or `Cnn`, never `Auto`; `None` while
    /// DLSS does not draw or before its first frame. A CNN request that NGX did not take -- a
    /// DLSS library without the CNN model, or a driver-side override such as the NVIDIA app's
    /// DLSS model presets -- reads `Transformer`, which is how a menu can say the CNN model is
    /// not available here. See [`ackee_upscale::dlss::Dlss::active_model`].
    pub fn dlss_model_active(&self) -> Option<ackee_upscale::dlss::DlssModel> {
        if !self.upscaling() {
            return None;
        }
        self.frame.published().dlss_model_active
    }

    /// Renders as if the GPU had no renderable 32-bit float textures (`false`), packing the
    /// screen-space passes' depth into 8-bit channels as such GPUs do, or goes back to what the
    /// GPU supports (`true`). For testing the fallback on any GPU.
    pub fn set_float_render_targets(&mut self, enabled: bool) -> Result<(), String> {
        if enabled && !self.assets.detected_caps.float_render_targets {
            return Err("this GPU can't render to 32-bit float textures".into());
        }
        self.frame
            .command(FrameCommand::SetFloatRenderTargets(enabled))?;
        match self.frame.is_here() {
            true => self.assets.caps = self.frame.published().caps,
            false => self.assets.caps.float_render_targets = enabled,
        }
        Ok(())
    }
}

impl RenderFrame {
    /// See [`Renderer::set_float_render_targets`].
    fn set_float_render_targets(&mut self, enabled: bool) -> Result<(), String> {
        if enabled && !self.detected_caps.float_render_targets {
            return Err("this GPU can't render to 32-bit float textures".into());
        }
        let previous = self.caps;
        self.caps.float_render_targets = enabled;
        if let Err(error) = self.reload_shaders() {
            self.caps = previous;
            return Err(error);
        }
        Ok(())
    }
}

impl Renderer {
    /// Lights the scene with an environment (see [`ackee_asset::load_environment`]) and shows
    /// its sky behind everything, or goes back to the hemisphere ambient light and the clear
    /// color. Both tiers shade it the same way.
    pub fn set_environment(&mut self, environment: Option<&ackee_asset::environment::Environment>) {
        let textures = crate::environment::EnvironmentTextures::upload(
            &self.assets.device,
            &self.assets.queue,
            environment,
        );
        self.assets.environment_present = textures.present();
        self.assets
            .pending
            .changes
            .push(crate::asset_changes::AssetChange::Environment(textures));
    }

    /// Lights surfaces inside a baked light probe volume (see [`ackee_asset::load_light_probes`])
    /// with its indirect light, or removes it. Outside the volume, and without one, shading
    /// uses the environment or the hemisphere ambient term. Both tiers read the probes the
    /// same way.
    pub fn set_light_probes(&mut self, volume: Option<&ackee_asset::probes::ProbeVolumeData>) {
        let probes = crate::probes::LightProbesGpu::uploaded(
            &self.assets.device,
            &self.assets.queue,
            volume,
        );
        self.set_light_probe_volume(probes);
    }

    /// The same, for a scene whose baked light follows the clock: two keyframes of one volume
    /// and how far the day has got from the first to the second.
    ///
    /// The two are mixed per probe on the CPU on the way into the one volume the GPU holds
    /// (`crate::probes`), which is what closes ADR 0018's "several volumes with blending". A
    /// weight of exactly zero uploads `a`'s own texels, so it is
    /// [`set_light_probes(a)`](Self::set_light_probes) said the long way; a weight of one
    /// uploads `b`'s. Where the two volumes are not the same shape, `b` is ignored.
    ///
    /// It uploads a volume every time it is called, so call it when the weight has moved
    /// rather than once a frame. `ackee_engine::probe_keyframes` calls it on a
    /// sixty-fourth of a segment, which for a six-keyframe day is a few times a second.
    pub fn set_light_probes_blend(
        &mut self,
        a: &ackee_asset::probes::ProbeVolumeData,
        b: &ackee_asset::probes::ProbeVolumeData,
        t: f32,
    ) {
        let probes = crate::probes::LightProbesGpu::blended(
            &self.assets.device,
            &self.assets.queue,
            Some(a),
            Some(b),
            t,
        );
        self.set_light_probe_volume(probes);
    }

    /// Hands an uploaded probe volume to the frame, which binds it from the next frame on.
    fn set_light_probe_volume(&mut self, probes: crate::probes::LightProbesGpu) {
        self.assets.light_probes_present = probes.present();
        self.assets
            .pending
            .changes
            .push(crate::asset_changes::AssetChange::LightProbes(probes));
    }

    /// Whether a light probe volume lights the scene.
    pub fn has_light_probes(&self) -> bool {
        self.assets.light_probes_present
    }
}

impl RenderFrame {
    /// Brings the frame's own state up to what the assets half changed since the last frame
    /// ([`crate::asset_changes`]), in the order it was changed.
    fn apply_asset_changes(&mut self, changes: Vec<crate::asset_changes::AssetChange>) {
        use crate::asset_changes::AssetChange;
        let mut rebind = false;
        for change in changes {
            match change {
                AssetChange::MeshReplaced(handle) | AssetChange::MeshRemoved(handle) => {
                    if let Some(scene) = self.ray_scene.as_mut() {
                        // The BLAS built from the old range is now a BLAS of the wrong mesh,
                        // or of none; and a micromap baked over the old triangles goes too.
                        scene.invalidate_mesh(handle);
                        scene.set_micromap(handle, None);
                    }
                    // The morph groups are keyed by handle and hold the *old* mesh's delta
                    // texture, which is now a texture of the wrong shapes -- and which they
                    // would otherwise keep alive.
                    self.morph_groups
                        .retain(|(mesh, _), _| *mesh != handle.to_bits());
                    self.screen_space.invalidate_morph_mesh(handle.to_bits());
                }
                AssetChange::OpacityMicromap(mesh, attached) => {
                    if let Some(scene) = self.ray_scene.as_mut() {
                        scene.set_micromap(mesh, attached);
                    }
                }
                AssetChange::TextureReplaced(texture) => {
                    if let Some(scene) = self.ray_scene.as_mut() {
                        scene.forget_micromaps_of(texture);
                    }
                }
                AssetChange::Environment(textures) => {
                    self.environment.replace(&self.device, textures);
                    rebind = true;
                }
                AssetChange::LightProbes(probes) => {
                    self.light_probes = probes;
                    rebind = true;
                }
                AssetChange::DiffusionProfile(profile) => {
                    self.subsurface.profile_index(profile);
                }
                AssetChange::VirtualMesh {
                    name,
                    header,
                    placed,
                } => {
                    if let Some(virtual_geometry) = self.virtual_geometry.as_mut() {
                        let inserted =
                            virtual_geometry.insert(&self.device, &self.queue, &name, &header);
                        debug_assert_eq!(
                            inserted, placed,
                            "the streamer put a virtual mesh somewhere the upload was not told"
                        );
                    }
                }
            }
        }
        if rebind {
            self.rebuild_frame_bind_group();
        }
    }

    fn rebuild_frame_bind_group(&mut self) {
        let full = self.caps.tier == Tier::Full;
        let frame_layout = match (&self.frame_layout_full, full) {
            (Some(layout), true) => layout,
            _ => &self.frame_layout_downlevel,
        };
        self.frame_bind_group = self.clusters.frame_bind_group(
            &self.device,
            frame_layout,
            FrameResources {
                frame: &self.frame_buffer,
                // The Downlevel layout has no probe bindings, so the group must not carry
                // them either.
                probes: self
                    .probes
                    .as_ref()
                    .filter(|_| full)
                    .map(ProbeVolumes::frame_resources),
                reflection_probes: self
                    .reflection_probes
                    .as_ref()
                    .filter(|_| full)
                    .map(ReflectionProbes::frame_resources),
                shadows: &self.shadow_maps,
                shadow_sampler: &self.shadow_sampler,
                local_shadow_matrices: &self.local_shadow_matrices,
                environment: &self.environment,
                light_probes: &self.light_probes.view,
                ambient_occlusion: self
                    .screen_space
                    .ao_view(self.frame_textures.ambient_occlusion),
                reflections: self
                    .screen_space
                    .reflection_view(self.frame_textures.reflections),
                traced_reflections: self.traced_reflections_view(),
                scene_colour: self.scene_colour_view(),
                photometric_profiles: self.photometric_view(),
                contact_shadows: self.contact_shadow_view(),
                shadow_tint: self.shadow_tint_view(),
                sky_view: self.atmosphere.sky_view(),
                aerial_perspective: self.aerial_view(),
                sky_sampler: self.atmosphere.sampler(),
                fog: self.fog_view(),
                decals: self.decal_resources(),
                surface_state: self.surface_state.view(),
                cloud_shadow: full.then(|| self.clouds.shadow_map()),
            },
        );
        // The deck's own march reads the sky-view table for its ambient light, and this is
        // where the table can have been swapped out from under it: a scene that turns its
        // atmosphere off binds a 1x1 black in its place.
        let sky_view = self.atmosphere.sky_view().clone();
        self.clouds.set_sky_view(&self.device, &sky_view);
    }

    /// The volumetric fog's froxels, or a 1x1x1 that adds nothing and takes nothing away.
    /// The Downlevel tier has no volume at all and always gets the latter.
    fn fog_view(&self) -> Option<&wgpu::TextureView> {
        // The volumes outlive a tier switch, but the binding does not: only the Full layout
        // has one, so a group built for Downlevel must leave it out even though the texture
        // is still there.
        self.fog
            .as_ref()
            .filter(|_| self.caps.tier == Tier::Full)
            .map(crate::fog::FogGpu::view)
    }

    /// The decals' two image arrays, the Full tier only. The decals themselves ride in the
    /// lights buffer.
    fn decal_resources(&self) -> Option<(&wgpu::TextureView, &wgpu::TextureView)> {
        self.decals
            .as_ref()
            .filter(|_| self.caps.tier == Tier::Full)
            .map(|decals| (decals.albedo(), decals.normal()))
    }
}

impl Renderer {
    /// Whether decals and fog volumes are looked up in the cluster grid (the default) or
    /// every one is walked, as they were before Phase 25 binned them. For tests, which render
    /// the same frame both ways and require the same bytes; nothing else has a reason to turn
    /// it off.
    #[doc(hidden)]
    pub fn set_scene_lists_clustered(&mut self, clustered: bool) {
        self.assets.settings.scene_lists_clustered = clustered;
        if let Some(frame) = self.frame.eager() {
            frame.scene_lists_clustered = clustered;
        }
    }
}

impl RenderFrame {
    /// The aerial-perspective froxels, the Full tier only.
    fn aerial_view(&self) -> Option<&wgpu::TextureView> {
        (self.caps.tier == Tier::Full).then(|| self.atmosphere.aerial())
    }

    /// What the contact march left of the main light, or white where it is off. The Full
    /// tier only, and white there too until a frame has both the pre-pass and the setting.
    fn contact_shadow_view(&self) -> Option<&wgpu::TextureView> {
        (self.caps.tier == Tier::Full).then(|| {
            self.screen_space
                .contact_view(self.frame_textures.contact_shadows)
        })
    }

    /// The coloured shadow layer a transparent caster writes. The Full tier only.
    fn shadow_tint_view(&self) -> Option<&wgpu::TextureView> {
        self.shadow_maps.tint_array.as_ref()
    }

    /// The photometric profiles a spot light can be shaped by, as one array texture.
    ///
    /// The Full tier only: the Downlevel layout has no binding for it, and a spot light with
    /// a profile there is the plain cone it always was.
    fn photometric_view(&self) -> Option<&wgpu::TextureView> {
        (self.caps.tier == Tier::Full).then_some(&self.photometric_view)
    }

    /// The lit frame a transmissive surface shows through itself.
    ///
    /// It is the frame before this one -- the same copy the screen-space reflections march --
    /// because the forward pass draws its transparent surfaces in the same render pass as its
    /// opaque ones, and a pass cannot read the target it is writing. A frame of lag on what
    /// is seen through glass is the usual trade in a forward renderer, and the alternative is
    /// splitting the forward pass in two.
    ///
    /// The Full tier only: the Downlevel layout has no binding 20, and refraction there falls
    /// back to the environment in the refracted direction.
    fn scene_colour_view(&self) -> Option<&wgpu::TextureView> {
        (self.caps.tier == Tier::Full).then(|| self.screen_space.previous_colour_view())
    }

    /// The traced reflections the frame bind group binds: the denoised target on a device that
    /// traces, a 1x1 empty one there when this frame did not, and nothing at all — the binding
    /// is not in the layout — on a device without ray queries.
    fn traced_reflections_view(&self) -> Option<&wgpu::TextureView> {
        // The layout carries binding 19 only where it was built with the capability, which is
        // the Full tier on a device that traces: forcing the Downlevel tier swaps in a layout
        // without it, and a group holding one entry too many is a validation error.
        self.ray_reflections
            .as_ref()
            .filter(|_| self.caps.tier == Tier::Full && self.detected_caps.ray_query)
            .map(|traced| traced.resolved_view(self.frame_textures.traced_reflections))
    }
}

impl Renderer {
    /// Multiplies the environment's sky and lighting (1 by default).
    pub fn set_environment_intensity(&mut self, intensity: f32) {
        self.assets.settings.environment_intensity = intensity.max(0.0);
        if let Some(frame) = self.frame.eager() {
            frame.environment.intensity = self.assets.settings.environment_intensity;
        }
    }

    /// Whether frames record GPU timings per graph pass while the profiler runs (the device
    /// has timestamp queries inside command encoders).
    pub fn gpu_timing_supported(&self) -> bool {
        self.frame.published().gpu_timing_supported
    }

    /// Whether pipelines are built through a pipeline cache (Vulkan, with a directory set by
    /// [`crate::set_pipeline_cache_directory`]), and whether it started from a saved file.
    pub fn pipeline_cache_state(&self) -> Option<bool> {
        self.frame
            .sync()
            .pipeline_cache
            .as_ref()
            .map(|file| file.loaded)
    }

    /// Writes the pipeline cache to its file (also done when the renderer is dropped).
    pub fn save_pipeline_cache(&self) -> std::io::Result<()> {
        match &self.frame.sync().pipeline_cache {
            Some(file) => file.save(),
            None => Ok(()),
        }
    }

    /// Adds line segments to draw over the next frame, hidden behind scene geometry unless
    /// `on_top`. The queue is cleared once that frame is rendered.
    pub fn draw_debug_lines(&mut self, lines: impl IntoIterator<Item = crate::DebugLine>) {
        self.assets.settings.debug_lines.extend(lines);
    }

    /// Shows a debug view instead of the lit scene (or the scene again with
    /// [`DebugView::None`]). Debug views skip bloom and tonemapping, so their colors are exact.
    /// How finely the voxel clipmap holds the scene.
    pub fn voxel_settings(&self) -> VoxelSettings {
        self.assets.settings.voxels
    }

    /// Sets how finely the voxel clipmap holds the scene. It takes effect next frame.
    pub fn set_voxel_settings(&mut self, settings: VoxelSettings) {
        // Kept only where there is a clipmap to hold it, so it reads back as the default
        // where there is none.
        if self.frame.published().voxels_built {
            self.assets.settings.voxels = settings;
            if let Some(frame) = self.frame.eager() {
                frame.apply_gi_settings(self.assets.settings.voxels, self.assets.settings.probes);
            }
        }
    }

    /// Whether the probes trace the clipmap, and how far apart they sit.
    pub fn probe_settings(&self) -> ProbeSettings {
        self.assets.settings.probes
    }

    /// Sets the probe grid. It takes effect next frame, and turning it on builds the voxel
    /// clipmap too, since that is what the probes trace.
    pub fn set_probe_settings(&mut self, settings: ProbeSettings) {
        if self.frame.published().probes_built {
            self.assets.settings.probes = settings;
            if let Some(frame) = self.frame.eager() {
                frame.apply_gi_settings(self.assets.settings.voxels, self.assets.settings.probes);
            }
        }
    }
}

impl RenderFrame {
    /// The frame half's clipmap and probes follow the settings.
    fn apply_gi_settings(&mut self, voxel_settings: VoxelSettings, probe_settings: ProbeSettings) {
        if let Some(voxels) = &mut self.voxels {
            voxels.set_settings(voxel_settings);
        }
        if let Some(probes) = &mut self.probes {
            probes.set_settings(probe_settings);
        }
    }
}

impl Renderer {
    /// Reads the average colour of one face of a reflection probe's cube map, for tests
    /// (blocks on the GPU). `None` without the Full tier's probes.
    pub fn read_reflection_probe(&self, probe: usize, face: u32) -> Option<[f32; 4]> {
        let probes = self.frame.sync().reflection_probes.as_ref().filter(|_| {
            self.frame.sync().caps.compute_shaders
                && probe < crate::MAX_REFLECTION_PROBES
                && face < 6
        })?;
        Some(probes.face_colour(
            &self.frame.sync().device,
            &self.frame.sync().queue,
            probe,
            face,
        ))
    }

    /// Reads one face of a reflection probe's prefiltered cube map at one mip, row by row, for
    /// tests (blocks on the GPU). `None` without the Full tier's probes.
    pub fn read_reflection_probe_mip(
        &self,
        probe: usize,
        face: u32,
        mip: u32,
    ) -> Option<Vec<[f32; 4]>> {
        let probes = self.frame.sync().reflection_probes.as_ref().filter(|_| {
            self.frame.sync().caps.compute_shaders
                && probe < crate::MAX_REFLECTION_PROBES
                && face < 6
                && mip < crate::REFLECTION_PROBE_MIPS
        })?;
        Some(probes.face_texels(
            &self.frame.sync().device,
            &self.frame.sync().queue,
            probe,
            face,
            mip,
        ))
    }

    /// Whether frames update the probes: this GPU can (the Full tier's compute passes) and
    /// [`ProbeSettings::enabled`] asked for it.
    pub fn has_probes(&self) -> bool {
        self.frame.published().has_probes
    }
}

impl RenderFrame {
    /// See [`Renderer::has_probes`].
    pub fn has_probes(&self) -> bool {
        self.probes
            .as_ref()
            .is_some_and(|probes| self.has_voxel_clipmap() && probes.settings().enabled)
    }
}

impl Renderer {
    /// Reads a cascade of probes' irradiance maps back, as the last frame left them (blocks on
    /// the GPU).
    pub fn read_probes(&self, cascade: usize) -> Option<ProbeSnapshot> {
        let probes = self
            .frame
            .sync()
            .probes
            .as_ref()
            .filter(|_| self.has_probes())?;
        (cascade < crate::ddgi::PROBE_CASCADES)
            .then(|| probes.snapshot(&self.frame.sync().device, &self.frame.sync().queue, cascade))
    }
}

impl RenderFrame {
    /// Whether frames build the voxel clipmap: this GPU can (the Full tier's compute passes)
    /// and either [`VoxelSettings::enabled`] or the Voxels debug view asked for it.
    /// Whether this frame's reflections trace the scene rather than the screen. `Auto` traces
    /// wherever the device can; `RayTraced` on a device that can't says so once and falls back,
    /// because a scene has to render either way.
    fn ray_traced_reflections(&self, reflections: Option<crate::post::Reflections>) -> bool {
        let Some(reflections) = reflections else {
            return false;
        };
        match reflections.mode {
            crate::post::ReflectionMode::ScreenSpace => false,
            crate::post::ReflectionMode::Auto => self.ray_scene.is_some() && self.ray_tracing(),
            crate::post::ReflectionMode::RayTraced => {
                let traced = self.ray_scene.is_some() && self.ray_tracing();
                if !traced {
                    static ONCE: std::sync::Once = std::sync::Once::new();
                    ONCE.call_once(|| {
                        tracing::warn!(
                            "the scene asks for ray-traced reflections and this GPU has no ray \
                             queries; the screen-space trace stands in"
                        );
                    });
                }
                traced
            }
        }
    }
}

impl Renderer {
    pub fn has_voxel_clipmap(&self) -> bool {
        self.frame.published().has_voxel_clipmap
    }
}

impl RenderFrame {
    /// See [`Renderer::has_voxel_clipmap`].
    pub fn has_voxel_clipmap(&self) -> bool {
        self.voxels.as_ref().is_some_and(|voxels| {
            let wanted = voxels.settings().enabled
                || self.debug_view == DebugView::Voxels
                // The probes trace the clipmap, so asking for them asks for it.
                || self
                    .probes
                    .as_ref()
                    .is_some_and(|probes| probes.settings().enabled);
            self.caps.compute_shaders && self.caps.storage_buffers && wanted
        })
    }
}

impl Renderer {
    /// Reads a cascade of the voxel clipmap back, as the last frame left it (blocks on the
    /// GPU). `None` without a clipmap, or past [`VOXEL_CASCADES`](crate::VOXEL_CASCADES).
    pub fn read_voxels(&self, cascade: usize) -> Option<VoxelSnapshot> {
        let voxels = self
            .frame
            .sync()
            .voxels
            .as_ref()
            .filter(|_| self.has_voxel_clipmap())?;
        (cascade < crate::voxel::VOXEL_CASCADES)
            .then(|| voxels.snapshot(&self.frame.sync().device, &self.frame.sync().queue, cascade))
    }

    /// Leaves these entities out of the frames drawn from now on: their meshes, sprites,
    /// particles, local lights and terrains. For an editor hiding entities in its scene view;
    /// a game switches entities off with [`crate::Visibility`] instead, and both are left out.
    pub fn set_hidden(&mut self, hidden: std::collections::HashSet<Entity>) {
        self.assets.editor_hidden = hidden.clone();
        self.assets.hidden = hidden;
        // Whatever the world has switched off joins them again at the next frame.
        self.assets.hidden_switched = true;
        self.assets.hidden_tick = None;
    }

    /// Switches room and portal culling on or off ([`crate::rooms`], ADR 0064). On by
    /// default; a scene without rooms culls nothing either way. Gameplay reaches it as the
    /// graphics setting `room_culling`.
    pub fn set_room_culling(&mut self, on: bool) {
        self.assets.room_culling = on;
    }

    /// Whether rooms and portals cull what their walls hide.
    pub fn room_culling(&self) -> bool {
        self.assets.room_culling
    }

    /// What the last frame's room culling came to: the camera's room, the rooms and portals
    /// the walk reached, and what it left out of the frame.
    pub fn room_report(&self) -> crate::rooms::RoomReport {
        self.assets
            .room_report
            .lock()
            .map(|report| report.clone())
            .unwrap_or_default()
    }

    /// Makes this frame's hidden set: the editor's, and whatever the world has switched off.
    /// It is made again only when a switch or the hierarchy changed since it was last made
    /// (at or after that tick, so a world nothing advances the tick of is never trusted), and
    /// nothing is rebuilt while nothing is, or was, switched off.
    fn refresh_hidden(&mut self, world: &World) {
        let now = world.change_tick();
        if let Some(tick) = self.assets.hidden_tick.filter(|&tick| tick <= now) {
            let after = tick.saturating_sub(1);
            let changed = |any: &mut dyn Iterator<Item = Entity>| any.next().is_some();
            use ackee_ecs::Changed;
            use ackee_scene::hierarchy::{Children, Parent};
            if !changed(
                &mut world.query_ref_filtered_since::<Entity, Changed<crate::Visibility>>(after),
            ) && !changed(&mut world.query_ref_filtered_since::<Entity, Changed<Parent>>(after))
                && !changed(&mut world.query_ref_filtered_since::<Entity, Changed<Children>>(after))
            {
                return;
            }
        }
        self.assets.hidden_tick = Some(now);
        let switched = crate::visibility::switched_off(world);
        if switched.is_empty() && !self.assets.hidden_switched {
            return;
        }
        self.assets.hidden_switched = !switched.is_empty();
        self.assets.hidden = match self.assets.editor_hidden.is_empty() {
            true => switched,
            false => self
                .assets
                .editor_hidden
                .union(&switched)
                .copied()
                .collect(),
        };
    }

    /// Makes the appearance overrides again ([`crate::Appearance`], ADR 0070): every frame
    /// while any is in force, and otherwise only when an override has changed since the last
    /// time, so a world that has none costs a scan of an empty query.
    ///
    /// Every frame, rather than when an override or the hierarchy changed, because the map
    /// is keyed by entity: a different world handed to the same renderer (an editor's, a
    /// test's) has the same entity numbers, and only walking the world again tells the two
    /// apart. What it walks is the overridden subtrees and nothing else.
    fn refresh_appearances(&mut self, world: &World) {
        let now = world.change_tick();
        if self.assets.appearances.is_empty()
            && let Some(tick) = self.assets.appearance_tick.filter(|&tick| tick <= now)
        {
            let after = tick.saturating_sub(1);
            let mut changed = world
                .query_ref_filtered_since::<Entity, ackee_ecs::Changed<crate::Appearance>>(after);
            if changed.next().is_none() {
                return;
            }
        }
        self.assets.appearance_tick = Some(now);
        let resolved = crate::appearance::resolved(world);
        if resolved.is_empty() && self.assets.appearances.is_empty() {
            return;
        }
        self.assets.appearances = std::sync::Arc::new(resolved);
    }

    /// Draws the 3D camera orthographically, `half_height` metres above and below the middle
    /// of the view, as an editor's axis views do; `None` goes back to perspective. It sees
    /// what the 2D camera does: no local lights, depth of field or motion blur.
    pub fn set_orthographic(&mut self, half_height: Option<f32>) {
        self.assets.orthographic = half_height.filter(|h| h.is_finite() && *h > 0.0);
    }

    pub fn set_debug_view(&mut self, view: DebugView) {
        self.assets.settings.debug_view = view;
        if let Some(frame) = self.frame.eager() {
            frame.apply_debug_view(view);
        }
    }
}

impl RenderFrame {
    /// The frame half draws the view: the post chain is made again for one that changes what
    /// it shows.
    fn apply_debug_view(&mut self, view: DebugView) {
        if view == self.debug_view {
            return;
        }
        self.debug_view = view;
        self.post.debug = view != DebugView::None && !view.is_lighting();
        self.post.debug_exposure = view == DebugView::Exposure;
        self.post.resize(&self.device, self.width, self.height);
    }
}

impl Renderer {
    pub fn debug_view(&self) -> DebugView {
        self.assets.settings.debug_view
    }

    /// Whether an environment lights the scene.
    pub fn has_environment(&self) -> bool {
        self.assets.environment_present
    }

    pub fn shader_sources(&self) -> &ShaderSources {
        &self.assets.shader_sources
    }

    /// Where shaders come from. Setting a directory reloads from it right away, and
    /// [`Renderer::poll_shader_changes`] watches it afterwards; the previous shaders stay if
    /// the reload fails.
    pub fn set_shader_sources(&mut self, sources: ShaderSources) -> Result<(), String> {
        self.frame
            .command(FrameCommand::SetShaderSources(sources.clone()))?;
        self.assets.shader_stamp = match &sources {
            ShaderSources::Directory(dir) => newest_modification(dir),
            ShaderSources::Builtin => None,
        };
        self.assets.shader_sources = sources;
        Ok(())
    }

    /// Rebuilds every pipeline from the current shader sources. If a shader doesn't
    /// preprocess or compile, the old pipelines stay and the error is returned.
    ///
    /// A command for the frame half (`FrameCommand::ReloadShaders`), which builds the
    /// pipelines: with a render thread, the next frame is drawn with the new ones.
    pub fn reload_shaders(&mut self) -> Result<(), String> {
        self.frame.command(FrameCommand::ReloadShaders)
    }
}

impl RenderFrame {
    /// See [`Renderer::set_shader_sources`]. The previous sources stay if the new ones do not
    /// build.
    fn set_shader_sources(&mut self, sources: ShaderSources) -> Result<(), String> {
        let previous = std::mem::replace(&mut self.shader_sources, sources);
        let reloaded = self.reload_shaders();
        if reloaded.is_err() {
            self.shader_sources = previous;
        }
        reloaded
    }

    /// See [`Renderer::reload_shaders`].
    fn reload_shaders(&mut self) -> Result<(), String> {
        // On this thread alone: the validation error scope below is this thread's (wgpu keeps
        // them per thread), and a pipeline a worker built would fail outside it.
        let _serial = SerialPipelines::begin();
        let shaders =
            BuiltShaders::build(&self.shader_sources, &self.caps).map_err(|e| e.to_string())?;
        // Built again from these sources, against this tier's frame layout, the next frame that
        // draws outlines.
        self.outline_gpu = None;
        let scope = self.device.push_error_scope(wgpu::ErrorFilter::Validation);
        let full = self.caps.tier == Tier::Full;
        // A joint palette is a storage block on the Full tier and a uniform one below it, so a
        // tier that moves takes the layout and the buffer's usage with it. The pipelines below
        // are built against this layout, which is why it is remade first.
        if self.skin_storage != full {
            self.skin_storage = full;
            self.skin_layout = create_skin_layout(&self.device, full);
            self.morph_layouts = create_morph_layouts(&self.device, full);
            // The window is the tier's own: the uniform block's width below Full, and the
            // storage window from its narrowest again above it.
            self.skin_window = PaletteLayout::new(full, self.skin_alignment, 0, []).window;
            self.skin_bytes = self.skin_bytes.max(4 * self.skin_window);
            (self.skin_buffer, self.skin_bind_group) = create_skin_buffer(
                &self.device,
                &self.skin_layout,
                full,
                self.skin_bytes,
                self.skin_window,
            );
            self.skin_generation += 1;
        }
        // The morph groups are built against the layouts above and hold the buffer above, so
        // they go whenever either does -- and whenever the shaders do, since the pipelines they
        // are bound to are about to be replaced.
        self.morph_groups.clear();
        let cache = self.pipeline_cache.as_ref().map(|file| &file.cache);
        let frame_layout = match (&self.frame_layout_full, full) {
            (Some(layout), true) => layout,
            _ => &self.frame_layout_downlevel,
        };
        if let (Some(culler), Some(source)) =
            (self.virtual_culler.as_mut(), shaders.virtual_cull.as_ref())
        {
            let module = self
                .device
                .create_shader_module(wgpu::ShaderModuleDescriptor {
                    label: Some("ackee virtual cull shader"),
                    source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(source)),
                });
            culler.rebuild_pipelines(&self.device, &module, cache);
        }
        if let (Some(rasterer), Some(source), Some(frame_layout_full)) = (
            self.virtual_rasterer.as_mut(),
            shaders.virtual_raster.as_ref(),
            self.frame_layout_full.as_ref(),
        ) {
            let module = self
                .device
                .create_shader_module(wgpu::ShaderModuleDescriptor {
                    label: Some("ackee virtual raster shader"),
                    source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(source)),
                });
            let mesh_module = shaders.virtual_mesh.as_ref().map(|source| {
                self.device
                    .create_shader_module(wgpu::ShaderModuleDescriptor {
                        label: Some("ackee virtual mesh shader"),
                        source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(source)),
                    })
            });
            let (motion_formats, motion_depth_format) =
                crate::screen_space::motion_formats(shaders.packed_depth);
            rasterer.rebuild_pipelines(
                &self.device,
                &RasterShaders {
                    module: &module,
                    frame_layout: frame_layout_full,
                    material_layout: &self.material_layout,
                    hdr_format: crate::post::HDR_FORMAT,
                    depth_format: DEPTH_FORMAT,
                    shadow_format: DEPTH_FORMAT,
                    motion_formats,
                    motion_depth_format,
                    mesh_module: mesh_module.as_ref(),
                },
                cache,
            );
        }
        if let (Some(software), Some(source)) = (
            self.virtual_software.as_mut(),
            shaders.virtual_software.as_ref(),
        ) {
            let module = self
                .device
                .create_shader_module(wgpu::ShaderModuleDescriptor {
                    label: Some("ackee virtual software shader"),
                    source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(source)),
                });
            software.rebuild_pipelines(
                &self.device,
                &SoftwareShaders {
                    module: &module,
                    visibility_format: crate::virtual_raster::VISIBILITY_FORMAT,
                    depth_format: DEPTH_FORMAT,
                },
                cache,
            );
        }
        if let (Some(meshlets), Some(cull), Some(hzb)) = (
            self.meshlets.as_mut(),
            shaders.meshlet_cull.as_ref(),
            shaders.meshlet_hzb.as_ref(),
        ) {
            let module = |label, source| {
                self.device
                    .create_shader_module(wgpu::ShaderModuleDescriptor {
                        label: Some(label),
                        source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(source)),
                    })
            };
            let cull = module("ackee meshlet cull shader", cull);
            let hzb = module("ackee depth pyramid shader", hzb);
            meshlets.rebuild_pipelines(
                &self.device,
                &crate::meshlets::MeshletShaders {
                    cull: &cull,
                    hzb: &hzb,
                },
                self.caps.mesh_shaders,
                cache,
            );
        }
        let scene = create_scene_pipelines(
            &self.device,
            &SceneLayouts {
                frame: frame_layout,
                material: &self.material_layout,
                object: self.object_layout(),
                shadow_light: &self.shadow_light_layout,
                skin: &self.skin_layout,
                morph: &self.morph_layouts,
                meshlet: self.meshlets.as_ref().map(MeshletRenderer::draw_layout),
                mesh_shaders: full && self.caps.mesh_shaders,
                coloured_shadows: full,
            },
            &shaders,
            cache,
        );
        let overlay = Overlay::new(
            &self.device,
            crate::post::HDR_FORMAT,
            DEPTH_FORMAT,
            &shaders.overlay,
            &shaders.lit_particles,
            frame_layout,
            cache,
        );
        let particle_compute = match (&mut self.particle_compute, self.caps.compute_shaders) {
            (Some(compute), true) => {
                compute.rebuild_pipeline(&self.device, &shaders.particles, cache);
                None
            }
            (None, true) => Some(ParticleCompute::new(
                &self.device,
                &shaders.particles,
                cache,
            )),
            (_, false) => None,
        };
        // Precipitation is remade rather than rebuilt: the tier decides how big its occlusion
        // map is and whether it has a compute path at all, so the pipelines and the textures
        // move together. What is lost is one frame of the map and whatever had just landed,
        // which the next frame draws again.
        let precipitation = crate::precipitation::Precipitation::new(
            &self.device,
            &self.caps,
            &crate::precipitation::PrecipitationShaders {
                simulate: shaders.precipitation_sim.as_deref(),
                draw: shaders.precipitation.as_deref(),
                debug: &shaders.precipitation_debug,
            },
            frame_layout,
            cache,
        );
        // The clouds are remade for the same reason the precipitation is: the tier decides how
        // big the shape volume is and which of the two entry points draws the deck, so the
        // pipelines and the textures move together. What is lost is the march's history, which
        // the next frame fills again.
        let clouds = crate::clouds::Clouds::new(
            &self.device,
            &self.queue,
            &self.caps,
            &shaders.clouds(),
            cache,
        );
        if let (Some(probes), Some(frame_layout)) = (
            &mut self.probes,
            self.frame_layout_full.as_ref().filter(|_| full),
        ) {
            probes.rebuild_pipelines(
                &self.device,
                &shaders.probes(),
                frame_layout,
                self.ray_scene.as_ref().map(RayScene::layout),
                cache,
            );
        }
        if let Some(reflection_probes) = &mut self.reflection_probes {
            reflection_probes.rebuild_pipelines(&self.device, &shaders.reflection_probes(), cache);
        }
        if let Some(voxels) = &mut self.voxels {
            voxels.rebuild_pipelines(
                &self.device,
                &shaders.voxels(),
                VoxelPipelineLayouts {
                    frame: self.frame_layout_full.as_ref().filter(|_| full),
                    terrain: Some(&self.terrain.factory.layout),
                },
                cache,
            );
        }
        let ui = crate::ui::UiRenderer::new(&self.device, self.color_format, &shaders.ui, cache);
        self.atmosphere
            .rebuild_pipelines(&self.device, &shaders.atmosphere(), cache);
        // The fog's compute shaders are built against the frame layout, and that changes with
        // the tier. Its volumes do not: the frame group and both sky groups hold them, and
        // handing those a new texture nothing has written is exactly the bug that made a
        // scene go black after a tier switch. So the pipelines are rebuilt and the volumes
        // stay where they are.
        if let Some(fog) = self.fog.as_mut() {
            // Only against a Full frame layout. A Downlevel one makes its group visible to the
            // fragment stage alone, and a compute pipeline built against it is a validation
            // error -- which is fine, because the pass it would drive never runs there.
            if full {
                fog.rebuild_pipelines(&self.device, frame_layout, &shaders.fog, cache);
            }
            fog.enabled = full && self.fog_settings.any();
        }
        self.debug_lines.rebuild_pipelines(
            &self.device,
            self.color_format,
            DEPTH_FORMAT,
            &shaders.debug_lines,
            cache,
        );
        // Frame generation's composite is made again from the new sources on its next frame.
        self.frame_generation.drop_composite();
        let sky_pipeline = self
            .environment
            .create_pipeline(&self.device, &shaders.sky, cache);
        let screen_space = if self.clusters.is_full() != full
            || self.screen_space.packed_depth() != shaders.packed_depth
        {
            Some(ScreenSpace::new(
                &self.device,
                &self.queue,
                crate::screen_space::ScreenCaps {
                    full,
                    mesh_shaders: self.caps.mesh_shaders,
                },
                &shaders.screen(),
                &self.material_layout,
                &motion_vertex_layouts(),
                cache,
            ))
        } else {
            self.screen_space.rebuild_pipelines(
                &self.device,
                &shaders.screen(),
                &self.material_layout,
                &motion_vertex_layouts(),
                cache,
            );
            None
        };
        // The meshlet path's pre-pass and shadow pipelines, for the same reason as the ray
        // passes below: the pre-pass ones are built against the depth copy's format, which
        // `set_float_render_targets` changes, and the shadow ones are gone on the Downlevel
        // tier and back when Full is.
        let meshlet_views = create_meshlet_view_pipelines(
            &self.device,
            &shaders,
            &MeshletViewLayouts {
                material: &self.material_layout,
                shadow_light: &self.shadow_light_layout,
                object: self.object_layout(),
                meshlet: self.meshlets.as_ref().map(MeshletRenderer::draw_layout),
            },
            screen_space.as_ref().unwrap_or(&self.screen_space),
            full && self.caps.mesh_shaders,
            cache,
        );
        // The ray passes are rebuilt from scratch: they have no state beyond their targets,
        // their layouts follow the depth copy's format, and this is also how editing
        // `ray_reflections.wgsl` while the game runs reaches the GPU.
        let ray_reflections =
            self.ray_scene
                .as_ref()
                .filter(|_| self.caps.ray_query)
                .map(|scene| {
                    crate::ray_reflections::RayReflections::new(
                        &self.device,
                        &self.queue,
                        &shaders.ray(),
                        frame_layout,
                        scene.layout(),
                        shaders.packed_depth,
                        cache,
                    )
                });
        let terrain_pipelines = self.terrain.build_pipelines(
            &self.device,
            &terrain_inputs(
                &shaders,
                frame_layout,
                &self.shadow_light_layout,
                screen_space.as_ref().unwrap_or(&self.screen_space),
                cache,
            ),
        );
        // Culling moves between a compute pass and the CPU with the tier.
        let compute = foliage_compute(&self.caps);
        let new_foliage = (self.foliage.compute() != compute)
            .then(|| crate::foliage::FoliageGpu::new(&self.device, compute));
        let foliage_pipelines = new_foliage
            .as_ref()
            .unwrap_or(&self.foliage)
            .build_pipelines(
                &self.device,
                &foliage_inputs(
                    &shaders,
                    frame_layout,
                    &self.material_layout,
                    &self.shadow_light_layout,
                    screen_space.as_ref().unwrap_or(&self.screen_space),
                    cache,
                ),
            );
        let mut post = crate::post::PostProcess::new(
            &self.device,
            &self.queue,
            self.width,
            self.height,
            crate::post::PostInputs {
                output_format: self.color_format,
                post: &shaders.post,
                exposure: &shaders.exposure,
                compute: self.caps.compute_shaders,
                cache,
            },
        );
        // Lights and cluster lists move between buffers and textures with the tier.
        let mut clusters = None;
        if self.clusters.is_full() != full {
            clusters = Some((
                ClusterData::new(&self.device, full, &shaders.clusters(), cache),
                ShadowMaps::new(&self.device, full, &self.shadow_settings),
            ));
        } else if full {
            self.clusters
                .rebuild_pipelines(&self.device, &shaders.clusters(), cache);
        }
        if let Some(error) = pollster::block_on(scope.pop()) {
            return Err(error.to_string());
        }
        if let Some(screen_space) = screen_space {
            self.screen_space = screen_space;
            self.frame_textures = FrameTextures::default();
        }
        if ray_reflections.is_some() {
            self.ray_reflections = ray_reflections;
            self.frame_textures = FrameTextures::default();
        }
        // Ray Reconstruction's guide pass is made again from these shaders by the next frame
        // that uses it, as the pre-pass's guide pipelines are.
        self.ray_reconstruction_guides = None;
        // The ray scene's own compute pass follows the same shaders, so editing
        // `ray_terrain.wgsl` while the game runs reaches the GPU too.
        if self.caps.ray_query
            && let Some(scene) = self.ray_scene.as_mut()
        {
            scene.rebuild_pipelines(
                &self.device,
                &shaders.ray_scene(),
                &self.terrain.factory.layout,
                cache,
            );
        }
        if let Some((clusters, shadow_maps)) = clusters {
            self.frame_bind_group = clusters.frame_bind_group(
                &self.device,
                frame_layout,
                FrameResources {
                    frame: &self.frame_buffer,
                    probes: self
                        .probes
                        .as_ref()
                        .filter(|_| full)
                        .map(ProbeVolumes::frame_resources),
                    reflection_probes: self
                        .reflection_probes
                        .as_ref()
                        .filter(|_| full)
                        .map(ReflectionProbes::frame_resources),
                    shadows: &shadow_maps,
                    shadow_sampler: &self.shadow_sampler,
                    local_shadow_matrices: &self.local_shadow_matrices,
                    environment: &self.environment,
                    light_probes: &self.light_probes.view,
                    ambient_occlusion: self
                        .screen_space
                        .ao_view(self.frame_textures.ambient_occlusion),
                    reflections: self
                        .screen_space
                        .reflection_view(self.frame_textures.reflections),
                    traced_reflections: self.traced_reflections_view(),
                    scene_colour: self.scene_colour_view(),
                    photometric_profiles: self.photometric_view(),
                    // The maps being swapped in, not the ones being replaced: a tier that
                    // has no tint layer must not have its binding either.
                    contact_shadows: self.contact_shadow_view(),
                    shadow_tint: shadow_maps.tint_array.as_ref(),
                    sky_view: self.atmosphere.sky_view(),
                    aerial_perspective: self.aerial_view(),
                    sky_sampler: self.atmosphere.sampler(),
                    fog: self.fog_view(),
                    decals: self.decal_resources(),
                    surface_state: self.surface_state.view(),
                    cloud_shadow: full.then(|| self.clouds.shadow_map()),
                },
            );
            self.clusters = clusters;
            self.shadow_maps = shadow_maps;
        }
        post.settings = self.post.settings;
        post.debug = self.post.debug;
        post.resize(&self.device, self.width, self.height);
        let storage = self.caps.tier == Tier::Full;
        if self.objects.chunked() == storage {
            self.objects = ObjectBuffers::new(&self.device, self.object_layout(), storage, 64);
        }
        self.scene = scene;
        self.meshlet_views = meshlet_views;
        self.terrain.set_pipelines(terrain_pipelines);
        if let Some(foliage) = new_foliage {
            self.foliage = foliage;
            self.foliage_layers.reset();
        }
        self.foliage.set_pipelines(foliage_pipelines);
        self.overlay = overlay;
        self.ui = ui;
        self.post = post;
        self.camera_effects = crate::camera_effects::CameraEffectsGpu::new(
            &self.device,
            &shaders.camera_effects,
            self.caps.tier == Tier::Full,
            !self.caps.float_render_targets,
            cache,
        );
        // The upscaler's inputs are passes and per-size textures, all made again; the upscaler
        // itself keeps its history, and the post-processing made above is pointed back at the
        // upscaled texture by the next frame that draws one.
        self.upscale =
            crate::upscaling::UpscaleGpu::new(&self.device, &shaders.upscale_inputs, cache);
        // The profiles the scene has are kept; only the passes that blur by them are rebuilt.
        let profiles = self.subsurface.profiles().to_vec();
        self.subsurface =
            crate::subsurface::SubsurfaceGpu::new(&self.device, &shaders.subsurface, cache);
        for profile in profiles {
            self.subsurface.profile_index(profile);
        }
        self.environment.sky_pipeline = sky_pipeline;
        // The grooms themselves are buffers rather than pipelines and survive; what is rebuilt
        // is the passes that draw them, and the per-entity state, which the next frame makes
        // again from the groom.
        self.hair = crate::hair_pass::HairGpu::new(
            &self.device,
            &self.queue,
            &self.caps,
            &shaders.hair(),
            cache,
            !self.caps.float_render_targets,
        );
        if particle_compute.is_some() {
            self.particle_compute = particle_compute;
        } else if !self.caps.compute_shaders {
            self.particle_compute = None;
        }
        let falling = self.precipitation.frame();
        let overhead = self.clouds.frame();
        self.precipitation = precipitation;
        self.clouds = clouds;
        self.precipitation.set_frame(&self.queue, falling);
        self.clouds.set(overhead);
        // The frame group names the cloud shadow map, and the map is a new texture now.
        self.rebuild_frame_bind_group();
        tracing::info!("shaders reloaded");
        Ok(())
    }

    /// The object bind group layout the current tier uses.
    fn object_layout(&self) -> &wgpu::BindGroupLayout {
        match (&self.object_storage_layout, self.caps.tier) {
            (Some(storage), Tier::Full) => storage,
            _ => &self.object_chunk_layout,
        }
    }
}

impl Renderer {
    /// Reloads shaders when a file in the shader directory changed since the last check.
    /// Returns whether a reload was attempted; errors are logged and the old shaders stay.
    ///
    /// The watch is the main thread's; what it finds is a reload command to the frame half.
    pub fn poll_shader_changes(&mut self) -> bool {
        let ShaderSources::Directory(dir) = &self.assets.shader_sources else {
            return false;
        };
        let stamp = newest_modification(dir);
        if stamp == self.assets.shader_stamp {
            return false;
        }
        self.assets.shader_stamp = stamp;
        if let Err(error) = self.reload_shaders() {
            tracing::error!(%error, "shader reload failed; keeping the previous shaders");
        }
        true
    }

    /// The last frame's cluster light lists as the CPU bins them, with the current tier's
    /// per-cluster capacity. `None` when the frame had no point or spot lights.
    pub fn light_clusters_cpu(&self) -> Option<LightClusters> {
        let (inputs, lights) = self.frame.sync().last_cluster_inputs.as_ref()?;
        Some(crate::clustered::cpu::bin_lights(
            &inputs.all_bounds(),
            lights,
            self.frame.sync().clusters.per_cluster(),
        ))
    }

    /// The last frame's cluster light lists as the compute passes built them (Full tier
    /// only; blocks until the GPU finishes).
    pub fn light_clusters_gpu(&self) -> Option<LightClusters> {
        self.frame.sync().last_cluster_inputs.as_ref()?;
        self.frame
            .sync()
            .clusters
            .read_lists(&self.frame.sync().device, &self.frame.sync().queue)
    }

    /// Creates a terrain with no tiles uploaded yet. Draw it by giving an entity a
    /// [`crate::TerrainRenderer`].
    pub fn create_terrain(&mut self, desc: &crate::TerrainDesc) -> Handle<crate::GpuTerrain> {
        let terrain =
            self.assets
                .terrain_factory
                .create(&self.assets.device, &self.assets.queue, desc);
        self.assets.terrains.insert(terrain)
    }

    /// Sets a terrain's layer textures, one entry per splat layer (see
    /// [`crate::TerrainLayerTextures`]). Cooked BC7 and BC5 textures stay compressed when the
    /// GPU supports it. Returns the textures that were left out because their size doesn't
    /// match the others of their kind.
    pub fn set_terrain_textures(
        &mut self,
        terrain: Handle<crate::GpuTerrain>,
        textures: &[crate::TerrainLayerTextures<'_>],
    ) -> Vec<crate::TerrainTextureMisfit> {
        let compressed = self.assets.caps.compressed_textures;
        match self.assets.terrains.get_mut(terrain) {
            Some(gpu) => self.assets.terrain_factory.set_textures(
                &self.assets.device,
                &self.assets.queue,
                gpu,
                textures,
                compressed,
            ),
            None => Vec::new(),
        }
    }

    /// Uploads (or replaces) tile `(x, z)` of a terrain. Returns false when every slot is
    /// taken or the terrain doesn't exist.
    pub fn upload_terrain_tile(
        &mut self,
        terrain: Handle<crate::GpuTerrain>,
        x: u32,
        z: u32,
        tile: &ackee_terrain::TileData,
    ) -> bool {
        match self.assets.terrains.get_mut(terrain) {
            Some(gpu) => {
                crate::terrain::upload_tile(&mut self.assets.pending.writes, gpu, x, z, tile)
            }
            None => false,
        }
    }

    /// Writes the vertices (and their cells) inside `rect` of an uploaded tile again, for edits
    /// that change a small part of a tile. Returns false when the tile isn't uploaded.
    pub fn update_terrain_tile_region(
        &mut self,
        terrain: Handle<crate::GpuTerrain>,
        x: u32,
        z: u32,
        tile: &ackee_terrain::TileData,
        rect: ackee_terrain::TileRect,
    ) -> bool {
        match self.assets.terrains.get_mut(terrain) {
            Some(gpu) => crate::terrain::update_tile_region(
                &mut self.assets.pending.writes,
                gpu,
                x,
                z,
                tile,
                rect,
            ),
            None => false,
        }
    }

    /// Frees a tile's slot; the tile is no longer drawn. Returns whether it was uploaded.
    pub fn remove_terrain_tile(
        &mut self,
        terrain: Handle<crate::GpuTerrain>,
        x: u32,
        z: u32,
    ) -> bool {
        self.assets
            .terrains
            .get_mut(terrain)
            .is_some_and(|gpu| crate::terrain::remove_tile(gpu, x, z))
    }

    /// A terrain's GPU state (which tiles are uploaded).
    pub fn terrain(&self, terrain: Handle<crate::GpuTerrain>) -> Option<&crate::GpuTerrain> {
        self.assets.terrains.get(terrain)
    }

    pub fn destroy_terrain(&mut self, terrain: Handle<crate::GpuTerrain>) {
        self.assets.terrains.remove(terrain);
    }

    /// Creates a foliage set without instances. Draw it by giving an entity a
    /// [`crate::FoliageRenderer`]; its meshes and materials must stay alive while it draws.
    pub fn create_foliage(&mut self, desc: &crate::FoliageDesc) -> Handle<crate::GpuFoliage> {
        let set = crate::foliage::FoliageGpu::create(desc, &self.assets.meshes);
        self.assets.foliage_sets.insert(set)
    }

    /// Sets the instances (in world space) of patch `key` of a foliage set, for layer `layer`.
    /// Returns false when the set or layer doesn't exist.
    pub fn set_foliage_patch(
        &mut self,
        foliage: Handle<crate::GpuFoliage>,
        key: u64,
        layer: usize,
        instances: &[crate::FoliageInstanceDesc],
    ) -> bool {
        match self.assets.foliage_sets.get_mut(foliage) {
            Some(set) if layer < set.desc().layers.len() => {
                crate::foliage::set_patch(set, key, layer, instances);
                true
            }
            _ => false,
        }
    }

    /// Removes a patch. Returns whether it was there.
    pub fn remove_foliage_patch(&mut self, foliage: Handle<crate::GpuFoliage>, key: u64) -> bool {
        self.assets
            .foliage_sets
            .get_mut(foliage)
            .is_some_and(|set| crate::foliage::remove_patch(set, key))
    }

    /// Sets the time a foliage set sways at, in seconds, once per frame.
    ///
    /// Which way it sways and how far is the frame's own wind ([`Renderer::set_wind`]), which
    /// every set shares; a layer's `wind_strength` is what scales it per layer.
    pub fn set_foliage_wind(&mut self, foliage: Handle<crate::GpuFoliage>, seconds: f32) {
        if self.assets.foliage_sets.contains(foliage) {
            let sway = self
                .assets
                .settings
                .foliage_sway
                .entry(foliage)
                .or_default();
            crate::foliage::set_wind(sway, seconds, self.assets.settings.wind);
        }
    }

    pub fn foliage(&self, foliage: Handle<crate::GpuFoliage>) -> Option<&crate::GpuFoliage> {
        self.assets.foliage_sets.get(foliage)
    }

    pub fn destroy_foliage(&mut self, foliage: Handle<crate::GpuFoliage>) {
        self.assets.foliage_sets.remove(foliage);
        self.assets.settings.foliage_sway.remove(&foliage);
    }

    /// Draw counts from the last rendered frame.
    pub fn stats(&self) -> RenderStats {
        self.frame.published().stats
    }

    /// The size of the window or offscreen target, which is what the UI is laid out in.
    pub fn size(&self) -> (u32, u32) {
        self.assets.output_size
    }

    /// The size the scene is rendered at, before the composite scales it to [`Renderer::size`].
    pub fn render_size(&self) -> (u32, u32) {
        (self.frame.published().width, self.frame.published().height)
    }

    /// Render size over output size, along each axis: dynamic resolution's while it runs
    /// ([`Renderer::dynamic_resolution_running`]), the upscaler's while one draws (the
    /// horizontal ratio of NGX's recommended size while DLSS draws at it), and the one
    /// [`Renderer::set_render_scale`] last set otherwise.
    pub fn render_scale(&self) -> f32 {
        self.frame.published().render_scale
    }
}

impl RenderFrame {
    /// See [`Renderer::render_scale`].
    pub fn render_scale(&self) -> f32 {
        if let Some(scale) = self.dynamic.scale() {
            scale
        } else if self.dlss_sized {
            self.width as f32 / self.output_width.max(1) as f32
        } else if self.upscale_mode() {
            self.upscale_scale
        } else {
            self.render_scale
        }
    }

    /// Whether an upscaling mode sets the render scale: a temporal upscaler draws
    /// ([`Renderer::upscaling`]), or FSR 1 stands in for one ([`Renderer::spatial_upscaling`]).
    fn upscale_mode(&self) -> bool {
        self.post.settings.anti_aliasing.upscales()
    }
}

impl Renderer {
    /// Renders the scene at a fraction (or a multiple) of the output's size. The composite
    /// scales it to the output with a linear filter and the UI is drawn after, at the output's
    /// size. Clamped to 0.25..=2. Debug lines are not drawn at any scale but 1: they test
    /// against the scene's depth buffer, which is no longer the output's size.
    ///
    /// While an upscaling mode is chosen ([`AntiAliasing::upscales`]) this sets the scale it
    /// draws at instead, over what its quality mode chose (and over NGX's recommended size,
    /// for DLSS), and no higher than 1: an upscaler reconstructs the output from below it. The
    /// scale without one is kept for when it is turned off.
    ///
    /// While dynamic resolution runs, the scale set here is stored and waits: the controller
    /// chooses the scale until it stops ([`Renderer::set_dynamic_resolution`]).
    pub fn set_render_scale(&mut self, scale: f32) {
        let scale = if scale.is_finite() {
            scale.clamp(0.25, 2.0)
        } else {
            1.0
        };
        let asked = &mut self.assets.settings.render_scale;
        if self.assets.settings.post.anti_aliasing.upscales() {
            let scale = scale.min(1.0);
            if scale == asked.upscale && asked.upscale_by_name {
                return;
            }
            asked.upscale = scale;
            asked.upscale_by_name = true;
        } else {
            if scale == asked.scale {
                return;
            }
            asked.scale = scale;
        }
        self.apply_sizing();
    }

    /// Brings the frame half's post settings, render scales and DLSS switch up to what was
    /// asked for, doing what each change needs: the histories a new mode or reflection path
    /// cannot reproject start over, the fallbacks are said, and the render size is worked out
    /// again where an upscaler, a scale or DLSS moved it, which resizes the post chain -- or,
    /// where only the post settings changed, the post chain is made again at the size it has.
    /// Nothing is done where nothing changed.
    fn apply_sizing(&mut self) {
        let FrameSettings {
            post: settings,
            render_scale: asked,
            dlss,
            dlss_model,
            ..
        } = self.assets.settings;
        if let Some(frame) = self.frame.eager() {
            frame.apply_sizing_from(settings, asked, dlss, dlss_model);
        }
    }
}

impl RenderFrame {
    fn apply_sizing_from(
        &mut self,
        settings: crate::post::PostSettings,
        asked: RenderScale,
        dlss: bool,
        dlss_model: ackee_upscale::dlss::DlssModel,
    ) {
        self.dlss_model = dlss_model;
        let previous = self.post.settings;
        let post_changed = settings != previous;
        let scale_changed = asked
            != RenderScale {
                scale: self.render_scale,
                upscale: self.upscale_scale,
                upscale_by_name: self.upscale_scale_by_name,
            };
        let dlss_changed = dlss != self.dlss_enabled;
        if !(post_changed || scale_changed || dlss_changed) {
            return;
        }
        if settings.anti_aliasing != previous.anti_aliasing {
            self.screen_space.reset_history();
        }
        if settings.reflections != previous.reflections
            && let Some(traced) = self.ray_reflections.as_mut()
        {
            traced.reset_history();
        }
        self.render_scale = asked.scale;
        self.upscale_scale = asked.upscale;
        self.upscale_scale_by_name = asked.upscale_by_name;
        self.dlss_enabled = dlss;
        self.post.settings = settings;
        let mut resize = scale_changed;
        if dlss_changed && settings.anti_aliasing == AntiAliasing::Dlss {
            // The upscaler in use is the other one now, and so may be the render size.
            self.log_upscale_fallback(AntiAliasing::Dlss);
            resize = true;
        }
        if post_changed && (settings.anti_aliasing.upscales() || previous.anti_aliasing.upscales())
        {
            // Into or out of an upscaler, the render size may move with it, and that resizes
            // the post-processing on its own.
            self.log_upscale_fallback(settings.anti_aliasing);
            resize = true;
        }
        let resized = resize && self.apply_render_size();
        if post_changed && !resized {
            self.post.resize(&self.device, self.width, self.height);
        }
    }

    /// Works the render size out from the output's and the scale in force (or NGX's
    /// recommendation while DLSS draws), and resizes what is sized by it. Everything but the
    /// post chain sizes itself on the frame it is next used. Returns whether the size changed.
    fn apply_render_size(&mut self) -> bool {
        let recommended = self.dlss_recommended_size();
        self.dlss_sized = recommended.is_some();
        let (width, height) = match recommended {
            Some([width, height]) => (width.clamp(1, 16384), height.clamp(1, 16384)),
            None => self.size_at(self.render_scale()),
        };
        if (width, height) == (self.width, self.height) {
            return false;
        }
        self.width = width;
        self.height = height;
        self.post.resize(&self.device, width, height);
        true
    }

    /// The render size at `scale` of the output's. While dynamic resolution runs and DLSS
    /// draws, each side is kept inside the range NGX evaluates the quality mode at without
    /// recreating its feature.
    fn size_at(&self, scale: f32) -> (u32, u32) {
        let scaled = |v: u32| ((v as f32 * scale).round() as u32).clamp(1, 16384);
        let (width, height) = (scaled(self.output_width), scaled(self.output_height));
        match (self.dynamic.scale(), self.dynamic.dlss_range) {
            (Some(_), Some((min, max))) => {
                (width.clamp(min[0], max[0]), height.clamp(min[1], max[1]))
            }
            _ => (width, height),
        }
    }

    /// The render size NGX recommends for the output and the quality mode, while DLSS draws
    /// and neither a scale set by name nor dynamic resolution chooses it; `None` otherwise,
    /// and where NGX has no recommendation. Makes the upscaler if it is not made yet, since
    /// the recommendation is its to give.
    fn dlss_recommended_size(&mut self) -> Option<[u32; 2]> {
        if !self.upscaling()
            || self.post.settings.anti_aliasing != AntiAliasing::Dlss
            || self.upscale_scale_by_name
            || self.dynamic.controller.is_some()
            || !self.dlss()
        {
            return None;
        }
        self.ensure_upscaler();
        let key = (
            [self.output_width, self.output_height],
            self.post.settings.upscaler_quality,
        );
        if let Some((cached, size)) = self.dlss_recommended
            && cached == key
        {
            return size;
        }
        let slot = self
            .upscaler
            .get_mut()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some((_, ActiveUpscaler::Dlss(dlss))) = slot.as_ref() else {
            // DLSS could not start after all: the portable FSR draws, at its own scale.
            return None;
        };
        let size = dlss.optimal_render_size(key.0, key.1);
        self.dlss_recommended = Some((key, size));
        size
    }

    /// Whether this device can run a temporal upscaler at all: the Full tier, with the compute
    /// the portable FSR is written in and the 32-bit float depth every upscaler reads.
    fn upscaling_supported(&self) -> bool {
        self.caps.tier == Tier::Full && self.caps.compute_shaders && self.caps.float_render_targets
    }
}

impl Renderer {
    /// Whether a temporal upscaler draws the frames: one is asked for and the device can run
    /// one. On a device that cannot, [`AntiAliasing::Fsr`] and [`AntiAliasing::Dlss`] draw
    /// with TAA at the render size and FSR 1 ([`Renderer::spatial_upscaling`]).
    pub fn upscaling(&self) -> bool {
        self.frame.published().upscaling
    }
}

impl RenderFrame {
    /// See [`Renderer::upscaling`].
    pub fn upscaling(&self) -> bool {
        self.upscale_mode() && self.upscaling_supported()
    }
}

impl Renderer {
    /// Whether an upscaling mode is drawn with FSR 1 in place of a temporal upscaler: on the
    /// Downlevel tier, and on a Full-tier device without what the temporal ones need. TAA
    /// resolves at the render size, the quality mode sets that size as it does for the others,
    /// and FSR 1's EASU and RCAS take the tonemapped frame to the output's size where the
    /// composite would stretch it. No history, no compute: it fits the WebGL2-class budget.
    pub fn spatial_upscaling(&self) -> bool {
        self.frame.published().spatial_upscaling
    }
}

impl RenderFrame {
    /// See [`Renderer::spatial_upscaling`].
    pub fn spatial_upscaling(&self) -> bool {
        self.upscale_mode() && !self.upscaling_supported()
    }
}

impl Renderer {
    /// Whether `mode` runs as itself here rather than falling back.
    ///
    /// The three that are not upscalers always do. FSR does everywhere too: the portable
    /// FSR 3.1 on a device that can run a temporal upscaler, and FSR 1 (with TAA at the render
    /// size) on every other, so a menu can offer it on any machine. DLSS runs where the device
    /// can drive it ([`RenderCaps::dlss`], and [`Renderer::set_dlss`] on top); asking for it
    /// elsewhere draws with FSR.
    pub fn upscaler_available(&self, mode: AntiAliasing) -> bool {
        self.frame.published().upscaler_available(mode)
    }
}

impl RenderFrame {
    /// See [`Renderer::upscaler_available`].
    pub fn upscaler_available(&self, mode: AntiAliasing) -> bool {
        match mode {
            AntiAliasing::None | AntiAliasing::Fxaa | AntiAliasing::Taa => true,
            AntiAliasing::Fsr => true,
            AntiAliasing::Dlss => self.upscaling_supported() && self.dlss(),
        }
    }
}

impl Renderer {
    /// The name of the temporal upscaler drawing the frames (`"fsr3"`, `"dlss"`, or
    /// `"bilinear"` after one failed), or `None` while none is. FSR 1 is not a temporal
    /// upscaler and is not named here.
    pub fn active_upscaler(&self) -> Option<&'static str> {
        if !self.upscaling() {
            return None;
        }
        self.frame.published().active_upscaler
    }
}

impl RenderFrame {
    /// Makes the upscaler for the mode asked for, if the one there was made for another mode
    /// or DLSS has come or gone beneath it. Returns whether it made one.
    fn ensure_upscaler(&mut self) -> bool {
        let mode = self.post.settings.anti_aliasing;
        let wants_dlss = mode == AntiAliasing::Dlss && self.upscaler_available(mode);
        let current = self
            .upscaler
            .get_mut()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if current.as_ref().is_some_and(|(made_for, upscaler)| {
            *made_for == mode
                && (matches!(upscaler, ActiveUpscaler::Failed(_))
                    || matches!(upscaler, ActiveUpscaler::Dlss(_)) == wants_dlss)
        }) {
            return false;
        }
        let upscaler = self.make_upscaler(mode);
        self.dlss_recommended = None;
        self.upscaler_fresh = true;
        *self
            .upscaler
            .get_mut()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some((mode, upscaler));
        true
    }

    /// The upscaler for `mode`: the one step where the choice between them is made.
    ///
    /// DLSS where [`Renderer::upscaler_available`] says it runs, and the portable FSR (the
    /// FSR 3.1 port in `ackee_upscale::fsr3`) for FSR and wherever DLSS does not. The portable
    /// FSR is our shader and our history, so a frame drawn twice is the same frame twice.
    ///
    /// [`RenderCaps::dlss`] is answered without starting NGX, so DLSS can still turn out not to
    /// run here (an old driver, no `nvngx_dlss.dll`): that is said once in the log, the axis
    /// goes off for good, and the portable FSR draws.
    fn make_upscaler(&mut self, mode: AntiAliasing) -> ActiveUpscaler {
        debug_assert!(mode.upscales(), "only an upscaling mode makes an upscaler");
        if mode == AntiAliasing::Dlss && self.upscaler_available(mode) {
            match ackee_upscale::dlss::Dlss::new(&self.device, &self.queue) {
                Ok(mut dlss) => {
                    dlss.set_quality(self.post.settings.upscaler_quality);
                    dlss.set_model(self.dlss_model);
                    tracing::info!(backend = ?dlss.backend(), "DLSS draws the frames");
                    return ActiveUpscaler::Dlss(Box::new(dlss));
                }
                Err(error) => {
                    tracing::warn!(
                        reason = crate::caps::why(&error),
                        "DLSS could not start; drawing with the portable FSR"
                    );
                    self.caps.dlss = false;
                    self.detected_caps.dlss = false;
                    self.info.dlss = false;
                }
            }
        }
        ActiveUpscaler::Other(Box::new(ackee_upscale::fsr3::Fsr3::new(&self.device)))
    }
}

impl Renderer {
    /// Whether DLSS Ray Reconstruction can denoise the traced reflections here: DLSS draws
    /// ([`Renderer::upscaler_available`]), the device traces ([`Renderer::ray_tracing`]) and
    /// has [`RenderCaps::ray_reconstruction`]. What `upscaler_available_ray_reconstruction` says
    /// by name. Whether a frame uses it also takes [`crate::PostSettings::ray_reconstruction`],
    /// [`AntiAliasing::Dlss`] and reflections traced that frame.
    pub fn ray_reconstruction_available(&self) -> bool {
        self.frame.published().ray_reconstruction_available
    }
}

impl RenderFrame {
    /// See [`Renderer::ray_reconstruction_available`].
    pub fn ray_reconstruction_available(&self) -> bool {
        self.upscaler_available(AntiAliasing::Dlss)
            && self.ray_tracing()
            && self.caps.ray_reconstruction
    }
}

impl Renderer {
    /// Whether the last frame was denoised and upscaled by DLSS Ray Reconstruction.
    pub fn ray_reconstruction_active(&self) -> bool {
        self.frame.published().ray_reconstructed
    }

    /// Whether the last frame went to the GPU in more than one submission because its upscaler
    /// or frame generator submitted the encoder it was handed: DLSS on its older path (an
    /// `ackee_ngx.dll` older than interface 6 on D3D12, or `ACKEE_DLSS_SPLICE=off`). Since 28e
    /// DLSS splices its work into the frame and this is `false`.
    pub fn frame_submitted_early(&self) -> bool {
        self.frame.published().submitted_early
    }

    /// The Ray Reconstruction guides the last frame that drew with it wrote, read back at the
    /// render size; `None` before any has. Blocks on the GPU: for tests and tools.
    pub fn read_ray_reconstruction_guides(
        &self,
    ) -> Result<Option<crate::RayReconstructionGuideImages>, RenderError> {
        let Some(textures) = self
            .frame
            .sync()
            .ray_reconstruction_guides
            .as_ref()
            .and_then(crate::ray_reconstruction::RayReconstructionGuides::textures)
        else {
            return Ok(None);
        };
        // These three are four bytes a texel, which is what the readback copies; the motion,
        // two floats a texel, has a readback of its own.
        let hit = read_texture(
            &self.frame.sync().device,
            &self.frame.sync().queue,
            textures.hit_distance,
        )?;
        let specular_motion = self
            .frame
            .sync()
            .ray_reconstruction_guides
            .as_ref()
            .map(|guides| {
                guides.read_specular_motion(&self.frame.sync().device, &self.frame.sync().queue)
            })
            .transpose()?
            .flatten()
            .unwrap_or_default();
        Ok(Some(crate::RayReconstructionGuideImages {
            diffuse_albedo: read_texture(
                &self.frame.sync().device,
                &self.frame.sync().queue,
                textures.diffuse_albedo,
            )?,
            specular_albedo: read_texture(
                &self.frame.sync().device,
                &self.frame.sync().queue,
                textures.specular_albedo,
            )?,
            hit_distance: hit
                .rgba8
                .as_chunks::<4>()
                .0
                .iter()
                .map(|bytes| f32::from_le_bytes(*bytes))
                .collect(),
            specular_motion,
        }))
    }

    /// Whether anything of Ray Reconstruction has been made on this renderer: the NGX feature,
    /// its guide pass and targets, or the pre-pass's guide pipelines. None of it is until a
    /// frame draws with it.
    pub fn ray_reconstruction_resources(&self) -> bool {
        self.frame.sync().ray_reconstruction_guides.is_some()
            || self.frame.sync().screen_space.has_guide_pipelines()
            || self
                .frame
                .sync()
                .meshlet_views
                .as_ref()
                .is_some_and(|views| views.guide_motion.is_some())
            || self
                .frame
                .sync()
                .ray_reconstruction
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .is_some()
    }
}

impl RenderFrame {
    /// Whether this frame, whose reflections are traced, is denoised by Ray Reconstruction; and
    /// if so, everything it needs is made. The conditions are those of
    /// [`Renderer::ray_reconstruction_available`], the setting, DLSS actually drawing (not
    /// the FSR it fell back to), and Ray Reconstruction having started on this device. A
    /// device where it cannot start, or where it failed a frame, says so once and keeps Super
    /// Resolution and the engine's denoiser from then on.
    fn ray_reconstruction_frame(&mut self) -> bool {
        let settings = self.post.settings;
        if !(self.upscaling()
            && settings.anti_aliasing == AntiAliasing::Dlss
            && settings.ray_reconstruction
            && self.ray_reconstruction_available())
        {
            return false;
        }
        if self
            .ray_reconstruction_failed
            .swap(false, std::sync::atomic::Ordering::Relaxed)
        {
            self.give_up_ray_reconstruction("it failed a frame");
            return false;
        }
        let dlss_draws = matches!(
            self.upscaler
                .get_mut()
                .unwrap_or_else(|poisoned| poisoned.into_inner()),
            Some((_, ActiveUpscaler::Dlss(_)))
        );
        if !dlss_draws {
            return false;
        }
        let limits = self.device.limits();
        if limits.max_color_attachments < GUIDE_PRE_PASS_TARGETS
            || limits.max_color_attachment_bytes_per_sample < GUIDE_PRE_PASS_BYTES
        {
            self.give_up_ray_reconstruction(
                "the device takes fewer colour targets than the pre-pass writes its guides into",
            );
            return false;
        }
        let slot = self
            .ray_reconstruction
            .get_mut()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if slot.is_none() {
            match ackee_upscale::dlss::DlssRayReconstruction::new(&self.device, &self.queue) {
                Ok(rr) => {
                    tracing::info!(
                        backend = ?rr.backend(),
                        "DLSS Ray Reconstruction denoises the traced reflections"
                    );
                    *slot = Some(Box::new(rr));
                }
                Err(error) => {
                    let reason = crate::caps::why(&error);
                    self.give_up_ray_reconstruction(&reason);
                    return false;
                }
            }
        }
        if let Some(rr) = slot.as_mut() {
            rr.set_quality(settings.upscaler_quality);
        }
        // The guide pass and the pre-pass permutation, from the shaders in force.
        let defines = shader_defines(&self.caps);
        let cache = self.pipeline_cache.as_ref().map(|file| &file.cache);
        if self.ray_reconstruction_guides.is_none() {
            match self
                .shader_sources
                .build("ray_reconstruction.wgsl", &defines)
            {
                Ok(source) => {
                    self.ray_reconstruction_guides =
                        Some(crate::ray_reconstruction::RayReconstructionGuides::new(
                            &self.device,
                            &source,
                            cache,
                        ));
                }
                Err(error) => {
                    tracing::error!(%error, "the Ray Reconstruction guide shader does not build");
                    return false;
                }
            }
        }
        if !self.screen_space.has_guide_pipelines() {
            let mut guide_defines = defines.clone();
            guide_defines.push("RR_GUIDES");
            match self.shader_sources.build("motion.wgsl", &guide_defines) {
                Ok(source) => self.screen_space.ensure_guide_pipelines(
                    &self.device,
                    &source,
                    &self.material_layout,
                    &motion_vertex_layouts(),
                    cache,
                ),
                Err(error) => {
                    tracing::error!(%error, "the pre-pass with Ray Reconstruction's guides does not build");
                    return false;
                }
            }
        }
        if let Some(views) = self
            .meshlet_views
            .as_mut()
            .filter(|views| views.guide_motion.is_none())
        {
            let mut guide_defines = defines.clone();
            guide_defines.push("RR_GUIDES");
            match self
                .shader_sources
                .build("meshlet_motion.wgsl", &guide_defines)
            {
                Ok(source) => views.ensure_guides(
                    &self.device,
                    &source,
                    &crate::screen_space::guide_motion_targets(self.screen_space.packed_depth()),
                    cache,
                ),
                Err(error) => {
                    tracing::error!(%error, "the meshlet pre-pass with Ray Reconstruction's guides does not build");
                    return false;
                }
            }
        }
        if let Some(guides) = self.ray_reconstruction_guides.as_mut() {
            guides.ensure_targets(&self.device, self.width, self.height);
        }
        true
    }

    /// The outline pass for this frame: its pipeline the first time it is wanted, its uniform,
    /// and its bind group over the pre-pass's depth and normals.
    ///
    /// The ink is worked out here once a frame -- the colour asked for, with the tonemapper and
    /// the white balance undone -- because the curve can change with the grade and the
    /// exposure with the camera; the shader only divides by the exposure, which it reads from
    /// the meter where the scene is metered.
    fn prepare_outline(
        &mut self,
        settings: &crate::toon::OutlineSettings,
        projection: Mat4,
        view_proj: Mat4,
    ) {
        if self.outline_gpu.is_none() {
            let defines = shader_defines(&self.caps);
            let source = match self.shader_sources.build("outline.wgsl", &defines) {
                Ok(source) => source,
                Err(error) => {
                    tracing::error!(%error, "the outline shader does not build");
                    return;
                }
            };
            let frame_layout = match (&self.frame_layout_full, self.caps.tier == Tier::Full) {
                (Some(layout), true) => layout,
                _ => &self.frame_layout_downlevel,
            };
            let cache = self.pipeline_cache.as_ref().map(|file| &file.cache);
            self.outline_gpu = Some(crate::toon::OutlineGpu::new(
                &self.device,
                frame_layout,
                &source,
                cache,
            ));
        }
        let post = &self.post;
        let exposure = post
            .settings
            .exposure
            .multiplier(self.frame_camera_physical.as_ref());
        let ink = crate::toon::ink(settings, post.settings.tonemapping, &post.grading);
        let uniform = crate::toon::OutlineUniform::new(
            settings,
            projection,
            view_proj,
            ink,
            post.settings.exposure.is_metered(),
            exposure,
            (self.width, self.height),
        );
        if let Some(gpu) = self.outline_gpu.as_mut() {
            gpu.prepare(
                &self.device,
                &self.queue,
                &uniform,
                self.screen_space.generation,
                self.screen_space.depth_view(),
                self.screen_space.normal_view(),
                &post.exposure.result_view,
                // The pre-pass's opacity marks (its scatter target's alpha): where a surface
                // under an appearance override is dithered.
                self.screen_space.scatter_view(),
            );
        }
    }

    /// Turns Ray Reconstruction off for good on this renderer, saying why once, and lets its
    /// feature and guides go.
    fn give_up_ray_reconstruction(&mut self, reason: &str) {
        tracing::warn!(
            reason,
            "DLSS Ray Reconstruction could not run; traced reflections keep Super Resolution and \
             the engine's denoiser"
        );
        self.caps.ray_reconstruction = false;
        self.detected_caps.ray_reconstruction = false;
        *self
            .ray_reconstruction
            .get_mut()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
        self.ray_reconstruction_guides = None;
    }

    /// Says once in the log that an asked-for mode is drawn with another.
    fn log_upscale_fallback(&mut self, requested: AntiAliasing) {
        if !requested.upscales() {
            return;
        }
        if !self.upscaling_supported() {
            if !self.upscale_fallbacks_logged[1] {
                self.upscale_fallbacks_logged[1] = true;
                tracing::warn!(
                    requested = ?requested,
                    tier = self.caps.tier.name(),
                    "temporal upscaling needs the Full tier; drawing with TAA and FSR 1 instead"
                );
            }
        } else if !self.upscaler_available(requested) && !self.upscale_fallbacks_logged[0] {
            self.upscale_fallbacks_logged[0] = true;
            tracing::warn!(
                requested = ?requested,
                "this upscaler is not available on this machine; drawing with the portable FSR"
            );
        }
    }
}

impl Renderer {
    /// The texture mip bias every material samples with: `log2(render / output)` while an
    /// upscaler draws below the output's size, so textures are as sharp as they would be at
    /// the output's; exactly zero otherwise.
    pub fn texture_mip_bias(&self) -> f32 {
        self.frame.published().mip_bias
    }

    /// How many phases the camera's jitter cycles through: eight for TAA, and more for an
    /// upscaler the further below the output it draws ([`ackee_upscale::jitter_phases`]).
    pub fn jitter_phases(&self) -> u32 {
        if self.upscaling() {
            ackee_upscale::jitter_phases(
                self.frame.published().width,
                self.frame.published().output_width,
            )
        } else {
            crate::screen_space::JITTER_PHASES
        }
    }

    pub fn adapter(&self) -> &wgpu::Adapter {
        &self.assets.adapter
    }

    pub fn device(&self) -> &wgpu::Device {
        &self.assets.device
    }

    pub fn queue(&self) -> &wgpu::Queue {
        &self.assets.queue
    }

    /// Blocks until the GPU has finished everything submitted so far. Frame times only cover
    /// the GPU's work if each frame waits for it; games otherwise leave it to catch up.
    pub fn wait_for_gpu(&self) -> Result<(), RenderError> {
        self.assets
            .device
            .poll(wgpu::PollType::wait_indefinitely())
            .map_err(|source| RenderError::GpuWait(source.to_string()))?;
        Ok(())
    }

    /// The offscreen color target (sRGB RGBA8, sampleable), or `None` for window renderers.
    pub fn target_view(&self) -> Option<&wgpu::TextureView> {
        match &self.frame.sync().target {
            Target::Offscreen { view, .. } => Some(view),
            Target::Surface { .. } | Target::Recording { .. } => None,
        }
    }

    /// Changes whenever [`Renderer::target_view`] is replaced by a new texture (on resize).
    pub fn target_generation(&self) -> u64 {
        self.frame.published().target_generation
    }

    /// Resizes the render target. Zero sizes (minimized windows) are ignored.
    ///
    /// The main thread knows the new size at once; the target itself is the frame half's and
    /// is resized by command (`FrameCommand::Resize`).
    pub fn resize(&mut self, width: u32, height: u32) {
        if width == 0 || height == 0 || (width, height) == self.assets.output_size {
            return;
        }
        self.assets.output_size = (width, height);
        self.frame
            .command(FrameCommand::Resize { width, height })
            .expect("a resize cannot fail");
    }
}

impl RenderFrame {
    /// See [`Renderer::resize`].
    fn resize(&mut self, width: u32, height: u32) {
        if width == 0 || height == 0 || (width, height) == (self.output_width, self.output_height) {
            return;
        }
        self.output_width = width;
        self.output_height = height;
        // A real frame still waiting was drawn for the old size; the next frame draws at the
        // new one, and the generator starts over at it. One the presenting thread holds goes
        // out first, before the surface changes under it.
        self.flush_real_present();
        self.frame_generation.set_pending(false);
        match &mut self.target {
            Target::Surface { surface, config } => {
                config.width = width;
                config.height = height;
                surface.configure(&self.device, config);
            }
            Target::Offscreen { texture, view } => {
                (*texture, *view) = create_offscreen_target(&self.device, width, height);
                self.target_generation += 1;
            }
            Target::Recording {
                width: w,
                height: h,
                ..
            } => (*w, *h) = (width, height),
        }
        self.apply_render_size();
    }
}

impl RenderFrame {
    // ----- Presentation and frame generation ------------------------------------------------

    /// Whether this renderer presents what it draws: a window's, or a recording one's. Only
    /// these ever generate frames.
    fn presents(&self) -> bool {
        matches!(
            self.target,
            Target::Surface { .. } | Target::Recording { .. }
        )
    }
}

impl Renderer {
    /// Asks for frame generation, or not (`[window] frame_generation`, `frame_generation` by
    /// name). It takes effect on a renderer that presents -- a window's -- on the Full tier; any
    /// other renderer (headless runs, replays, screenshots, `ackee render`, the editor)
    /// stores it, reads it back, and draws exactly what it draws without it. See
    /// `crate::frame_generation` (in the crate's source) for what a generating frame does.
    pub fn set_frame_generation(&mut self, enabled: bool) {
        self.assets.settings.frame_generation = enabled;
        if let Some(frame) = self.frame.eager() {
            frame.frame_generation.set_enabled(enabled);
        }
    }

    /// What [`Renderer::set_frame_generation`] last set; off by default.
    pub fn frame_generation(&self) -> bool {
        self.assets.settings.frame_generation
    }

    /// Whether this renderer can generate frames: it presents (a window), draws on the Full
    /// tier with what the portable generator needs (compute and float targets), its target's
    /// format is one the generators take, it is not a browser, and no generator has failed
    /// for good on it. What `frame_generation_available` says by name.
    pub fn frame_generation_available(&self) -> bool {
        self.frame.published().frame_generation_available
    }
}

impl RenderFrame {
    /// See [`Renderer::frame_generation_available`].
    pub fn frame_generation_available(&self) -> bool {
        !cfg!(target_arch = "wasm32")
            && self.presents()
            && self.upscaling_supported()
            && crate::frame_generation::FrameGeneration::takes_format(self.color_format)
            && !self.frame_generation.failed()
    }
}

impl Renderer {
    /// The generator drawing the in-between frames (`"dlss frame generation"` or
    /// `"fsr3 frame generation"`), or `None` before one is made.
    pub fn frame_generator(&self) -> Option<&'static str> {
        self.frame.published().frame_generator
    }

    /// How many images this renderer has presented, generated ones included.
    pub fn presented_frames(&self) -> u64 {
        self.frame.published().presented_frames
    }

    /// How many of the presented images were generated frames.
    pub fn generated_frames(&self) -> u64 {
        self.frame.published().generated_frames
    }

    /// When the recent presents were (the last 65,536), oldest first, on the clock
    /// [`ackee_core::profile::now`] reads.
    pub fn present_history(
        &self,
    ) -> impl DoubleEndedIterator<Item = crate::PresentRecord> + ExactSizeIterator + '_ {
        // The whole log while the frame half is here; the last few presents while it is away.
        match self.frame.is_here() {
            true => self.frame.sync().frame_generation.log().recent(),
            false => &self.frame.published().recent_presents,
        }
        .iter()
        .copied()
    }

    /// Draws on a render thread (`true`), or here, in the call that reads the frame (`false`,
    /// the default): `[window] pipelined_rendering`, which the windowed runner turns on
    /// (Phase 23, step 5).
    ///
    /// Pipelined, [`Renderer::render_world`] reads the frame, waits for the thread to finish the
    /// frame before, and hands the new one over; the thread draws and presents it while the
    /// main thread simulates the next. So a frame is on screen one frame later, and the
    /// simulation never runs more than one frame ahead of the draw. What only the frame
    /// half knows -- the render size and scale, dynamic resolution, frame generation's log --
    /// reads back as the frame before the one being drawn left it; the settings and the
    /// commands (a resize, a shader reload) go with the next packet. Frame generation's images
    /// are presented off the thread that simulates: a window's by a thread of its own, on the
    /// GPU's times ([`crate::presentation::ReadyPacer`]), and a recording renderer's real frame
    /// by the render thread ([`crate::presentation::RealFramePacer`]).
    ///
    /// Turning it off waits for the thread's draw and stops the thread, and returns what that
    /// draw came to. Headless runs, the editor and the tests stay synchronous; on the web
    /// there is no thread and this does nothing.
    pub fn set_pipelined(&mut self, pipelined: bool) -> Result<(), RenderError> {
        #[cfg(not(target_arch = "wasm32"))]
        return self.frame.set_pipelined(pipelined);
        #[cfg(target_arch = "wasm32")]
        {
            let _ = pipelined;
            Ok(())
        }
    }

    /// Whether frames are drawn on a render thread ([`Renderer::set_pipelined`]).
    pub fn pipelined(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        return self.frame.pipelined();
        #[cfg(target_arch = "wasm32")]
        false
    }

    /// Waits for the render thread to finish the frame it is drawing and takes the frame half
    /// back, so what reads it here and now (GPU read-backs, the tests' switches) can; the next
    /// frame hands it over again. Returns what the draw came to. Nothing to wait for on a
    /// synchronous renderer.
    pub fn finish_drawing(&mut self) -> Result<(), RenderError> {
        self.frame.take_back();
        self.frame.failed.take().map_or(Ok(()), Err)
    }

    /// Whether a real frame is drawn and waits to be presented after the generated frame
    /// before it ([`Renderer::present_pending`]).
    pub fn has_pending_present(&self) -> bool {
        self.frame.published().pending_present
    }

    /// Presents the real frame a generating frame left waiting, if there is one: the caller
    /// paces it after the generated frame (the windowed runner waits for half a frame
    /// without vsync). A frame that starts with one still waiting presents it first, so it
    /// is never lost, only shown late. Returns whether one was presented.
    pub fn present_pending(&mut self) -> Result<bool, RenderError> {
        self.frame.sync_mut().present_pending()
    }
}

impl RenderFrame {
    /// See [`Renderer::present_pending`].
    pub fn present_pending(&mut self) -> Result<bool, RenderError> {
        if !self.frame_generation.pending() {
            return Ok(false);
        }
        self.frame_generation.set_pending(false);
        let Some(acquired) = self.acquire()? else {
            return Ok(false);
        };
        let view = acquired.texture().create_view(&Default::default());
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("ackee frame generation real frame"),
            });
        self.frame_generation.record_real(&mut encoder, &view);
        self.queue.submit([encoder.finish()]);
        self.present(acquired, false)?;
        Ok(true)
    }
}

impl Renderer {
    /// The images a recording renderer ([`Renderer::recording`]) presented since this was
    /// last asked, in the order they were presented. Empty for every other renderer.
    pub fn take_presented_images(&mut self) -> Vec<crate::PresentedImage> {
        match &mut self.frame.sync_mut().target {
            Target::Recording { images, .. } => std::mem::take(images),
            _ => Vec::new(),
        }
    }

    // ----- V-Sync and the frame rate limit ---------------------------------------------------

    /// Asks for a V-Sync mode (`vsync` and `vsync_mode` by name, `[window] vsync` to start
    /// with). A window's surface takes the present mode at once, without losing anything it
    /// holds: the first of [`VsyncMode::preferences`](crate::VsyncMode::preferences) it offers
    /// (FIFO where it offers none of them). Any other renderer stores the mode and reads it
    /// back. See [`crate::presentation`].
    ///
    /// The surface is reconfigured here rather than at the next frame because nothing holds
    /// one of its textures between frames: a frame acquires, draws and presents inside
    /// [`Renderer::render_world`], and a real frame frame generation leaves waiting is kept in
    /// the generator's own texture until [`Renderer::present_pending`] acquires again.
    pub fn set_vsync_mode(&mut self, mode: crate::VsyncMode) {
        self.assets.settings.vsync = mode;
        if let Some(frame) = self.frame.eager() {
            frame.apply_vsync_mode(mode);
        }
    }
}

impl RenderFrame {
    /// The window's surface takes the present mode for `mode`, where it is not what it has.
    fn apply_vsync_mode(&mut self, mode: crate::VsyncMode) {
        self.vsync_mode = mode;
        let present_mode = mode.choose(&self.present_modes);
        if matches!(&self.target, Target::Surface { config, .. } if config.present_mode != present_mode)
        {
            self.flush_real_present();
        }
        if let Target::Surface { surface, config } = &mut self.target
            && config.present_mode != present_mode
        {
            tracing::info!(?mode, from = ?config.present_mode, to = ?present_mode, "V-Sync");
            config.present_mode = present_mode;
            surface.configure(&self.device, config);
        }
    }
}

impl Renderer {
    /// What [`Renderer::set_vsync_mode`] last asked for; [`VsyncMode::On`](crate::VsyncMode)
    /// by default.
    pub fn vsync_mode(&self) -> crate::VsyncMode {
        self.assets.settings.vsync
    }

    /// The present mode the window's surface uses, or `None` for a renderer without one
    /// (headless, recording, the editor's viewports).
    pub fn present_mode(&self) -> Option<wgpu::PresentMode> {
        self.frame.published().present_mode
    }

    /// The present modes the window's surface offers; empty without one.
    pub fn supported_present_modes(&self) -> &[wgpu::PresentMode] {
        &self.frame.published().present_modes
    }

    /// Asks for a frame rate limit in frames a second, 0 for none (`frame_rate_limit` by name).
    /// Negative and non-finite values are taken as 0. Only the windowed runner acts on it --
    /// it paces the *rendered* frames, so with frame generation twice as many are presented --
    /// and every other renderer stores it and reads it back.
    pub fn set_frame_rate_limit(&mut self, fps: f32) {
        self.assets.frame_rate_limit = if fps.is_finite() { fps.max(0.0) } else { 0.0 };
    }

    /// What [`Renderer::set_frame_rate_limit`] last set; 0, no limit, by default.
    pub fn frame_rate_limit(&self) -> f32 {
        self.assets.frame_rate_limit
    }

    /// The refresh rate of the display the window is on, in hertz, as the windowed runner last
    /// said; 0 where nobody has said (headless, or a platform that does not know).
    pub fn set_display_refresh_rate(&mut self, hz: f32) {
        self.assets.display_refresh_rate = if hz.is_finite() { hz.max(0.0) } else { 0.0 };
    }

    /// See [`Renderer::set_display_refresh_rate`].
    pub fn display_refresh_rate(&self) -> f32 {
        self.assets.display_refresh_rate
    }

    // ----- Dynamic resolution ------------------------------------------------------------

    /// Asks for dynamic resolution, or not (`[window] dynamic_resolution`, `dynamic_resolution`
    /// by name). It runs on a renderer that presents -- a window's -- and has not been held
    /// ([`Renderer::hold_dynamic_resolution`]): the render scale then moves between the
    /// bounds of [`Renderer::dynamic_resolution_settings`] to hold its frame budget, while the
    /// output size stays where it is ([`crate::dynamic_resolution`]). Any other renderer
    /// (headless runs, screenshots, captures, parity, `ackee render`, the editor) stores it,
    /// reads it back, and draws at the scale it draws at without it. Off by default.
    pub fn set_dynamic_resolution(&mut self, enabled: bool) {
        self.assets.settings.dynamic.enabled = enabled;
        if let Some(frame) = self.frame.eager() {
            frame.apply_dynamic_request(self.assets.settings.dynamic);
        }
    }

    /// What [`Renderer::set_dynamic_resolution`] last set.
    pub fn dynamic_resolution(&self) -> bool {
        self.assets.settings.dynamic.enabled
    }
}

impl RenderFrame {
    /// The frame half's controller takes what was asked for; it starts, stops and sizes the
    /// frame at the next draw.
    fn apply_dynamic_request(&mut self, request: DynamicRequest) {
        self.dynamic.enabled = request.enabled;
        self.dynamic.settings = request.settings;
        self.dynamic.held = request.held;
    }
}

impl Renderer {
    /// Sets dynamic resolution's frame budget and bounds, sanitized
    /// ([`DynamicResolution::sanitized`](crate::DynamicResolution::sanitized)). Kept while
    /// it is off. While an upscaler draws, the upper bound is at most 1; while DLSS does, the
    /// bounds are also kept inside the range NGX evaluates the quality mode at.
    pub fn set_dynamic_resolution_settings(&mut self, settings: crate::DynamicResolution) {
        self.assets.settings.dynamic.settings = settings.sanitized();
        if let Some(frame) = self.frame.eager() {
            frame.apply_dynamic_request(self.assets.settings.dynamic);
        }
    }

    /// The frame budget and bounds dynamic resolution holds to.
    pub fn dynamic_resolution_settings(&self) -> crate::DynamicResolution {
        self.assets.settings.dynamic.settings
    }

    /// Holds the scale although this renderer presents: the windowed runner does this for a
    /// run that must reproduce itself (a replay, on a fixed time step), which then draws at
    /// the scale it would draw at with dynamic resolution off.
    pub fn hold_dynamic_resolution(&mut self, held: bool) {
        self.assets.settings.dynamic.held = held;
        if let Some(frame) = self.frame.eager() {
            frame.apply_dynamic_request(self.assets.settings.dynamic);
        }
    }

    /// Whether the controller is choosing the render scale: dynamic resolution is asked for,
    /// this renderer presents and is not held, and a frame has been drawn since.
    pub fn dynamic_resolution_running(&self) -> bool {
        self.frame.published().dynamic_running
    }

    /// The render scale in use: the render width over the output width while dynamic
    /// resolution runs, and [`Renderer::render_scale`] otherwise. What
    /// `dynamic_resolution_scale` reads by name.
    pub fn dynamic_resolution_scale(&self) -> f32 {
        match self.frame.published().dynamic_running {
            true => {
                self.frame.published().width as f32
                    / self.frame.published().output_width.max(1) as f32
            }
            false => self.render_scale(),
        }
    }

    /// How the frames are timed while dynamic resolution runs; `None` while it does not.
    pub fn dynamic_resolution_timing(&self) -> Option<crate::FrameTiming> {
        self.frame.published().dynamic_timing
    }

    /// How many times dynamic resolution has changed the scale since it started running.
    pub fn dynamic_resolution_changes(&self) -> u64 {
        self.frame.published().dynamic_changes
    }

    /// The last frame time dynamic resolution measured, in milliseconds (see
    /// [`Renderer::dynamic_resolution_timing`] for what was measured).
    pub fn frame_time_ms(&self) -> Option<f32> {
        self.frame.published().frame_time_ms
    }

    /// Replaces the GPU's frame times with `source`'s, for tests and tools: after each frame
    /// dynamic resolution asks it how long a frame at that render size took, and the next frame
    /// takes the answer as if the GPU had given it. `None` goes back to measuring.
    pub fn set_frame_time_source(
        &mut self,
        source: Option<crate::dynamic_resolution::FrameTimeSource>,
    ) {
        self.frame.sync_mut().dynamic.source = source;
        self.frame.sync_mut().dynamic.injected.clear();
    }

    /// How many upscaled frames have started the upscaler's history over: the first, a cut, a
    /// new mode, quality or output size, or a render size that no longer fits the textures.
    /// A render size changed by dynamic resolution inside them does not count.
    pub fn upscaler_resets(&self) -> u64 {
        self.frame.published().upscaler_resets
    }
}

impl RenderFrame {
    /// Whether dynamic resolution should run on this renderer now.
    fn dynamic_resolution_wanted(&self) -> bool {
        !cfg!(target_arch = "wasm32")
            && self.dynamic.enabled
            && !self.dynamic.held
            && self.presents()
    }

    /// The bounds the controller keeps to: the setting's, at most 1 while an upscaling mode
    /// is chosen, and inside NGX's range while DLSS draws.
    fn dynamic_bounds(&self) -> (f32, f32) {
        let settings = self.dynamic.settings.sanitized();
        let (mut lower, mut upper) = (settings.min, settings.max);
        if self.upscale_mode() {
            upper = upper.min(1.0);
            lower = lower.min(upper);
        }
        if let Some((min, max)) = self.dynamic.dlss_range {
            let (width, height) = (
                self.output_width.max(1) as f32,
                self.output_height.max(1) as f32,
            );
            let low = (min[0] as f32 / width).max(min[1] as f32 / height);
            let high = (max[0] as f32 / width).min(max[1] as f32 / height).max(low);
            upper = upper.clamp(low, high);
            lower = lower.clamp(low, high).min(upper);
        }
        (lower, upper)
    }

    /// NGX's range of render sizes for the quality mode at the output, while DLSS draws.
    fn dlss_dynamic_range(&mut self) -> Option<([u32; 2], [u32; 2])> {
        if !self.upscaling() || self.post.settings.anti_aliasing != AntiAliasing::Dlss {
            return None;
        }
        let key = (
            [self.output_width, self.output_height],
            self.post.settings.upscaler_quality,
        );
        if let Some((cached, range)) = self.dynamic.dlss_range_cache
            && cached == key
        {
            return range;
        }
        let slot = self
            .upscaler
            .get_mut()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some((_, ActiveUpscaler::Dlss(dlss))) = slot.as_ref() else {
            return None;
        };
        let range = dlss.render_size_range(key.0, key.1);
        self.dynamic.dlss_range_cache = Some((key, range));
        range
    }

    /// Runs dynamic resolution for the frame about to be drawn: starts or stops the
    /// controller, hands it the measurements that have arrived, and sizes the frame at the
    /// scale it chose. Does nothing at all while dynamic resolution is off, which is what
    /// keeps every other frame as it was.
    fn step_dynamic_resolution(&mut self) {
        if !self.dynamic_resolution_wanted() {
            self.dynamic.last_draw = None;
            self.dynamic.dlss_range = None;
            if self.dynamic.controller.take().is_some() {
                // Back to the fixed scale: the quality mode's, or the one set by name.
                self.apply_render_size();
            }
            return;
        }
        let now = ackee_core::profile::now();
        if !std::mem::replace(&mut self.dynamic.timer_tried, true) {
            self.dynamic.timer =
                crate::dynamic_resolution::FrameTimer::new(&self.device, &self.queue);
            if self.dynamic.timer.is_none() {
                tracing::warn!(
                    "dynamic resolution: this device has no timestamps inside encoders, so the \
                     CPU's frame interval stands in for the GPU's frame time"
                );
            }
        }
        self.dynamic.dlss_range = self.dlss_dynamic_range();
        let (lower, upper) = self.dynamic_bounds();
        let budget = self.dynamic.settings.sanitized().budget_ms;
        let mut samples = std::mem::take(&mut self.dynamic.injected);
        if self.dynamic.source.is_none() {
            match self.dynamic.timer.as_mut() {
                Some(timer) => samples.extend(timer.collect(&self.device)),
                None => {
                    if let Some((at, scale)) = self.dynamic.last_draw
                        && let Some(interval) = now.checked_sub(at)
                    {
                        samples.push((scale, interval.as_secs_f32() * 1000.0));
                    }
                }
            }
        }
        let state = &mut self.dynamic;
        let controller = state
            .controller
            .get_or_insert_with(|| crate::ResolutionController::new(budget, lower, upper));
        controller.set_budget(budget);
        controller.set_bounds(lower, upper);
        for (scale, ms) in samples {
            state.last_ms = Some(ms);
            controller.update(scale, ms);
        }
        state.last_draw = Some((now, controller.scale()));
        self.apply_render_size();
    }

    /// The size an upscaler's inputs are pooled at while dynamic resolution runs: the render
    /// size at the upper bound, so a render size the controller moves inside it keeps the
    /// same textures and the upscaler's history. `None` while it does not run.
    fn dynamic_capacity(&self) -> Option<(u32, u32)> {
        let controller = self.dynamic.controller.as_ref()?;
        let (width, height) = self.size_at(controller.bounds().1);
        Some((width.max(self.width), height.max(self.height)))
    }

    /// Acquires the texture this frame presents: the window's next one, or a recording
    /// renderer's own. `None` when the window has none to give this frame (hidden, timed out,
    /// or reconfigured because it changed), and the frame is skipped.
    fn acquire(&mut self) -> Result<Option<Acquired>, RenderError> {
        self.flush_real_present();
        // Where a frame waits for the display or the GPU to give back an image.
        ackee_core::profile_scope!("acquire");
        match &mut self.target {
            Target::Surface { surface, config } => match surface.get_current_texture() {
                wgpu::CurrentSurfaceTexture::Success(texture) => {
                    Ok(Some(Acquired::Surface(texture)))
                }
                wgpu::CurrentSurfaceTexture::Suboptimal(texture) => {
                    surface.configure(&self.device, config);
                    Ok(Some(Acquired::Surface(texture)))
                }
                wgpu::CurrentSurfaceTexture::Timeout | wgpu::CurrentSurfaceTexture::Occluded => {
                    Ok(None)
                }
                wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                    surface.configure(&self.device, config);
                    Ok(None)
                }
                wgpu::CurrentSurfaceTexture::Validation => Err(RenderError::SurfaceValidation),
            },
            Target::Recording { width, height, .. } => {
                let (texture, _) = create_offscreen_target(&self.device, *width, *height);
                Ok(Some(Acquired::Recording(texture)))
            }
            Target::Offscreen { .. } => Ok(None),
        }
    }

    /// Presents an acquired texture whose commands are submitted, and notes it.
    fn present(&mut self, acquired: Acquired, generated: bool) -> Result<(), RenderError> {
        ackee_core::profile_scope!("present");
        match acquired {
            Acquired::Surface(texture) => self.queue.present(texture),
            Acquired::Recording(texture) => {
                let image = read_texture(&self.device, &self.queue, &texture)?;
                if let Target::Recording { images, .. } = &mut self.target {
                    images.push(crate::PresentedImage { image, generated });
                }
            }
        }
        self.frame_generation.log_mut().record(generated);
        Ok(())
    }

    /// Whether this frame generates, with everything it needs made; and whether the
    /// generator's targets were made for it (which starts the generator over). A frame that
    /// cannot generate lets the generator go.
    fn frame_generation_frame(&mut self) -> (bool, bool) {
        if !(self.frame_generation.enabled() && self.frame_generation_available()) {
            self.frame_generation.release();
            return (false, false);
        }
        // DLSS's generator where DLSS Super Resolution draws the frame (not the FSR it may
        // have fallen back to), FSR 3's everywhere else.
        let dlss_upscales = self.upscaling()
            && self.post.settings.anti_aliasing == AntiAliasing::Dlss
            && matches!(
                self.upscaler
                    .get_mut()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()),
                Some((_, ActiveUpscaler::Dlss(_)))
            );
        let adapter = self.adapter.get_info();
        let sources = &self.shader_sources;
        let defines = shader_defines(&self.caps);
        self.frame_generation.ensure(
            &self.device,
            &self.queue,
            &adapter,
            self.color_format,
            (self.output_width, self.output_height),
            dlss_upscales,
            || match sources.build("frame_generation_present.wgsl", &defines) {
                Ok(source) => Some(source),
                Err(error) => {
                    tracing::error!(%error, "the frame generation composite does not preprocess");
                    None
                }
            },
        )
    }
}

impl Renderer {
    /// What the surface takes: sRGB, or one of the two HDR encodings.
    ///
    /// An offscreen target -- every screenshot, every parity capture, every test -- is always
    /// sRGB, which is why a capture of an HDR window is the SDR picture.
    pub fn display_output(&self) -> crate::grading::DisplayOutput {
        self.frame.published().display
    }

    /// How bright the display is taken to be, for the HDR encodings.
    pub fn display_brightness(&self) -> crate::grading::DisplayBrightness {
        self.assets.settings.display_brightness
    }

    pub fn set_display_brightness(&mut self, brightness: crate::grading::DisplayBrightness) {
        self.assets.settings.display_brightness = brightness;
        if let Some(frame) = self.frame.eager() {
            frame.apply_display_brightness(brightness);
        }
    }
}

impl RenderFrame {
    /// The composite's grading uniform takes the brightness, where it is a new one.
    fn apply_display_brightness(&mut self, brightness: crate::grading::DisplayBrightness) {
        if brightness != self.post.brightness {
            self.post.brightness = brightness;
            self.post.write_grading(&self.queue);
        }
    }
}

impl Renderer {
    /// The layer a photometric profile has, uploading it if the scene has not used it yet.
    ///
    /// A spot light names a layer rather than a texture: a clustered forward pass shades
    /// hundreds of lights at once and cannot bind a texture per light, so every profile lives
    /// in one array. `None` once [`MAX_PHOTOMETRIC_PROFILES`] are in use, and such a light
    /// keeps its plain cone.
    pub fn photometric_profile(&mut self, profile: &ackee_asset::ies::IesProfile) -> Option<u32> {
        self.assets
            .photometric_profiles
            .layer(&mut self.assets.pending.writes, profile)
    }

    /// The index a diffusion profile has, adding it if the scene has not used it yet.
    ///
    /// A material scatters by naming an index, so this is what turns a `*.diffusion.ron` into
    /// something a `MaterialDesc` can carry. Indices are never given up.
    pub fn diffusion_profile(
        &mut self,
        profile: crate::subsurface::DiffusionProfile,
    ) -> Option<u32> {
        let (index, added) = self.assets.diffusion_profiles.index(profile);
        if added {
            self.assets
                .pending
                .changes
                .push(crate::asset_changes::AssetChange::DiffusionProfile(profile));
        }
        index
    }

    /// The diffusion profiles the scene has, in index order.
    pub fn diffusion_profiles(&self) -> &[crate::subsurface::DiffusionProfile] {
        self.assets.diffusion_profiles.list()
    }

    /// Tonemapping, colour grading and the film effects.
    pub fn grading(&self) -> &crate::grading::ColorGrading {
        &self.assets.settings.grading
    }

    /// Sets the grade. A lookup table is uploaded with the next frame, and a new grade is held
    /// (in an `Arc` every frame shares) only when it differs from the last, so this is cheap to
    /// call with the same grade and not a per-frame call with a new one.
    pub fn set_grading(&mut self, grading: crate::grading::ColorGrading) {
        if *self.assets.settings.grading != grading {
            self.assets.settings.grading = std::sync::Arc::new(grading);
        }
    }

    /// The slot a global material parameter has, giving it one if it has none.
    ///
    /// A material names its parameters by slot, so this is what turns a name in a material
    /// file into something a `MaterialDesc` can carry. A slot is never given up, so a material
    /// created before anything ever set the parameter still reads the right one afterwards.
    /// `None` once [`MAX_MATERIAL_PARAMETERS`](crate::MAX_MATERIAL_PARAMETERS) names are in
    /// use.
    pub fn material_parameter_slot(&mut self, name: &str) -> Option<u32> {
        self.assets.parameter_slots.slot(name)
    }

    /// Sets a global material parameter, giving it a slot if it has none.
    ///
    /// Every material that named it multiplies by the new value on the next frame: this
    /// writes four floats into one uniform buffer and rebuilds nothing.
    pub fn set_material_parameter(&mut self, name: &str, value: [f32; 4]) {
        if let Some(slot) = self.assets.parameter_slots.slot(name) {
            self.assets.settings.parameters[slot as usize] = value;
            if let Some(frame) = self.frame.eager() {
                frame
                    .parameters
                    .set_values(&self.assets.settings.parameters);
            }
        }
    }

    /// A global material parameter's value, if anything has ever set it or named it.
    pub fn material_parameter(&self, name: &str) -> Option<[f32; 4]> {
        self.assets
            .parameter_slots
            .existing_slot(name)
            .map(|slot| self.assets.settings.parameters[slot as usize])
    }

    /// Every global material parameter with a slot, in the order the slots were handed out.
    pub fn material_parameters(&self) -> Vec<(String, [f32; 4])> {
        self.assets
            .parameter_slots
            .names()
            .iter()
            .zip(self.assets.settings.parameters)
            .map(|(name, value)| (name.clone(), value))
            .collect()
    }

    /// Sets the wind this frame and every frame after it is drawn in.
    ///
    /// The direction is flattened onto the horizontal plane and normalized (a wind straight
    /// down is nothing to bend a blade of grass with), the speed is clamped at zero and the
    /// gust to 0..1, and a value that is not finite is refused rather than passed on: an
    /// infinity here would reach every vertex of every swaying surface in one frame.
    ///
    /// It lands in two places at once, which is what lets a vertex shader and a material graph
    /// read the same wind: the frame uniform (and the shadow and pre-pass views beside it),
    /// and the global material parameter [`WIND_PARAMETER`](crate::WIND_PARAMETER), whose four
    /// components are [`WindFrame::packed`].
    ///
    /// The renderer never sets it itself: a world with no weather in it never calls this, and
    /// keeps [`WindFrame::default`] -- the wind foliage swayed in before this existed.
    pub fn set_wind(&mut self, wind: WindFrame) {
        let finite = wind.direction.is_finite()
            && wind.speed.is_finite()
            && wind.gust.is_finite()
            && wind.seconds.is_finite();
        if !finite {
            ackee_core::log::warn!(?wind, "the wind has to be finite; it is unchanged");
            return;
        }
        let wind = WindFrame {
            direction: Vec3::new(wind.direction.x, 0.0, wind.direction.z)
                .normalize_or(self.assets.settings.wind.direction),
            speed: wind.speed.max(0.0),
            gust: wind.gust.clamp(0.0, 1.0),
            seconds: wind.seconds,
        };
        self.assets.settings.previous_wind_seconds = self.assets.settings.wind.seconds;
        self.assets.settings.wind = wind;
        if let Some(frame) = self.frame.eager() {
            frame.previous_wind_seconds = self.assets.settings.previous_wind_seconds;
            frame.wind = wind;
        }
        self.set_material_parameter(crate::WIND_PARAMETER, wind.packed());
    }

    /// The wind the next frame will be drawn in.
    pub fn wind(&self) -> WindFrame {
        self.assets.settings.wind
    }

    /// Sets what falls on this frame and every frame after it: rain, snow, or nothing.
    ///
    /// `None`, or a [`PrecipitationFrame`] whose intensity is zero or not a number, turns the
    /// whole feature off -- no occlusion map, no compute pass, no draw, no buffers written --
    /// and a frame drawn with it off is byte for byte the frame the same scene drew before
    /// precipitation existed. That is the contract a weatherless scene rests on, and
    /// `crates/ackee_render/tests/precipitation.rs` is where it is checked.
    ///
    /// The renderer never sets it itself. A world with weather in it feeds this from
    /// `Weather` each frame beside the wind; a world without one never calls it.
    pub fn set_precipitation(&mut self, precipitation: Option<PrecipitationFrame>) {
        let sane = precipitation.filter(|p| {
            let finite = p.intensity.is_finite() && p.wind.is_finite() && p.gust.is_finite();
            if !finite {
                ackee_core::log::warn!(?p, "precipitation has to be finite; it is switched off");
            }
            finite
        });
        self.assets.settings.precipitation = sane;
        if let Some(frame) = self.frame.eager() {
            frame.precipitation.set_frame(&self.assets.queue, sane);
        }
    }

    /// What is falling, or `None` for nothing.
    pub fn precipitation(&self) -> Option<PrecipitationFrame> {
        self.assets.settings.precipitation
    }

    /// Sets the cloud deck this frame and every frame after it is drawn under.
    ///
    /// `None`, or a [`CloudsFrame`](crate::CloudsFrame) whose coverage is zero or not a
    /// number, turns the whole feature off: no march, no shadow map, no cloud term in any
    /// shader, and a frame drawn with it off is byte for byte the frame the same scene drew
    /// before there were clouds (`crates/ackee_render/tests/clouds.rs`). So is a frame in a
    /// scene with no procedural sky, whatever is set here: a deck hangs in an atmosphere and
    /// reads its sky-view table for the light that falls on it, and a cube-map sky has
    /// neither.
    ///
    /// The renderer never sets it itself. A world with weather in it feeds this from `Weather`
    /// and the scene's `volumetric_clouds` section each frame beside the wind and the rain;
    /// a world without one never calls it.
    pub fn set_clouds(&mut self, clouds: Option<crate::clouds::CloudsFrame>) {
        let sane = clouds.filter(|c| {
            let finite = c.coverage.is_finite()
                && c.precipitation.is_finite()
                && c.wind.is_finite()
                && c.seconds.is_finite()
                && c.settings.bottom.is_finite()
                && c.settings.top.is_finite()
                && c.settings.density.is_finite();
            if !finite {
                ackee_core::log::warn!(?c, "the clouds have to be finite; they are switched off");
            }
            finite
        });
        self.assets.settings.clouds = sane;
        if let Some(frame) = self.frame.eager() {
            frame.clouds.set(sane);
        }
    }

    /// The deck overhead, or `None` for a clear sky.
    pub fn clouds(&self) -> Option<crate::clouds::CloudsFrame> {
        self.assets.settings.clouds
    }

    /// The cloud shadow map as the last frame left it: one byte a texel, row-major from the
    /// map's (-X, -Z) corner, [`CLOUD_SHADOW_SIZE`](crate::CLOUD_SHADOW_SIZE) on a side. 255
    /// is open sun and 0 is under a cloud.
    ///
    /// Copies the map and waits for it, which is a thing to do in a test and not in a frame.
    /// Empty in a frame that drew no deck.
    pub fn read_cloud_shadow(&self) -> Vec<u8> {
        match self.frame.sync().clouds.shadows() {
            true => self
                .frame
                .sync()
                .clouds
                .read_shadow_map(&self.frame.sync().device, &self.frame.sync().queue),
            false => Vec::new(),
        }
    }

    /// Sets the surface state this frame and every frame after it is drawn with: how wet the
    /// ground is, how deep the snow lies on it, what has walked through that snow and where
    /// the water has pooled, over a square of ground around the camera.
    ///
    /// The state itself is the CPU's. `ackee_engine::surface::SurfaceGrid` advances a 2 m cell
    /// a fixed tick from the cooked sky-exposure maps, the weather and the drying, and packs a
    /// window of it; this uploads the window and puts where it sits into the frame and terrain
    /// uniforms. Nothing is read back and nothing here decides anything.
    ///
    /// It is cheap to call every frame and cheaper to call every fourth: the upload happens
    /// only where [`SurfaceStateFrame::version`](crate::SurfaceStateFrame::version) or the
    /// window has moved, which is why the frame carries a version at all, and
    /// [`SURFACE_UPLOAD_PERIOD`](crate::surface_state::SURFACE_UPLOAD_PERIOD) is the period
    /// `ackee_engine::terrain_foliage::feed_surface_state` keeps to. A refresh is a quarter of
    /// a megabyte (256 × 256 × 4), plus another quarter the first time the exposure plane
    /// arrives.
    ///
    /// `None` puts the window back to nothing. Every shader tests the window's width before it
    /// reads a texel, so a frame drawn with it off is byte for byte the frame the same scene
    /// drew before there was any surface state — the contract
    /// `crates/ackee_render/tests/surface_state.rs` checks. The renderer never sets it itself.
    pub fn set_surface_state(&mut self, state: Option<crate::SurfaceStateFrame<'_>>) {
        // Held until the frame uploads it; copied only where it is a new picture.
        self.assets.settings.surface = state.and_then(|state| {
            crate::surface_state::SurfaceStateImage::accept(
                state,
                self.assets.settings.surface.as_ref(),
            )
        });
    }

    /// Whether a scene has fed any surface state.
    pub fn surface_state(&self) -> bool {
        self.assets.settings.surface.is_some()
    }
}

impl RenderFrame {
    /// The frame uniform's `surface_weather`: the seconds the puddles ripple at, how hard it is
    /// raining and whether snow is falling.
    ///
    /// The ripples are driven from the precipitation the scene has already set rather than
    /// from the hit buffer the compute pass fills: the hit buffer is the Full tier's and lives
    /// on the GPU, and binding it to the forward pass would cost the Downlevel tier a slot it
    /// does not have. Rings hashed from a metre lattice at the rain's own rate look the same
    /// and cost one texture fetch less.
    fn surface_weather(&self) -> [f32; 4] {
        let Some(precipitation) = self.precipitation.frame() else {
            return [self.wind.seconds, 0.0, 0.0, 0.0];
        };
        let snow = precipitation.kind == crate::PrecipitationKind::Snow;
        [
            self.wind.seconds,
            match snow {
                true => 0.0,
                false => precipitation.intensity.clamp(0.0, 1.0),
            },
            f32::from(u8::from(snow)),
            0.0,
        ]
    }
}

impl Renderer {
    /// Every splash slot's hit: where precipitation last landed there, when, and what landed.
    ///
    /// The list the surface state reads for its ripples and its wetness, exposed here for the
    /// CPU as well because a test has to be able to count what landed. A slot nothing has
    /// landed in has [`PrecipitationHit::kind`](crate::PrecipitationHit::kind) of `None`. Empty
    /// on a tier with no hit buffer (Downlevel) and where nothing is falling.
    ///
    /// This copies a buffer off the GPU and waits for it, so it is for tools and tests rather
    /// than for a frame.
    pub fn precipitation_hits(&self) -> Vec<crate::precipitation::PrecipitationHit> {
        self.frame
            .sync()
            .precipitation
            .read_hits(&self.frame.sync().device, &self.frame.sync().queue)
    }

    /// How many drops have landed and begun a new fall since the counters were last reset, and
    /// how many are above the world right now. Read back, so tools and tests only.
    pub fn precipitation_counters(&self) -> crate::precipitation::PrecipitationCounters {
        self.frame
            .sync()
            .precipitation
            .read_counters(&self.frame.sync().device, &self.frame.sync().queue)
    }

    /// Where every drop the last frame placed is, and how wide it is (0 where it is under
    /// something and not drawn). Read back, so tools and tests only.
    pub fn precipitation_drops(&self) -> Vec<crate::precipitation::PrecipitationDropGpu> {
        self.frame
            .sync()
            .precipitation
            .read_drops(&self.frame.sync().device, &self.frame.sync().queue)
    }

    /// Zeroes the running hit and spawn counters, so that what follows can be counted on its
    /// own.
    pub fn reset_precipitation_counters(&mut self) {
        let frame = self.frame.sync_mut();
        frame.precipitation.reset_counters(&frame.queue);
    }

    /// Bloom and exposure settings.
    /// Uploads a decal's images and gives back the layer they went into, for a
    /// [`crate::decals::DecalDesc`] to name. `None` on the Downlevel tier, which has no
    /// decals, or once the atlas is full.
    ///
    /// Both images are resampled to [`crate::decals::DECAL_IMAGE_SIZE`] square. A decal is a
    /// mark on a wall; a wall's own texture is the place for a texture budget.
    pub fn decal_image(
        &mut self,
        albedo: &ackee_asset::ImageData,
        normal: Option<&ackee_asset::ImageData>,
    ) -> Option<u32> {
        self.assets
            .decal_images
            .as_mut()?
            .image(&mut self.assets.pending.writes, albedo, normal)
    }

    /// Places the next frame's sub-pixel sample, for an offline capture that accumulates
    /// several of them into one image. `None` gives the jitter back to the temporal filter.
    ///
    /// The offset is in clip space, so half a pixel is `1 / width` across.
    pub fn set_capture_jitter(&mut self, jitter: Option<Vec2>) {
        self.assets.settings.capture_jitter = jitter;
        if let Some(frame) = self.frame.eager() {
            frame.capture_jitter = jitter;
        }
    }

    /// The fog the scene is under.
    pub fn fog(&self) -> crate::fog::FogSettings {
        self.assets.settings.fog
    }

    /// Sets it. Density zero is no fog, and renders the frame a scene without fog always did.
    pub fn set_fog(&mut self, settings: crate::fog::FogSettings) {
        self.assets.settings.fog = settings;
        if let Some(frame) = self.frame.eager() {
            frame.apply_fog(settings);
        }
    }
}

impl RenderFrame {
    /// The frame half's froxel volume turns on or off with the fog.
    fn apply_fog(&mut self, settings: crate::fog::FogSettings) {
        if settings == self.fog_settings {
            return;
        }
        self.fog_settings = settings;
        if let Some(fog) = self.fog.as_mut() {
            fog.enabled = settings.any();
        }
    }
}

impl Renderer {
    /// How many spot lights' shafts through the fog the last frame drew: every spot light the
    /// camera could see with fog along its cone (ADR 0061). Zero without fog and on the
    /// Downlevel tier, which draws none.
    pub fn fog_beams(&self) -> usize {
        self.frame
            .sync()
            .fog
            .as_ref()
            .map_or(0, |fog| fog.beams() as usize)
    }

    /// How many beams one 32-pixel tile of the screen could list in the last frame: as many as
    /// it had, up to what one storage binding of the device holds for the frame's tiles
    /// ([`crate::fog::beams_per_tile`]). A tile with more keeps the brightest at the camera.
    pub fn fog_beams_per_tile(&self) -> usize {
        self.frame
            .sync()
            .fog
            .as_ref()
            .map_or(0, |fog| fog.beam_capacity() as usize)
    }

    /// The geometry arena's vertex bytes held and allowed, and how many meshes its ceiling has
    /// left unplaced (ADR 0065): `None` where the device has no arena.
    #[doc(hidden)]
    pub fn geometry_arena_report(&self) -> Option<(u64, u64, u32)> {
        self.frame.sync().geometry.as_ref().map(|arena| {
            let (held, limit) = arena.vertex_bytes();
            (held, limit, arena.unplaced())
        })
    }

    /// What the meshes' geometry takes on the GPU (Phase 33a): the arena's buffers, the
    /// overflow the frame built past its ceiling, and the vertex and index buffers meshes hold
    /// of their own. With a render thread the arena's half is as the last frame left it.
    #[doc(hidden)]
    pub fn geometry_memory_report(&self) -> GeometryMemoryReport {
        let mesh_buffer_bytes = self
            .assets
            .meshes
            .iter()
            .map(|(_, mesh)| mesh.own_buffer_bytes())
            .sum();
        let frame = self.frame.sync();
        let (arena_bytes, arena_held_bytes, (overflow_meshes, overflow_bytes)) =
            frame.geometry.as_ref().map_or((0, 0, (0, 0)), |arena| {
                (
                    arena.allocated_bytes(),
                    arena.held_bytes(),
                    arena.overflow_report(),
                )
            });
        GeometryMemoryReport {
            arena_bytes,
            arena_held_bytes,
            overflow_meshes,
            overflow_bytes,
            mesh_buffer_bytes,
        }
    }

    /// The scene pipelines the renderer built at start, one line each and sorted (Phase 33b):
    /// what a test compares between a build on the worker pool and one on a single thread.
    #[doc(hidden)]
    pub fn scene_pipeline_report(&self) -> Vec<String> {
        let frame = self.frame.sync();
        let scene = &frame.scene;
        let mut lines = Vec::new();
        for (kind, set) in [
            ("forward", &scene.forward),
            ("forward reuse", &scene.forward_reuse),
            ("meshlet", &scene.meshlet),
            ("meshlet reuse", &scene.meshlet_reuse),
            ("mesh shader", &scene.meshlet_tasks),
            ("mesh shader reuse", &scene.meshlet_tasks_reuse),
        ] {
            lines.extend(set.keys().map(|key| format!("{kind} {key:?}")));
        }
        lines.extend((0..scene.overdraw.len()).map(|i| format!("overdraw {i}")));
        lines.extend(
            (0..scene.shadows.len() * 2).map(|i| format!("shadow {} {}", i / 2, i % 2 == 1)),
        );
        lines.extend((0..scene.tints.len()).map(|i| format!("tint {i}")));
        lines.sort();
        lines
    }

    /// Lowers the geometry arena's ceiling to `bytes` a region, as a device at the WebGPU floor
    /// would have it: for a test of what a full arena does, which a desktop GPU never has.
    #[doc(hidden)]
    pub fn cap_geometry_arena(&mut self, bytes: u64) {
        if let Some(arena) = self.frame.sync_mut().geometry.as_mut() {
            arena.cap(bytes);
        }
    }

    /// Caps [`Renderer::fog_beams_per_tile`] below the device's, or lifts the cap: for a test of
    /// what a full list keeps, which a desktop GPU never has.
    #[doc(hidden)]
    pub fn cap_fog_beams_per_tile(&mut self, cap: Option<usize>) {
        if let Some(fog) = self.frame.sync_mut().fog.as_mut() {
            fog.set_beam_capacity_cap(cap.map(|cap| cap.min(u32::MAX as usize) as u32));
        }
    }

    /// Toon shading, or `None` for the physical shading.
    pub fn toon(&self) -> Option<crate::toon::ToonSettings> {
        self.assets.settings.toon
    }

    /// Sets it. The settings are three vectors in the frame uniform, so this rebuilds nothing
    /// and costs nothing to change every frame.
    pub fn set_toon(&mut self, settings: Option<crate::toon::ToonSettings>) {
        self.assets.settings.toon = settings;
        if let Some(frame) = self.frame.eager() {
            frame.toon = settings;
        }
    }

    /// Ink outlines, or `None` for none.
    pub fn outline(&self) -> Option<crate::toon::OutlineSettings> {
        self.assets.settings.outline
    }

    /// Sets them. Outlines read the depth and normal pre-pass, so turning them on asks for it
    /// the way ambient occlusion does; `None` takes their pass out of the frame graph.
    pub fn set_outline(&mut self, settings: Option<crate::toon::OutlineSettings>) {
        self.assets.settings.outline = settings;
        if let Some(frame) = self.frame.eager() {
            frame.outline = settings;
        }
    }

    /// The air the scene is under, or `None` for the cube-map sky.
    pub fn atmosphere(&self) -> Option<crate::atmosphere::AtmosphereSettings> {
        self.assets.settings.atmosphere
    }

    /// Sets it. A procedural sky replaces the skybox and lights the scene from its own tables,
    /// so a scene with both keeps its cube map for nothing; `None` goes back to it.
    pub fn set_atmosphere(&mut self, settings: Option<crate::atmosphere::AtmosphereSettings>) {
        self.assets.settings.atmosphere = settings;
        if let Some(frame) = self.frame.eager()
            && frame.apply_atmosphere(settings)
        {
            frame.rebuild_frame_bind_group();
        }
    }
}

impl RenderFrame {
    /// The frame half's sky follows the settings. Returns whether the frame bind group has to
    /// be made again: it holds the sky-view and froxel views, and which of them is bound is
    /// what turning the atmosphere on or off decides.
    fn apply_atmosphere(
        &mut self,
        settings: Option<crate::atmosphere::AtmosphereSettings>,
    ) -> bool {
        if settings == self.atmosphere_settings {
            return false;
        }
        self.atmosphere_settings = settings;
        let enabled = settings.is_some();
        if self.atmosphere.enabled == enabled {
            return false;
        }
        self.atmosphere.enabled = enabled;
        true
    }
}

impl Renderer {
    /// How far the main light's shadows reach, how finely they are sampled and how soft
    /// they are.
    /// The shadow settings the scene asked for. What is drawn is these under the scalability
    /// overrides ([`Renderer::effective_shadow_settings`]).
    pub fn shadow_settings(&self) -> crate::shadows::ShadowSettings {
        self.assets.scene_shadows
    }

    /// The shadow settings drawn with: the scene's under the scalability overrides.
    pub fn effective_shadow_settings(&self) -> crate::shadows::ShadowSettings {
        self.assets.settings.shadows
    }

    /// Sets them. A change of resolution or cascade count rebuilds the shadow maps and the
    /// frame bind group that holds them, so this is not a per-frame call; the distance and the
    /// two filters are read afresh each frame and cost nothing to change.
    pub fn set_shadow_settings(&mut self, settings: crate::shadows::ShadowSettings) {
        self.assets.scene_shadows = settings;
        let settings = self.assets.settings.scalability.shadows(settings);
        self.assets.settings.shadows = settings;
        if let Some(frame) = self.frame.eager()
            && frame.apply_shadow_settings(settings)
        {
            frame.rebuild_frame_bind_group();
        }
    }
}

impl Renderer {
    /// The scalability settings ([`crate::Scalability`], ADR 0071), which a game's graphics
    /// presets set by name. Out-of-range values are brought into range. The shadow overrides
    /// apply at once (a new resolution or cascade count rebuilds the maps); the texture size
    /// cap applies to textures uploaded from now on; the rest are read every frame.
    pub fn set_scalability(&mut self, scalability: crate::scalability::Scalability) {
        let scalability = scalability.sanitized();
        if scalability == self.assets.settings.scalability {
            return;
        }
        self.assets.settings.scalability = scalability;
        let scene = self.assets.scene_shadows;
        self.set_shadow_settings(scene);
        self.apply_texture_budget();
    }

    pub fn scalability(&self) -> crate::scalability::Scalability {
        self.assets.settings.scalability
    }

    /// The local lights a view lists at most on this tier, under the scalability budget.
    pub fn light_budget(&self) -> u32 {
        let tier = match self.assets.caps.tier {
            Tier::Full => crate::clustered::FULL_LIGHTS,
            Tier::Downlevel => crate::clustered::DOWNLEVEL_LIGHTS,
        } as u32;
        self.assets.settings.scalability.light_budget.min(tier)
    }

    /// Frees a texture. Materials still naming it sample as if the map were missing; an engine
    /// frees only what nothing it loaded uses any more ([`Renderer::textures_in_use`]).
    pub fn remove_texture(&mut self, handle: Handle<GpuTexture>) -> bool {
        let removed = self.assets.textures.remove(handle);
        if let Some(texture) = &removed {
            self.assets.settings.material_table_stale = true;
            if let Some((slot, _)) = texture.stream {
                self.assets.streaming.forget(slot);
            }
        }
        removed.is_some()
    }

    /// How many triangles a mesh has: what a `mesh_quality` setting left resident.
    pub fn mesh_triangles(&self, handle: Handle<GpuMesh>) -> Option<u32> {
        self.assets
            .meshes
            .get(handle)
            .map(|mesh| mesh.index_count() / 3)
    }

    /// A texture's size as it was uploaded: what a `texture_quality` cap left of it.
    pub fn texture_size(&self, handle: Handle<GpuTexture>) -> Option<(u32, u32)> {
        self.assets.textures.get(handle).map(|texture| {
            let size = texture._texture.size();
            (size.width, size.height)
        })
    }

    /// Frees a mesh: its buffers, its Downlevel sections, its place in the geometry arena and
    /// what the frame built from it (its BLAS, its morph groups). An entity still naming it
    /// draws nothing, so an engine frees only what nothing it spawned uses any more
    /// ([`Renderer::meshes_in_use`]). A frame already reading the mesh keeps it until that
    /// frame is drawn: its pool snapshot holds the mesh, and the arena gives the ranges back
    /// when the frame applies the removal, before anything reads them.
    pub fn remove_mesh(&mut self, handle: Handle<GpuMesh>) -> bool {
        let Some(mesh) = self.assets.meshes.remove(handle) else {
            return false;
        };
        for section in &mesh.downlevel {
            self.assets.meshes.remove(section.mesh);
        }
        if self.assets.arena {
            self.assets
                .pending
                .arena
                .push(crate::geometry::ArenaCommand::Remove(handle));
        }
        self.assets
            .pending
            .changes
            .push(crate::asset_changes::AssetChange::MeshRemoved(handle));
        true
    }

    /// Every mesh something draws: the meshes, skinned meshes, further primitives and levels
    /// of detail of `world`'s entities, and the levels of this renderer's foliage sets.
    pub fn meshes_in_use(&self, world: &World) -> std::collections::HashSet<Handle<GpuMesh>> {
        let mut used = std::collections::HashSet::new();
        used.extend(world.query_ref::<&MeshRenderer>().map(|r| r.mesh));
        used.extend(world.query_ref::<&SkinnedMeshRenderer>().map(|r| r.mesh));
        for parts in world.query_ref::<&MeshParts>() {
            used.extend(parts.parts.iter().map(|part| part.mesh));
        }
        for lods in world.query_ref::<&crate::components::MeshLods>() {
            used.extend(lods.levels.iter().map(|level| level.mesh));
            used.extend(lods.level_parts.iter().flatten().map(|part| part.mesh));
        }
        for (_, set) in self.assets.foliage_sets.iter() {
            used.extend(
                set.desc()
                    .layers
                    .iter()
                    .flat_map(|layer| layer.lods.iter().map(|lod| lod.mesh)),
            );
        }
        used
    }

    /// Every texture a live material names.
    pub fn textures_in_use(&self) -> std::collections::HashSet<Handle<GpuTexture>> {
        self.assets
            .materials
            .iter()
            .flat_map(|(_, material)| {
                let d = &material.desc;
                [
                    d.base_color_texture,
                    d.metallic_roughness_texture,
                    d.normal_texture,
                    d.occlusion_texture,
                    d.height_texture,
                    d.detail_normal_texture,
                    d.emissive_texture,
                    d.clearcoat_texture,
                    d.sheen_texture,
                    d.layer_texture,
                    d.region_texture,
                    d.micro_texture,
                    d.wrinkle_texture,
                ]
                .into_iter()
                .flatten()
                .map(|map| map.texture)
            })
            .collect()
    }
}

impl RenderFrame {
    /// The frame half's shadow maps follow the settings. Returns whether they were made again,
    /// which the frame bind group that holds them has to be as well.
    fn apply_shadow_settings(&mut self, settings: crate::shadows::ShadowSettings) -> bool {
        if settings == self.shadow_settings {
            return false;
        }
        let rebuild = settings.reallocates(&self.shadow_settings);
        self.shadow_settings = settings;
        if rebuild {
            self.shadow_maps =
                ShadowMaps::new(&self.device, self.caps.tier == Tier::Full, &settings);
        }
        rebuild
    }
}

impl Renderer {
    pub fn post_settings(&self) -> crate::post::PostSettings {
        self.assets.settings.post
    }

    pub fn set_post_settings(&mut self, settings: crate::post::PostSettings) {
        let previous = self.assets.settings.post;
        // Choosing an upscaler, or another quality for one, sets the scale it draws at; a
        // scale set by name afterwards still has the last word.
        if settings.anti_aliasing.upscales()
            && (!previous.anti_aliasing.upscales()
                || previous.upscaler_quality != settings.upscaler_quality)
        {
            self.assets.settings.render_scale.upscale =
                settings.upscaler_quality.render_scale().min(1.0);
            self.assets.settings.render_scale.upscale_by_name = false;
        }
        self.assets.settings.post = settings;
        self.apply_sizing();
    }

    // ----- Resources ---------------------------------------------------------------------

    /// Uploads a mesh. Tangents are generated if it has none, and a missing second UV set
    /// repeats the first.
    /// Takes a cooked cluster DAG for drawing, and returns the handle a
    /// [`VirtualMeshRenderer`](crate::VirtualMeshRenderer) names it by.
    ///
    /// `name` is the pack name of the `*.ackgeo` header, which is what the streamer reads the
    /// pages by; `materials` are the engine materials the DAG's own material indices select
    /// from; `proxy` is the mesh cooked beside it, which is what a ray traces against.
    ///
    /// `None` where the device is not driving itself: a Downlevel GPU has no resident page
    /// buffer, and a virtual model there draws its proxy through the vertex path. This is the
    /// one place that decides, so nothing downstream has to ask what tier it is on — and it
    /// answers for the tier the renderer is on *now*, not the one it was built for, because
    /// `set_tier` and `ACKEE_GPU_DRIVEN=off` can take the path away after it was.
    pub fn upload_virtual_mesh(
        &mut self,
        name: &str,
        header: &ackee_geometry::GeometryHeader,
        materials: Vec<Handle<Material>>,
        proxy: Option<Handle<GpuMesh>>,
    ) -> Option<Handle<VirtualMesh>> {
        if !self.gpu_driven() || !self.assets.virtual_streamer {
            return None;
        }
        // Where its descriptors go is known now; the streamer puts them there, and loads its
        // roots, with the next frame (`AssetChange::VirtualMesh`).
        let placed = self.assets.virtual_placer.place(header);
        self.assets
            .pending
            .changes
            .push(crate::asset_changes::AssetChange::VirtualMesh {
                name: name.to_owned(),
                header: Box::new(header.clone()),
                placed,
            });
        Some(self.assets.virtual_meshes.insert(VirtualMesh::new(
            header.clone(),
            placed,
            materials,
            proxy,
        )))
    }

    /// A loaded virtual geometry asset: its clusters, levels and pages, for the inspector and
    /// the tools.
    pub fn virtual_mesh(&self, handle: Handle<VirtualMesh>) -> Option<&VirtualMesh> {
        self.assets.virtual_meshes.get(handle)
    }

    /// Blocks until every cluster page read in progress has finished and been written in.
    ///
    /// For tools and tests that want a finished picture rather than a frame: a screenshot of a
    /// scene whose pages were still arriving would show whatever had got there, and
    /// `ackee parity` compares screenshots.
    ///
    /// With a render thread, a packet drawn with deterministic streaming on
    /// ([`Renderer::set_deterministic_streaming`]) has its pages finished on the thread after
    /// it is drawn, so this waits for nothing; otherwise it takes the frame half back first.
    pub fn finish_virtual_streaming(&mut self) {
        if self.frame.streaming_finished_there() {
            return;
        }
        self.frame.sync_mut().finish_virtual_streaming();
    }

    /// Whether virtual geometry's streaming is held to a schedule rather than to the disk.
    ///
    /// A frame asks for the pages it wanted through a buffer read back a frame or two later,
    /// and the reads themselves run on the VFS workers. Both are fast and neither is on a
    /// clock, so on one run a page lands for frame 240 and on the next it lands for 241 —
    /// which is one cluster of one statue drawn coarser, and two runs of the same replay that
    /// do not match. With this on, the frame waits for the readback and for the reads it
    /// started, so residency follows the frame counter and nothing else.
    ///
    /// The engine turns it on for a run with a fixed time step — a replay, a headless capture,
    /// a parity screenshot — and leaves it off for a run on the wall clock, where waiting for
    /// the disk is the one thing a frame must not do.
    pub fn set_deterministic_streaming(&mut self, deterministic: bool) {
        self.assets.settings.deterministic_streaming = deterministic;
        if let Some(frame) = self.frame.eager() {
            frame.apply_deterministic_streaming(deterministic);
        }
    }
}

impl RenderFrame {
    /// See [`Renderer::trace_rays`].
    #[cfg(not(target_arch = "wasm32"))]
    fn trace_rays(
        &mut self,
        rays: &[crate::mega_geometry::Ray],
        textures: &PoolSnapshot<GpuTexture>,
        white: Handle<GpuTexture>,
    ) -> Option<Vec<crate::mega_geometry::TracedHit>> {
        let scene = self.ray_scene.as_ref()?;
        let arena = self.geometry.as_ref()?;
        let frame_layout = self.frame_layout_full.as_ref()?;
        let source = self
            .shader_sources
            .build("trace_rays.wgsl", &shader_defines(&self.caps))
            .ok()?;
        let device = &self.device;
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("ackee trace rays"),
            source: wgpu::ShaderSource::Wgsl(Cow::Owned(source)),
        });
        let storage = |binding, read_only| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let own_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ackee trace rays"),
            entries: &[storage(0, true), storage(1, false)],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ackee trace rays"),
            bind_group_layouts: &[Some(frame_layout), Some(scene.layout()), Some(&own_layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("ackee trace rays"),
            layout: Some(&layout),
            module: &module,
            entry_point: Some("cs_trace"),
            compilation_options: Default::default(),
            cache: None,
        });
        let ray_bytes = bytemuck::cast_slice::<_, u8>(rays);
        let ray_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ackee trace rays"),
            size: ray_bytes.len() as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        self.queue.write_buffer(&ray_buffer, 0, ray_bytes);
        let hit_bytes =
            (rays.len() * size_of::<crate::mega_geometry::TracedHit>()) as wgpu::BufferAddress;
        let hits = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ackee traced hits"),
            size: hit_bytes,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ackee traced hits readback"),
            size: hit_bytes,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let white_view = &textures.get(white)?.view;
        let views = scene.materials().texture_views(textures, white_view);
        let clusters = self
            .cluster_rays
            .as_ref()
            .zip(self.virtual_geometry.as_ref())
            .map(|(rays, virtual_geometry)| (virtual_geometry.buffers().pages, rays.entries()));
        let scene_group =
            scene.bind_group(device, arena, &views, self.parameters.buffer(), clusters);
        let own_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ackee trace rays"),
            layout: &own_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: ray_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: hits.as_entire_binding(),
                },
            ],
        });
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("ackee trace rays"),
        });
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("ackee trace rays"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &self.frame_bind_group, &[]);
            pass.set_bind_group(1, &scene_group, &[]);
            pass.set_bind_group(2, &own_group, &[]);
            pass.dispatch_workgroups((rays.len() as u32).div_ceil(64), 1, 1);
        }
        encoder.copy_buffer_to_buffer(&hits, 0, &readback, 0, hit_bytes);
        self.queue.submit([encoder.finish()]);
        readback.slice(..).map_async(wgpu::MapMode::Read, |_| {});
        device.poll(wgpu::PollType::wait_indefinitely()).ok()?;
        let mapped = readback.slice(..).get_mapped_range().ok()?;
        let traced = bytemuck::cast_slice(&mapped).to_vec();
        Some(traced)
    }

    /// See [`Renderer::finish_virtual_streaming`].
    fn finish_virtual_streaming(&mut self) {
        if let Some(virtual_geometry) = self.virtual_geometry.as_mut() {
            virtual_geometry.finish_streaming(&self.queue);
        }
    }

    fn apply_deterministic_streaming(&mut self, deterministic: bool) {
        if let Some(culler) = self.virtual_culler.as_mut() {
            culler.set_wait_for_requests(deterministic);
        }
        if let Some(rays) = self.cluster_rays.as_mut() {
            rays.set_deterministic(deterministic);
        }
    }
}

impl Renderer {
    /// Cluster page reads started since the renderer was made, which is what a test watching
    /// the request loop settle counts.
    pub fn virtual_page_reads(&self) -> u64 {
        self.frame
            .sync()
            .virtual_geometry
            .as_ref()
            .map_or(0, VirtualGeometryRenderer::reads_started)
    }

    /// How virtual geometry picks its cut of a DAG and how many pages it keeps resident, from
    /// the scene's `environment`.
    pub fn set_virtual_geometry(&mut self, settings: VirtualSettings) {
        self.assets.settings.virtual_geometry = settings;
        if let Some(frame) = self.frame.eager() {
            frame.apply_virtual_settings(settings);
        }
    }
}

impl RenderFrame {
    /// The frame half's traversal and streamer follow the settings.
    fn apply_virtual_settings(&mut self, settings: VirtualSettings) {
        if settings == self.virtual_settings {
            return;
        }
        self.virtual_settings = settings;
        if let Some(virtual_geometry) = self.virtual_geometry.as_mut() {
            virtual_geometry.set_streaming(settings.streaming);
        }
    }
}

impl Renderer {
    /// Traces virtual models through their full-detail clusters (RTX Mega Geometry, ADR 0063)
    /// where the device can (`true`, the default), or through the proxies every other device
    /// traces (`false`). Ray-traced reflections, the dynamic probes' rays and the shadow rays
    /// at their hits all follow it; nothing is rebuilt to switch. The graphics setting
    /// `mega_geometry`; a device without the capability ([`RenderCaps::mega_geometry`]) takes
    /// the proxies whatever this says.
    pub fn set_mega_geometry(&mut self, on: bool) {
        self.assets.settings.mega_geometry = on;
    }

    /// Whether RTX Mega Geometry is asked for ([`Renderer::set_mega_geometry`]).
    pub fn mega_geometry(&self) -> bool {
        self.assets.settings.mega_geometry
    }

    /// Traces masked meshes through the opacity micromaps attached to them
    /// ([`Renderer::set_opacity_micromap`]) where the device can (`true`, the default), or
    /// alpha tests every candidate hit as every other device does (`false`). The graphics
    /// setting `opacity_micromaps`; nothing is rebuilt to switch, and a device without the
    /// capability ([`RenderCaps::opacity_micromaps`]) alpha tests whatever this says.
    pub fn set_opacity_micromaps(&mut self, on: bool) {
        self.assets.settings.opacity_micromaps = on;
    }

    /// Whether opacity micromaps are asked for ([`Renderer::set_opacity_micromaps`]).
    pub fn opacity_micromaps(&self) -> bool {
        self.assets.settings.opacity_micromaps
    }

    /// Why masked meshes trace without opacity micromaps on this renderer, or `None` where they
    /// trace with them ([`RenderCaps::opacity_micromaps`]).
    pub fn why_no_opacity_micromaps(&self) -> Option<&str> {
        self.assets.why_no_opacity_micromaps.as_deref()
    }

    /// Attaches a masked mesh's opacity micromap ([`ackee_geometry::micromap`]), baked from
    /// `data` — the mesh as it was uploaded — and the material `binding` names; `None` takes it
    /// away. The ray scene builds the mesh's BLAS over it for every instance drawn with that
    /// material as it was baked, and the ordinary masked BLAS for any other
    /// (`OpacityMicromapBinding::matches`). A mesh replaced under its
    /// handle loses its micromap, which is attached again with the new data.
    pub fn set_opacity_micromap(
        &mut self,
        mesh: Handle<GpuMesh>,
        data: &MeshData,
        binding: Option<crate::opacity_micromap::OpacityMicromapBinding>,
    ) {
        if !self.assets.meshes.contains(mesh) {
            return;
        }
        let attached = binding.map(|binding| crate::opacity_micromap::AttachedMicromap {
            binding,
            inputs: std::sync::Arc::new(crate::opacity_micromap::MicromapInputs {
                positions: data.positions.clone(),
                indices: data.indices.clone(),
            }),
        });
        self.assets
            .pending
            .changes
            .push(crate::asset_changes::AssetChange::OpacityMicromap(
                mesh, attached,
            ));
    }

    /// Whether the forward pass tests against the depth the pre-pass drew, rather than drawing
    /// the opaque scene's depth again (the graphics setting `depth_reuse`; off by default).
    ///
    /// The forward pass then shades each pixel's surface once: the pre-pass has already found
    /// it, alpha test and level-of-detail dither included, so a masked leaf behind another, or a
    /// wall behind a wall, never reaches the forward pass's fragment shader. A dense forest's
    /// forward pass costs a fraction of what it did (`docs/perf.md`, Veilwood's frame). It
    /// takes a frame with a pre-pass (temporal anti-aliasing, an upscaler, ambient occlusion,
    /// reflections or outlines), on the Full tier; a frame with hair, virtual geometry, Ray
    /// Reconstruction's guides, a morphing draw on the vertex path or the overdraw view draws as
    /// before. What changes in the picture: a single-sided surface seen from behind, which the
    /// pre-pass already took for the nearest surface there, is drawn rather than seen through.
    pub fn set_depth_reuse(&mut self, on: bool) {
        self.assets.settings.depth_reuse = on;
    }

    /// Whether the forward pass tests against the pre-pass's depth
    /// ([`Renderer::set_depth_reuse`]).
    pub fn depth_reuse(&self) -> bool {
        self.assets.settings.depth_reuse
    }

    /// Whether the last frame drawn traced virtual models through their clusters: the device
    /// can, it is switched on, the frame traced and it had virtual models in it. The graphics
    /// setting `mega_geometry_active` (read only). With a render thread it is a frame late.
    pub fn mega_geometry_active(&self) -> bool {
        self.frame.published().stats.mega_geometry.active
    }

    pub fn virtual_geometry_settings(&self) -> VirtualSettings {
        self.assets.settings.virtual_geometry
    }

    /// Uploads a mesh. Its blendshapes, if it has any, answer to their own names.
    ///
    /// A model's shapes are named on the model ([`ackee_asset::ModelData::morph_names`]) and a
    /// [`MorphWeights`](crate::MorphWeights) indexes that list, so a mesh uploaded without the
    /// names has no way of knowing which weight drives which of its targets and falls back to
    /// its own order — right for a single-primitive model, wrong for a face whose lashes carry
    /// six of the head's fifty-two. Use [`Renderer::upload_mesh_with_morphs`] where the model
    /// is at hand.
    pub fn upload_mesh(&mut self, mesh: &MeshData) -> Handle<GpuMesh> {
        self.upload_mesh_with_morphs(mesh, &[])
    }

    /// Uploads a mesh, telling it which model-level weight each of its blendshapes answers to.
    ///
    /// `morph_names` is the model's list; a target whose name is not in it keeps its own index,
    /// which is what an empty list leaves every target with.
    pub fn upload_mesh_with_morphs(
        &mut self,
        mesh: &MeshData,
        morph_names: &[String],
    ) -> Handle<GpuMesh> {
        let generated;
        let tangents = if mesh.has_tangents() {
            &mesh.tangents
        } else {
            generated = ackee_asset::generate_tangents(
                &mesh.positions,
                &mesh.normals,
                &mesh.uvs,
                &mesh.indices,
            );
            &generated
        };
        let vertices: Vec<Vertex> = (0..mesh.vertex_count())
            .map(|i| {
                let uv = mesh.uvs.get(i).copied().unwrap_or_default();
                Vertex {
                    position: mesh.positions[i],
                    normal: mesh.normals.get(i).copied().unwrap_or([0.0, 1.0, 0.0]),
                    uv,
                    tangent: tangents[i],
                    uv1: mesh.uvs1.get(i).copied().unwrap_or(uv),
                }
            })
            .collect();
        // Buffers of the mesh's own only where the device has no geometry arena. Where it has
        // one the arena is the only copy (Phase 33a): the vertex path draws the mesh's slices
        // of it, a BLAS is built from it and a meshlet draw fetches through it, and a mesh past
        // its ceiling is given buffers of its own by the frame, from the bytes queued below.
        let own_buffers = (!self.assets.arena).then(|| {
            let device = &self.assets.device;
            (
                device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("ackee mesh vertices"),
                    contents: bytemuck::cast_slice(&vertices),
                    usage: mesh_usage(wgpu::BufferUsages::VERTEX, self.assets.mesh_storage),
                }),
                device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("ackee mesh indices"),
                    contents: bytemuck::cast_slice(&mesh.indices),
                    usage: mesh_usage(wgpu::BufferUsages::INDEX, self.assets.mesh_storage),
                }),
            )
        });
        let vertex_count = u32::try_from(vertices.len()).expect("mesh has too many vertices");
        let index_count = u32::try_from(mesh.indices.len()).expect("mesh has too many indices");
        // The mesh's copy for the geometry arena. The arena is the frame's (ADR 0065), so the
        // copy is queued and placed before the next frame draws.
        //
        // Meshlets for the GPU-driven path: a mesh that arrived from a cooked pack or a glTF
        // file already carries them; one a game built itself is cut here, which costs a
        // millisecond on a mesh of any size worth drawing this way.
        let arena_copy = self.assets.arena.then(|| {
            let meshlets = match self.assets.caps.gpu_driven {
                true => mesh
                    .meshlets
                    .clone()
                    .or_else(|| ackee_asset::meshlets::build(mesh)),
                false => None,
            };
            (
                bytemuck::cast_slice(&vertices).to_vec(),
                mesh.indices.clone(),
                meshlets,
            )
        });
        let skin_buffer = mesh.is_skinned().then(|| {
            // A mesh whose vertices stop at four influences has no second set at all, and gets
            // zeros for it: the same deformation, at the cost of the attributes.
            let skin: Vec<SkinVertex> = mesh
                .joints
                .iter()
                .zip(&mesh.weights)
                .enumerate()
                .map(|(vertex, (&joints, &weights))| SkinVertex {
                    joints,
                    weights,
                    joints1: mesh.joints1.get(vertex).copied().unwrap_or_default(),
                    weights1: mesh.weights1.get(vertex).copied().unwrap_or_default(),
                    joints2: mesh.joints2.get(vertex).copied().unwrap_or_default(),
                    weights2: mesh.weights2.get(vertex).copied().unwrap_or_default(),
                })
                .collect();
            self.assets
                .device
                .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("ackee mesh skin"),
                    contents: bytemuck::cast_slice(&skin),
                    // The skinning pass reads the same weights as a storage buffer.
                    usage: mesh_usage(wgpu::BufferUsages::VERTEX, self.assets.arena),
                })
        });
        // Which model-level weight each of the mesh's targets answers to. Worked out once here,
        // because both blendshape paths need it and neither has the model at hand again.
        let slots: Vec<u32> = mesh
            .morph_targets
            .iter()
            .enumerate()
            .map(|(index, target)| {
                morph_names
                    .iter()
                    .position(|name| *name == target.name)
                    .map_or(index as u32, |slot| slot as u32)
            })
            .collect();
        // The sparse record table the skinning pass reads is the Full tier's: without a compute
        // pass there is nothing to read it with.
        let morphs = self
            .assets
            .skinning_pass
            .then(|| crate::skinning::upload_morphs(&self.assets.device, mesh, &slots))
            .flatten();
        // The delta texture is every tier's, because the vertex path is every tier's fallback.
        let vertex_morphs = crate::morphs::upload_vertex_morphs(
            &self.assets.device,
            &self.assets.queue,
            mesh,
            slots,
        );
        let joint_spheres = match mesh.is_skinned() {
            true => crate::skinning::joint_spheres(mesh),
            false => Vec::new(),
        };
        // The furthest a shape can push a vertex, which a morphing draw's bounds are grown by.
        // Taken from the file rather than from the record table, because the record table is
        // the Full tier's and a Downlevel face is culled by the same box.
        let morph_displacement = mesh
            .morph_targets
            .iter()
            .flat_map(|target| target.positions.iter())
            .map(|delta| Vec3::from(*delta).length())
            .fold(0.0f32, f32::max);
        // Cloth, where the mesh's vertices carry paint. The topology is built whatever the
        // tier -- the engine asks for it to build its own simulation from, and the Downlevel
        // path has nothing else to weld by -- and only the buffers are the Full tier's.
        let cloth = crate::cloth::build_cloth(mesh).map(|topology| {
            crate::cloth_pass::upload_cloth(
                &self.assets.device,
                std::sync::Arc::new(topology),
                bytemuck::cast_slice(&vertices).to_vec(),
                self.assets.cloth_simulates,
            )
        });
        let bounds = Aabb::from_points(mesh.positions.iter().copied());
        let downlevel = self.upload_downlevel_sections(
            mesh,
            &vertices,
            (
                own_buffers.as_ref().map(|(v, i)| (v, i)),
                vertex_count,
                index_count,
            ),
            vertex_morphs.as_ref(),
            (bounds, &joint_spheres, morph_displacement),
        );
        let (vertex_buffer, index_buffer) = own_buffers.unzip();
        let handle = self.assets.meshes.insert(GpuMesh {
            vertex_buffer,
            index_buffer,
            geometry_source: None,
            vertex_count,
            index_count,
            skin_buffer,
            bounds: Aabb::from_points(mesh.positions.iter().copied()),
            morphs,
            vertex_morphs,
            joint_spheres,
            morph_displacement,
            cloth,
            downlevel,
        });
        // A section only folded draws the whole mesh's vertices and triangles, which are in the
        // arena under the handle just made. The sections were inserted first, as they always
        // were, so every handle is the one it was before the arena was the only copy.
        let folded: Vec<Handle<GpuMesh>> = self
            .assets
            .meshes
            .get(handle)
            .map(|whole| {
                whole
                    .downlevel
                    .iter()
                    .filter(|section| section.joints.is_empty())
                    .map(|section| section.mesh)
                    .collect()
            })
            .unwrap_or_default();
        for section in folded {
            if let Some(section) = self.assets.meshes.get_mut(section)
                && section.vertex_buffer.is_none()
            {
                section.geometry_source = Some(handle);
            }
        }
        if let Some((vertices, indices, meshlets)) = arena_copy {
            self.assets
                .pending
                .arena
                .push(crate::geometry::ArenaCommand::Place(
                    crate::geometry::ArenaUpload {
                        mesh: handle,
                        vertices,
                        indices,
                        meshlets,
                    },
                ));
        }
        handle
    }

    /// The meshes the Downlevel tier draws in place of `mesh` (see [`GpuMesh::downlevel`]):
    /// one per skin section where the mesh's joints pass a uniform palette, or one folded copy
    /// where only its influences pass eight. None for every other mesh.
    ///
    /// Each is inserted into the pool as a mesh of its own, so that a section is drawn exactly
    /// as any skinned mesh is -- its own vertices, its own indices, its own influences and its
    /// own block of the palette -- and nothing between the draw list and the pass has to know
    /// what a section is. The bounds and the joint spheres are the whole mesh's, since a section
    /// is culled with its character and posed by the same joints.
    fn upload_downlevel_sections(
        &mut self,
        mesh: &MeshData,
        vertices: &[Vertex],
        whole: (Option<(&wgpu::Buffer, &wgpu::Buffer)>, u32, u32),
        vertex_morphs: Option<&crate::morphs::VertexMorphs>,
        (bounds, joint_spheres, morph_displacement): (
            Aabb,
            &[Option<crate::skinning::JointSphere>],
            f32,
        ),
    ) -> Vec<DownlevelSection> {
        if !mesh.is_skinned() {
            return Vec::new();
        }
        let computed;
        let sections = if mesh.skin_sections.is_empty() {
            computed = ackee_asset::skin_sections::split(mesh, MAX_JOINTS_DOWNLEVEL);
            &computed
        } else {
            &mesh.skin_sections
        };
        // A section's own buffers, or none where it folds a mesh whose only copy is in the
        // arena (its source is set once that mesh has a handle).
        let section_mesh = |renderer: &mut Self,
                            buffers: Option<(wgpu::Buffer, wgpu::Buffer)>,
                            (vertex_count, index_count): (u32, u32),
                            skin: &[SkinVertex],
                            rows: Option<&[u32]>| {
            let skin_buffer =
                renderer
                    .assets
                    .device
                    .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("ackee mesh skin (Downlevel)"),
                        contents: bytemuck::cast_slice(skin),
                        usage: wgpu::BufferUsages::VERTEX,
                    });
            let vertex_morphs =
                vertex_morphs
                    .zip(rows)
                    .map(|(whole, rows)| crate::morphs::VertexMorphs {
                        view: whole.view.clone(),
                        rows: renderer.assets.device.create_buffer_init(
                            &wgpu::util::BufferInitDescriptor {
                                label: Some("ackee morph rows (Downlevel)"),
                                contents: bytemuck::cast_slice(rows),
                                usage: wgpu::BufferUsages::VERTEX,
                            },
                        ),
                        slots: whole.slots.clone(),
                    });
            let (vertex_buffer, index_buffer) = buffers.unzip();
            renderer.assets.meshes.insert(GpuMesh {
                vertex_buffer,
                index_buffer,
                geometry_source: None,
                vertex_count,
                index_count,
                skin_buffer: Some(skin_buffer),
                bounds,
                morphs: None,
                vertex_morphs,
                joint_spheres: joint_spheres.to_vec(),
                morph_displacement,
                cloth: None,
                downlevel: Vec::new(),
            })
        };
        let rows = vertex_morphs.and_then(|_| {
            let limit = self.assets.device.limits().max_texture_dimension_2d;
            crate::morphs::plan_morph_table(mesh, limit).map(|plan| plan.rows)
        });
        if sections.is_empty() {
            if !mesh.has_twelve_influences() {
                return Vec::new();
            }
            // Only folded: the same vertices and triangles, eight influences a vertex.
            let skin: Vec<SkinVertex> = (0..mesh.vertex_count())
                .map(|vertex| {
                    let (joints, weights) = mesh.folded_influences(vertex);
                    SkinVertex {
                        joints: joints[0],
                        weights: weights[0],
                        joints1: joints[1],
                        weights1: weights[1],
                        ..Default::default()
                    }
                })
                .collect();
            let (buffers, vertex_count, index_count) = whole;
            let handle = section_mesh(
                self,
                buffers.map(|(vertices, indices)| (vertices.clone(), indices.clone())),
                (vertex_count, index_count),
                &skin,
                rows.as_deref(),
            );
            return vec![DownlevelSection {
                mesh: handle,
                joints: Vec::new(),
            }];
        }
        let expanded = ackee_asset::skin_sections::expand(mesh, sections);
        let mut out = Vec::with_capacity(sections.len());
        for (section, range) in sections.iter().zip(&expanded.ranges) {
            let indices = &expanded.indices[range.start as usize..range.end as usize];
            // A section's copies are contiguous: they were made in the order its triangles
            // first named them.
            let first = indices.iter().copied().min().unwrap_or(0);
            let last = indices.iter().copied().max().map_or(0, |i| i + 1);
            let copies = first as usize..last as usize;
            let local: Vec<u32> = indices.iter().map(|&i| i - first).collect();
            let section_vertices: Vec<Vertex> = expanded.source[copies.clone()]
                .iter()
                .map(|&source| vertices[source as usize])
                .collect();
            let skin: Vec<SkinVertex> = copies
                .clone()
                .map(|copy| SkinVertex {
                    joints: expanded.joints[copy][0],
                    weights: expanded.weights[copy][0],
                    joints1: expanded.joints[copy][1],
                    weights1: expanded.weights[copy][1],
                    ..Default::default()
                })
                .collect();
            let section_rows: Option<Vec<u32>> = rows.as_ref().map(|rows| {
                expanded.source[copies.clone()]
                    .iter()
                    .map(|&source| rows[source as usize])
                    .collect()
            });
            let vertex_buffer =
                self.assets
                    .device
                    .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("ackee mesh vertices (skin section)"),
                        contents: bytemuck::cast_slice(&section_vertices),
                        usage: wgpu::BufferUsages::VERTEX,
                    });
            let index_buffer =
                self.assets
                    .device
                    .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("ackee mesh indices (skin section)"),
                        contents: bytemuck::cast_slice(&local),
                        usage: wgpu::BufferUsages::INDEX,
                    });
            let handle = section_mesh(
                self,
                Some((vertex_buffer, index_buffer)),
                (section_vertices.len() as u32, local.len() as u32),
                &skin,
                section_rows.as_deref(),
            );
            out.push(DownlevelSection {
                mesh: handle,
                joints: section.joints.clone(),
            });
        }
        out
    }

    /// Uploads a groom: the guides resampled, the children grown around them, and a card mesh
    /// built over a subset of the guides so that every groom has a far level of detail and a
    /// Downlevel representation without an artist having made one.
    ///
    /// The children are generated here rather than stored, from an integer hash of the guide
    /// and child indices, so two uploads of one groom -- in two runs, on two machines -- give
    /// the same strands. [`GroomData::cards`] replaces the generated card mesh with an
    /// authored one.
    pub fn upload_groom(&mut self, groom: &GroomData) -> Handle<GpuGroom> {
        use wgpu::BufferUsages as U;
        let built = crate::hair::build_groom(groom);
        // The buffers are only ever bound where the device has storage buffers at all; a
        // WebGL2-class device draws the cards and never looks at them.
        let storage = match self.assets.detected_caps.storage_buffers {
            true => U::STORAGE,
            false => U::COPY_DST,
        };
        let vec4s = |points: &[Vec3]| -> Vec<[f32; 4]> {
            match points.is_empty() {
                // A buffer of nothing cannot be created, let alone bound.
                true => vec![[0.0; 4]],
                false => points.iter().map(|p| [p.x, p.y, p.z, 0.0]).collect(),
            }
        };
        let buffer = |label: &str, contents: &[u8], usage: U| {
            self.assets
                .device
                .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some(label),
                    contents,
                    usage,
                })
        };
        let rest = buffer(
            "ackee groom guides",
            bytemuck::cast_slice(&vec4s(&built.guides)),
            storage,
        );
        let offsets = buffer(
            "ackee groom child offsets",
            bytemuck::cast_slice(&vec4s(&built.offsets)),
            storage,
        );
        let strands = match built.strands.is_empty() {
            true => vec![crate::hair::StrandRecord::default()],
            false => built.strands.clone(),
        };
        let strands = buffer(
            "ackee groom strands",
            bytemuck::cast_slice(&strands),
            storage,
        );
        let card_vertices = match built.cards.vertices.is_empty() {
            true => vec![crate::hair::HairCardVertex::default()],
            false => built.cards.vertices.clone(),
        };
        let cards = buffer(
            "ackee groom cards",
            bytemuck::cast_slice(&card_vertices),
            U::VERTEX,
        );
        let card_indices = buffer(
            "ackee groom card indices",
            bytemuck::cast_slice(match built.cards.indices.is_empty() {
                true => &[0u32][..],
                false => &built.cards.indices,
            }),
            U::INDEX,
        );
        if groom.children > crate::hair::MAX_CHILDREN {
            tracing::warn!(
                groom = %groom.name,
                children = groom.children,
                limit = crate::hair::MAX_CHILDREN,
                "a groom asks for more children per guide than the renderer grows",
            );
        }
        self.assets.grooms.insert(GpuGroom {
            name: groom.name.clone(),
            rest,
            offsets,
            strands,
            cards,
            card_indices,
            card_index_count: built.cards.indices.len() as u32,
            guide_count: built.guide_count,
            strand_count: built.strands.len() as u32,
            spacing: built.spacing,
            card_spacing: built.spacing * built.card_stride as f32,
            clump_coverage: built.clump_coverage,
            radius: built.radius,
            centre: built.centre,
            root_width: groom.root_width,
            tip_width: groom.tip_width,
            root_colour: groom.root_colour,
            tip_colour: groom.tip_colour,
            rest_points: built.guides,
            child_offsets: built.offsets,
            card_points: built.cards.vertices,
            card_guides: built.card_guides,
        })
    }

    /// Gives a groom's buffers back. Hair still naming it draws nothing.
    pub fn destroy_groom(&mut self, groom: Handle<GpuGroom>) -> bool {
        self.assets.grooms.remove(groom).is_some()
    }

    pub fn groom(&self, groom: Handle<GpuGroom>) -> Option<&GpuGroom> {
        self.assets.grooms.get(groom)
    }

    /// The guides a groom was uploaded with, resampled to [`HAIR_POINTS`](crate::HAIR_POINTS)
    /// points each, in the root's space.
    ///
    /// Here so that a test can compare what two uploads produced without a read-back: the
    /// buffers are written from exactly these.
    pub fn groom_guides(&self, groom: Handle<GpuGroom>) -> Option<&[Vec3]> {
        self.assets
            .grooms
            .get(groom)
            .map(|groom| &groom.rest_points[..])
    }

    /// Every strand's offset from its guide, point by point, as it was uploaded. The guides
    /// come first and are offset from themselves by nothing.
    pub fn groom_child_offsets(&self, groom: Handle<GpuGroom>) -> Option<&[Vec3]> {
        self.assets
            .grooms
            .get(groom)
            .map(|groom| &groom.child_offsets[..])
    }

    /// How many strands a groom came to, guides and children together.
    pub fn groom_strands(&self, groom: Handle<GpuGroom>) -> Option<(u32, u32)> {
        self.assets
            .grooms
            .get(groom)
            .map(|groom| (groom.guide_count, groom.strand_count))
    }

    pub fn hair_settings(&self) -> HairSettings {
        self.assets.settings.hair
    }

    pub fn set_hair_settings(&mut self, settings: HairSettings) {
        self.assets.settings.hair = settings;
        if let Some(frame) = self.frame.eager() {
            frame.hair_settings = settings;
        }
    }

    /// Advances the hair simulation by a fixed step on the next frame.
    ///
    /// The renderer has no notion of fixed time of its own: it reads the world's `Time` for the
    /// frame's step, and that is a frame's step rather than a tick's. A game that steps its
    /// physics at a fixed rate calls this once a tick with that rate, and the next frame's
    /// simulation advances by the sum of what it was told rather than by however long the frame
    /// took. Never calling it leaves hair on the frame's own step, which is what a scene that
    /// has no fixed step wants.
    pub fn step_hair(&mut self, delta: f32) {
        if delta.is_finite() && delta > 0.0 {
            *self.assets.settings.hair_step.get_or_insert(0.0) += delta;
        }
    }

    /// What one frame's hair came to, which is also in [`RenderStats::hair`].
    pub fn hair_stats(&self) -> crate::hair::HairStats {
        self.frame.sync().hair.stats()
    }
}

impl RenderFrame {
    /// This frame's grooms, as the hair passes want them: the world-space root each one is
    /// pinned to, its capsules in world space, and how big it is on screen.
    ///
    /// `skinned` is here for [`HairRoot::JointOf`], which reaches a joint of an entity other
    /// than the one wearing the groom. That is the ordinary case for a character: a groom is a
    /// component, several grooms means several entities, and they all ride one skeleton. The
    /// palettes are gathered by entity rather than looked up one at a time because a crowd is
    /// many grooms over few skeletons.
    fn hair_entries<'w>(
        &self,
        content: &'w [WornHair],
        skinned: &'w [SkinnedEntry],
        view: &FrameCamera,
    ) -> Vec<HairEntry<'w>> {
        let wanted = content
            .iter()
            .any(|(_, _, hair, _)| matches!(hair.root, HairRoot::JointOf { .. }));
        let palettes: std::collections::HashMap<Entity, (Mat4, &'w [Mat4])> = match wanted {
            false => std::collections::HashMap::new(),
            true => skinned
                .iter()
                .filter_map(|(entity, model, renderer, ..)| {
                    Some(((*entity)?, (*model, &renderer.joints[..])))
                })
                .collect(),
        };
        // A groom's points are in the character's space, so what puts them on a head is that
        // joint's *skinning* matrix -- the joint's global times its inverse bind, which is what
        // a palette entry already is. `bind_global` is whatever takes the groom's own points
        // into that bind space, and is the identity for every groom that came out of a side-car.
        let joint = |palette: Option<&[Mat4]>, index: u32, bind_global: Mat4| {
            palette
                .and_then(|palette| palette.get(index as usize))
                .map_or(bind_global, |skinning| *skinning * bind_global)
        };
        content
            .iter()
            .filter_map(|(entity, model, hair, palette)| {
                let groom = self.drawn.grooms.get(hair.groom)?;
                // The model matrix is the wearer's, except where the groom rides another
                // entity's joint: then it is that entity's, because the joint and the palette
                // it came from are in that entity's model space and nothing else would agree.
                let (model, local) = match hair.root {
                    HairRoot::Transform(matrix) => (*model, matrix),
                    HairRoot::Joint { index, bind_global } => {
                        (*model, joint(palette.as_deref(), index, bind_global))
                    }
                    HairRoot::JointOf {
                        entity,
                        index,
                        bind_global,
                    } => match palettes.get(&entity) {
                        Some((other, palette)) => {
                            (*other, joint(Some(palette), index, bind_global))
                        }
                        None => (*model, bind_global),
                    },
                };
                let root = model * local;
                let bounds = Aabb {
                    min: groom.centre - Vec3::splat(groom.radius),
                    max: groom.centre + Vec3::splat(groom.radius),
                };
                Some(HairEntry {
                    entity: *entity,
                    hair,
                    root,
                    capsules: hair
                        .capsules
                        .iter()
                        .map(|capsule| crate::hair::HairCapsule {
                            a: model.transform_point3(capsule.a),
                            b: model.transform_point3(capsule.b),
                            radius: capsule.radius * model_scale(&model),
                        })
                        .collect(),
                    // In pixels, which is the unit `lod_cards` and `lod_strands` are written in:
                    // `screen_size` gives a fraction of the view's height, and what decides
                    // whether a fibre is worth drawing is how many pixels it has to cover.
                    screen_size: screen_size(view, &root, &bounds) * self.height.max(1) as f32,
                })
            })
            .collect()
    }

    /// Writes the garments an engine steps itself into copies of their meshes, and says which
    /// draw binds which copy.
    ///
    /// The Downlevel tier has no compute pass and no arena to pose into, so a cloth it draws
    /// cannot be a posed copy: it is an ordinary mesh with a vertex buffer of this entity's own,
    /// rewritten each frame from the particles the engine handed in. The same path runs on the
    /// Full tier wherever positions are supplied, because a deterministic replay has to draw the
    /// same frame on both tiers and the only way to promise that is to draw it the same way.
    ///
    /// The copies are the frame's own ([`crate::frame_meshes`]): the mesh pool is only read
    /// here, for the painted mesh a copy is made from.
    fn prepare_supplied_cloth(
        &mut self,
        cloth: &[(Entity, Mat4, crate::cloth::ClothRenderer)],
        entries: &[SceneEntry],
    ) -> std::collections::HashMap<(Entity, u32), Handle<GpuMesh>> {
        let mut copies = std::collections::HashMap::new();
        let mut registry = std::mem::take(&mut self.cloth_cpu);
        let mut scratch = std::mem::take(&mut self.cloth_scratch);
        registry.begin(self.frame_number);
        if !cloth.is_empty() {
            // What the frame actually asks for, gathered before any copy is made or written.
            let wanted: Vec<(Entity, u32, Handle<GpuMesh>, Mat4)> = entries
                .iter()
                .filter_map(|(entity, model, mesh, _, _, _, slot, _)| {
                    let entity = (*entity)?;
                    let renderer = cloth_for(cloth, entity, *slot)?;
                    let positions = renderer.positions.as_ref()?;
                    let painted = self.drawn.meshes.get(*mesh)?.cloth()?;
                    if renderer.blend <= 0.0 || positions.is_empty() {
                        return None;
                    }
                    if painted.particle_count() > crate::cloth::MAX_DOWNLEVEL_CLOTH_VERTICES {
                        if registry.warn_once(*mesh) {
                            tracing::warn!(
                                particles = painted.particle_count(),
                                limit = crate::cloth::MAX_DOWNLEVEL_CLOTH_VERTICES,
                                "the cloth mesh has more particles than a CPU-stepped garment \
                                 carries; it is drawn skinned instead",
                            );
                        }
                        return None;
                    }
                    Some((entity, *slot, *mesh, *model))
                })
                .collect();
            // The copies themselves, into the frame's own meshes.
            for &(entity, slot, mesh, _) in &wanted {
                if registry.copy_of(entity, slot, mesh).is_some() {
                    continue;
                }
                let Some(clone) = self.clone_mesh_for_cloth(mesh) else {
                    continue;
                };
                let handle = self.cloth_meshes.insert(clone);
                registry.insert(entity, slot, mesh, handle);
            }
            for (entity, slot, mesh, model) in wanted {
                let (Some(copy), Some(painted), Some(renderer)) = (
                    registry.copy_of(entity, slot, mesh),
                    self.drawn.meshes.get(mesh).and_then(|mesh| mesh.cloth()),
                    cloth_for(cloth, entity, slot),
                ) else {
                    continue;
                };
                let positions = renderer.positions.as_ref().expect("filtered above");
                let bounds = crate::cloth_pass::write_cloth_vertices(
                    painted,
                    positions,
                    model,
                    &mut scratch,
                );
                let Some(target) = self.cloth_meshes.get(copy) else {
                    continue;
                };
                let Some(vertex_buffer) = target.vertex_buffer.as_ref() else {
                    continue;
                };
                self.queue
                    .write_buffer(vertex_buffer, 0, bytemuck::cast_slice(scratch.vertices()));
                let particles = painted.particle_count();
                // The cloth moved: the box it is culled by is the one it moved into rather than
                // the one it was authored in.
                if let Some(target) = self.cloth_meshes.get_mut(copy) {
                    target.bounds = bounds;
                }
                registry.touch(entity, slot, particles);
                copies.insert((entity, slot), copy);
            }
        }
        for dropped in registry.retire() {
            self.cloth_meshes.remove(dropped);
        }
        self.cloth_cpu = registry;
        self.cloth_scratch = scratch;
        copies
    }

    /// One entity's own copy of a painted mesh: the same triangles, a vertex buffer of its own,
    /// and none of the things a posed copy has.
    ///
    /// It carries no skin (the deformation is already in the vertices), no arena range, no
    /// meshlets and no blendshapes: every one of those describes the mesh it was cloned from
    /// rather than this one, which is a buffer something rewrites every frame.
    fn clone_mesh_for_cloth(&self, source: Handle<GpuMesh>) -> Option<GpuMesh> {
        let mesh = self.drawn.meshes.get(source)?;
        let bytes = mesh.cloth()?.vertices.len() as u64 * 4;
        let vertex_buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ackee cloth vertices"),
            size: bytes,
            usage: mesh_usage(
                wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                self.mesh_storage,
            ),
            mapped_at_creation: false,
        });
        Some(GpuMesh {
            vertex_buffer: Some(vertex_buffer),
            // The source's triangles: its own index buffer, or its slice of the arena.
            index_buffer: mesh.index_buffer.clone(),
            geometry_source: Some(mesh.geometry_source.unwrap_or(source)),
            vertex_count: (bytes / crate::geometry::ARENA_VERTEX_STRIDE) as u32,
            index_count: mesh.index_count(),
            skin_buffer: None,
            bounds: mesh.bounds(),
            morphs: None,
            vertex_morphs: None,
            joint_spheres: Vec::new(),
            morph_displacement: 0.0,
            cloth: None,
            downlevel: Vec::new(),
        })
    }
}

impl Renderer {
    /// Advances the cloth simulation by a fixed step on the next frame.
    ///
    /// The same contract as [`Renderer::step_hair`], and for the same reason: the renderer reads
    /// the world's `Time` for the frame's step, which is a frame's step rather than a tick's. A
    /// game that steps its physics at a fixed rate calls this once a tick with that rate, and
    /// the next frame's solve advances by the sum of what it was told. Never calling it leaves
    /// cloth on the frame's own step.
    pub fn step_cloth(&mut self, delta: f32) {
        if delta.is_finite() && delta > 0.0 {
            *self.assets.settings.cloth_step.get_or_insert(0.0) += delta;
        }
    }

    /// Advances both of the renderer's simulations, which is what a fixed tick wants: hair and
    /// cloth are stepped by the same clock in every game that has both.
    pub fn step_simulations(&mut self, delta: f32) {
        self.step_hair(delta);
        self.step_cloth(delta);
    }

    /// The particles a painted mesh was welded into: what an engine builds its own
    /// `ackee_anim::xpbd::ClothSim` from, and the order
    /// [`ClothRenderer::positions`](crate::ClothRenderer::positions) is read in.
    ///
    /// `rest`, `paint` and `triangles` are the simulation's; `weld` maps each render vertex to
    /// its particle, for anything that wants to go the other way. `None` for a mesh nothing
    /// painted.
    pub fn cloth_particles(
        &self,
        mesh: Handle<GpuMesh>,
    ) -> Option<std::sync::Arc<crate::ClothTopology>> {
        self.assets
            .meshes
            .get(mesh)
            .and_then(|mesh| mesh.cloth())
            .map(|cloth| std::sync::Arc::clone(&cloth.topology))
    }

    /// What one frame's cloth came to, which is also in [`RenderStats::cloth`].
    pub fn cloth_stats(&self) -> crate::cloth::ClothStats {
        self.frame.sync().cloth_stats()
    }
}

impl RenderFrame {
    /// See [`Renderer::cloth_stats`].
    pub fn cloth_stats(&self) -> crate::cloth::ClothStats {
        let gpu = self.cloth.stats();
        let cpu = self.cloth_cpu.stats();
        crate::cloth::ClothStats {
            cloths: gpu.cloths + cpu.cloths,
            supplied: cpu.supplied,
            ..gpu
        }
    }
}

impl Renderer {
    /// One garment's particles, read back out of the solver's own buffer, for the tests that
    /// compare the compute path with `ackee_anim`'s.
    #[doc(hidden)]
    #[cfg(not(target_arch = "wasm32"))]
    pub fn read_cloth_particles(&self, entity: Entity, slot: u32) -> Option<Vec<Vec3>> {
        self.frame.sync().cloth.read_particles(
            &self.frame.sync().device,
            &self.frame.sync().queue,
            entity,
            slot,
        )
    }

    /// Uploads an sRGB color texture with a single level, for sprites and UI images. Material
    /// maps use [`Renderer::upload_texture_with`].
    pub fn upload_texture(&mut self, image: &ImageData) -> Handle<GpuTexture> {
        self.upload_texture_with(image, TextureOptions::SPRITE)
    }

    /// Uploads a loaded texture: an image with [`Renderer::upload_texture_with`], a cooked
    /// texture with [`Renderer::upload_cooked_texture`] (whose own mip chain replaces
    /// `options.mipmaps`).
    pub fn upload_texture_data(
        &mut self,
        texture: &TextureData,
        options: TextureOptions,
    ) -> Handle<GpuTexture> {
        match texture {
            TextureData::Image(image) => self.upload_texture_with(image, options),
            TextureData::Cooked(cooked) => self.upload_cooked_texture(cooked, options.color_space),
            TextureData::Streamed(streamed) => {
                self.upload_streamed_texture(streamed, options.color_space)
            }
        }
    }

    /// Uploads a cooked texture whose top levels stream (Phase 28i): with a texture budget
    /// ([`Renderer::texture_streaming_active`]) its tail now and the rest as the frames ask for
    /// it; without one, every level read now, which is exactly the texture it was split from.
    pub fn upload_streamed_texture(
        &mut self,
        texture: &ackee_asset::StreamedTexture,
        color_space: ColorSpace,
    ) -> Handle<GpuTexture> {
        if self.texture_streaming_active()
            && let Some(handle) =
                self.upload_streamed(std::sync::Arc::new(texture.clone()), color_space)
        {
            return handle;
        }
        match texture.to_cooked() {
            Ok(cooked) => self.upload_cooked_whole(&cooked, color_space),
            Err(error) => {
                tracing::warn!(%error, "a streamed texture's levels cannot be read; its tail is drawn");
                self.upload_cooked_whole(&texture.tail_texture(), color_space)
            }
        }
    }

    /// Uploads a cooked texture with its mip chain. Block-compressed levels upload as they
    /// are when the GPU supports BC textures ([`RenderCaps::compressed_textures`]), and are
    /// decoded to RGBA8 otherwise.
    ///
    /// With a texture budget ([`Renderer::texture_streaming_active`]), a texture large enough
    /// streams from memory: its tail resident and its top levels kept here until the frames
    /// ask for them.
    pub fn upload_cooked_texture(
        &mut self,
        texture: &CookedTexture,
        color_space: ColorSpace,
    ) -> Handle<GpuTexture> {
        if self.texture_streaming_active()
            && let Some(streamed) = ackee_asset::StreamedTexture::from_cooked(
                texture,
                ackee_asset::DEFAULT_STREAM_MIN_SIZE,
            )
            && let Some(handle) = self.upload_streamed(std::sync::Arc::new(streamed), color_space)
        {
            return handle;
        }
        self.upload_cooked_whole(texture, color_space)
    }

    /// [`Renderer::upload_cooked_texture`] with every level resident.
    fn upload_cooked_whole(
        &mut self,
        texture: &CookedTexture,
        color_space: ColorSpace,
    ) -> Handle<GpuTexture> {
        // A map larger than the device can hold is not a reason to lose the frame. A cooked
        // texture already carries the smaller versions of itself, so the top levels are simply
        // not uploaded and the first one that fits becomes level zero. The scalability's
        // `texture_quality` caps it further, the same way (ADR 0071).
        let limit = self.material_texture_limit();
        let dropped = levels_over_limit(texture.width, texture.height, texture.levels.len(), limit);
        if dropped > 0 {
            let (width, height) = (texture.width, texture.height);
            let kept = mip_size(width, height, dropped);
            tracing::warn!(
                width,
                height,
                limit,
                "the texture is larger than this GPU allows; its top {dropped} mip levels are \
                 dropped, leaving {}x{}",
                kept.0,
                kept.1,
            );
            if !fits_texture_limit(kept.0, kept.1, limit) {
                // A chain that stops before a level that fits (a cooked texture with only some
                // of its mips): decode what is left and shrink it the way a raw image is.
                let smallest = texture.decode_level(texture.levels.len() - 1);
                return self.upload_texture_with(
                    &smallest,
                    TextureOptions {
                        color_space,
                        mipmaps: true,
                    },
                );
            }
            let trimmed = CookedTexture {
                width: kept.0,
                height: kept.1,
                encoding: texture.encoding,
                levels: texture.levels[dropped..].to_vec(),
            };
            return self.upload_cooked_whole(&trimmed, color_space);
        }
        let srgb = color_space == ColorSpace::Srgb;
        let compressed = self.assets.caps.compressed_textures;
        let (format, data): (wgpu::TextureFormat, Vec<u8>) = match texture.encoding {
            TextureEncoding::Bc7 if compressed => (
                if srgb {
                    wgpu::TextureFormat::Bc7RgbaUnormSrgb
                } else {
                    wgpu::TextureFormat::Bc7RgbaUnorm
                },
                texture.levels.concat(),
            ),
            TextureEncoding::Bc5 if compressed => {
                (wgpu::TextureFormat::Bc5RgUnorm, texture.levels.concat())
            }
            // Linear light, whatever the slot's colour space: neither format has an sRGB form.
            TextureEncoding::Bc6h if compressed => {
                (wgpu::TextureFormat::Bc6hRgbUfloat, texture.levels.concat())
            }
            TextureEncoding::Rgba16f => (wgpu::TextureFormat::Rgba16Float, texture.levels.concat()),
            TextureEncoding::Bc6h => (
                wgpu::TextureFormat::Rgba16Float,
                (0..texture.levels.len())
                    .flat_map(|level| texture.decode_level_rgba16f(level))
                    .collect(),
            ),
            TextureEncoding::Rgba8 => (rgba8_format(color_space), texture.levels.concat()),
            TextureEncoding::Bc7 | TextureEncoding::Bc5 => (
                rgba8_format(color_space),
                (0..texture.levels.len())
                    .flat_map(|level| texture.decode_level(level).rgba8)
                    .collect(),
            ),
        };
        let handle = self.create_texture(
            texture.width,
            texture.height,
            texture.levels.len() as u32,
            format,
            &data,
        );
        let gpu = self.assets.textures.get_mut(handle).expect("just created");
        gpu.options = TextureOptions {
            color_space,
            mipmaps: true,
        };
        handle
    }

    /// Uploads a texture in the given color space, with a mip chain if asked.
    pub fn upload_texture_with(
        &mut self,
        image: &ImageData,
        options: TextureOptions,
    ) -> Handle<GpuTexture> {
        assert_eq!(
            image.rgba8.len(),
            (image.width * image.height * 4) as usize,
            "image data size mismatch"
        );
        // A raw image has no smaller version of itself to fall back on, so one is made: halved,
        // averaging each 2x2 block, until both sides fit what the device allows -- and, for a
        // material map (one with mips), what the scalability's `texture_quality` allows.
        let limit = match options.mipmaps {
            true => self.material_texture_limit(),
            false => self.assets.caps.max_texture_size,
        };
        if !fits_texture_limit(image.width, image.height, limit) {
            let fitted = downsample_to_fit(image, options.color_space, limit);
            tracing::warn!(
                width = image.width,
                height = image.height,
                limit,
                "the image is larger than this GPU allows; it is downsampled to {}x{}",
                fitted.width,
                fitted.height,
            );
            return self.upload_texture_with(&fitted, options);
        }
        let levels = if options.mipmaps {
            image.mip_chain(options.color_space)
        } else {
            vec![image.clone()]
        };
        // With a texture budget a material map large enough streams from memory, its chain
        // built here as it would have been uploaded (Phase 28i).
        if options.mipmaps
            && self.texture_streaming_active()
            && image.width.max(image.height) >= ackee_asset::DEFAULT_STREAM_MIN_SIZE
        {
            let cooked = CookedTexture {
                width: image.width,
                height: image.height,
                encoding: TextureEncoding::Rgba8,
                levels: levels.iter().map(|level| level.rgba8.clone()).collect(),
            };
            if let Some(streamed) = ackee_asset::StreamedTexture::from_cooked(
                &cooked,
                ackee_asset::DEFAULT_STREAM_MIN_SIZE,
            ) && let Some(handle) =
                self.upload_streamed(std::sync::Arc::new(streamed), options.color_space)
            {
                return handle;
            }
        }
        let data: Vec<u8> = levels
            .iter()
            .flat_map(|l| l.rgba8.iter().copied())
            .collect();
        let handle = self.create_texture(
            image.width,
            image.height,
            levels.len() as u32,
            rgba8_format(options.color_space),
            &data,
        );
        self.assets
            .textures
            .get_mut(handle)
            .expect("just created")
            .options = options;
        handle
    }

    /// The largest a material texture is uploaded at: the device's limit, under the
    /// scalability's `texture_quality`.
    fn material_texture_limit(&self) -> u32 {
        let device = self.assets.caps.max_texture_size;
        match self.assets.settings.scalability.max_texture_size() {
            Some(cap) => cap.min(device),
            None => device,
        }
    }

    /// Creates a sampled texture from every mip level's bytes, level 0 first.
    fn create_texture(
        &mut self,
        width: u32,
        height: u32,
        mip_level_count: u32,
        format: wgpu::TextureFormat,
        data: &[u8],
    ) -> Handle<GpuTexture> {
        self.create_texture_with_usage(
            width,
            height,
            mip_level_count,
            format,
            data,
            wgpu::TextureUsages::TEXTURE_BINDING,
        )
    }

    /// [`Self::create_texture`] with the usages a streamed texture also needs: it is copied
    /// from when its residency changes.
    fn create_texture_with_usage(
        &mut self,
        width: u32,
        height: u32,
        mip_level_count: u32,
        format: wgpu::TextureFormat,
        data: &[u8],
        usage: wgpu::TextureUsages,
    ) -> Handle<GpuTexture> {
        let texture = self.assets.device.create_texture_with_data(
            &self.assets.queue,
            &wgpu::TextureDescriptor {
                label: Some("ackee texture"),
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage,
                view_formats: &[],
            },
            wgpu::util::TextureDataOrder::LayerMajor,
            data,
        );
        let view = texture.create_view(&Default::default());
        // A new texture may be the one that lengthens the bindless array.
        self.assets.settings.material_table_stale = true;
        self.assets.textures.insert(GpuTexture {
            _texture: texture,
            view,
            options: TextureOptions::SPRITE,
            bytes: data.len() as u64,
            stream: None,
        })
    }

    /// Whether cooked BC textures upload compressed. They can be turned off (to test what GPUs
    /// without BC support see), but only turned on where the GPU supports them. Affects
    /// textures uploaded afterwards.
    pub fn set_compressed_textures(&mut self, enabled: bool) -> Result<(), String> {
        if enabled && !self.assets.detected_caps.compressed_textures {
            return Err("this GPU doesn't support BC textures".into());
        }
        self.frame
            .command(FrameCommand::SetCompressedTextures(enabled))?;
        self.assets.caps.compressed_textures = enabled;
        Ok(())
    }
}

impl RenderFrame {
    /// See [`Renderer::set_compressed_textures`].
    fn set_compressed_textures(&mut self, enabled: bool) -> Result<(), String> {
        if enabled && !self.detected_caps.compressed_textures {
            return Err("this GPU doesn't support BC textures".into());
        }
        self.caps.compressed_textures = enabled;
        Ok(())
    }
}

impl Renderer {
    /// Creates a material. Stale texture handles sample as if the map were missing.
    pub fn create_material(&mut self, desc: MaterialDesc) -> Handle<Material> {
        let profile = self.subsurface_index(&desc);
        let material = self.build_material(desc, profile);
        self.assets.settings.material_table_stale = true;
        let handle = self.assets.materials.insert(material);
        self.assets.streaming.users.add(handle, &desc);
        handle
    }

    /// Changes a material in place (material file hot reload); entities using the handle draw
    /// with the new parameters.
    pub fn update_material(&mut self, handle: Handle<Material>, desc: MaterialDesc) -> bool {
        if !self.assets.materials.contains(handle) {
            return false;
        }
        let profile = self.subsurface_index(&desc);
        let mut rebuilt = self.build_material(desc, profile);
        let slot = self
            .assets
            .materials
            .get_mut(handle)
            .expect("checked above");
        self.assets.streaming.users.remove(handle, &slot.desc);
        self.assets.streaming.users.add(handle, &desc);
        // A hot reload replaces what the file said and not what the model did: the wrinkle
        // names were resolved against a model this material never mentions, and resolving them
        // again would need it back.
        rebuilt.wrinkles = slot.wrinkles;
        *slot = rebuilt;
        self.assets.settings.material_table_stale = true;
        true
    }

    /// Tells a skin material which morph target drives each of its wrinkle maps.
    ///
    /// The names are resolved against the model's own list here, once, exactly as a primitive's
    /// morph targets are when it is uploaded -- `morph_names` is
    /// [`ackee_asset::ModelData::morph_names`], the same list a
    /// [`MorphWeights`](crate::MorphWeights) is indexed by. Afterwards a frame reads an index,
    /// which is what lets a crowd of faces crease without a string comparison in it.
    ///
    /// A drive naming a shape the model has not got is kept and reads as zero, so a character
    /// whose rig is missing a brow shape loses the brow wrinkle and nothing else. Returns
    /// whether the material exists.
    pub fn set_material_wrinkles(
        &mut self,
        handle: Handle<Material>,
        drives: &[crate::faces::WrinkleDrive],
        morph_names: &[String],
    ) -> bool {
        let Some(material) = self.assets.materials.get_mut(handle) else {
            return false;
        };
        material.wrinkles = Default::default();
        for drive in drives {
            let Some(slot) = material.wrinkles.get_mut(drive.map) else {
                ackee_core::log::warn!(
                    map = drive.map,
                    limit = crate::faces::WRINKLE_MAPS,
                    "a wrinkle drive names a map this material has no room for",
                );
                continue;
            };
            let resolved = morph_names.iter().position(|name| *name == drive.morph);
            if resolved.is_none() {
                ackee_core::log::warn!(
                    morph = drive.morph.as_str(),
                    "a wrinkle map is driven by a shape this model has not got; it stays flat",
                );
            }
            *slot = crate::faces::ResolvedWrinkle {
                slot: resolved.map(|index| index as u32),
                gain: drive.gain,
            };
        }
        true
    }

    /// Fixes the pupil at a fraction of the iris radius instead of letting the light decide,
    /// or hands it back to the light with `None`.
    ///
    /// A shot is directed. A close-up cutting from a window to a candle wants the pupil the
    /// storyboard says, not the one a second and a half of adaptation would have reached by
    /// the frame the cut lands on, and an eye in a photograph of a lighting setup wants the
    /// pupil the photograph had. This is the override; everything else follows the scene.
    pub fn set_pupil(&mut self, radius: Option<f32>) {
        self.assets.settings.pupil = radius;
        self.assets.settings.pupil_reset |= radius.is_none();
        if let Some(frame) = self.frame.eager() {
            frame.apply_pupil(radius, radius.is_none());
        }
    }
}

impl RenderFrame {
    /// The frame half's pupil takes the override, and starts its adaptation over where it was
    /// handed back to the light.
    fn apply_pupil(&mut self, radius: Option<f32>, reset: bool) {
        self.pupil_override = radius;
        if reset {
            self.pupil.reset();
        }
    }
}

impl Renderer {
    /// Where the pupil is now, as a fraction of an eye material's own iris radius.
    pub fn pupil(&self) -> f32 {
        self.frame.sync().pupil_radius
    }
}

impl RenderFrame {
    /// The pupils and the wrinkles of every face in the frame.
    ///
    /// Pupil first: an eye adapts to the light that is there, not to the exposure the image is
    /// developed at, so the meter is the scene's own key illuminance -- the directional lights,
    /// the ambient, and what the local lights deliver where the camera is standing, which is
    /// close enough to where the face is for a portrait and is a number the CPU already has.
    /// Metering it on the GPU beside the auto-exposure histogram would be more faithful and
    /// would cost a readback, and a readback is a frame of latency in the one place a frame of
    /// latency is visible.
    fn update_character_materials(
        &mut self,
        content: &FrameContent,
        local_lights: &[&LocalLight],
        camera: Vec3,
        surface_light: [f32; 3],
        ambient: [f32; 3],
    ) {
        let mut luminance = LUMINANCE_WEIGHTS
            .iter()
            .zip(surface_light.iter().zip(ambient))
            .map(|(weight, (direct, ambient))| weight * (direct + ambient))
            .sum::<f32>();
        for (transform, extra) in &content.extra_directional {
            let _ = transform;
            luminance += LUMINANCE_WEIGHTS
                .iter()
                .zip(extra.color)
                .map(|(weight, colour)| weight * colour * extra.intensity)
                .sum::<f32>();
        }
        for light in local_lights {
            // Candela over the square of the distance is lux, windowed by the light's range
            // the way the shader windows it, and the renderer's unit is the kilolux.
            let distance = (light.position - camera).length().max(0.1);
            if distance > light.range {
                continue;
            }
            let grey = LUMINANCE_WEIGHTS
                .iter()
                .zip(light.color)
                .map(|(weight, colour)| weight * colour)
                .sum::<f32>();
            luminance += grey * light.intensity / (distance * distance) / LUX_PER_LIGHT_UNIT;
        }
        self.pupil_radius = match self.pupil_override {
            Some(fixed) => fixed,
            None => self.pupil.advance(luminance, self.frame_delta),
        };

        // Which entity's shapes drive which material's wrinkles. A material is shared, so what
        // a frame can do is drive it from the faces that wear it; two characters sharing one
        // skin material and making different expressions is one material and two expressions,
        // and the last one written is the one both wear. Faces are authored per character, so
        // the case is a warning in a book rather than a mechanism in a renderer.
        let mut updates: Vec<(Handle<Material>, Option<&[f32]>)> = Vec::new();
        let weights_of = |entity: Option<Entity>| -> Option<&[f32]> {
            let entity = entity?;
            content
                .morphs
                .iter()
                .find(|(e, _)| *e == entity)
                .map(|(_, w)| w.weights.as_slice())
        };
        for (entity, _, renderer, ..) in &content.meshes {
            updates.push((renderer.material, weights_of(*entity)));
        }
        for (entity, _, renderer, parts, _, levels) in &content.skinned {
            let weights = weights_of(*entity);
            updates.push((renderer.material, weights));
            updates.extend(parts.iter().map(|part| (part.material, weights)));
            updates.extend(
                levels
                    .iter()
                    .map(|(_, _, material, ..)| (*material, weights)),
            );
            updates.extend(
                levels
                    .iter()
                    .flat_map(|level| &level.4)
                    .map(|part| (part.material, weights)),
            );
        }
        let pupil = self.pupil_radius;
        // The material pool is only read: the words are the frame's (`CharacterUniforms`).
        self.character_uniforms.retain_live(&self.drawn.materials);
        for (handle, weights) in updates {
            let Some(material) = self.drawn.materials.get(handle) else {
                continue;
            };
            match material.desc.surface_kind {
                crate::faces::SurfaceKind::Skin => {
                    if material.desc.wrinkle_texture.is_none() {
                        continue;
                    }
                    let words = self.character_uniforms.words(handle, material);
                    if words.set_wrinkle_weights(&material.wrinkles, weights.unwrap_or(&[])) {
                        self.queue.write_buffer(
                            &material.uniform,
                            WRINKLE_OFFSET,
                            bytemuck::bytes_of(&words.wrinkles),
                        );
                    }
                }
                kind if kind.is_eye() => {
                    // The pupil is the eye's alone; the tearline and the occlusion shell have
                    // no iris to put one in.
                    if kind != crate::faces::SurfaceKind::Eye {
                        continue;
                    }
                    let radius = material.desc.eye.pupil_override.unwrap_or_else(|| {
                        let (low, high) =
                            (material.desc.eye.pupil_min, material.desc.eye.pupil_max);
                        low + (high - low) * pupil.clamp(0.0, 1.0)
                    });
                    let words = self.character_uniforms.words(handle, material);
                    if words.set_pupil(radius) {
                        self.queue.write_buffer(
                            &material.uniform,
                            PUPIL_OFFSET,
                            bytemuck::bytes_of(&words.pupil),
                        );
                    }
                }
                _ => {}
            }
        }
    }
}

impl Renderer {
    /// Which morph slot drives each of a skin material's wrinkle maps, as
    /// [`Renderer::set_material_wrinkles`] resolved them. `None` in a slot is a drive whose
    /// shape the model has not got, or a map nothing drives.
    pub fn material_wrinkle_slots(
        &self,
        handle: Handle<Material>,
    ) -> Option<[Option<u32>; crate::faces::WRINKLE_MAPS]> {
        let material = self.assets.materials.get(handle)?;
        Some(std::array::from_fn(|i| material.wrinkles[i].slot))
    }

    /// The parameters a material was created with.
    pub fn material_desc(&self, handle: Handle<Material>) -> Option<&MaterialDesc> {
        self.assets.materials.get(handle).map(|m| &m.desc)
    }

    /// Frees a material. Entities still referencing it are skipped when drawing.
    pub fn remove_material(&mut self, handle: Handle<Material>) -> bool {
        let removed = self.assets.materials.remove(handle);
        if let Some(material) = &removed {
            self.assets.streaming.users.remove(handle, &material.desc);
        }
        let removed = removed.is_some();
        // The table keeps a slot per material handle, so a freed one is zeroed rather than
        // shifting every material after it: entries must stay where the handles point.
        self.assets.settings.material_table_stale |= removed;
        removed
    }

    pub fn material_count(&self) -> usize {
        self.assets.materials.len()
    }

    /// The index a material's diffusion profile has, giving it one if the scene has not used
    /// it yet. Separate from `build_material` because taking an index is the one part of
    /// building a material that changes the renderer.
    fn subsurface_index(&mut self, desc: &MaterialDesc) -> Option<u32> {
        desc.subsurface
            .and_then(|profile| self.diffusion_profile(profile))
    }

    fn build_material(&self, desc: MaterialDesc, subsurface: Option<u32>) -> Material {
        let maps = desc
            .maps()
            .map(|map| map.filter(|m| self.assets.textures.contains(m.texture)));
        let views: [&wgpu::TextureView; MATERIAL_MAPS] = std::array::from_fn(|i| {
            let fallback = if i == 1 {
                self.assets.flat_normal_texture
            } else {
                self.assets.white_texture
            };
            let handle = maps[i].map_or(fallback, |m| m.texture);
            &self
                .assets
                .textures
                .get(handle)
                .expect("checked above")
                .view
        });
        let uv1_maps = maps
            .iter()
            .enumerate()
            .filter(|(_, m)| m.is_some_and(|m| m.uv_set == 1))
            .fold(0, |bits, (i, _)| bits | (1 << i));
        // Which maps stream, and from which level (texture streaming's feedback, Phase 28i).
        let mut streams = [[0u32; 4]; 3];
        for (i, map) in maps.iter().enumerate() {
            let stream = map
                .and_then(|m| self.assets.textures.get(m.texture))
                .and_then(|texture| texture.stream);
            if let Some((slot, top)) = stream {
                streams[i / 4][i % 4] = (slot + 1) << 5 | top.min(31);
            }
        }
        let e = &desc.extensions;
        let attenuation = e.attenuation();
        let transform = desc.texture_transform;
        // Which layers the shader has to run at all. A plain material sets none of them and
        // takes exactly the path it took before there were layers.
        //
        // A face's maps ride in the clearcoat and sheen slots and are not those layers, so the
        // flags a face sets are its own: skin's peach fuzz is the sheen lobe, and nothing here
        // is ever lacquered.
        let character = desc.surface_kind.repurposes_slots();
        let mut layer_flags = 0u32;
        if !character && (e.clearcoat > 0.0 || desc.clearcoat_texture.is_some()) {
            layer_flags |= LAYER_CLEARCOAT;
        }
        let fuzz = desc.surface_kind == crate::faces::SurfaceKind::Skin && desc.skin.fuzz > 0.0;
        if fuzz || (!character && (e.sheen_color != [0.0; 3] || desc.sheen_texture.is_some())) {
            layer_flags |= LAYER_SHEEN;
        }
        if e.anisotropy != 0.0 {
            layer_flags |= LAYER_ANISOTROPY;
        }
        if e.transmission > 0.0 {
            layer_flags |= LAYER_TRANSMISSION;
        }
        if e.iridescence > 0.0 {
            layer_flags |= LAYER_IRIDESCENCE;
        }
        if !transform.is_identity() {
            layer_flags |= LAYER_TRANSFORM;
        }
        if desc.surface_kind == crate::faces::SurfaceKind::Skin && desc.skin.lobe_mix > 0.0 {
            layer_flags |= LAYER_DUAL_LOBE;
        }
        let uniform = self
            .assets
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("ackee material uniforms"),
                contents: bytemuck::bytes_of(&MaterialUniform {
                    base_color: desc.base_color,
                    params: [
                        desc.metallic.clamp(0.0, 1.0),
                        desc.roughness.clamp(0.04, 1.0),
                        desc.normal_scale,
                        desc.occlusion_strength.clamp(0.0, 1.0),
                    ],
                    emissive: [desc.emissive[0], desc.emissive[1], desc.emissive[2], 0.0],
                    maps: [u32::from(maps[1].is_some()), uv1_maps, 0, 0],
                    alpha: [
                        desc.alpha_cutoff,
                        f32::from(u8::from(desc.view_model)),
                        0.0,
                        0.0,
                    ],
                    parameters: [
                        crate::parameters::slot_code(desc.base_color_parameter),
                        crate::parameters::slot_code(desc.roughness_parameter),
                        crate::parameters::slot_code(desc.emissive_parameter),
                        // The diffusion profile, as index + 1 so that zero is "this surface
                        // does not scatter". The pre-pass writes it into its normal target,
                        // which is how the blur knows where to run.
                        crate::parameters::slot_code(subsurface),
                    ],
                    layers: [
                        e.clearcoat.clamp(0.0, 1.0),
                        e.clearcoat_roughness.clamp(0.0, 1.0),
                        // Vellus hair is a soft wide lobe, not a fabric's tight one.
                        match fuzz {
                            true => FUZZ_ROUGHNESS,
                            false => e.sheen_roughness.clamp(0.0, 1.0),
                        },
                        e.specular.clamp(0.0, 1.0),
                    ],
                    sheen: {
                        // Peach fuzz is the sheen lobe with a grazing bias on it, so skin
                        // writes its weight where a sheen colour would have gone. It is
                        // colourless: the hair is unpigmented and takes the light's own colour.
                        let colour = match fuzz {
                            true => [desc.skin.fuzz.clamp(0.0, 1.0); 3],
                            false => e.sheen_color,
                        };
                        [colour[0], colour[1], colour[2], e.dielectric_f0()]
                    },
                    specular: [
                        e.specular_color[0],
                        e.specular_color[1],
                        e.specular_color[2],
                        e.emissive_strength,
                    ],
                    anisotropy: [
                        e.anisotropy.clamp(-1.0, 1.0),
                        e.anisotropy_rotation,
                        e.transmission.clamp(0.0, 1.0),
                        e.thickness.max(0.0),
                    ],
                    volume: [
                        attenuation[0],
                        attenuation[1],
                        attenuation[2],
                        f32::from(u8::from(attenuation != [0.0; 3])),
                    ],
                    iridescence: [
                        e.iridescence.clamp(0.0, 1.0),
                        e.iridescence_ior.max(1.0),
                        e.iridescence_thickness_min,
                        e.iridescence_thickness_max,
                    ],
                    transform: [
                        transform.scale[0],
                        transform.scale[1],
                        transform.offset[0],
                        transform.offset[1],
                    ],
                    subsurface: {
                        let profile = desc.subsurface.unwrap_or_default();
                        [
                            profile.transmission_tint[0],
                            profile.transmission_tint[1],
                            profile.transmission_tint[2],
                            profile.thickness_scale,
                        ]
                    },
                    surface: [
                        // Parallax costs nothing without a height map to walk.
                        match desc.height_texture.is_some() {
                            true => desc.height_scale.max(0.0),
                            false => 0.0,
                        },
                        desc.detail_scale.max(1e-3),
                        match desc.detail_normal_texture.is_some() {
                            true => desc.detail_strength.clamp(0.0, 1.0),
                            false => 0.0,
                        },
                        // The weather, in one number: how much darker the wet goes, or a
                        // negative for a surface it does not touch at all. A face is never
                        // weathered whatever it asked for -- skin under rain is a thing the
                        // skin shading does, not a thing a wet pavement does -- and the shader
                        // enforces that as well, so neither side can forget. Nor is a view model:
                        // the surface state under it is whatever the gun is poking through, and
                        // snow settling on a rifle's receiver indoors is not weather.
                        match desc.weather
                            && !desc.view_model
                            && desc.surface_kind == crate::faces::SurfaceKind::Standard
                        {
                            true => desc.porosity.clamp(0.0, 1.0),
                            false => -1.0,
                        },
                    ],
                    skin_lobes: [
                        desc.skin.lobe_ratio.clamp(0.05, 8.0),
                        desc.skin.lobe_mix.clamp(0.0, 1.0),
                        desc.skin.micro_tiling.max(1e-3),
                        match desc.micro_texture.is_some() {
                            true => desc.skin.micro_strength.clamp(0.0, 1.0),
                            false => 0.0,
                        },
                    ],
                    skin_detail: [
                        desc.skin.cavity_strength.clamp(0.0, 1.0),
                        desc.skin.specular_occlusion.clamp(0.0, 1.0),
                        desc.skin.fuzz.clamp(0.0, 1.0),
                        desc.skin.fuzz_bias.max(0.0),
                    ],
                    skin_regions: match desc.region_texture.is_some() {
                        true => desc.skin.region_roughness,
                        // No mask is every region at once, which has to come out as the
                        // roughness the material already had rather than as four of them
                        // multiplied together.
                        false => [1.0; 4],
                    },
                    // The weights are this frame's and are written again each frame the morphs
                    // that drive them move; what is built here is the material at rest.
                    skin_wrinkles: [
                        0.0,
                        0.0,
                        0.0,
                        match desc.wrinkle_texture.is_some() {
                            true => desc.skin.wrinkle_strength.max(0.0),
                            false => 0.0,
                        },
                    ],
                    eye_iris: [
                        desc.eye.iris_depth.max(0.0),
                        desc.eye.cornea_ior.max(1.0),
                        desc.eye.iris_radius.max(1e-4),
                        desc.eye.limbus_width.max(0.0),
                    ],
                    eye_pupil: [
                        desc.eye.iris_centre[0],
                        desc.eye.iris_centre[1],
                        // As the material at rest: a frame with an eye in it writes the pupil
                        // the light asked for over this.
                        desc.eye.pupil_override.unwrap_or(desc.eye.texture_pupil),
                        desc.eye.caustic.max(0.0),
                    ],
                    character: [
                        desc.surface_kind.code(),
                        desc.skin.micro_fade.max(1e-3),
                        match desc.micro_texture.is_some() {
                            true => desc.eye.veins.clamp(0.0, 1.0),
                            false => 0.0,
                        },
                        match desc.surface_kind {
                            crate::faces::SurfaceKind::EyeOcclusion => {
                                desc.eye.occlusion_strength.clamp(0.0, 1.0)
                            }
                            _ => desc.teeth.back_darkening.clamp(0.0, 1.0),
                        },
                    ],
                    character_extra: [
                        desc.teeth.gradient[0],
                        desc.teeth.gradient[1],
                        desc.eye.texture_pupil.clamp(1e-3, 1.0),
                        // 1 for a material that keeps its physical shading in a toon scene;
                        // zero, as it always was, for one that follows the scene.
                        f32::from(u8::from(!desc.toon)),
                    ],
                    streams,
                    transform_extra: [
                        transform.rotation.sin(),
                        transform.rotation.cos(),
                        // The flags count, they are not bits: `f32::from_bits(2)` is a
                        // subnormal, and a GPU that flushes subnormals to zero reads it as no
                        // layers at all. Every flag fits exactly in a float as a number.
                        layer_flags as f32,
                        0.0,
                    ],
                }),
                // Written to after creation as well as at it: an eye's pupil and a face's
                // wrinkles are what the frame is doing, not what the material was made with.
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            });
        let mut entries = vec![
            wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(views[0]),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::Sampler(&self.assets.sampler),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::TextureView(views[1]),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: wgpu::BindingResource::TextureView(views[2]),
            },
            wgpu::BindGroupEntry {
                binding: 5,
                resource: wgpu::BindingResource::TextureView(views[3]),
            },
            wgpu::BindGroupEntry {
                binding: 6,
                resource: wgpu::BindingResource::TextureView(views[4]),
            },
            wgpu::BindGroupEntry {
                binding: 7,
                resource: self.assets.parameter_buffer.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 8,
                resource: wgpu::BindingResource::TextureView(views[5]),
            },
            wgpu::BindGroupEntry {
                binding: 9,
                resource: wgpu::BindingResource::TextureView(views[6]),
            },
        ];
        // The three the Downlevel tier's layout leaves out (see `material_surface_maps`).
        if self.assets.material_surface_maps {
            entries.extend((10..=12).map(|binding| wgpu::BindGroupEntry {
                binding,
                resource: wgpu::BindingResource::TextureView(views[binding as usize - 3]),
            }));
        }
        // Texture streaming's feedback buffer, which the layout of the same tier binds.
        if let Some(ring) = self.assets.streaming.ring() {
            entries.push(wgpu::BindGroupEntry {
                binding: 13,
                resource: ring.words().as_entire_binding(),
            });
        }
        let bind_group = self
            .assets
            .device
            .create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("ackee material bind group"),
                layout: &self.assets.material_layout,
                entries: &entries,
            });
        Material {
            bind_group,
            uniform,
            built_wrinkles: [
                0.0,
                0.0,
                0.0,
                match desc.wrinkle_texture.is_some() {
                    true => desc.skin.wrinkle_strength.max(0.0),
                    false => 0.0,
                },
            ],
            built_pupil: [
                desc.eye.iris_centre[0],
                desc.eye.iris_centre[1],
                desc.eye.pupil_override.unwrap_or(desc.eye.texture_pupil),
                desc.eye.caustic.max(0.0),
            ],
            desc,
            wrinkles: Default::default(),
        }
    }

    /// Replaces a mesh's data in place (hot reload); existing handles see the new mesh.
    pub fn replace_mesh(&mut self, handle: Handle<GpuMesh>, mesh: &MeshData) -> bool {
        if !self.assets.meshes.contains(handle) {
            return false;
        }
        let uploaded = self.upload_mesh(mesh);
        let new_mesh = self.assets.meshes.remove(uploaded).expect("just uploaded");
        let replaced = self
            .assets
            .meshes
            .replace(handle, new_mesh)
            .expect("checked above");
        // The old mesh's Downlevel sections are meshes of the old data; the new one brought its
        // own.
        for section in &replaced.downlevel {
            self.assets.meshes.remove(section.mesh);
        }
        if self.assets.arena {
            // The old arena ranges go back to the free list once the new mesh has taken its
            // own, when the frame places what was queued, and every structure built from the
            // old one is forgotten.
            self.assets
                .pending
                .arena
                .push(crate::geometry::ArenaCommand::Replace {
                    from: uploaded,
                    to: handle,
                });
        }
        // Every structure the frame built from the old data is forgotten, by the frame.
        self.assets
            .pending
            .changes
            .push(crate::asset_changes::AssetChange::MeshReplaced(handle));
        true
    }

    /// Replaces a texture's pixels in place (hot reload), keeping its color space and mipmap
    /// setting, and refreshes materials using it.
    pub fn replace_texture(&mut self, handle: Handle<GpuTexture>, image: &ImageData) -> bool {
        let Some(options) = self.assets.textures.get(handle).map(|t| t.options) else {
            return false;
        };
        let uploaded = self.upload_texture_with(image, options);
        let new_texture = self
            .assets
            .textures
            .remove(uploaded)
            .expect("just uploaded");
        let replaced = self
            .assets
            .textures
            .replace(handle, new_texture)
            .expect("checked above");
        // What streamed under the old texture stops; what streams under the new one follows
        // it to this handle.
        if let Some((slot, _)) = replaced.stream {
            self.assets.streaming.forget(slot);
        }
        if let Some((slot, _)) = self.assets.textures.get(handle).and_then(|t| t.stream) {
            self.assets.streaming.rebind(slot, handle);
        }
        self.rebuild_texture_users(handle);
        // And a micromap baked from its old alpha says nothing about the new one. (A streamed
        // texture's new residency is the same image, so its swaps keep their micromaps.)
        self.assets
            .pending
            .changes
            .push(crate::asset_changes::AssetChange::TextureReplaced(handle));
        true
    }

    /// Builds again every material that samples `texture`, whose view is a different texture
    /// now (a hot reload, or a streamed texture's new residency), keeping each material's
    /// resolved wrinkle drives.
    fn rebuild_texture_users(&mut self, texture: Handle<GpuTexture>) {
        for material_handle in self.assets.streaming.users.of(texture) {
            let Some(desc) = self
                .assets
                .materials
                .get(material_handle)
                .map(|material| material.desc)
            else {
                continue;
            };
            let profile = self.subsurface_index(&desc);
            let mut rebuilt = self.build_material(desc, profile);
            let material = self
                .assets
                .materials
                .get_mut(material_handle)
                .expect("looked up above");
            rebuilt.wrinkles = material.wrinkles;
            *material = rebuilt;
        }
        // The texture kept its slot, but the view behind it is a different texture now.
        self.assets.settings.material_table_stale = true;
    }

    // ----- Rendering ---------------------------------------------------------------------

    /// Draws the world from its first active `Camera`, or else its first active `Camera2d`.
    ///
    /// Entities are placed with their world transform (`GlobalTransform` in hierarchies),
    /// blended between fixed steps when they are `Interpolated`.
    pub fn render_world(&mut self, world: &World) -> Result<(), RenderError> {
        let alpha = interpolation_alpha(world);
        let camera = world
            .query_ref::<(
                &Transform,
                Option<&GlobalTransform>,
                Option<&Interpolated>,
                &Camera,
            )>()
            .find(|(.., camera)| camera.active)
            .map(|(t, g, i, c)| (render_transform(t, g, i, alpha), *c));
        self.render_world_with_camera(world, camera)
    }

    /// Draws the world from the given 3D viewpoint (for example an editor camera that is not
    /// an entity). `None` uses the world's first active `Camera2d`, or clears the frame.
    pub fn render_world_with_camera(
        &mut self,
        world: &World,
        camera: Option<(Transform, Camera)>,
    ) -> Result<(), RenderError> {
        // A lost device draws nothing more; the caller stops on the error (`device_health.rs`).
        self.assets.health.check()?;
        // Texture streaming's reads and evictions for this frame, from the feedback two frames
        // back (Phase 28i): before the frame's settings and changes are taken, so the swaps'
        // rebuilt materials and queued copies travel with this frame.
        self.update_texture_streaming();
        // What adapts over time adapts by the world's step, so a fixed-step replay repeats: the
        // game's step for what moves with the world, the real one for what follows the screen.
        let (frame_delta, frame_real_delta) = world
            .resource::<ackee_core::Time>()
            .map_or((1.0 / 60.0, 1.0 / 60.0), |time| {
                (time.delta_secs(), time.real_delta_secs())
            });
        let physical_camera = camera.and_then(|(_, camera)| camera.physical);
        self.refresh_hidden(world);
        self.refresh_appearances(world);
        let extract_scope = ackee_core::profile::scope("render extract");
        let settings = self.take_frame_settings(frame_delta, frame_real_delta, physical_camera);
        let changes = std::mem::take(&mut self.assets.pending);
        // The size the frame half will draw at, which is what the camera's aspect follows. With
        // a render thread this frame is read while the frame before is still being drawn, so
        // it is the size the frame before that left (a frame staler, which only a resize or
        // dynamic resolution's rounding moves).
        let render_size = self.render_size();
        let packet = self.extract(world, camera, settings, changes, render_size);
        drop(extract_scope);
        let drawn = self.frame.draw(packet);
        // A device lost while the frame was drawn is why the draw failed, if it did.
        self.assets.health.check()?;
        drawn
    }

    /// The frame's settings as the schedule left them, taking what accumulates between frames
    /// (the debug lines and the simulations' steps) so the next frame starts from nothing.
    fn take_frame_settings(
        &mut self,
        frame_delta: f32,
        frame_real_delta: f32,
        physical_camera: Option<crate::exposure::PhysicalCamera>,
    ) -> FrameSettings {
        FrameSettings {
            debug_lines: std::mem::take(&mut self.assets.settings.debug_lines),
            hair_step: self.assets.settings.hair_step.take(),
            cloth_step: self.assets.settings.cloth_step.take(),
            material_table_stale: std::mem::take(&mut self.assets.settings.material_table_stale),
            pupil_reset: std::mem::take(&mut self.assets.settings.pupil_reset),
            texture_feedback: self.assets.settings.texture_feedback.take(),
            frame_delta,
            frame_real_delta,
            physical_camera,
            profiler_frame: ackee_core::profile::current_frame(),
            ..self.assets.settings.clone()
        }
    }
}

impl RenderFrame {
    /// Brings the frame half up to a frame's settings before the frame is drawn, so the draw,
    /// and everything it calls, reads them where it always has. Each change does what it needs
    /// (see [`FrameSettings`]); a synchronous renderer applied them as they were set, and finds
    /// nothing to do here but the per-frame values.
    fn apply_frame_settings(&mut self, settings: FrameSettings) {
        let FrameSettings {
            post,
            fog,
            shadows,
            toon,
            outline,
            atmosphere,
            environment_intensity,
            wind,
            previous_wind_seconds,
            foliage_sway,
            parameters,
            precipitation,
            clouds,
            grading,
            surface,
            material_table_stale,
            capture_jitter,
            hair,
            virtual_geometry,
            debug_lines,
            hair_step,
            cloth_step,
            frame_delta,
            frame_real_delta,
            physical_camera,
            profiler_frame,
            render_scale,
            dlss,
            dlss_model,
            frame_generation,
            vsync,
            dynamic,
            debug_view,
            pupil,
            pupil_reset,
            voxels,
            probes,
            gpu_driven,
            ray_tracing,
            deterministic_streaming,
            display_brightness,
            scene_lists_clustered,
            mega_geometry,
            opacity_micromaps,
            depth_reuse,
            scalability,
            texture_feedback,
        } = settings;
        self.texture_feedback_frame = texture_feedback.filter(|_| self.texture_feedback.is_some());
        if dlss != self.dlss_enabled {
            // What `Renderer::set_dlss` does as it sets the switch.
            self.info.dlss = dlss && self.caps.dlss;
        }
        self.apply_sizing_from(post, render_scale, dlss, dlss_model);
        let mut rebind = self.apply_shadow_settings(shadows);
        rebind |= self.apply_atmosphere(atmosphere);
        if rebind {
            self.rebuild_frame_bind_group();
        }
        self.apply_fog(fog);
        self.toon = toon;
        self.outline = outline;
        self.environment.intensity = environment_intensity;
        self.wind = wind;
        self.previous_wind_seconds = previous_wind_seconds;
        self.foliage_sway = foliage_sway;
        self.parameters.set_values(&parameters);
        self.precipitation.set_frame(&self.queue, precipitation);
        self.clouds.set(clouds);
        // The grade and the surface state upload here, with the frame, where their setters
        // used to upload as they were called: each only where it is not what the GPU has.
        if !std::sync::Arc::ptr_eq(&self.drawn_grading, &grading) {
            if self.post.grading != *grading {
                self.post
                    .set_grading(&self.device, &self.queue, (*grading).clone());
            }
            self.drawn_grading = grading;
        }
        self.surface_state
            .set(&self.queue, surface.as_deref().map(|image| image.frame()));
        // The terrain's own passes bind a light's or a view's uniform at group 0, so the
        // window has to reach them through the terrain uniform as well, or the shadow of a
        // footprint would be cast by ground that had not been pressed down.
        self.terrain.set_surface_window(self.surface_state.window());
        // Kept until a frame that traces rebuilds the table, as before.
        self.material_table_dirty |= material_table_stale;
        self.capture_jitter = capture_jitter;
        self.hair_settings = hair;
        self.apply_virtual_settings(virtual_geometry);
        self.queued_debug_lines = debug_lines;
        self.hair_step = hair_step;
        self.cloth_step = cloth_step;
        self.frame_delta = frame_delta;
        self.frame_real_delta = frame_real_delta;
        self.frame_camera_physical = physical_camera;
        self.profiler_frame = profiler_frame;
        self.frame_generation.set_enabled(frame_generation);
        if vsync != self.vsync_mode {
            self.apply_vsync_mode(vsync);
        }
        self.apply_dynamic_request(dynamic);
        self.apply_debug_view(debug_view);
        self.apply_pupil(pupil, pupil_reset);
        self.apply_gi_settings(voxels, probes);
        self.gpu_driven = gpu_driven;
        if ray_tracing != self.ray_tracing {
            // What `Renderer::set_ray_tracing` does as it sets the switch.
            self.info.ray_query = ray_tracing;
        }
        self.ray_tracing = ray_tracing;
        self.apply_deterministic_streaming(deterministic_streaming);
        self.apply_display_brightness(display_brightness);
        self.scene_lists_clustered = scene_lists_clustered;
        self.mega_geometry_on = mega_geometry;
        self.opacity_micromaps_on = opacity_micromaps;
        self.depth_reuse_on = depth_reuse;
        self.scalability = scalability;
    }
}

impl Renderer {
    /// The levels of detail a skinned model draws its own mesh at.
    ///
    /// The same component and the same thresholds a static model uses, and for the same reason:
    /// a character is worth its hundred thousand triangles across the street and not at the end
    /// of it. What differs is that every level shares the skeleton — a simplified body is the
    /// same body with fewer vertices, bound to the same joints — so they share the palette, and
    /// the model's other primitives are not levels of anything and draw at all of them.
    /// The levels a skinned model draws at, and whether they carry their own further
    /// primitives (in which case the entity's own parts are not drawn beside them).
    fn skinned_levels(
        &self,
        view: &FrameCamera,
        model: Mat4,
        renderer: &SkinnedMeshRenderer,
        lods: Option<&crate::components::MeshLods>,
        scalability: &crate::scalability::Scalability,
    ) -> (Vec<SkinnedLevel>, bool) {
        let plain = || {
            (
                vec![(0, renderer.mesh, renderer.material, 1.0, Vec::new())],
                false,
            )
        };
        let Some(lods) = lods.filter(|lods| lods.levels.len() > 1) else {
            return plain();
        };
        let Some(mesh) = self.assets.meshes.get(renderer.mesh) else {
            return plain();
        };
        let (index, fade) =
            lods.select(scalability.biased_screen_size(screen_size(view, &model, &mesh.bounds)));
        let own = has_level_parts(lods);
        let at = |index: usize, fade: f32| {
            let level = &lods.levels[index];
            (
                index,
                level.mesh,
                level.material.unwrap_or(renderer.material),
                fade,
                match own {
                    true => lods.level_parts[index].clone(),
                    false => Vec::new(),
                },
            )
        };
        if fade >= 1.0 || index + 1 >= lods.levels.len() {
            return (vec![at(index, 1.0)], own);
        }
        // Mid-crossover, exactly as a static model does it: the fine level keeps the dither
        // cells below `fade` and the coarse one is given the negative of the same number, so
        // the two interleave rather than both keeping the same half.
        (vec![at(index, fade), at(index + 1, fade - 1.0)], own)
    }

    /// Reads one frame out of the world. Touches no GPU state, so it can run while the GPU is
    /// still busy with the frame before it.
    pub(crate) fn extract(
        &self,
        world: &World,
        camera: Option<(Transform, Camera)>,
        settings: FrameSettings,
        changes: crate::asset_changes::AssetChanges,
        render_size: (u32, u32),
    ) -> FramePacket {
        let alpha = interpolation_alpha(world);
        // The main light casts the shadows and gives the ambient light: the first with
        // shadows, or else the first.
        let mut directional: Vec<(Transform, DirectionalLight)> = world
            .query_ref::<(
                &Transform,
                Option<&GlobalTransform>,
                Option<&Interpolated>,
                &DirectionalLight,
            )>()
            .map(|(t, g, i, l)| {
                let transform = render_transform(t, g, i, alpha);
                let mut light = *l;
                // A sun below the horizon is a light shining upwards, which the shading would
                // take at face value and use to light every ceiling in the scene. Fading it
                // here rather than in the shader keeps the authored intensity where the scene
                // wrote it and needs no uniform to say which light is which.
                if light.sun || light.moon {
                    light.intensity *= crate::horizon_fade(transform.forward());
                }
                (transform, light)
            })
            .collect();
        // A light the scene called the sun is the main light, whatever order it spawned in:
        // it casts the shadows and it is the disc the atmosphere draws. Only where nothing
        // claims to be the sun does the old rule -- the first with shadows, else the first --
        // decide, which is every scene written before there was weather.
        let main = directional
            .iter()
            .position(|(_, l)| l.sun)
            .or_else(|| directional.iter().position(|(_, l)| l.shadows))
            .unwrap_or(0);
        let (light_transform, light) = if directional.is_empty() {
            (
                Transform::default().looking_to(Vec3::new(-0.4, -1.0, -0.6), Vec3::Y),
                DirectionalLight::default(),
            )
        } else {
            directional.remove(main)
        };
        directional.truncate(MAX_DIRECTIONAL_LIGHTS - 1);
        let points = world
            .query_ref::<(
                Entity,
                &Transform,
                Option<&GlobalTransform>,
                Option<&Interpolated>,
                &PointLight,
            )>()
            .filter(|(e, ..)| !self.assets.hidden.contains(e))
            .map(|(_, t, g, i, l)| LocalLight {
                kind: LightKind::Point,
                position: render_transform(t, g, i, alpha).translation,
                direction: Vec3::NEG_Z,
                color: tinted(l.color, l.temperature),
                // Lumens spread over the whole sphere.
                intensity: l.intensity / (4.0 * std::f32::consts::PI),
                range: l.range,
                shadows: l.shadows,
                radius: l.radius,
                ..Default::default()
            });
        let spots = world
            .query_ref::<(
                Entity,
                &Transform,
                Option<&GlobalTransform>,
                Option<&Interpolated>,
                &SpotLight,
            )>()
            .filter(|(e, ..)| !self.assets.hidden.contains(e))
            .map(|(_, t, g, i, l)| {
                let transform = render_transform(t, g, i, alpha);
                let outer = l.outer_angle.clamp(1e-3, std::f32::consts::FRAC_PI_2);
                LocalLight {
                    kind: LightKind::Spot,
                    position: transform.translation,
                    direction: transform.forward(),
                    color: tinted(l.color, l.temperature),
                    intensity: l.intensity,
                    range: l.range,
                    cone: Some((l.inner_angle.clamp(0.0, outer).cos(), outer.cos())),
                    outer_angle: outer,
                    shadows: l.shadows,
                    radius: l.radius,
                    profile: l.profile,
                    volumetric: l.volumetric.max(0.0),
                    ..Default::default()
                }
            });
        let rects = world
            .query_ref::<(
                Entity,
                &Transform,
                Option<&GlobalTransform>,
                Option<&Interpolated>,
                &RectLight,
            )>()
            .filter(|(e, ..)| !self.assets.hidden.contains(e))
            .map(|(_, t, g, i, l)| {
                let transform = render_transform(t, g, i, alpha);
                let half = [l.size[0].max(0.0) * 0.5, l.size[1].max(0.0) * 0.5];
                let area = (4.0 * half[0] * half[1]).max(1e-6f32);
                LocalLight {
                    kind: LightKind::Rect,
                    position: transform.translation,
                    direction: transform.forward(),
                    color: tinted(l.color, l.temperature),
                    // Lumens over the rectangle's area, into the hemisphere in front of it:
                    // the luminance a surface of that size and power has.
                    intensity: l.intensity / (std::f32::consts::PI * area),
                    range: l.range,
                    axis_x: transform.right(),
                    axis_y: transform.up(),
                    half_size: half,
                    two_sided: l.two_sided,
                    ..Default::default()
                }
            });
        let discs = world
            .query_ref::<(
                Entity,
                &Transform,
                Option<&GlobalTransform>,
                Option<&Interpolated>,
                &DiscLight,
            )>()
            .filter(|(e, ..)| !self.assets.hidden.contains(e))
            .map(|(_, t, g, i, l)| {
                let transform = render_transform(t, g, i, alpha);
                let radius = l.radius.max(1e-4);
                let area = std::f32::consts::PI * radius * radius;
                LocalLight {
                    kind: LightKind::Disc,
                    position: transform.translation,
                    direction: transform.forward(),
                    color: tinted(l.color, l.temperature),
                    intensity: l.intensity / (std::f32::consts::PI * area),
                    range: l.range,
                    axis_x: transform.right(),
                    axis_y: transform.up(),
                    half_size: [radius, radius],
                    two_sided: l.two_sided,
                    ..Default::default()
                }
            });
        // The lights that are off are dropped here, so they take no place in the budget, no
        // cluster lists and no shadow slot (see `LocalLight::is_dark`).
        let mut local_lights: Vec<LocalLight> = points
            .chain(spots)
            .chain(rects)
            .chain(discs)
            .filter(|light| !light.is_dark())
            .collect();
        let aspect = render_size.0 as f32 / render_size.1 as f32;
        let camera_2d = world
            .query_ref::<(
                &Transform,
                Option<&GlobalTransform>,
                Option<&Interpolated>,
                &Camera2d,
            )>()
            .find(|(.., camera)| camera.active)
            .map(|(t, g, i, c)| (render_transform(t, g, i, alpha), *c));

        let view = match (camera, camera_2d) {
            (Some((transform, camera)), _) if self.assets.orthographic.is_some() => {
                let half_height = self.assets.orthographic.unwrap_or(1.0);
                let half_width = half_height * aspect;
                let depth = camera.far.max(1.0);
                let proj = ackee_core::math::camera::rh::proj::directx::orthographic(
                    -half_width,
                    half_width,
                    -half_height,
                    half_height,
                    -depth,
                    depth,
                );
                FrameCamera {
                    view_proj: proj * transform.matrix().inverse(),
                    projection: proj,
                    near: 1.0,
                    far: depth,
                    perspective: false,
                    position: transform.translation,
                    forward: transform.forward(),
                    right: transform.right(),
                    up: transform.up(),
                    clear_color: camera.clear_color,
                }
            }
            (Some((transform, camera)), _) => {
                // wgpu clip space matches DirectX: depth in [0, 1], Y up.
                let proj = ackee_core::math::camera::rh::proj::directx::perspective(
                    camera.fov_y(),
                    aspect,
                    camera.near,
                    camera.far,
                );
                FrameCamera {
                    view_proj: proj * transform.matrix().inverse(),
                    projection: proj,
                    near: camera.near,
                    far: camera.far,
                    perspective: true,
                    position: transform.translation,
                    forward: transform.forward(),
                    right: transform.right(),
                    up: transform.up(),
                    clear_color: camera.clear_color,
                }
            }
            (None, Some((transform, camera))) => {
                let half_height = camera.height.max(1e-3) * 0.5;
                let half_width = half_height * aspect;
                let proj = ackee_core::math::camera::rh::proj::directx::orthographic(
                    -half_width,
                    half_width,
                    -half_height,
                    half_height,
                    -1000.0,
                    1000.0,
                );
                FrameCamera {
                    view_proj: proj * transform.matrix().inverse(),
                    projection: proj,
                    near: 1.0,
                    far: 1000.0,
                    perspective: false,
                    position: transform.translation,
                    forward: transform.forward(),
                    right: transform.right(),
                    up: transform.up(),
                    clear_color: camera.clear_color,
                }
            }
            (None, None) => {
                let view = FrameCamera {
                    view_proj: Mat4::IDENTITY,
                    projection: Mat4::IDENTITY,
                    near: 1.0,
                    far: 1000.0,
                    perspective: false,
                    position: Vec3::ZERO,
                    forward: Vec3::NEG_Z,
                    right: Vec3::X,
                    up: Vec3::Y,
                    clear_color: Camera::default().clear_color,
                };
                let (ui, ui_images, ui_fonts) = self.extract_ui(world);
                let content = FrameContent {
                    ui,
                    ui_images,
                    ui_fonts,
                    ..Default::default()
                };
                return FramePacket {
                    camera: view,
                    light_transform,
                    light,
                    content,
                    settings,
                    pools: self.frame_pools(),
                    changes,
                };
            }
        };

        // Rooms and portals (ADR 0064): the rooms the camera's own and the open portals it
        // can see reach, and a test everything below is read through. Without rooms, or
        // without perspective, the test keeps everything.
        let mut graph_cache = self
            .assets
            .room_graph
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let room_graph = match self.assets.room_culling && view.perspective {
            true => crate::rooms::RoomGraph::from_world_cached(world, &mut graph_cache),
            false => None,
        };
        let no_rooms = crate::rooms::RoomGraph::default();
        let graph = room_graph.unwrap_or(&no_rooms);
        let mut rooms = match room_graph {
            Some(graph) => graph.visit(&crate::rooms::RoomView {
                eye: view.position,
                view_proj: view.view_proj,
            }),
            None => crate::rooms::RoomVisit::inactive(),
        };
        let mut culled = crate::rooms::RoomCounts::default();
        // A culled room's meshes stay for the sun's views, the ray scene and the clipmap,
        // where any of them could be drawn this frame; otherwise they are dropped.
        // (Probes carry them whether or not rays are traced, so the traced case needs only
        // reflections.)
        let carry_culled = light.shadows
            || (settings.ray_tracing && settings.post.reflections.is_some())
            || settings.voxels.enabled
            || settings.probes.enabled
            || settings.debug_view != DebugView::None;
        let mut room_members = self
            .assets
            .room_members
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        room_members.begin_frame();
        rooms.begin_members(graph, &mut room_members);
        let placed = |t: &Transform, g: Option<&GlobalTransform>, i: Option<&Interpolated>| {
            render_transform(t, g, i, alpha)
        };
        // A mesh's bounds where it stands; `None` where the mesh is not uploaded.
        let mesh_bounds = |model: &Mat4, mesh: Handle<GpuMesh>| {
            self.assets
                .meshes
                .get(mesh)
                .map(|mesh| crate::rooms::world_bounds(model, &mesh.bounds))
        };
        if rooms.active {
            let before = local_lights.len();
            local_lights.retain(|l| {
                let outer = (l.kind == LightKind::Spot).then_some(l.outer_angle);
                let reach =
                    crate::rooms::light_bounds(l.position, l.direction, l.cull_radius(), outer);
                rooms.keeps(graph, &reach)
            });
            culled.lights = (before - local_lights.len()) as u32;
        }
        // Whether something stays by its bounds (kept where it has none), or by a sphere about
        // a point.
        let keeps = |bounds: Option<Aabb>| bounds.is_none_or(|bounds| rooms.keeps(graph, &bounds));
        let keeps_near =
            |at: Vec3, reach: f32| rooms.keeps(graph, &crate::rooms::sphere_bounds(at, reach));
        let (ui, ui_images, ui_fonts) = self.extract_ui(world);
        let skinned: Vec<SkinnedEntry> = world
            .query_ref::<(
                Entity,
                &Transform,
                Option<&GlobalTransform>,
                Option<&Interpolated>,
                &SkinnedMeshRenderer,
                Option<&MeshParts>,
                Option<&crate::skinning::SkinningMode>,
                Option<&crate::components::MeshLods>,
            )>()
            .filter(|(e, ..)| !self.assets.hidden.contains(e))
            .filter(|(_, t, g, i, r, ..)| {
                // A raised arm leaves the bind pose's box: a metre's allowance.
                let kept = !rooms.active || {
                    let model = placed(t, *g, *i).matrix();
                    keeps(mesh_bounds(&model, r.mesh).map(|b| crate::rooms::grown(&b, 1.0)))
                };
                culled.models += u32::from(!kept);
                kept
            })
            .map(|(e, t, g, i, r, parts, mode, lods)| {
                let model = render_transform(t, g, i, alpha).matrix();
                let (levels, own_parts) =
                    self.skinned_levels(&view, model, r, lods, &settings.scalability);
                // Levels with further primitives of their own draw those in place of these.
                let parts = match own_parts {
                    true => Vec::new(),
                    false => parts.map_or_else(Vec::new, |parts| parts.parts.clone()),
                };
                (
                    Some(e),
                    model,
                    SkinnedPose::new(r),
                    parts,
                    mode.copied().unwrap_or_default(),
                    levels,
                )
            })
            .collect();
        // Poses by entity, made only if some groom is worn by a skinned model.
        let mut poses: Option<std::collections::HashMap<Entity, std::sync::Arc<[Mat4]>>> = None;
        let hair = world
            .query_ref::<(
                Entity,
                &Transform,
                Option<&GlobalTransform>,
                Option<&Interpolated>,
                &HairRenderer,
                Option<&SkinnedMeshRenderer>,
            )>()
            .filter(|(e, ..)| !self.assets.hidden.contains(e))
            .filter(|(_, t, g, i, ..)| {
                let kept = !rooms.active || keeps_near(placed(t, *g, *i).translation, 1.5);
                culled.models += u32::from(!kept);
                kept
            })
            .map(|(e, t, g, i, hair, own)| {
                // The wearer's own pose where it is a skinned model: shared with its
                // skinned entry rather than copied again.
                let palette = own.map(|own| {
                    poses
                        .get_or_insert_with(|| {
                            skinned
                                .iter()
                                .filter_map(|entry| Some((entry.0?, entry.2.joints.clone())))
                                .collect()
                        })
                        .get(&e)
                        .cloned()
                        .unwrap_or_else(|| std::sync::Arc::from(own.joints.as_slice()))
                });
                (
                    e,
                    render_transform(t, g, i, alpha).matrix(),
                    hair.clone(),
                    palette,
                )
            })
            .collect();
        // The camera's walk over the static meshes -- where each stands, whether the rooms keep
        // it and which levels of detail it draws -- on the worker pool, in the world's order
        // (Phase 23). What the rooms remember of each is read there and written back here, so
        // what they decide and remember is what one thread would have.
        let rows: Vec<_> = world
            .query_ref::<(
                Entity,
                &Transform,
                Option<&GlobalTransform>,
                Option<&Interpolated>,
                &MeshRenderer,
                Option<&crate::components::MeshLods>,
                Option<&MeshParts>,
            )>()
            .filter(|(e, ..)| !self.assets.hidden.contains(e))
            .collect();
        let walked: Vec<(Entity, crate::rooms::Found, bool, Vec<MeshEntry>)> = {
            let (rooms, members, view) = (&rooms, &*room_members, &view);
            let scalability = &settings.scalability;
            let mesh_pool = &self.assets.meshes;
            ackee_core::tasks::par_chunks_here(&rows, EXTRACT_CHUNK, |_, chunk| {
                chunk
                    .iter()
                    .map(|&(e, t, g, i, r, lods, parts)| {
                        let model = render_transform(t, g, i, alpha).matrix();
                        // Held by the rooms as the model's own mesh and its other primitives,
                        // together, worked out once for as long as it stands still.
                        let bounds = || {
                            let mesh_bounds = |mesh: Handle<GpuMesh>| {
                                mesh_pool
                                    .get(mesh)
                                    .map(|mesh| crate::rooms::world_bounds(&model, &mesh.bounds))
                            };
                            parts
                                .iter()
                                .flat_map(|p| &p.parts)
                                .filter_map(|part| mesh_bounds(part.mesh))
                                .fold(mesh_bounds(r.mesh), |all, b| {
                                    Some(all.map_or(b, |a| crate::rooms::union(&a, &b)))
                                })
                        };
                        let key =
                            r.mesh.to_bits() ^ parts.map_or(0, |p| p.parts.len() as u64) << 48;
                        let (keeps, found) = rooms.look_up(graph, members, e, &model, key, bounds);
                        let behind = !keeps;
                        if behind && !carry_culled {
                            return (e, found, behind, Vec::new());
                        }
                        let chosen = level_choice(mesh_pool, view, model, *r, lods, scalability);
                        let mut levels = levels_at(&chosen, Some(e), model, *r, lods);
                        match lods.filter(|lods| has_level_parts(lods) && !chosen.is_empty()) {
                            // A model whose levels carry their own further primitives: each
                            // drawn level's own, at its fade.
                            Some(lods) => {
                                levels.extend(chosen.iter().flat_map(|&(index, fade)| {
                                    lods.level_parts[index].iter().map(move |part| {
                                        let renderer = MeshRenderer {
                                            mesh: part.mesh,
                                            material: part.material,
                                        };
                                        (Some(e), model, renderer, fade)
                                    })
                                }))
                            }
                            // Otherwise the levels are the *model's*: a second primitive is
                            // another part of the same object, not a coarser version of it,
                            // so it draws at every distance.
                            None => {
                                levels.extend(parts.iter().flat_map(|p| &p.parts).map(|part| {
                                    let renderer = MeshRenderer {
                                        mesh: part.mesh,
                                        material: part.material,
                                    };
                                    (Some(e), model, renderer, 1.0)
                                }));
                            }
                        }
                        let levels = levels
                            .into_iter()
                            .map(|(e, model, r, fade)| (e, model, r, fade, behind))
                            .collect();
                        (e, found, behind, levels)
                    })
                    .collect::<Vec<_>>()
            })
            .into_iter()
            .flatten()
            .collect()
        };
        let mut meshes: Vec<MeshEntry> = Vec::with_capacity(walked.len());
        for (e, found, behind, levels) in walked {
            room_members.remember(e, found);
            culled.meshes += u32::from(behind);
            meshes.extend(levels);
        }
        let mut virtual_room_culled = Vec::new();
        let virtual_meshes: Vec<(Option<Entity>, Mat4, VirtualMeshRenderer)> = world
            .query_ref::<(
                Entity,
                &Transform,
                Option<&GlobalTransform>,
                Option<&Interpolated>,
                &VirtualMeshRenderer,
            )>()
            .filter(|(e, ..)| !self.assets.hidden.contains(e))
            // A model at no opacity under an appearance override is drawn nowhere.
            .filter(|(e, ..)| {
                !self
                    .assets
                    .appearances
                    .get(e)
                    .is_some_and(crate::Appearance::is_invisible)
            })
            .map(|(e, t, g, i, r)| (Some(e), render_transform(t, g, i, alpha).matrix(), *r))
            .filter(|(e, model, r)| {
                let kept = !rooms.active || {
                    let bounds = self
                        .assets
                        .virtual_meshes
                        .get(r.asset)
                        .map(|mesh| crate::rooms::world_bounds(model, &mesh.bounds()));
                    keeps(bounds)
                };
                if !kept {
                    culled.models += 1;
                    if settings.ray_tracing {
                        virtual_room_culled.push((*e, *model, *r));
                    }
                }
                kept
            })
            .collect();
        let content = FrameContent {
            appearances: self.assets.appearances.clone(),
            meshes,
            virtual_meshes,
            virtual_room_culled,
            skinned,
            morphs: world
                .query_ref::<(Entity, &crate::components::MorphWeights)>()
                .filter(|(_, weights)| !weights.weights.is_empty())
                .map(|(entity, weights)| (entity, weights.clone()))
                .collect(),
            hair,
            cloth: world
                .query_ref::<(
                    Entity,
                    &Transform,
                    Option<&GlobalTransform>,
                    Option<&Interpolated>,
                    &crate::cloth::ClothRenderer,
                )>()
                .filter(|(e, ..)| !self.assets.hidden.contains(e))
                .filter(|(_, t, g, i, _)| {
                    let kept = !rooms.active || keeps_near(placed(t, *g, *i).translation, 2.0);
                    culled.models += u32::from(!kept);
                    kept
                })
                .map(|(e, t, g, i, cloth)| {
                    (e, render_transform(t, g, i, alpha).matrix(), cloth.clone())
                })
                .collect(),
            sprites: world
                .query_ref::<(
                    Entity,
                    &Transform,
                    Option<&GlobalTransform>,
                    Option<&Interpolated>,
                    &Sprite,
                )>()
                .filter(|(e, ..)| !self.assets.hidden.contains(e))
                .filter(|(_, t, g, i, s)| {
                    let kept = !rooms.active || {
                        let at = placed(t, *g, *i);
                        let size = s.size[0].abs().max(s.size[1].abs());
                        keeps_near(at.translation, size * at.scale.abs().max_element())
                    };
                    culled.models += u32::from(!kept);
                    kept
                })
                .map(|(_, t, g, i, s)| (render_transform(t, g, i, alpha).matrix(), *s))
                .collect(),
            particles: world
                .query_ref::<(Entity, &ParticleEmitter)>()
                .filter(|(e, emitter)| {
                    !self.assets.hidden.contains(e) && !emitter.particles.is_empty()
                })
                .filter(|(_, emitter)| {
                    let kept = !rooms.active || keeps(Some(crate::rooms::particle_bounds(emitter)));
                    culled.emitters += u32::from(!kept);
                    kept
                })
                .map(|(_, emitter)| emitter.clone())
                .collect(),
            ui,
            ui_images,
            ui_fonts,
            extra_directional: directional,
            local_lights,
            terrains: world
                .query_ref::<(
                    Entity,
                    &Transform,
                    Option<&GlobalTransform>,
                    Option<&Interpolated>,
                    &crate::terrain::TerrainRenderer,
                )>()
                .filter(|(e, ..)| !self.assets.hidden.contains(e))
                .map(|(_, t, g, i, r)| (render_transform(t, g, i, alpha).translation, r.terrain))
                .collect(),
            foliage: world
                .query_ref::<(Entity, &crate::foliage::FoliageRenderer)>()
                .filter(|(e, _)| !self.assets.hidden.contains(e))
                .map(|(_, renderer)| renderer.foliage)
                .collect(),
            reflection_probes: world
                .query_ref::<(
                    &Transform,
                    Option<&GlobalTransform>,
                    Option<&Interpolated>,
                    &crate::components::ReflectionProbe,
                )>()
                .map(|(t, g, i, probe)| PlacedProbe {
                    position: render_transform(t, g, i, alpha).translation,
                    half_extents: probe.half_extents,
                    blend: probe.blend,
                })
                .filter(|probe| {
                    let kept = rooms.keeps(
                        graph,
                        &Aabb {
                            min: probe.position - probe.half_extents,
                            max: probe.position + probe.half_extents,
                        },
                    );
                    culled.volumes += u32::from(!kept);
                    kept
                })
                .collect(),
            fog_volumes: world
                .query_ref::<(
                    &Transform,
                    Option<&GlobalTransform>,
                    Option<&Interpolated>,
                    &crate::components::FogVolume,
                )>()
                .filter_map(|(t, g, i, volume)| {
                    let (half_extents, sphere) = match volume.shape {
                        // A global fog volume is the scene's own fog written twice.
                        ackee_scene::volume::VolumeShapeDesc::Global => return None,
                        ackee_scene::volume::VolumeShapeDesc::Box { size } => {
                            (Vec3::from(size) * 0.5, false)
                        }
                        ackee_scene::volume::VolumeShapeDesc::Sphere { radius } => {
                            (Vec3::splat(radius), true)
                        }
                    };
                    Some(crate::fog::PlacedFogVolume {
                        transform: render_transform(t, g, i, alpha).matrix(),
                        half_extents,
                        sphere,
                        blend: volume.blend,
                        fog: volume.fog,
                    })
                })
                .filter(|volume| {
                    let local = Aabb {
                        min: -volume.half_extents,
                        max: volume.half_extents,
                    };
                    let kept = rooms.keeps(
                        graph,
                        &crate::rooms::world_bounds(&volume.transform, &local),
                    );
                    culled.volumes += u32::from(!kept);
                    kept
                })
                .collect(),
            decals: world
                .query_ref::<(
                    &Transform,
                    Option<&GlobalTransform>,
                    Option<&Interpolated>,
                    &crate::components::Decal,
                )>()
                .map(|(t, g, i, decal)| crate::decals::PlacedDecal {
                    transform: render_transform(t, g, i, alpha).matrix(),
                    desc: decal.desc,
                })
                .filter(|decal| {
                    // The unit box either way of the projector is what it paints inside.
                    let local = Aabb {
                        min: Vec3::splat(-1.0),
                        max: Vec3::splat(1.0),
                    };
                    let kept =
                        rooms.keeps(graph, &crate::rooms::world_bounds(&decal.transform, &local));
                    culled.volumes += u32::from(!kept);
                    kept
                })
                .collect(),
        };
        rooms.culled = culled;
        if let Ok(mut report) = self.assets.room_report.lock() {
            *report = crate::rooms::RoomReport::new(room_graph, &rooms);
        }
        FramePacket {
            camera: view,
            light_transform,
            light,
            content,
            settings,
            pools: self.frame_pools(),
            changes,
        }
    }

    /// Snapshots of the asset pools, for a packet: a reference each, copying nothing.
    fn frame_pools(&self) -> FramePools {
        FramePools {
            meshes: self.assets.meshes.snapshot(),
            virtual_meshes: self.assets.virtual_meshes.snapshot(),
            textures: self.assets.textures.snapshot(),
            materials: self.assets.materials.snapshot(),
            terrains: self.assets.terrains.snapshot(),
            foliage_sets: self.assets.foliage_sets.snapshot(),
            grooms: self.assets.grooms.snapshot(),
        }
    }

    /// How many times an asset pool has been copied because a frame still held a snapshot of
    /// it when the pool changed. Zero on one thread, where the draw lets go of its snapshots
    /// before the schedule runs again; with a render thread, one per changed pool per frame.
    #[doc(hidden)]
    pub fn pool_snapshot_copies(&self) -> u64 {
        self.assets.meshes.copies()
            + self.assets.virtual_meshes.copies()
            + self.assets.textures.copies()
            + self.assets.materials.copies()
            + self.assets.terrains.copies()
            + self.assets.foliage_sets.copies()
            + self.assets.grooms.copies()
    }

    /// How many of the uploads' writes into existing resources are waiting for the next frame
    /// ([`GpuWrites`](crate::asset_changes::GpuWrites)).
    #[doc(hidden)]
    pub fn deferred_gpu_writes(&self) -> usize {
        self.assets.pending.writes.len()
    }

    /// The UI's commands, the views of the images they name and the fonts its text is in, or
    /// nothing where the world has no canvas.
    fn extract_ui(
        &self,
        world: &World,
    ) -> (
        Option<ackee_scene::ui::UiCanvas>,
        std::collections::HashMap<String, wgpu::TextureView>,
        crate::text::UiFonts,
    ) {
        let Some(canvas) = world.resource::<ackee_scene::ui::UiCanvas>() else {
            return (
                None,
                std::collections::HashMap::new(),
                crate::text::UiFonts::default(),
            );
        };
        let fonts = world
            .resource::<crate::text::UiFonts>()
            .cloned()
            .unwrap_or_default();
        let images = world
            .resource::<crate::ui::UiTextures>()
            .map(|textures| {
                textures
                    .0
                    .iter()
                    .filter_map(|(path, handle)| {
                        Some((
                            path.clone(),
                            self.assets.textures.get(*handle)?.view.clone(),
                        ))
                    })
                    .collect()
            })
            .unwrap_or_default();
        (Some(canvas.clone()), images, fonts)
    }
}

impl RenderFrame {
    fn overlay_texture_view(&self, texture: OverlayTexture) -> &wgpu::TextureView {
        let handle = match texture {
            OverlayTexture::Texture(handle) if self.drawn.textures.contains(handle) => handle,
            OverlayTexture::SoftDot => self.soft_dot,
            _ => self.white_texture,
        };
        &self
            .drawn
            .textures
            .get(handle)
            .expect("built-in textures exist")
            .view
    }

    /// Lays out the frame's cluster traversal: the camera's view, and what it is allowed to
    /// expand into.
    fn prepare_virtual_geometry(
        &mut self,
        draws: &[VirtualDraw],
        camera: &FrameCamera,
        view_proj: &Mat4,
        cascades: &[Mat4],
    ) -> VirtualFrame {
        if self.virtual_culler.is_none() || self.virtual_geometry.is_none() {
            return VirtualFrame::default();
        }
        // The deepest DAG in the frame is how many waves the traversal can need; a wave that
        // expanded nothing dispatches nothing, so this is a ceiling and not a cost.
        let waves = self
            .drawn
            .virtual_meshes
            .iter()
            .map(|(_, mesh)| mesh.levels() + 1)
            .max()
            .unwrap_or(1);
        // Pixels one world unit covers at one unit from the camera: the projection's vertical
        // scale times half the screen.
        let pixels = camera.projection.y_axis.y * self.height as f32 * 0.5;
        let mut views = vec![(
            VirtualView {
                frustum: Frustum::new(view_proj),
                camera: camera.position,
                pixels_per_unit: pixels.max(1.0),
                error: self.virtual_settings.error.max(1e-3),
                cone_culling: true,
                perspective: true,
                requests_pages: true,
            },
            None,
        )];
        // A cascade of its own per shadow view, at a coarser error: a shadow is a soft edge a
        // few texels wide, and a cut fine enough for the screen is detail nothing can see in
        // it. The projection is orthographic, so the error covers the same number of texels
        // wherever the cluster is and `pixels_per_unit` is the map's scale rather than the
        // camera's.
        for cascade in cascades {
            // Clip-space extent of one world unit, over the three world axes. Taking it from
            // the matrix's own columns rather than from a projection width is what makes it
            // right whichever way the light is pointing: a cascade's matrix is its projection
            // *times its view*, so the column that happens to be called x is a rotation away
            // from the direction the map is widest along.
            let texels = [cascade.x_axis, cascade.y_axis, cascade.z_axis]
                .iter()
                .map(|axis| axis.x.hypot(axis.y))
                .fold(0.0f32, f32::max);
            views.push((
                VirtualView {
                    frustum: Frustum::new(cascade),
                    // An orthographic view has no camera position to speak of; nothing reads
                    // it but the cone test, which is off here.
                    camera: camera.position,
                    pixels_per_unit: (texels * crate::shadows::CASCADE_SIZE as f32 * 0.5).max(1.0),
                    error: (self.virtual_settings.error * SHADOW_ERROR).max(1e-3),
                    // A caster is drawn from both sides: a cluster facing away from the light
                    // still writes the depth the far side of the object would have.
                    cone_culling: false,
                    perspective: false,
                    // Only the camera's misses become page requests. A cascade that wants a
                    // page it has not got should draw a coarser cluster rather than pull the
                    // streamer away from what is on the screen.
                    requests_pages: false,
                },
                None,
            ));
        }
        // The pyramid the meshlet path built from the previous frame's depth: the two paths
        // draw into the same targets, so what hid a meshlet hides a cluster.
        let pyramid = self
            .meshlets
            .as_ref()
            .and_then(MeshletRenderer::virtual_pyramid);
        let pyramid_generation = self
            .meshlets
            .as_ref()
            .map_or(0, MeshletRenderer::pyramid_generation);
        views[0].1 = pyramid;
        let culler = self.virtual_culler.as_mut().expect("checked above");
        let frame = culler.prepare(&self.device, &self.queue, draws, &views, waves);
        let generation = culler.generation();
        if let (Some(culler), Some(resident), Some(pyramid_view)) = (
            self.virtual_culler.as_mut(),
            self.virtual_geometry.as_ref(),
            self.meshlets
                .as_ref()
                .map(MeshletRenderer::pyramid_or_empty),
        ) {
            culler.ensure_group(
                &self.device,
                resident.buffers(),
                resident.generation(),
                &self.objects,
                pyramid_view,
                pyramid_generation,
                generation,
            );
        }
        frame
    }

    /// Lays out the frame's visibility buffer and the resolve passes over it.
    fn prepare_virtual_raster(
        &mut self,
        view_projs: &[Mat4],
        motion: &MotionMatrices,
    ) -> RasterFrame {
        let (Some(rasterer), Some(culler), Some(resident)) = (
            self.virtual_rasterer.as_mut(),
            self.virtual_culler.as_ref(),
            self.virtual_geometry.as_ref(),
        ) else {
            return RasterFrame::default();
        };
        let draws = !self.virtual_frame.is_empty() && !self.virtual_buckets.is_empty();
        // After the dither is known: a dithering frame keeps off the task variants.
        rasterer.set_path(
            &self.device,
            self.virtual_settings.raster.resolve(self.caps.mesh_shaders),
        );
        let bins: Vec<(u32, u32)> = (0..self.virtual_frame.views)
            .map(|view| (culler.bin_offsets(view).0, culler.bin_capacity()))
            .collect();
        let frame = rasterer.prepare(
            &self.device,
            &self.queue,
            (self.width, self.height),
            self.virtual_buckets.len() as u32,
            &bins,
            view_projs,
            motion,
            draws,
        );
        if !frame.is_empty() {
            rasterer.ensure_groups(
                &self.device,
                resident.buffers(),
                resident.generation(),
                culler.instances(),
                culler.lists(),
                self.objects.buffer(),
                self.screen_space.previous_models(),
                culler.generation(),
            );
        }
        frame
    }

    /// Lays out the frame's compute raster: the camera's small bin, and the buffer it draws it
    /// into.
    ///
    /// Only the camera's. A cascade renders depth alone, which is the one thing fixed-function
    /// hardware is unambiguously good at and where a visibility id has nothing to say — so the
    /// shadow views keep drawing both of their bins the ordinary way.
    fn prepare_virtual_software(&mut self, view_proj: &Mat4) -> SoftwareFrame {
        let (Some(software), Some(culler), Some(resident)) = (
            self.virtual_software.as_mut(),
            self.virtual_culler.as_ref(),
            self.virtual_geometry.as_ref(),
        ) else {
            return SoftwareFrame::default();
        };
        let draws = self.virtual_settings.software_raster
            && !self.virtual_frame.is_empty()
            && !self.virtual_buckets.is_empty();
        let frame = software.prepare(
            &self.device,
            &self.queue,
            (self.width, self.height),
            (culler.bin_offsets(0).1, culler.bin_capacity()),
            view_proj,
            draws,
        );
        if !frame.is_empty() {
            software.ensure_groups(
                &self.device,
                resident.buffers(),
                resident.generation(),
                culler.instances(),
                culler.lists(),
                self.objects.buffer(),
                culler.generation(),
            );
        }
        frame
    }
}

impl Renderer {
    /// The cut of an asset's DAG the traversal's CPU mirror picks, as the asset's own cluster
    /// indices, and the pages it wanted and could not have.
    ///
    /// This is the definition `virtual_cull.wgsl` has to agree with, and the tests compare the
    /// two. It is also what the tools and the editor's debug views ask, which is why it is
    /// public rather than a test helper: "which clusters would this camera draw" is a question
    /// worth being able to ask of a scene that looks wrong.
    ///
    /// `pixels_per_unit` is what one world unit covers at one unit from the camera; a frame's
    /// is [`Renderer::pixels_per_unit`].
    pub fn virtual_cut(
        &self,
        asset: Handle<VirtualMesh>,
        model: &Mat4,
        view_proj: &Mat4,
        camera: Vec3,
        pixels_per_unit: f32,
        error: f32,
    ) -> (Vec<u32>, Vec<u32>) {
        let (Some(mesh), Some(resident)) = (
            self.assets.virtual_meshes.get(asset),
            self.frame.sync().virtual_geometry.as_ref(),
        ) else {
            return (Vec::new(), Vec::new());
        };
        // In the model's own space, which is where the clusters are. The GPU works in world
        // space instead and the two agree: a uniform scale cancels out of the projection, and
        // a non-uniform one is folded in as its largest axis on both sides.
        let scale = [model.x_axis, model.y_axis, model.z_axis]
            .iter()
            .map(|axis| axis.truncate().length())
            .fold(0.0f32, f32::max);
        let view = crate::virtual_geometry_cpu::ClusterView {
            camera: model.inverse().transform_point3(camera),
            scale: pixels_per_unit * scale,
            error: error.max(1e-3),
            frustum: Some(Frustum::new(&(*view_proj * *model))),
            cone_culling: true,
            perspective: true,
            max_error: f32::INFINITY,
        };
        let index = mesh.asset();
        let selection = crate::virtual_geometry_cpu::select(mesh.header(), &view, &|page| {
            resident.resident_page(index, page)
        });
        (selection.drawn, selection.requested)
    }

    /// Pixels one world unit covers at one unit from the camera, for the frame's size and a
    /// camera's projection: what a cluster's error is projected by.
    pub fn pixels_per_unit(&self, projection: &Mat4) -> f32 {
        (projection.y_axis.y * self.frame.published().height as f32 * 0.5).max(1.0)
    }

    /// The clusters the last frame's traversal selected, as (instance, cluster) pairs into the
    /// renderer's shared arrays. Waits for the GPU, so it is for tests and tools only.
    pub fn virtual_visible_clusters(&self) -> Vec<(u32, u32)> {
        self.frame
            .sync()
            .virtual_culler
            .as_ref()
            .map(|culler| culler.read_visible(&self.frame.sync().device, &self.frame.sync().queue))
            .unwrap_or_default()
    }

    /// Where an asset's clusters start in the renderer's shared array, so a pair the traversal
    /// reported can be read as one of the asset's own cluster indices.
    pub fn virtual_cluster_offset(&self, asset: Handle<VirtualMesh>) -> Option<u32> {
        self.assets
            .virtual_meshes
            .get(asset)
            .map(|mesh| mesh.placed().cluster_offset)
    }

    /// The visibility buffer the last frame's virtual geometry raster wrote: width, height and
    /// per pixel the packed cluster and triangle and the instance, zero where nothing was drawn.
    /// Waits for the GPU. For the tests that hold the vertex and mesh rasters to the same ids.
    #[doc(hidden)]
    pub fn read_visibility(&mut self) -> Option<(u32, u32, Vec<[u32; 2]>)> {
        let frame = self.frame.sync_mut();
        frame
            .virtual_rasterer
            .as_ref()?
            .read_visibility(&frame.device, &frame.queue)
    }

    /// Lays every mesh-shader draw's grid — virtual geometry's bins and its task batches, the
    /// meshlet path's buckets — out in rows of `width` workgroups instead of the device's
    /// widest, so a test can make one span several rows with a few hundred clusters; `None`
    /// puts the device's back. Nothing without mesh shaders.
    #[doc(hidden)]
    pub fn set_mesh_row_width(&mut self, width: Option<u32>) {
        let frame = self.frame.sync_mut();
        if let Some(rasterer) = frame.virtual_rasterer.as_mut() {
            rasterer.set_mesh_row_width(&frame.device, width);
        }
        if let Some(meshlets) = frame.meshlets.as_mut() {
            meshlets.set_mesh_row_width(&frame.device, width);
        }
    }
}

impl RenderFrame {
    /// Readies an upscaled frame: the inputs' textures at this frame's sizes, the upscaler for
    /// the mode asked for, the post-processing pointed at what it writes, and the numbers the
    /// upscale pass hands over. `clip_jitter` is the offset the frame is drawn with, in clip
    /// space.
    ///
    /// `pooled` asks for the inputs to be pooled at dynamic resolution's capacity, where it
    /// runs: the render size may then change inside the same textures without resetting the
    /// upscaler's history (`upscaling.rs`). Ray Reconstruction is never pooled; it is recreated
    /// at each new render size whatever the textures.
    fn prepare_upscale(
        &mut self,
        camera: &FrameCamera,
        clip_jitter: Vec2,
        jitter_phases: u32,
        pooled: bool,
    ) -> UpscaleFrame {
        let settings = self.post.settings;
        let mode = settings.anti_aliasing;
        let render_size = (self.width, self.height);
        let output_size = (self.output_width, self.output_height);
        let capacity = self.dynamic_capacity().filter(|_| pooled);
        let mut reset = self.upscale.ensure_targets(
            &self.device,
            capacity.unwrap_or(render_size),
            output_size,
            capacity.map(|_| self.screen_space.depth_copy_format()),
        );
        if let Some(targets) = self.upscale.targets() {
            self.post
                .set_upscaled(&self.device, Some((targets.id, &targets.output_view)));
        }
        // The upscaler was made (or made again) at the top of the frame, before anything was
        // sized: a new one has no history to keep.
        if std::mem::take(&mut self.upscaler_fresh) {
            reset = true;
        }
        if let Some((_, ActiveUpscaler::Dlss(dlss))) = self
            .upscaler
            .get_mut()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
        {
            dlss.set_quality(settings.upscaler_quality);
            dlss.set_model(self.dlss_model);
        }
        // A new mode, quality or size is a new image to accumulate, and a pre-pass history
        // that was thrown away (a cut, a tier change, a frame without motion vectors) is a
        // camera the upscaler's history cannot be reprojected from.
        let key = UpscaleKey {
            mode,
            quality: settings.upscaler_quality,
            // Pooled, the textures are what the upscaler's history is sized by, and the
            // render size moves inside them.
            render_size: capacity.unwrap_or(render_size),
            output_size,
        };
        reset |= self.upscale_key != Some(key) || self.screen_space.history.view_proj.is_none();
        self.upscale_key = Some(key);
        UpscaleFrame {
            render_size: [render_size.0, render_size.1],
            output_size: [output_size.0, output_size.1],
            // Clip space is two across the frame, so a pixel is two over the size; both are
            // x right and y up.
            jitter: [
                clip_jitter.x * render_size.0 as f32 * 0.5,
                clip_jitter.y * render_size.1 as f32 * 0.5,
            ],
            jitter_phases,
            reset,
            sharpness: settings.sharpness.clamp(0.0, 1.0),
            near: camera.near,
            far: camera.far,
            vertical_fov: 2.0 * (1.0 / camera.projection.y_axis.y).atan(),
            // The multiplier the composite will apply: the manual one, or the physical
            // camera's. A metered exposure is only known on the GPU, and hands over 1.
            exposure: settings
                .exposure
                .multiplier(self.frame_camera_physical.as_ref()),
        }
    }

    /// Draws a packet, reading the asset pools as the packet has them, and lets go of them
    /// afterwards: a snapshot kept past the draw would make the next upload copy its pool.
    fn draw(&mut self, packet: FramePacket) -> Result<(), RenderError> {
        let drawn = self.draw_packet(packet);
        self.drawn = FramePools::default();
        drawn
    }

    fn draw_packet(&mut self, packet: FramePacket) -> Result<(), RenderError> {
        let FramePacket {
            camera,
            light_transform,
            light,
            mut content,
            settings,
            pools,
            changes,
        } = packet;
        let (camera, light_transform, light) = (&camera, &light_transform, &light);
        self.apply_frame_settings(settings);
        // How long this frame half waited for the frame since it drew the last one: where it
        // waits, the CPU hands the frames over at its own pace (a frame rate limit).
        self.copy_schedule.draw_began();
        // The pools the draw reads are the packet's (`self.drawn`), not the renderer's own.
        self.drawn = pools;
        // What was uploaded since the last frame, into the arena the frame owns.
        if let Some(arena) = self.geometry.as_mut() {
            arena.apply(&self.device, &self.queue, changes.arena);
        }
        // The uploads' writes into what already existed, before anything is recorded: they
        // land with this frame's first submit, after the last frame's last (Phase 23, step 4).
        changes.writes.apply(&self.device, &self.queue);
        // Texture streaming's feedback starts the frame empty (Phase 28i).
        if let (Some(ring), Some((_, words))) =
            (self.texture_feedback.as_ref(), self.texture_feedback_frame)
        {
            ring.clear(&self.queue, words);
        }
        // And what else changed, into what the frame built from it.
        self.apply_asset_changes(changes.changes);
        // Earlier frames' GPU timings, if the GPU has reported them.
        if let Some(timer) = self.gpu_timer.as_mut() {
            timer.collect(&self.device);
        }
        self.collect_ready_times();
        // An upscaler draws below the output's size, so textures are sampled as sharply as they
        // would be at the output's: the mip bias rides in the parameter uniform, written before
        // it is uploaded. Zero whenever no upscaler draws, which uploads nothing new.
        let upscaling = self.upscaling();
        // The appearance override's dither phase (common/appearance.wgsl): stepped through the
        // pattern's sixteen cells a frame at a time wherever a temporal filter or an upscaler
        // resolves the frames, so a dithered surface comes out see-through; 0 without one,
        // where a moving pattern would only shimmer. Every pass that dithers reads this one.
        let temporal = matches!(self.post.settings.anti_aliasing, AntiAliasing::Taa)
            || self.post.settings.anti_aliasing.upscales()
            || self.capture_jitter.is_some();
        let dither_phase = match temporal {
            true => self.screen_space.frame_counter() % 16,
            false => 0,
        };
        // The upscaler for the mode, made before anything is sized: DLSS's recommended render
        // size is its to give, and one that could not start after all gives the size back.
        if upscaling && self.ensure_upscaler() {
            self.apply_render_size();
        }
        // Dynamic resolution chooses this frame's render size from the frames measured so far,
        // where it runs (a window); everywhere else this does nothing.
        self.step_dynamic_resolution();
        self.parameters.set_mip_bias(match upscaling {
            true => ackee_upscale::mip_bias(self.width, self.output_width),
            false => 0.0,
        });
        // The global material parameters, where any changed. Every material bind group already
        // points at this buffer, so a change is four floats and nothing else.
        self.parameters.upload(&self.queue);
        // A real frame the last frame left waiting goes out before this one is drawn: late
        // rather than never, whoever forgot to present it.
        self.present_pending()?;
        // Whether the frame before this one generated, which the generator's history needs;
        // taken before anything can skip this frame, so a skipped frame starts it over.
        let generation_continues = self.frame_generation.take_continuing();
        // A render thread's generating window acquires after the frame is submitted, so the
        // real frame the presenter holds can be shown while this one is drawn (Phase 23).
        let late = self.late_generation();
        // Acquire the frame first so a skipped frame does no work.
        let surface_texture = match self.presents() && !late {
            true => match self.acquire()? {
                Some(acquired) => Some(acquired),
                None => return Ok(()),
            },
            false => None,
        };

        // Cluster pages the last frames asked for, read on the VFS workers and written into
        // the resident buffer. Before anything else in the frame: a page that arrives now is
        // a page this frame's traversal can expand into.
        let virtual_requests: Vec<crate::virtual_geometry::PageId> = self
            .virtual_culler
            .as_ref()
            .map(|culler| culler.requests().to_vec())
            .unwrap_or_default();
        if let Some(virtual_geometry) = self.virtual_geometry.as_mut() {
            virtual_geometry.stream(&self.device, &self.queue, &virtual_requests);
        }

        // The sun's own colour, through the air between it and the camera.
        //
        // The sky has been the real sky since 19j and the light falling out of it had stayed
        // white, so a sun four degrees up lit a red sky and a neutral floor. Every photograph
        // ever taken at that hour says otherwise: what reddens the sky is the same air the
        // sunlight came through, and the model already computes it -- `sun_transmittance` is
        // what the sky-view table itself is built on.
        //
        // Without an atmosphere the scene's own light colour stands, as it did before: a
        // scene lit by a cooked HDR sky says what colour its sun is and means it.
        let color = light.color.map(|c| c * light.intensity);
        // What reaches a *surface*, which is not what reaches the sky. The sky-view table
        // holds scattering per unit of sun irradiance and the disc applies its own
        // transmittance (`atmosphere.wgsl`), so the atmosphere is given `color` as it is;
        // attenuating it here as well would count the same air twice and darken the sky.
        let surface_light = match &self.atmosphere_settings {
            Some(settings) => {
                let through = settings
                    .air
                    .sun_transmittance(settings.altitude_km, -light_transform.forward());
                [
                    color[0] * through.x,
                    color[1] * through.y,
                    color[2] * through.z,
                ]
            }
            None => color,
        };
        let (view_proj, camera_position, clear_color) =
            (camera.view_proj, camera.position, camera.clear_color);
        // The main light's cascades.
        let cascade_count = if light.shadows {
            self.shadow_maps.cascades
        } else {
            0
        };
        let shadow_settings = self.shadow_settings;
        let cascades = if !light.shadows {
            Vec::new()
        } else if camera.perspective {
            crate::shadows::cascades(
                &view_proj_view(camera).inverse(),
                &camera.projection,
                camera.near,
                camera.far,
                light_transform.forward(),
                cascade_count,
                &shadow_settings,
            )
        } else {
            let focus = camera.position + camera.forward * SHADOW_FOCUS_DISTANCE;
            crate::shadows::orthographic_cascades(
                focus,
                light_transform.forward(),
                cascade_count,
                &shadow_settings,
            )
        };
        // Point and spot lights whose range reaches into the view (perspective cameras only),
        // nearest first when there are more than the tier's budget, binned into clusters.
        let camera_frustum = Frustum::new(&view_proj);
        let mut local_lights: Vec<&LocalLight> = content
            .local_lights
            .iter()
            .filter(|l| {
                let reach = Aabb {
                    min: l.position - Vec3::splat(l.range),
                    max: l.position + Vec3::splat(l.range),
                };
                camera.perspective && camera_frustum.intersects(&Mat4::IDENTITY, &reach)
            })
            .collect();
        let budget = self
            .clusters
            .light_budget()
            .min(self.scalability.light_budget as usize);
        if local_lights.len() > budget {
            local_lights.sort_by(|a, b| {
                let distance = |l: &LocalLight| l.position.distance_squared(camera_position);
                distance(a).total_cmp(&distance(b))
            });
            local_lights.truncate(budget);
        }
        // The nearest shadowed spot and point lights get shadow layers.
        let mut shadowed: Vec<usize> = (0..local_lights.len())
            .filter(|&i| local_lights[i].shadows)
            .collect();
        shadowed.sort_by(|&a, &b| {
            let distance = |i: usize| local_lights[i].position.distance_squared(camera_position);
            distance(a).total_cmp(&distance(b))
        });
        shadowed.truncate(self.shadow_maps.local_lights);
        let mut uniforms: Vec<LocalLightUniform> =
            local_lights.iter().map(|l| l.uniform()).collect();
        // (layer, view-projection) for every spot and point shadow layer.
        let mut local_views: Vec<(usize, Mat4, f32)> = Vec::new();
        for (slot, &i) in shadowed.iter().enumerate() {
            let light = local_lights[i];
            let first = slot * LOCAL_SHADOW_LAYERS_PER_LIGHT;
            let texel = match light.cone {
                Some(_) => {
                    let (view_proj, texel) = crate::shadows::spot_shadow(
                        light.position,
                        light.direction,
                        light.outer_angle,
                        light.range,
                    );
                    local_views.push((first, view_proj, light.range));
                    texel
                }
                None => {
                    let (faces, texel) =
                        crate::shadows::point_shadow_faces(light.position, light.range);
                    for (face, view_proj) in faces.into_iter().enumerate() {
                        local_views.push((first + face, view_proj, light.range));
                    }
                    texel
                }
            };
            uniforms[i].spot[2] = (first + 1) as f32;
            uniforms[i].spot[3] = texel;
        }
        // The spot lights' shafts, which the fog works out per pixel rather than through its
        // froxels, which draw a narrow cone's edge as a staircase (fog.rs, `fog.wgsl`, ADR
        // 0061): every spot light of the frame, each flagged in its own uniform so the froxels
        // leave it out, and of those the ones the camera can see with fog along them drawn,
        // brightest at the camera first. The Full tier's, where there is fog to draw them in.
        let fog_beams: Vec<crate::fog::FogBeam> =
            match self.caps.tier == Tier::Full && self.fog.is_some() && self.fog_settings.any() {
                true => {
                    let spots: Vec<crate::fog::BeamSource> = (0..local_lights.len())
                        .filter(|&i| local_lights[i].kind == LightKind::Spot)
                        .map(|i| {
                            // A spot light has no area axes; `axis_y.w` is the flag.
                            uniforms[i].axis_y[3] = 1.0;
                            let light = local_lights[i];
                            let (cos_inner, cos_outer) = light.cone.unwrap_or((-1.0, -1.0));
                            let [r, g, b] = light.color;
                            crate::fog::BeamSource {
                                light: i as u32,
                                apex: light.position,
                                direction: light.direction.normalize_or(Vec3::NEG_Z),
                                cos_inner,
                                cos_outer,
                                range: light.range,
                                intensity: light.intensity
                                    * (0.2126 * r + 0.7152 * g + 0.0722 * b).max(0.0),
                                radius: light.radius,
                                volumetric: light.volumetric,
                            }
                        })
                        .collect();
                    let mut beams = crate::fog::select_beams(
                        &spots,
                        &crate::fog::BeamView {
                            camera: camera_position,
                            view_proj,
                            fog: self.fog_settings,
                            volumes: &content.fog_volumes,
                        },
                    );
                    // The brightest first, the camera's own lamp before them all.
                    beams.truncate(self.scalability.fog_beams as usize);
                    beams
                }
                false => Vec::new(),
            };
        let mut local_matrices =
            vec![[[0.0f32; 4]; 4]; self.shadow_maps.local_lights * LOCAL_SHADOW_LAYERS_PER_LIGHT];
        for &(layer, view_proj, _) in &local_views {
            local_matrices[layer] = view_proj.to_cols_array_2d();
        }
        if !local_views.is_empty() {
            self.queue.write_buffer(
                &self.local_shadow_matrices,
                0,
                bytemuck::cast_slice(&local_matrices),
            );
        }
        // The rain occlusion map's own view, decided here because it is drawn by the shadow
        // pipelines from the shadow casters: it is one more orthographic depth view of the
        // static world, and everything below that lays those views out has to know about it.
        let occlusion_view = self.precipitation.begin_frame(camera.position);
        // Every shadow view's matrix at its dynamic offset: the cascades, then the occlusion
        // map, then the spot and point layers. The occlusion map goes after the cascades
        // rather than at the end so that the terrain and the foliage, which pick their nodes
        // per cascade, can take it as one more of them.
        let shadow_views: Vec<Mat4> = cascades
            .iter()
            .map(|c| c.view_proj)
            .chain(occlusion_view.map(|view| view.view_proj))
            .chain(local_views.iter().map(|&(_, view_proj, _)| view_proj))
            .collect();
        if !shadow_views.is_empty() {
            let stride = self.shadow_view_stride as usize;
            let entry = size_of::<ShadowViewUniform>();
            let mut bytes = vec![0u8; shadow_views.len() * stride];
            for (i, view_proj) in shadow_views.iter().enumerate() {
                let view = ShadowViewUniform {
                    view_proj: view_proj.to_cols_array_2d(),
                    wind: self.wind.packed(),
                    wind_time: [self.wind.seconds, dither_phase as f32, 0.0, 0.0],
                };
                bytes[i * stride..i * stride + entry].copy_from_slice(bytemuck::bytes_of(&view));
            }
            self.queue
                .write_buffer(&self.shadow_light_buffer, 0, &bytes);
        }
        let mut compute_work = Default::default();
        // The decals and fog volumes the frame keeps (past their caps, the nearest), and on a
        // perspective camera the spheres they are binned into the clusters by (decals.rs,
        // fog.rs). Both the Full tier's; the fog volumes only where there is fog to draw.
        let view = view_proj_view(camera);
        let scene_lists_clustered = self.scene_lists_clustered && camera.perspective;
        let margin = |froxels| {
            scene_lists_clustered.then(|| {
                crate::clustered::CullMargin::new(
                    &camera.projection,
                    camera.near,
                    (self.width, self.height),
                    froxels,
                )
            })
        };
        let (decal_margin, fog_margin) = (
            margin(None),
            margin(Some((crate::fog::FROXELS.0, crate::fog::FROXELS.1))),
        );
        let kept_decals = match self.decals.as_mut() {
            Some(decals) if self.caps.tier == Tier::Full => {
                decals.select(&content.decals, camera.position)
            }
            _ => std::borrow::Cow::Borrowed(&[][..]),
        };
        let decal_frame = crate::decals::DecalFrame::new(
            &kept_decals,
            &view,
            camera.position,
            decal_margin.as_ref(),
        );
        let fog_volumes = match self.fog.as_mut() {
            Some(fog) if self.caps.tier == Tier::Full && self.fog_settings.any() => {
                fog.select(&content.fog_volumes, camera.position)
            }
            _ => std::borrow::Cow::Borrowed(&[][..]),
        };
        let fog_spheres = fog_margin.as_ref().map_or_else(Vec::new, |margin| {
            crate::fog::volume_spheres(&fog_volumes, &view, camera.position, margin)
        });
        let scene_lists = crate::clustered::gpu::SceneLists {
            decal_bytes: decal_frame.bytes(),
            decals: &decal_frame.spheres,
            fog_volumes: &fog_spheres,
        };
        let decal_count = decal_frame.count();
        // Bit 0: the decals are in the clusters' lists; bit 1: the fog volumes are.
        let scene_list_flags =
            u32::from(!decal_frame.spheres.is_empty()) | u32::from(!fog_spheres.is_empty()) << 1;
        if !local_lights.is_empty() || decal_count > 0 || !fog_spheres.is_empty() {
            let cull_lights: Vec<CullLight> = local_lights
                .iter()
                .map(|l| {
                    let spot = l.cone.map(|(_, cos_outer)| (l.direction, cos_outer));
                    // The bounding sphere, not the range: an area light reaches its own
                    // extent further than a point at its centre would.
                    CullLight::new(&view, l.position, l.cull_radius(), spot)
                })
                .collect();
            let inputs = BoundsInputs::new(&camera.projection, camera.near, camera.far);
            compute_work = self.clusters.prepare(
                &self.queue,
                bytemuck::cast_slice(&uniforms),
                &cull_lights,
                &inputs,
                &scene_lists,
            );
            self.last_cluster_inputs = (!local_lights.is_empty()).then_some((inputs, cull_lights));
        } else {
            self.last_cluster_inputs = None;
        }
        // Screen-space effects: the depth and motion pre-pass feeds ambient occlusion and TAA,
        // and TAA jitters what the forward pass draws.
        let settings = self.post.settings;
        // An upscaler asked for where none can run draws with TAA instead.
        let taa = settings.anti_aliasing == AntiAliasing::Taa
            || (settings.anti_aliasing.upscales() && !upscaling);
        // The two debug views of an upscaler's inputs, which read the pre-pass in any mode.
        let upscale_debug = match self.debug_view {
            DebugView::MotionVectors => Some(crate::upscaling::UpscaleDebug::MotionVectors),
            DebugView::ReactiveMask if upscaling => {
                Some(crate::upscaling::UpscaleDebug::ReactiveMask)
            }
            DebugView::ReactiveMask => Some(crate::upscaling::UpscaleDebug::Black),
            // Black, and the guides drawn over it where Ray Reconstruction draws the frame.
            DebugView::GuideBuffers => Some(crate::upscaling::UpscaleDebug::Black),
            _ => None,
        };
        let ambient_occlusion = settings.ambient_occlusion;
        // Reflections read the depth pre-pass, so asking for them asks for it.
        let reflections = settings
            .reflections
            // The reflection debug views turn the trace on for the frame they are shown in, the
            // way the voxel view turns the clipmap on: inspecting them should not mean editing
            // the scene first.
            .or_else(|| {
                (self.debug_view.shows_reflections() && self.ray_tracing())
                    .then(crate::post::Reflections::default)
            })
            .filter(|_| self.caps.tier == Tier::Full && camera.perspective);
        // The camera effects read the depth and the velocity, so asking for either asks for
        // the pre-pass; so does either of their debug views, the way the reflection views do.
        let effects = crate::camera_effects::EffectsFrame {
            camera: self.frame_camera_physical.unwrap_or_default(),
            near: camera.near,
            far: camera.far,
            depth_of_field: settings.depth_of_field.filter(|_| camera.perspective),
            motion_blur: settings.motion_blur.filter(|_| camera.perspective),
            debug: match self.debug_view {
                DebugView::CircleOfConfusion => 1,
                DebugView::Velocity => 2,
                _ => 0,
            },
        };
        // A surface that scatters is marked in the pre-pass's normal target, and the blur
        // reads that mark: asking for subsurface scattering asks for the pre-pass, the way
        // every other screen-space effect does. The Full tier only -- the Downlevel one wraps
        // its lighting in the forward shader instead and needs no pass at all.
        let subsurface = self.caps.tier == Tier::Full && self.subsurface.any();
        // The soft filter and the contact march are the Full tier's: Downlevel has neither the
        // texture loads one needs nor the depth copy the other marches. The contact march also
        // needs the pre-pass, which it therefore asks for.
        let atmosphere = self.atmosphere_settings;
        let atmosphere_sky = atmosphere.is_some();
        let fog_settings = self.fog_settings;
        let fog_on = fog_settings.any();
        let soft_shadows = self.caps.tier == Tier::Full && self.shadow_settings.soft;
        let coloured_shadows = self.caps.tier == Tier::Full;
        let contact_shadows = self.caps.tier == Tier::Full && self.shadow_settings.contact;
        // Frame generation, on a renderer that presents and asks for it (never an offscreen
        // one): the generator made, its targets at the output's size. It reads the pre-pass's
        // depth and motion, so it asks for the pre-pass too.
        let (generating, generation_targets_made) = match self.presents() {
            true => self.frame_generation_frame(),
            false => (false, false),
        };
        // A frame that was to generate late and cannot (its generator could not be made)
        // acquires here instead, as any other frame does at the top.
        let surface_texture = match (surface_texture, late && !generating) {
            (None, true) => match self.acquire()? {
                Some(acquired) => Some(acquired),
                None => return Ok(()),
            },
            (texture, _) => texture,
        };
        // Ink outlines read the pre-pass's depth and normals. Not in a debug view, whose colours
        // are exact, and not under an orthographic camera, whose depth is not the one the
        // silhouette test is written for.
        let outline_frame = self
            .outline
            .filter(|_| camera.perspective && self.debug_view == DebugView::None);
        let pre_pass = taa
            || upscaling
            || upscale_debug.is_some()
            || ambient_occlusion.is_some()
            || reflections.is_some()
            || effects.wanted()
            || subsurface
            || contact_shadows
            || generating
            || outline_frame.is_some()
            // Soft particles read the pre-pass's depth (Phase 41b).
            || content.particles.iter().any(|e| e.desc.soft > 0.0);
        if effects.wanted() {
            self.camera_effects
                .ensure_targets(&self.device, self.width, self.height);
        }
        if pre_pass {
            self.screen_space
                .ensure_targets(&self.device, self.width, self.height);
        }
        // Soft particles read the pre-pass's depth (Phase 41b); without one they are bound a
        // stand-in and the view uniform says they are not soft this frame.
        self.overlay.bind_depth(
            &self.device,
            pre_pass.then(|| self.screen_space.depth_view()),
        );
        // A frame with no pre-pass has no motion vectors, so the next one has nothing to
        // reproject from: forget the history rather than compare against a stale one.
        if !pre_pass && self.screen_space.history.view_proj.is_some() {
            self.screen_space.reset_history();
        }
        // Two gates, not one. The reflections trace when the scene asks for it; the probes
        // trace whenever the GPU can, because the structures are a better scene than the
        // clipmap whatever the reflections are set to. Either one builds the ray scene.
        let traced_reflections = self.ray_traced_reflections(reflections);
        let probes_trace_rays = self.ray_tracing()
            && self.has_probes()
            && self
                .probes
                .as_ref()
                .is_some_and(crate::ddgi::ProbeVolumes::can_trace);
        let ray_traced = traced_reflections || probes_trace_rays;
        // DLSS Ray Reconstruction takes the traced reflections raw, a ray a pixel at the render
        // size, in place of the engine's denoiser (`ray_reconstruction.rs`).
        let ray_reconstruction = traced_reflections && self.ray_reconstruction_frame();
        // The ray-traced pass needs the pre-pass's depth and normals, so it asks for the
        // pre-pass the way the screen-space one does.
        if traced_reflections {
            let scale = match ray_reconstruction {
                true => 1,
                false => reflections.map_or(2, |settings| settings.resolution.scale()),
            };
            let traced = self
                .ray_reflections
                .as_mut()
                .expect("ray tracing needs the reflection passes");
            traced.ensure_targets(&self.device, self.width, self.height, scale);
        }
        let frame_textures = FrameTextures {
            ambient_occlusion: ambient_occlusion.is_some(),
            contact_shadows,
            reflections: reflections.is_some(),
            screen_generation: self.screen_space.generation,
            traced_reflections,
            ray_generation: self.ray_reflections.as_ref().map_or(0, |t| t.generation),
        };
        if frame_textures != self.frame_textures {
            self.frame_textures = frame_textures;
            self.rebuild_frame_bind_group();
        }
        // An upscaler's sequence is longer than TAA's the further below the output it draws,
        // so every output pixel is covered by a render sample (the FSR and DLSS guides' rule).
        let jitter_phases = match upscaling {
            true => ackee_upscale::jitter_phases(self.width, self.output_width),
            false => crate::screen_space::JITTER_PHASES,
        };
        let clip_jitter = match (taa || upscaling, self.capture_jitter) {
            // An offline capture places the sub-frame itself: the temporal filter's own
            // sequence is eight phases long and a capture may want sixteen samples or
            // sixty-four, and they have to be the same every run.
            (_, Some(jitter)) => Some(jitter),
            (true, None) if upscaling => Some(self.screen_space.jitter_in(
                self.width,
                self.height,
                jitter_phases,
            )),
            (true, None) => Some(self.screen_space.jitter(self.width, self.height)),
            (false, None) => None,
        };
        let draw_view_proj = match clip_jitter {
            Some(jitter) => Mat4::from_translation(jitter.extend(0.0)) * view_proj,
            None => view_proj,
        };
        // The cloud deck, before the frame uniform is written: the march decides this frame's
        // shadow-map window and which of its two targets the sky will composite, and both of
        // those are numbers the uniforms below carry. Only where the scene has a procedural
        // sky -- a deck hangs in an atmosphere and reads the sky-view table for its ambient
        // light, and a scene with a cube-map sky has neither.
        let cloud_march = self.clouds.prepare(
            &self.device,
            &self.queue,
            &crate::clouds::CloudView {
                view_proj: draw_view_proj,
                camera_view_proj: view_proj,
                previous_view_proj: self
                    .screen_space
                    .history
                    .view_proj
                    .unwrap_or(draw_view_proj),
                camera: camera_position,
                sun: -light_transform.forward(),
                sun_colour: color,
                size: (self.width, self.height),
                sky: atmosphere.is_some(),
            },
        );
        if self.clouds.take_targets_changed() {
            self.atmosphere
                .set_cloud_targets(&self.device, self.clouds.targets());
        }
        let cloud_params = self.clouds.frame_params();
        let [tiles_x, tiles_y, slices] = CLUSTER_DIMS.map(|d| d as f32);
        let cluster_params = [
            camera.near,
            slices / (camera.far / camera.near).ln(),
            tiles_x / self.width as f32,
            tiles_y / self.height as f32,
        ];
        let mut extra_directions = [[0.0; 4]; MAX_DIRECTIONAL_LIGHTS - 1];
        let mut extra_colors = [[0.0; 4]; MAX_DIRECTIONAL_LIGHTS - 1];
        for (i, (transform, extra)) in content.extra_directional.iter().enumerate() {
            extra_directions[i] = transform.forward().extend(0.0).to_array();
            let [r, g, b] = extra.color.map(|c| c * extra.intensity);
            extra_colors[i] = [r, g, b, 1.0];
        }
        let toon_params = crate::toon::ToonSettings::frame_params(self.toon.as_ref());
        let frame = FrameUniform {
            camera_forward: camera.forward.extend(0.0).to_array(),
            cluster_params,
            light_counts: [
                content.extra_directional.len() as u32,
                local_lights.len() as u32,
                decal_count,
                scene_list_flags,
            ],
            extra_directions,
            extra_colors,
            view_proj: draw_view_proj.to_cols_array_2d(),
            camera_position: camera_position.extend(1.0).to_array(),
            light_direction: light_transform.forward().extend(0.0).to_array(),
            light_color: [surface_light[0], surface_light[1], surface_light[2], 1.0],
            ambient_color: [light.ambient[0], light.ambient[1], light.ambient[2], 1.0],
            cascade_view_proj: std::array::from_fn(|i| {
                cascades
                    .get(i)
                    .map_or([[0.0; 4]; 4], |c| c.view_proj.to_cols_array_2d())
            }),
            cascade_params: std::array::from_fn(|i| {
                cascades
                    .get(i)
                    .map_or([0.0; 4], |c| [c.split, c.texel, c.depth_range, 0.0])
            }),
            probe_min: self.light_probes.min,
            probe_cell: self.light_probes.cell,
            probe_counts: self.light_probes.counts,
            debug: [
                self.debug_view.code(),
                dither_phase,
                // Texture streaming's feedback (Phase 28i): on for this view, and the frame's
                // phase among the sixteen pixels of a block that write it.
                self.texture_feedback_frame
                    .filter(|_| self.caps.texture_feedback)
                    .map_or(0, |(frame, _)| 0x8000_0000 | (frame % 16) as u32),
                0,
            ],
            screen: [
                1.0 / self.width as f32,
                1.0 / self.height as f32,
                f32::from(u8::from(ambient_occlusion.is_some())),
                reflections.map_or(0.0, |r| r.max_roughness.max(0.0)),
            ],
            // The traced texture is at the traced resolution, so a fragment's pixel scales by
            // the frame's size; sampling it bilinearly is what fills in between the rays.
            reflections: match reflections.filter(|_| traced_reflections) {
                Some(settings) => [
                    settings.cut(true),
                    1.0 / self.width as f32,
                    1.0 / self.height as f32,
                    settings.distance.max(0.1),
                ],
                None => [0.0; 4],
            },
            sh: self.environment.sh,
            environment: [
                self.environment.shading_intensity(),
                self.environment.max_mip,
                0.0,
                0.0,
            ],
            shadow_params: [
                f32::from(u8::from(light.shadows)),
                cascades.len() as f32,
                1.0 / self.shadow_maps.size as f32,
                1.0 / LOCAL_SHADOW_SIZE as f32,
            ],
            soft_shadows: [
                // The sun's own width, as the metres of penumbra a metre of gap opens up:
                // twice the tangent of its half angle. The filter is off without it.
                match soft_shadows {
                    true => 2.0 * (light.angular_diameter.max(0.0).to_radians() * 0.5).tan(),
                    false => 0.0,
                },
                f32::from(u8::from(soft_shadows)),
                match contact_shadows {
                    true => crate::screen_space::CONTACT_DISTANCE,
                    false => 0.0,
                },
                crate::shadows::LOCAL_SHADOW_NEAR,
            ],
            atmosphere: [
                f32::from(u8::from(atmosphere.is_some())),
                // The froxels are laid out in kilometres, and the scene is in metres.
                crate::atmosphere::AERIAL_DISTANCE_KM * 1000.0,
                // The mip whose texels are wide enough to stand for a hemisphere: two levels
                // above the bottom is the sky over eight patches of sky, which is as blurred
                // as a diffuse lookup wants and not so blurred that a bright horizon is lost.
                (crate::atmosphere::SKY_VIEW_MIPS - 3) as f32,
                (crate::atmosphere::SKY_VIEW_MIPS - 1) as f32,
            ],
            fog: [
                fog_settings.density.max(0.0),
                fog_settings.height,
                fog_settings.falloff.max(0.0),
                fog_settings.anisotropy,
            ],
            fog_albedo: [
                fog_settings.albedo[0],
                fog_settings.albedo[1],
                fog_settings.albedo[2],
                match fog_on {
                    // The Downlevel path integrates to the surface itself, so its reach is
                    // only a flag; the Full path reads the froxels, which end where they end.
                    true => crate::fog::FOG_DISTANCE,
                    false => 0.0,
                },
            ],
            wind: self.wind.packed(),
            wind_time: [self.wind.seconds, self.previous_wind_seconds, 0.0, 0.0],
            surface: self.surface_state.window(),
            surface_weather: self.surface_weather(),
            cloud_slab: cloud_params[0],
            cloud_weather: cloud_params[1],
            cloud_detail: cloud_params[2],
            cloud_shadow: self.clouds.shadow_window(),
            toon: toon_params[0],
            toon_shadow: toon_params[1],
            toon_rim: toon_params[2],
        };
        self.queue
            .write_buffer(&self.frame_buffer, 0, bytemuck::bytes_of(&frame));
        // The outline pass's uniform and bind group, over the pre-pass this frame draws, and its
        // pipeline the first time a frame asks for one.
        if let Some(settings) = outline_frame {
            self.prepare_outline(&settings, camera.projection, view_proj);
        }
        if self.environment.present {
            self.environment.prepare_sky(
                &self.queue,
                &draw_view_proj,
                camera_position,
                (self.width, self.height),
                fog_on,
            );
        }
        if fog_on && let Some(fog) = self.fog.as_mut() {
            fog.prepare(
                &self.device,
                &self.queue,
                &crate::fog::FogFrame {
                    settings: fog_settings,
                    volumes: &fog_volumes,
                    view_proj: draw_view_proj,
                    camera_view_proj: view_proj,
                    previous_view_proj: self.screen_space.history.view_proj,
                    camera: camera_position,
                    frame: self.screen_space.frame_counter(),
                    beams: &fog_beams,
                    size: (self.width, self.height),
                },
            );
        }
        if let Some(settings) = atmosphere {
            // A scene with no sun whose key light is the moon: the moon took
            // the cascades, but it is still the moon to the sky. The air is given no sun at
            // all -- a direction straight down and no light from it, which is the night a
            // sun far under the horizon draws -- and the moon as the moon, so the sky is the
            // night sky with its stars and the moon's own scattering rather than a day sky lit
            // from the moon's direction.
            let moon_key = moon_is_key(light);
            let (to_sun, sun_colour) = match moon_key {
                true => (Vec3::NEG_Y, [0.0; 3]),
                false => (-light_transform.forward(), color),
            };
            // The moon is the light that says it is the moon. Where none does -- every scene
            // written before the flag existed -- the old guess stands: the second directional
            // light, because a scene that wanted a moon said so by spawning one second.
            let moon = match moon_key {
                true => Some((light_transform, light)),
                false => content
                    .extra_directional
                    .iter()
                    .find(|(_, light)| light.moon)
                    .or_else(|| {
                        content
                            .extra_directional
                            .iter()
                            .find(|(_, light)| light.intensity > 0.0)
                    })
                    .map(|(transform, light)| (transform, light)),
            }
            .map(|(transform, light)| {
                let colour = tinted(light.color, light.temperature);
                (-transform.forward(), colour.map(|c| c * light.intensity))
            });
            self.atmosphere.prepare(
                &self.queue,
                &crate::atmosphere::AtmosphereFrame {
                    settings,
                    view_proj: draw_view_proj,
                    camera: camera_position,
                    sun: to_sun,
                    sun_colour,
                    moon,
                    size: (self.width, self.height),
                    fog: fog_on,
                    clouds: self
                        .clouds
                        .active()
                        .then(|| crate::atmosphere::CloudBackground {
                            params: cloud_params,
                            target: self.clouds.composited(),
                        }),
                    // The stars come out as the sun goes down and are gone by the time it is
                    // properly up: a smooth step over the last few degrees of it, which is
                    // twilight said in one number.
                    stars: (STAR_INTENSITY * night(to_sun), self.wind.seconds),
                },
            );
        }
        self.queue.write_buffer(
            &self.overlay.view_buffer,
            0,
            bytemuck::bytes_of(&ViewUniform {
                view_proj: draw_view_proj.to_cols_array_2d(),
                right: camera.right.extend(0.0).to_array(),
                up: camera.up.extend(0.0).to_array(),
                // What soft particles need to measure the gap to the scene behind them.
                depth: [
                    camera.projection.z_axis.z,
                    camera.projection.w_axis.z,
                    f32::from(u8::from(!camera.perspective)),
                    f32::from(u8::from(pre_pass)),
                ],
            }),
        );

        // The faces in the frame: the pupils dilate to the light there is, and the wrinkle maps
        // follow the shapes that drive them. Both are per frame rather than per material,
        // because both are what the character is doing rather than what it is made of.
        self.update_character_materials(
            &content,
            &local_lights,
            camera_position,
            surface_light,
            light.ambient,
        );

        // Per-object uniforms, packed at the dynamic-offset stride: static meshes first, then
        // skinned ones (which also get a block of joint matrices).
        let visible: Vec<(Option<Entity>, Mat4, MeshRenderer, f32, bool)> = content
            .meshes
            .iter()
            .filter(|(_, _, r, ..)| {
                self.drawn.meshes.contains(r.mesh) && self.drawn.materials.contains(r.material)
            })
            .copied()
            .collect();
        // Whether a mesh and a material are both still there to draw with. A part of a model
        // whose handle has gone stale is dropped exactly as the model's own first mesh is.
        let skin_drawable = |mesh: Handle<GpuMesh>, material: Handle<Material>| {
            self.drawn.materials.contains(material)
                && self
                    .drawn
                    .meshes
                    .get(mesh)
                    .is_some_and(|m| m.skin_buffer.is_some())
        };
        // Borrowed from the packet, which the draw owns: nothing here needs a copy.
        let skinned: Vec<&SkinnedEntry> = content
            .skinned
            .iter()
            .filter(|(_, _, r, ..)| skin_drawable(r.mesh, r.material))
            .collect();
        // One block of joint matrices a character, as long as the longest of its skeleton and
        // the joints its meshes name (a mesh naming a joint the pose does not reach reads the
        // identity there, as it always has).
        let joint_span = |mesh: Handle<GpuMesh>| {
            self.drawn
                .meshes
                .get(mesh)
                .map_or(0, |m| m.joint_spheres.len())
        };
        let mut palette_lengths: Vec<usize> = skinned
            .iter()
            .map(|(_, _, renderer, parts, _, levels)| {
                levels
                    .iter()
                    .map(|&(_, mesh, ..)| joint_span(mesh))
                    .chain(parts.iter().map(|part| joint_span(part.mesh)))
                    .chain(
                        levels
                            .iter()
                            .flat_map(|level| &level.4)
                            .map(|part| joint_span(part.mesh)),
                    )
                    .chain([renderer.joints.len(), joint_span(renderer.mesh)])
                    .max()
                    .unwrap_or(0)
            })
            .collect();
        // Which character each block poses, and through which table: the characters' own
        // blocks first, and on the Downlevel tier a block more for every skin section of their
        // meshes, holding the joints the section names in the order it names them. A section
        // is found by the character and the section's own mesh.
        let mut block_sources: Vec<(usize, Option<Vec<u16>>)> =
            (0..skinned.len()).map(|i| (i, None)).collect();
        let mut section_blocks: std::collections::HashMap<(usize, Handle<GpuMesh>), usize> =
            std::collections::HashMap::new();
        if !self.skin_storage {
            for (i, (_, _, _, parts, _, levels)) in skinned.iter().enumerate() {
                let meshes = levels
                    .iter()
                    .map(|&(_, mesh, ..)| mesh)
                    .chain(parts.iter().map(|part| part.mesh))
                    .chain(
                        levels
                            .iter()
                            .flat_map(|level| &level.4)
                            .map(|part| part.mesh),
                    );
                for mesh in meshes {
                    let Some(gpu_mesh) = self.drawn.meshes.get(mesh) else {
                        continue;
                    };
                    for section in &gpu_mesh.downlevel {
                        if section.joints.is_empty()
                            || section_blocks.contains_key(&(i, section.mesh))
                        {
                            continue;
                        }
                        section_blocks.insert((i, section.mesh), block_sources.len());
                        palette_lengths.push(section.joints.len());
                        block_sources.push((i, Some(section.joints.clone())));
                    }
                }
            }
        }
        // The block a skinned draw binds: its section's where it is one, its character's
        // otherwise.
        let block_of =
            |i: usize, mesh: Handle<GpuMesh>| section_blocks.get(&(i, mesh)).copied().unwrap_or(i);
        let palettes = PaletteLayout::new(
            self.skin_storage,
            self.skin_alignment,
            self.skin_window,
            palette_lengths.iter().copied(),
        );
        if palettes.bytes > self.skin_bytes || palettes.window != self.skin_window {
            self.skin_bytes = palettes.bytes.next_power_of_two().max(self.skin_bytes);
            self.skin_window = palettes.window;
            (self.skin_buffer, self.skin_bind_group) = create_skin_buffer(
                &self.device,
                &self.skin_layout,
                self.skin_storage,
                self.skin_bytes,
                self.skin_window,
            );
            self.skin_generation += 1;
            // A morphing mesh's group holds the palette buffer beside its delta texture, so
            // the groups go with the buffer they were built over.
            self.morph_groups.clear();
        }
        // A block's matrices, from a character's pose: its first joints in order, or a
        // section's joints through its table.
        let palette_bytes = |joints: &[Mat4], block: usize| {
            let length = palettes.joints(block).min(palette_lengths[block]);
            let table = block_sources[block].1.as_deref();
            let mut bytes = Vec::with_capacity(length * 64);
            for local in 0..length {
                let joint = table.map_or(local, |table| usize::from(table[local]));
                let matrix = joints.get(joint).copied().unwrap_or(Mat4::IDENTITY);
                bytes.extend_from_slice(bytemuck::bytes_of(&matrix.to_cols_array()));
            }
            bytes
        };
        if !skinned.is_empty() {
            let mut bytes = vec![0u8; (palettes.bytes - palettes.window) as usize];
            for (block, &(i, _)) in block_sources.iter().enumerate() {
                let matrices = palette_bytes(&skinned[i].2.joints, block);
                let at = palettes.offsets[block] as usize;
                bytes[at..at + matrices.len()].copy_from_slice(&matrices);
            }
            self.queue.write_buffer(&self.skin_buffer, 0, &bytes);
        }

        // This frame's blendshape weights, a block of MORPH_WEIGHT_SLOTS floats an entity, in
        // the order the world gave them. One block drives every primitive of the model: a face,
        // its lashes and its teeth are separate meshes whose targets answer to the same names.
        let mut morph_offsets: std::collections::HashMap<Entity, u32> =
            std::collections::HashMap::new();
        // The same weights again, kept on the CPU: the vertex path chooses eight of them per
        // draw rather than handing the whole block to a shader, and it is the path every tier
        // below Full takes.
        let morph_weights: std::collections::HashMap<Entity, &[f32]> = content
            .morphs
            .iter()
            .map(|(entity, weights)| (*entity, weights.weights.as_slice()))
            .collect();
        if self.skinning.is_some() && !content.morphs.is_empty() {
            let slots = crate::skinning::MORPH_WEIGHT_SLOTS;
            let mut block = vec![0.0f32; content.morphs.len() * slots];
            for (index, (entity, weights)) in content.morphs.iter().enumerate() {
                morph_offsets.insert(*entity, (index * slots) as u32);
                let at = index * slots;
                for (slot, weight) in weights.weights.iter().take(slots).enumerate() {
                    block[at + slot] = *weight;
                }
            }
            if content.morphs.len() > self.morph_weight_capacity {
                self.morph_weight_capacity = content.morphs.len().next_power_of_two();
                self.morph_weights = self.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("ackee morph weights"),
                    size: (self.morph_weight_capacity * slots * 4) as u64,
                    usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
            }
            self.queue
                .write_buffer(&self.morph_weights, 0, bytemuck::cast_slice(&block));
        }
        if let Some(pass) = self.skinning.as_mut() {
            pass.begin(self.frame_number);
        }

        // The CPU's share of the frame, by what it scales with (`docs/perf.md`): the draw
        // lists, the shadow views' casters and the objects grow with the meshes in the world.
        let mut cpu_scope = ackee_core::profile::scope("render draw lists");
        // Draw lists. Meshes outside the camera's frustum are culled, skinned ones by the
        // bounds their palette gives them. Opaque meshes are sorted by pipeline, material
        // and mesh, so equal runs become instanced draws; transparent ones follow, back to
        // front. Shadow casters are the opaque meshes in the light's frustum.
        let mut opaque = Vec::new();
        let mut transparent = Vec::new();
        // Opaque meshes (with their bounds) that may cast shadows into some shadow view.
        let mut shadow_candidates: Vec<(Draw, Aabb)> = Vec::new();
        // Transparent casters, for the coloured shadow layer. They are gathered here rather
        // than taken from the forward list because a stained window can be off screen and
        // still colour the floor it lights: the camera's frustum has nothing to say about it.
        let mut tint_candidates: Vec<(Draw, Aabb)> = Vec::new();
        // Meshes to voxelize: opaque ones wherever they are, since indirect light comes from
        // what the camera can't see as much as from what it can.
        // Where the probes trace, the clipmap has nothing left to do: it is built only if the
        // game asks for it, the debug view shows it, or the reflection probes still trace it.
        let voxelize = self.has_voxel_clipmap()
            && (!probes_trace_rays
                || self.voxels.as_ref().is_some_and(|v| v.settings().enabled)
                || self.debug_view == DebugView::Voxels
                || !content.reflection_probes.is_empty());
        let trace_probes = self.has_probes();
        let mut voxel_objects: Vec<VoxelObject> = Vec::new();
        // Geometry to trace: opaque and masked meshes within the ray distance, in view or not,
        // since a mirror shows what the camera can't. Skinned meshes are posed into arena
        // copies of their own, so they go on a list of their own.
        let mut ray_distance = reflections
            .filter(|_| traced_reflections)
            .map_or(0.0, |r| r.distance.max(0.0));
        if probes_trace_rays && let Some(volumes) = self.probes.as_ref() {
            // A probe's ray stops at its cascade's own width, so the scene has to reach that
            // far around the camera whatever the reflections asked for.
            let settings = volumes.settings();
            let reach = settings.spacing_of(crate::ddgi::PROBE_CASCADES - 1)
                * crate::ddgi::PROBE_COUNTS[0] as f32;
            ray_distance = ray_distance.max(reach);
        }
        let mut ray_instances: Vec<RayInstance> = Vec::new();
        let mut ray_skinned: Vec<crate::ray_scene::RaySkinned> = Vec::new();
        // The lowest point of anything in the camera's view, which is as far down as a shadow
        // can fall onto something the cascades shade (`CascadeReceivers`); a terrain's lowest
        // possible point, its origin, counts whether or not its ground is that low.
        let mut receiver_floor = content
            .terrains
            .iter()
            .map(|(origin, _)| origin.y)
            .fold(f32::INFINITY, f32::min);
        let mut culled = 0;
        let mut skinned_draws = 0u32;
        let mut skinned_culled = 0u32;
        // What the GPU culls and draws for itself: every static opaque or masked mesh whose
        // model carries meshlets. The same test picks the forward pass's draws below and the
        // casters each cascade leaves to it.
        //
        // A material that sways is not one of them, whatever its mesh carries: the sway is a
        // per-object displacement the classic vertex paths apply, and the GPU-driven path emits
        // its vertices somewhere else entirely. A banner is a handful of triangles, so what it
        // costs to draw the old way is nothing.
        //
        // Nor is one that has asked not to cast ([`MaterialDesc::cast_shadows`]), and for the
        // same shape of reason: which casters a cascade draws is decided on the GPU, from the
        // arena, where there is no material to ask. Keeping such a draw on the vertex path is
        // what makes leaving it out of the caster lists below the whole answer.
        //
        // Nor, last, is a view model ([`MaterialDesc::view_model`]): its depth is squeezed in
        // the vertex stage from a flag in its object, and the meshlet shaders do not read it.
        let driven_path = self.gpu_driven();
        let meshlet_path = move |classic: bool,
                                 key: PipelineKey,
                                 mesh: Handle<GpuMesh>,
                                 arena: Option<&GeometryArena>| {
            driven_path
                && !classic
                && key.takes_meshlets()
                && arena.is_some_and(|arena| arena.placement(mesh).meshlets.is_some())
        };
        // A skinned entry carries its palette's index *and* which draw of the model it is,
        // because a character is several draws sharing one palette and anything keyed per draw
        // (the posed copies) would otherwise have them collide. An unskinned entry carries a
        // slot too, for the one case where it also needs a copy: a mesh that morphs.
        //
        // Collected rather than left lazy: posing reaches into the arena and the skinning pass
        // below, which it cannot do while an iterator still holds the pools they sit beside.
        let mut unskinned_slots: std::collections::HashMap<Entity, u32> =
            std::collections::HashMap::new();
        // The eight shapes each vertex-path draw carries, and last frame's eight beside them:
        // a face that is only morphing has motion of its own and nothing else in the frame
        // records it. One block a draw rather than one an entity, because a head and its lashes
        // carry different target lists and so choose different eights.
        let mut morph_blocks: Vec<crate::morphs::MorphPairs> = Vec::new();
        let mut previous_morph_blocks: Vec<crate::morphs::MorphPairs> = Vec::new();
        let mut morph_history: std::collections::HashMap<(Entity, u32), crate::morphs::MorphPairs> =
            std::collections::HashMap::new();
        // The garments the renderer's own solve steps, with the copy each one was posed into.
        #[allow(clippy::type_complexity)]
        let mut cloth_requests: Vec<(
            Entity,
            u32,
            &crate::cloth::ClothRenderer,
            Handle<GpuMesh>,
            Mat4,
            crate::skinning::PosedRange,
        )> = Vec::new();
        let entries: Vec<SceneEntry> = visible
            .iter()
            .map(|(entity, model, r, fade, behind)| {
                // An unskinned draw needs a slot only when it morphs, but it needs a *stable*
                // one: the copy it is posed into is found by it from frame to frame. Counting
                // an entity's draws in the order the world gave them is that.
                let slot = entity.map_or(0, |e| {
                    let slot = unskinned_slots.entry(e).or_default();
                    let at = *slot;
                    *slot += 1;
                    at
                });
                (
                    *entity, *model, r.mesh, r.material, None, *fade, slot, *behind,
                )
            })
            .chain(
                skinned
                    .iter()
                    .enumerate()
                    .flat_map(|(i, (entity, model, _, parts, mode, levels))| {
                        // Levels of detail replace the model's own mesh; its other primitives
                        // are parts of the same object rather than coarser versions of it, so
                        // they draw at every level. The slot packs the two, because a model
                        // mid-crossover draws both levels and they are different geometry.
                        levels
                            .iter()
                            .flat_map(move |(level, mesh, material, fade, own)| {
                                std::iter::once((*mesh, *material))
                                    .chain(parts.iter().map(|part| (part.mesh, part.material)))
                                    .chain(own.iter().map(|part| (part.mesh, part.material)))
                                    .enumerate()
                                    .map(move |(part, (mesh, material))| {
                                        let slot = crate::skinning::posed_slot(*level, part);
                                        (
                                            *entity,
                                            *model,
                                            mesh,
                                            material,
                                            Some((i, slot, *mode)),
                                            *fade,
                                            slot,
                                            false,
                                        )
                                    })
                            })
                    })
                    // The renderer's own mesh passed this above; its parts have not.
                    .filter(|&(_, _, mesh, material, ..)| skin_drawable(mesh, material)),
            )
            .collect();
        // The garments an engine steps itself: their vertices are written into copies of their
        // meshes here, before anything reads the mesh pool, and the draws below bind the copy.
        let cloth_copies = self.prepare_supplied_cloth(&content.cloth, &entries);
        // On the Downlevel tier a skinned mesh it cannot draw whole is drawn as its sections
        // (GpuMesh::downlevel): each an ordinary skinned mesh with a block of the palette of its
        // own, found through `block_of`. A garment an engine supplies is drawn from its copy,
        // unskinned, so it is left whole.
        let entries: Vec<SceneEntry> = if self.skin_storage {
            entries
        } else {
            entries
                .into_iter()
                .flat_map(|entry| {
                    let (entity, model, mesh, material, skin, fade, slot, behind) = entry;
                    let supplied = entity.is_some_and(|e| cloth_copies.contains_key(&(e, slot)));
                    let sections: Vec<Handle<GpuMesh>> = match (skin, supplied) {
                        (Some(_), false) => self.drawn.meshes.get(mesh).map_or(Vec::new(), |m| {
                            m.downlevel.iter().map(|section| section.mesh).collect()
                        }),
                        _ => Vec::new(),
                    };
                    if sections.is_empty() {
                        return vec![entry];
                    }
                    sections
                        .into_iter()
                        .map(|section| (entity, model, section, material, skin, fade, slot, behind))
                        .collect()
                })
                .collect()
        };
        for (entity, model, mesh, material, skin, fade, slot, behind) in entries {
            // A garment drawn from an engine's own particles is an ordinary unskinned mesh by
            // the time it gets here: the deformation is already in the vertices, so the copy
            // replaces the mesh and the palette has nothing left to do.
            let supplied = entity.and_then(|e| cloth_copies.get(&(e, slot)).copied());
            let (mesh, skin) = match supplied {
                Some(copy) => (copy, None),
                None => (mesh, skin),
            };
            let model = &model;
            let desc = &self
                .drawn
                .materials
                .get(material)
                .expect("filtered above")
                .desc;
            let gpu_mesh = crate::frame_meshes::Meshes::new(&self.drawn.meshes, &self.cloth_meshes)
                .get(mesh)
                .expect("filtered above");
            let bind_bounds = gpu_mesh.bounds;
            // A skinned draw's bounds are not its bind pose's: an arm raised leaves the box its
            // vertices were authored in. They come from the palette, joint sphere by joint
            // sphere, and with them a character is culled like everything else.
            let (spheres, displacement) = gpu_mesh.pose_bounds_inputs();
            let mut bounds = bind_bounds;
            match skin {
                Some((index, ..)) => {
                    if let Some(posed) = crate::skinning::posed_bounds(
                        spheres,
                        &skinned[index].2.joints,
                        displacement,
                    ) {
                        bounds = posed;
                    }
                }
                // A mesh that only morphs keeps its bind-pose box, grown by the furthest a
                // shape can push a vertex out of it.
                None if displacement > 0.0 => {
                    bounds.min -= Vec3::splat(displacement);
                    bounds.max += Vec3::splat(displacement);
                }
                None => {}
            }
            // The copy this draw is posed into, where it has one. A skinned draw gets one on
            // the GPU-skinning path, and whenever a ray needs it whatever the path; an
            // unskinned draw gets one only when it morphs, which is the one thing a plain
            // vertex shader has nowhere to do.
            let morph_block = entity.and_then(|e| morph_offsets.get(&e).copied());
            let morphing = morph_block.is_some() && gpu_mesh.morphs().is_some();
            // What the vertex path would need instead: the mesh's delta texture and the
            // entity's weights. It has neither only where the mesh has no shapes, the entity
            // drives none, or the table was too large for a texture this device can make.
            let vertex_morphing = entity
                .and_then(|e| morph_weights.get(&e))
                .is_some_and(|_| gpu_mesh.vertex_morphs().is_some());
            // Only where the palette is a storage block: the pass reads it as one, and a
            // tier forced down to Downlevel under a running renderer makes it a uniform block
            // of a different width. There the vertex shader skins, as it always did.
            // A garment the renderer simulates needs a copy whatever else is true of it: the
            // solve reads the skinned pose out of the copy and writes the cloth back into it,
            // and an unskinned cape (a flag) has no other reason to have one.
            let simulated_cloth = entity
                .filter(|_| self.cloth.simulates() && supplied.is_none())
                .and_then(|e| cloth_for(&content.cloth, e, slot))
                .filter(|cloth| cloth.simulate && cloth.blend > 0.0)
                .filter(|_| gpu_mesh.cloth().is_some());
            // A morphing mesh needs a copy where the compute path is the one that will shape it
            // -- or where a ray has to read the shaped vertices, which no vertex shader can be
            // asked for. With GPU skinning off it shapes itself in the vertex shader instead,
            // which is the whole point of having asked for it off.
            let wants_copy = self.skin_storage
                && ((skin.is_some() && (self.gpu_skinning || ray_traced))
                    || (morphing && (self.gpu_skinning || ray_traced || !vertex_morphing))
                    || simulated_cloth.is_some());
            let source = self
                .geometry
                .as_ref()
                .and_then(|arena| arena.placement(mesh).vertices);
            let posed_key = entity.map(|e| (e, slot));
            let posed = match (wants_copy, source, posed_key) {
                (true, Some(source), Some(key)) if self.skinning.is_some() => {
                    let arena = self.geometry.as_mut().expect("the pass poses into one");
                    let request = crate::skinning::SkinRequest {
                        key,
                        mesh,
                        palette: skin
                            .map(|(i, ..)| (palettes.offsets[block_of(i, mesh)] / 64) as u32),
                        weights: morphing.then_some(morph_block).flatten(),
                        mode: skin
                            .map_or(crate::skinning::SkinningMode::Linear, |(_, _, mode)| mode),
                    };
                    let pass = self.skinning.as_mut().expect("checked above");
                    pass.reserve(&self.device, &self.queue, arena, request, &source)
                }
                _ => None,
            };
            // Drawn from the copy rather than deformed again in the vertex shader. A simulated
            // garment always is -- the copy is where the solve wrote it -- and so is a morphing
            // mesh whose delta table would not fit a texture, which then has nowhere else for
            // its shapes to be applied.
            let from_copy = posed.is_some()
                && (self.gpu_skinning
                    || simulated_cloth.is_some()
                    || (morphing && !vertex_morphing));
            if let (Some(cloth), Some(entity), Some(range)) = (simulated_cloth, entity, posed) {
                cloth_requests.push((entity, slot, cloth, mesh, *model, range));
                // A garment is posed whether or not anything can see it this frame. The solve
                // reads the skinned pose out of the copy, so a copy nobody filled would be a
                // cape simulated against whatever was in the arena -- and a cape that walked
                // off screen for a frame would come back somewhere else entirely.
                if let Some(pass) = self.skinning.as_mut() {
                    pass.request((entity, slot));
                }
            }
            // The shapes this draw carries through its own vertex shader, where nothing else
            // applied them. The block's index becomes a dynamic offset once the frame knows how
            // many there are.
            let morph_index = match (vertex_morphing && !from_copy, entity) {
                (true, Some(entity)) => {
                    let weights = morph_weights.get(&entity).expect("checked above");
                    let table = gpu_mesh.vertex_morphs().expect("checked above");
                    let pairs = crate::morphs::top_morph_pairs(weights, &table.slots);
                    let previous = self
                        .screen_space
                        .history
                        .morphs
                        .get(&(entity, slot))
                        .copied()
                        .unwrap_or(pairs);
                    morph_history.insert((entity, slot), pairs);
                    morph_blocks.push(pairs);
                    previous_morph_blocks.push(previous);
                    Some(morph_blocks.len() - 1)
                }
                _ => None,
            };
            let mut draw = Draw {
                entity,
                mesh,
                material,
                key: PipelineKey {
                    template: desc.template,
                    // A posed copy is an ordinary unskinned mesh by the time anything draws
                    // it, and takes the pipeline, the batching and the bounds of one.
                    skinned: skin.is_some() && !from_copy,
                    double_sided: desc.double_sided,
                    morphing: morph_index.is_some(),
                },
                model: *model,
                skin_offset: (skin.is_some() && !from_copy)
                    .then(|| skin.map(|(i, ..)| palettes.offsets[block_of(i, mesh)] as u32))
                    .flatten(),
                posed: from_copy.then_some(posed).flatten(),
                morph: morph_index.map(|index| self.morph_pairs.offset(index)),
                slot,
                fade,
                sway: desc.sway,
                cast_shadows: desc.cast_shadows,
                view_model: desc.view_model,
                behind,
                driven: false,
                appearance: entity
                    .and_then(|e| content.appearances.get(&e))
                    .map(crate::appearance::ObjectAppearance::new)
                    .unwrap_or_default(),
            };
            // An override at no opacity draws nothing, casts nothing and is in no bounce of
            // light: the draw stops here, after its cloth has been asked for, so a cape that
            // fades back in is where it should be.
            if draw.appearance.transparency >= 1.0 {
                continue;
            }
            let transparent_template = desc.template == MaterialTemplate::Transparent;
            // Skinned meshes stand still in the clipmap: the voxelizer reads a mesh's vertices
            // as they were uploaded, without its joints.
            // A view model is not part of the world the light bounces around: it is half a
            // metre from the eye wherever the eye goes, and poking through whatever wall that
            // is. Nothing sees it but the camera.
            if voxelize && !transparent_template && skin.is_none() && !desc.view_model {
                voxel_objects.push(VoxelObject {
                    mesh,
                    model: *model,
                    bounds,
                    base_color: desc.base_color,
                    emissive: desc.emissive,
                });
            }
            if ray_traced
                && !transparent_template
                && !desc.view_model
                && within_ray_distance(model, &bounds, camera.position, ray_distance)
            {
                let instance = RayInstance {
                    mesh,
                    material,
                    model: *model,
                    previous_model: entity
                        .and_then(|e| self.screen_space.history.models.get(&e))
                        .copied()
                        .unwrap_or(*model),
                    masked: desc.template == MaterialTemplate::Masked,
                    double_sided: desc.double_sided,
                };
                match (skin.is_some() || morphing, entity, posed, source) {
                    // A skinned mesh traces the copy the skinning pass posed it into, keyed by
                    // entity and draw: two characters sharing a mesh are in different poses,
                    // and one character's head and body are two copies of one palette. A mesh
                    // without an entity has nothing to key that on and stays out.
                    (true, Some(entity), Some(range), Some(source)) => {
                        ray_skinned.push(crate::ray_scene::RaySkinned {
                            entity,
                            part: slot,
                            instance,
                            // The indices are the source mesh's: posing moves vertices and
                            // never re-topologises.
                            vertices: crate::geometry::ArenaRange {
                                vertex_offset: range.current,
                                vertex_count: range.vertex_count,
                                index_offset: source.index_offset,
                                index_count: source.index_count,
                            },
                        });
                        if let Some(pass) = self.skinning.as_mut() {
                            pass.request((entity, slot));
                        }
                    }
                    (true, ..) => {}
                    (false, ..) => ray_instances.push(instance),
                }
            }
            // A GPU-driven draw is not culled here at all. It is offered to every view the
            // meshlet path culls for — the camera and each shadow cascade — and a cascade sees
            // casters the camera cannot, so a camera-frustum test here would lose them.
            // A posed copy never goes to the GPU-driven path, whatever its material says: the
            // meshlets in the arena describe the mesh as it was uploaded, and the copy is the
            // same mesh somewhere else in a different shape.
            let driven = draw.posed.is_none()
                && meshlet_path(
                    draw.needs_vertex_path(),
                    draw.key,
                    mesh,
                    self.geometry.as_ref(),
                );
            draw.driven = driven;
            if !behind && camera_frustum.intersects(model, &bounds) {
                receiver_floor = receiver_floor.min(world_lowest(model, &bounds));
            }
            if behind {
                // Behind a wall the camera cannot see past (ADR 0064): the sun's views only.
                // One the GPU culls goes to it marked so, and its view of the camera drops it
                // first; one on the vertex path is in the sun's caster lists below.
                if driven {
                    opaque.push(draw);
                }
            } else if driven || camera_frustum.intersects(model, &bounds) {
                if let (Some(key), Some(pass)) = (posed_key, self.skinning.as_mut()) {
                    pass.request(key);
                }
                if transparent_template {
                    let distance = model.w_axis.truncate().distance_squared(camera.position);
                    transparent.push((distance, draw));
                } else {
                    opaque.push(draw);
                }
            } else {
                culled += 1;
                if skin.is_some() {
                    skinned_culled += 1;
                }
            }
            if skin.is_some() {
                skinned_draws += 1;
            }
            // A material that has asked not to cast is in neither list: not in the cascades,
            // not in the rain occlusion map and not in the coloured-shadow layer, which is
            // every shadow view there is. Nor is a view model, whatever it asked: a gun's
            // shadow on the far wall is a shadow of something that is not there, and a gun in
            // the rain occlusion map is a roof that follows the player about.
            let casts = desc.cast_shadows && !desc.view_model;
            if !shadow_views.is_empty() && !transparent_template && casts {
                shadow_candidates.push((draw, bounds));
            }
            if coloured_shadows && transparent_template && casts && !shadow_views.is_empty() {
                tint_candidates.push((draw, bounds));
            }
        }
        let handle_order = |material: Handle<Material>, mesh: Handle<GpuMesh>| {
            (material.to_bits(), mesh.to_bits())
        };
        opaque.sort_by_key(|d| (d.key.order(), handle_order(d.material, d.mesh)));
        transparent.sort_by(|a, b| b.0.total_cmp(&a.0));
        drop(cpu_scope);
        cpu_scope = ackee_core::profile::scope("render shadow lists");
        // Each shadow view's casters: candidates in its frustum, sorted for batching. The
        // cascades come first, and each of them is a view the meshlet path culls for, so their
        // static casters are left out here and drawn from the arena instead. Spot and point
        // shadows keep the vertex path: there can be dozens of their views in a frame, and each
        // one is already limited to a light's reach, so a per-view GPU cull would cost more
        // than the walk it replaced.
        let cascade_count = cascades.len();
        // The rain occlusion map's slot, where there is one: straight after the cascades.
        let occlusion_index = occlusion_view.map(|_| cascade_count);
        // One view a task, the render thread and the worker pool's free threads taking them
        // (Phase 23), back in the views' order.
        // A cascade leaves out the casters whose shadow cannot fall into the slice the camera
        // reads it for (`CascadeReceivers`). Not where something reads the cascades from outside
        // the camera's view -- the voxel clipmap lighting what it injects, the probes and the
        // traced reflections shading what their rays hit -- nor for a camera with no view to
        // slice.
        let receiver_culling = !voxelize && !trace_probes && !traced_reflections;
        let sweep = crate::shadows::ShadowSweep {
            direction: light_transform.forward().normalize_or(Vec3::NEG_Y),
            floor: receiver_floor,
        };
        let receivers: Vec<Option<crate::shadows::CascadeReceivers>> = cascades
            .iter()
            .map(|c| c.receivers.filter(|_| receiver_culling))
            .collect();
        let shadow_casters: Vec<Vec<Draw>> =
            ackee_core::tasks::par_chunks_here(&shadow_views, 1, |index, views| {
                let view_proj = &views[0];
                let driven = index < cascade_count;
                // The occlusion map is the *static* world seen from above: a character
                // standing in the rain does not keep it off the ground behind him, and a map
                // that said he did would flicker rain on and off as he walked. Every mesh in
                // it also takes the vertex path, because that map is not one of the views the
                // GPU-driven cull runs for.
                let static_only = occlusion_index == Some(index);
                // A mesh rooms culled casts into the sun's views -- the cascades and the rain
                // occlusion map -- and into no local light's (ADR 0064).
                let sun_view = index < cascade_count || static_only;
                let frustum = Frustum::new(view_proj);
                let mut casters: Vec<Draw> = shadow_candidates
                    .iter()
                    .filter(|(d, _)| sun_view || !d.behind)
                    .filter(|(d, _)| !(driven && d.driven))
                    .filter(|(d, _)| {
                        !static_only || (!d.key.skinned && !d.key.morphing && d.posed.is_none())
                    })
                    .filter(|(d, bounds)| d.key.skinned || frustum.intersects(&d.model, bounds))
                    .filter(|(d, bounds)| {
                        let Some(slice) = receivers.get(index).copied().flatten() else {
                            return true;
                        };
                        let (center, radius) = world_sphere(&d.model, bounds);
                        d.key.skinned || slice.reached_by(center, radius, &sweep)
                    })
                    .map(|(d, _)| *d)
                    .collect();
                casters.sort_by_key(|d| {
                    let material = if d.shadow_mode() != 0 {
                        d.material.to_bits()
                    } else {
                        0
                    };
                    (
                        d.shadow_mode(),
                        d.key.skinned,
                        d.key.morphing,
                        material,
                        d.mesh.to_bits(),
                    )
                });
                casters
            });
        // A character the camera cannot see may still cast into a cascade, and the cascade
        // draws its posed copy: the pass has to fill it whatever the camera thought.
        if let Some(pass) = self.skinning.as_mut() {
            for draw in shadow_casters.iter().flatten() {
                if let (Some(entity), Some(_)) = (draw.entity, draw.posed) {
                    pass.request((entity, draw.slot));
                }
            }
        }
        // Every view has now said what it needs, so the dispatches can be laid out: one per
        // mesh, covering every copy of it the frame asked for and no copy it did not.
        let skinning_counts = match (self.skinning.as_mut(), self.geometry.as_mut()) {
            (Some(pass), Some(arena)) => {
                pass.finish(
                    &self.device,
                    &self.queue,
                    arena,
                    &self.drawn.meshes,
                    &self.skin_buffer,
                    &self.morph_weights,
                );
                pass.counts()
            }
            _ => Default::default(),
        };
        // Cloth, after the copies exist and before anything draws them. The solve reads the
        // skinned pose out of the copy and writes the simulated one back into it, so the frame
        // below sees cloth exactly as it sees skinning and no pass of it learns what cloth is.
        if let (Some(skinning), Some(arena)) = (self.skinning.as_ref(), self.geometry.as_ref()) {
            let inputs = crate::cloth_pass::ClothFrameInputs {
                frame: self.frame_number,
                delta: self.cloth_step.take().unwrap_or(self.frame_delta),
            };
            let entries: Vec<crate::cloth_pass::ClothEntry<'_>> = cloth_requests
                .iter()
                .map(
                    |(entity, slot, cloth, mesh, model, posed)| crate::cloth_pass::ClothEntry {
                        entity: *entity,
                        slot: *slot,
                        cloth,
                        mesh: *mesh,
                        model: *model,
                        capsules: cloth
                            .capsules
                            .iter()
                            .map(|capsule| crate::cloth::ClothCapsule {
                                a: model.transform_point3(capsule.a),
                                b: model.transform_point3(capsule.b),
                                radius: capsule.radius * model_scale(model),
                            })
                            .collect(),
                        posed: *posed,
                    },
                )
                .collect();
            self.cloth.prepare(
                &self.device,
                &self.queue,
                &inputs,
                &entries,
                &self.drawn.meshes,
                arena.vertex_buffer(),
                skinning.current_positions(),
            );
        }
        // What the GPU can cull for itself goes first, so the rest of the frame is a run the
        // vertex path batches as it always did and the object buffer holds both in one list.
        //
        // The partition is stable and the list is already sorted by `(key, material, mesh)`,
        // of which a bucket is a prefix — so a bucket's draws come out as a contiguous run
        // and its block of the visible list is a prefix sum.
        let (driven, on_foot): (Vec<Draw>, Vec<Draw>) =
            opaque.into_iter().partition(|draw| draw.driven);
        let meshlet_count = driven.len();
        let mut meshlet_buckets: Vec<(PipelineKey, Handle<Material>)> = Vec::new();
        let meshlet_draws: Vec<MeshletDraw> = driven
            .iter()
            .enumerate()
            .map(|(object, draw)| {
                let bucket = match meshlet_buckets.last() {
                    Some(&last) if last == (draw.key, draw.material) => meshlet_buckets.len() - 1,
                    _ => {
                        meshlet_buckets.push((draw.key, draw.material));
                        meshlet_buckets.len() - 1
                    }
                };
                let placement = self
                    .geometry
                    .as_ref()
                    .expect("a meshlet draw has an arena")
                    .placement(draw.mesh);
                let mesh = crate::frame_meshes::Meshes::new(&self.drawn.meshes, &self.cloth_meshes)
                    .get(draw.mesh)
                    .expect("filtered above");
                let arena = placement
                    .vertices
                    .expect("a mesh with meshlets has an arena range");
                let meshlets = placement.meshlets.expect("filtered above");
                MeshletDraw {
                    object: object as u32,
                    mesh: MeshletMesh {
                        vertex_offset: arena.vertex_offset,
                        first_meshlet: meshlets.offset,
                        meshlet_count: meshlets.count,
                        bounds: mesh.bounds(),
                    },
                    bucket: bucket as u32,
                    // A cut-out or two-sided material shows triangles whose normals face away,
                    // so its clusters keep every one of them.
                    cone_cullable: draw.key.template != MaterialTemplate::Masked
                        && !draw.key.double_sided,
                    sun_only: draw.behind,
                }
            })
            .collect();
        let forward: Vec<Draw> = driven
            .into_iter()
            .chain(on_foot)
            .chain(transparent.into_iter().map(|(_, draw)| draw))
            .collect();
        // The coloured shadow layer's casters, per cascade, each carrying the object slot it
        // will be uploaded into: after the forward draws and the depth casters, in the order
        // the cascades are drawn.
        let mut tint_object =
            (forward.len() + shadow_casters.iter().map(Vec::len).sum::<usize>()) as u32;
        let tint_casters: Vec<Vec<(u32, Draw)>> = cascades
            .iter()
            .enumerate()
            .map(|(index, _)| {
                let frustum = Frustum::new(&shadow_views[index]);
                let casters: Vec<(u32, Draw)> = tint_candidates
                    .iter()
                    .filter(|(d, bounds)| d.key.skinned || frustum.intersects(&d.model, bounds))
                    .map(|(d, _)| {
                        let object = tint_object;
                        tint_object += 1;
                        (object, *d)
                    })
                    .collect();
                casters
            })
            .collect();
        let tint_models: Vec<Mat4> = tint_casters
            .iter()
            .flatten()
            .map(|(_, draw)| draw.model)
            .collect();

        // Virtual geometry's instances. They take no part in the draw lists above: nothing
        // about them is decided on the CPU, down to which clusters exist, so all the frame
        // does is say where each one is and hand the traversal its DAG.
        let virtual_object_base =
            forward.len() + shadow_casters.iter().map(Vec::len).sum::<usize>() + tint_models.len();
        // Kept with their entities: the pre-pass needs last frame's matrix for each of them,
        // which is what makes a turning statue's velocity its own and not the camera's.
        let virtual_placed: Vec<(Option<Entity>, Mat4)> = content
            .virtual_meshes
            .iter()
            .filter(|(_, _, r)| {
                self.drawn.virtual_meshes.contains(r.asset)
                    && self.drawn.materials.contains(r.material)
            })
            .map(|(entity, model, _)| (*entity, *model))
            .collect();
        let virtual_models: Vec<Mat4> = virtual_placed.iter().map(|(_, model)| *model).collect();
        // Their appearance overrides, in the same order (extraction left out the ones at no
        // opacity); a frame with one under an opacity draws the visibility buffer and the
        // cascades with the pipelines that dither, and the hardware raster takes both bins.
        let virtual_appearances: Vec<crate::appearance::ObjectAppearance> = virtual_placed
            .iter()
            .map(|(entity, _)| {
                entity
                    .and_then(|e| content.appearances.get(&e))
                    .map(crate::appearance::ObjectAppearance::new)
                    .unwrap_or_default()
            })
            .collect();
        let virtual_dithered = virtual_appearances.iter().any(|a| a.dithered());
        if let Some(rasterer) = self.virtual_rasterer.as_mut() {
            rasterer.set_dithered(virtual_dithered);
        }
        // One resolve pass per material, so the buckets are the distinct materials the
        // frame's virtual models name. The CPU knows them — a virtual model names one — which
        // is why there is no list built on the GPU here.
        let mut virtual_buckets: Vec<Handle<Material>> = Vec::new();
        let virtual_draws: Vec<VirtualDraw> = content
            .virtual_meshes
            .iter()
            .filter(|(_, _, r)| self.drawn.materials.contains(r.material))
            .filter_map(|(_, _, renderer)| {
                self.drawn
                    .virtual_meshes
                    .get(renderer.asset)
                    .map(|mesh| (mesh, renderer.material))
            })
            .enumerate()
            .map(|(index, (mesh, material))| {
                let placed = mesh.placed();
                let bucket = match virtual_buckets.iter().position(|&m| m == material) {
                    Some(at) => at as u32,
                    None => {
                        virtual_buckets.push(material);
                        virtual_buckets.len() as u32 - 1
                    }
                };
                VirtualDraw {
                    object: (virtual_object_base + index) as u32,
                    bounds: mesh.bounds(),
                    asset: placed.asset,
                    group_offset: placed.group_offset,
                    material_bucket: bucket,
                    group_count: placed.group_count,
                    page_offset: placed.page_offset,
                    root_offset: placed.root_offset,
                    root_count: placed.root_count,
                }
            })
            .collect();
        self.virtual_buckets = virtual_buckets;

        // RTX Mega Geometry: where the device can and it is on, each virtual model within reach
        // is offered to the cluster pool first, which answers with the cluster BLAS its ray
        // cut has; a model it has none for yet traces its proxy below. A frame without virtual
        // models, or on any other device, is the ray scene it always was.
        let room_culled = &content.virtual_room_culled;
        let mut cluster_frame = ray_traced
            && self.mega_geometry_on
            && !(content.virtual_meshes.is_empty() && room_culled.is_empty());
        let clustered: Vec<Option<crate::mega_geometry::ClusterPlacement>> =
            match (self.cluster_rays.as_mut(), self.virtual_geometry.as_mut()) {
                (Some(rays), Some(virtual_geometry)) if cluster_frame => {
                    let mut unkeyed = 0u32;
                    let mut reach: Vec<Option<usize>> = Vec::new();
                    let mut offered = Vec::new();
                    for (entity, model, renderer) in
                        content.virtual_meshes.iter().chain(room_culled)
                    {
                        let key = match entity {
                            Some(entity) => (entity.to_bits(), 0),
                            None => {
                                unkeyed += 1;
                                (u64::MAX, unkeyed)
                            }
                        };
                        let mesh = self
                            .drawn
                            .virtual_meshes
                            .get(renderer.asset)
                            .filter(|mesh| {
                                within_ray_distance(
                                    model,
                                    &mesh.bounds(),
                                    camera.position,
                                    ray_distance,
                                )
                            });
                        match mesh {
                            Some(mesh) => {
                                reach.push(Some(offered.len()));
                                offered.push(crate::mega_geometry::VirtualRay {
                                    key,
                                    mesh,
                                    model: *model,
                                    material: renderer.material,
                                });
                            }
                            None => reach.push(None),
                        }
                    }
                    match rays.prepare(
                        &self.device,
                        &self.queue,
                        virtual_geometry,
                        &self.drawn.virtual_meshes,
                        &offered,
                        camera.position,
                    ) {
                        Some(placements) => reach
                            .iter()
                            .map(|at| at.and_then(|at| placements[at]))
                            .collect(),
                        None => {
                            cluster_frame = false;
                            Vec::new()
                        }
                    }
                }
                (Some(rays), Some(virtual_geometry)) => {
                    rays.idle(virtual_geometry);
                    Vec::new()
                }
                _ => Vec::new(),
            };
        let mut ray_clusters: Vec<crate::ray_scene::RayClusterInstance> = Vec::new();
        // A ray has no DAG to walk, so a virtual model traces as the proxy cooked beside it:
        // one mesh at a detail the arena can hold, which is the same answer physics and the
        // light bake get.
        if ray_traced {
            for (index, (entity, model, renderer)) in
                content.virtual_meshes.iter().chain(room_culled).enumerate()
            {
                if let Some(Some(placement)) = clustered.get(index) {
                    let (Some(mesh), Some(material)) = (
                        self.drawn.virtual_meshes.get(renderer.asset),
                        self.drawn
                            .materials
                            .get(renderer.material)
                            .map(|m| *m.desc()),
                    ) else {
                        continue;
                    };
                    let bounds = mesh.bounds();
                    ray_clusters.push(crate::ray_scene::RayClusterInstance {
                        blas_address: placement.blas_address,
                        materials_base: placement.materials_base,
                        materials_count: placement.materials_count,
                        material: renderer.material,
                        model: *model,
                        previous_model: entity
                            .and_then(|e| self.screen_space.history.models.get(&e))
                            .copied()
                            .unwrap_or(*model),
                        masked: material.template == MaterialTemplate::Masked,
                        double_sided: material.double_sided,
                        centre: model.transform_point3((bounds.min + bounds.max) * 0.5),
                    });
                    continue;
                }
                let Some(proxy) = self
                    .drawn
                    .virtual_meshes
                    .get(renderer.asset)
                    .and_then(VirtualMesh::proxy)
                else {
                    continue;
                };
                let (Some(mesh), Some(material)) = (
                    self.drawn.meshes.get(proxy),
                    self.drawn
                        .materials
                        .get(renderer.material)
                        .map(|m| *m.desc()),
                ) else {
                    continue;
                };
                let bounds = mesh.bounds;
                if !within_ray_distance(model, &bounds, camera.position, ray_distance) {
                    continue;
                }
                ray_instances.push(RayInstance {
                    mesh: proxy,
                    material: renderer.material,
                    model: *model,
                    previous_model: entity
                        .and_then(|e| self.screen_space.history.models.get(&e))
                        .copied()
                        .unwrap_or(*model),
                    masked: material.template == MaterialTemplate::Masked,
                    double_sided: material.double_sided,
                });
            }
        }

        // This frame's morph pairs and last frame's, at matching offsets: the pre-pass reads
        // both, because what a talking face moves by is the difference between them.
        self.morph_pairs
            .write(&self.device, &self.queue, &morph_blocks);
        self.previous_morph_pairs
            .write(&self.device, &self.queue, &previous_morph_blocks);
        if self.morph_pairs.replaced() {
            // The groups hold the buffer itself, so a replacement takes them with it.
            self.morph_groups.clear();
        }
        // The pipelines and per-mesh groups a morphing draw needs, built the first frame that
        // asks for them. A Full-tier frame poses its faces in a compute pass and never does.
        for draw in forward.iter().filter(|d| d.key.morphing) {
            self.scene.ensure_forward(&self.device, draw.key);
            // The overdraw view draws the same vertices through a pipeline of its own. Built
            // whether or not the frame is in that view, so that turning the view on mid-frame
            // can never find a pipeline missing.
            self.scene.ensure_overdraw(&self.device, draw.key.skinned);
        }
        for draw in shadow_casters.iter().flatten().filter(|d| d.key.morphing) {
            self.scene
                .ensure_shadow(&self.device, draw.shadow_mode(), draw.key.skinned);
        }
        for draw in forward
            .iter()
            .chain(shadow_casters.iter().flatten())
            .filter(|d| d.key.morphing)
            .map(|d| (d.mesh, d.key.skinned))
            .collect::<Vec<_>>()
        {
            self.ensure_morph_group(draw.0, draw.1);
        }

        drop(cpu_scope);
        cpu_scope = ackee_core::profile::scope("render objects");
        // Objects: the forward draws, then each shadow view's casters, then the coloured
        // shadow layer's, then the virtual models.
        //
        // A draw's material says whether it sways, and the object carries the answer: the
        // vertex stages of all three passes read the object, and only the forward one is sure
        // of a material (see `ObjectUniform::faded`).
        let sway = |d: &Draw| match d.sway {
            true => SWAY_AMPLITUDE,
            false => 0.0,
        };
        let objects: Vec<ObjectUniform> =
            forward
                .iter()
                .chain(shadow_casters.iter().flatten())
                .map(|d| {
                    ObjectUniform::drawn(&d.model, d.fade, sway(d), d.view_model, &d.appearance)
                })
                .chain(tint_models.iter().map(ObjectUniform::new))
                .chain(virtual_models.iter().zip(&virtual_appearances).map(
                    |(model, appearance)| ObjectUniform::drawn(model, 1.0, 0.0, false, appearance),
                ))
                .collect();
        let object_layout = match (&self.object_storage_layout, self.caps.tier) {
            (Some(storage), Tier::Full) => storage,
            _ => &self.object_chunk_layout,
        };
        self.objects
            .upload(&self.device, &self.queue, object_layout, &objects);
        if pre_pass {
            let history = &self.screen_space.history;
            let previous_view_proj = history.view_proj.unwrap_or(view_proj);
            // Last frame's model matrices, laid out exactly like the object buffer above: the
            // forward draws, the shadow casters, then the virtual models. The casters stand in
            // as themselves — nothing reads their previous matrix — and are here so that the
            // virtual models, which do have one read, land on their own indices.
            let previous = |entity: Option<Entity>, model: Mat4| {
                entity
                    .and_then(|e| history.models.get(&e))
                    .copied()
                    .unwrap_or(model)
            };
            let previous_models: Vec<Mat4> = forward
                .iter()
                .map(|d| previous(d.entity, d.model))
                .chain(shadow_casters.iter().flatten().map(|d| d.model))
                .chain(tint_models.iter().copied())
                .chain(
                    virtual_placed
                        .iter()
                        .map(|&(entity, model)| previous(entity, model)),
                )
                .collect();
            // Last frame's palettes, laid out exactly as this frame's are: a draw binds both at
            // the one offset.
            let mut previous_joints = vec![0u8; (palettes.bytes - palettes.window) as usize];
            for (block, &(i, _)) in block_sources.iter().enumerate() {
                let (entity, _, renderer, ..) = &skinned[i];
                let joints = entity
                    .and_then(|e| history.joints.get(&e))
                    .unwrap_or(&renderer.joints);
                let matrices = palette_bytes(joints, block);
                let at = palettes.offsets[block] as usize;
                previous_joints[at..at + matrices.len()].copy_from_slice(&matrices);
            }
            self.screen_space.prepare_motion(
                &self.device,
                &self.queue,
                &MotionView {
                    view_proj: draw_view_proj.to_cols_array_2d(),
                    current: view_proj.to_cols_array_2d(),
                    previous: previous_view_proj.to_cols_array_2d(),
                    wind: self.wind.packed(),
                    wind_time: [
                        self.wind.seconds,
                        self.previous_wind_seconds,
                        dither_phase as f32,
                        0.0,
                    ],
                },
                &self.objects,
                &previous_models,
                crate::screen_space::MotionSkins {
                    buffer: &self.skin_buffer,
                    generation: self.skin_generation,
                    bytes: self.skin_bytes,
                    window: self.skin_window,
                },
                &previous_joints,
                (&self.morph_pairs.buffer, &self.previous_morph_pairs.buffer),
            );
            // The pre-pass's own groups over the meshes that morph in a vertex shader, built
            // here because recording holds the mesh pool they are looked up beside.
            let morphing: Vec<(u64, bool)> = forward
                .iter()
                .filter(|d| d.key.morphing)
                .map(|d| (d.mesh.to_bits(), d.key.skinned))
                .collect();
            for (mesh, skinned) in morphing {
                let Some(deltas) = self
                    .drawn
                    .meshes
                    .get(Handle::from_bits(mesh))
                    .and_then(GpuMesh::vertex_morphs)
                    .map(|table| table.view.clone())
                else {
                    continue;
                };
                self.screen_space
                    .ensure_morph_group(&self.device, mesh, skinned, &deltas);
            }
            if let Some(settings) = ambient_occlusion {
                self.screen_space
                    .prepare_ao(&self.queue, &camera.projection, settings);
            }
            if contact_shadows {
                // The view itself (world to view), which turns the light's direction into the
                // space the march walks in -- not its inverse, the camera's own transform,
                // which the cascades take and which would turn it the wrong way.
                self.screen_space.prepare_contact(
                    &self.queue,
                    &camera.projection,
                    &view_proj_view(camera),
                    light_transform.forward(),
                    shadow_settings,
                );
            }
            if let Some(settings) = reflections {
                self.screen_space.prepare_reflections(
                    &self.queue,
                    &camera.projection,
                    &camera.view_proj,
                    settings,
                );
            }
            if taa {
                // Where reflections are traced, a smooth surface's history is looked for where
                // its reflection was too: see taa.wgsl.
                let mirror_roughness = reflections
                    .filter(|_| traced_reflections)
                    .map_or(0.0, |settings| settings.cut(true));
                self.screen_space
                    .prepare_taa(&self.queue, &view_proj, mirror_roughness);
            }
        }
        let chunk = self.objects.chunked().then_some(OBJECT_CHUNK as u32);
        let item = |d: &Draw| DrawItem {
            key: (
                d.key,
                d.material,
                d.mesh,
                d.skin_offset,
                d.posed.map(|range| range.current),
                d.morph,
            ),
            instanced: d.skin_offset.is_none() && d.posed.is_none() && d.morph.is_none(),
        };
        // Both passes batch the same thing: what the GPU is not culling for itself. The
        // pre-pass draws the rest from the arena, in two halves either side of the depth
        // pyramid, so its depth still covers every static mesh — which matters, because that
        // depth is what ambient occlusion, the reflections, the temporal filter and the
        // pyramid itself all read.
        let forward_items: Vec<DrawItem<ForwardBatchKey>> =
            forward[meshlet_count..].iter().map(item).collect();
        let forward_batches: Vec<Batch<ForwardBatchKey>> =
            batch(&forward_items, meshlet_count as u32, chunk);
        // Where each batch's posed copy sat last frame, for the pre-pass. A posed copy is
        // geometry of its own and never shares a batch, so a batch has at most one.
        let previous_posed: Vec<Option<crate::skinning::PosedRange>> = forward_batches
            .iter()
            .map(|b| forward.get(b.first as usize).and_then(|draw| draw.posed))
            .collect();
        let mut first_object = forward.len() as u32;
        let shadow_batches: Vec<Vec<Batch<ShadowBatchKey>>> = shadow_casters
            .iter()
            .map(|casters| {
                let items: Vec<DrawItem<ShadowBatchKey>> = casters
                    .iter()
                    .map(|d| DrawItem {
                        key: (
                            d.shadow_mode(),
                            d.key.skinned,
                            d.key.morphing,
                            (d.shadow_mode() != 0).then_some(d.material),
                            d.mesh,
                            d.skin_offset,
                            d.posed.map(|range| range.current),
                            d.morph,
                        ),
                        instanced: d.skin_offset.is_none()
                            && d.posed.is_none()
                            && d.morph.is_none(),
                    })
                    .collect();
                let batches = batch(&items, first_object, chunk);
                first_object += casters.len() as u32;
                batches
            })
            .collect();

        // Indirect draws where the device takes a first instance in them (Full tier).
        let indirect = self.caps.indirect_draws
            && !self.objects.chunked()
            && self
                .device
                .features()
                .contains(wgpu::Features::INDIRECT_FIRST_INSTANCE);
        if indirect && !forward_batches.is_empty() {
            if forward_batches.len() > self.indirect_capacity {
                self.indirect_capacity = forward_batches.len().next_power_of_two();
                self.indirect_buffer = create_indirect_buffer(&self.device, self.indirect_capacity);
            }
            let mut args = Vec::with_capacity(forward_batches.len() * 20);
            let meshes = crate::frame_meshes::Meshes::new(&self.drawn.meshes, &self.cloth_meshes);
            for b in &forward_batches {
                let mesh = meshes.get(b.key.2).expect("filtered above");
                args.extend_from_slice(
                    wgpu::util::DrawIndexedIndirectArgs {
                        index_count: mesh.index_count,
                        instance_count: b.count,
                        first_index: 0,
                        base_vertex: 0,
                        first_instance: b.first,
                    }
                    .as_bytes(),
                );
            }
            self.queue.write_buffer(&self.indirect_buffer, 0, &args);
        }
        // The terrain and the foliage pick their nodes per orthographic view, and the rain
        // occlusion map is one: it comes after the cascades in this list exactly as it does in
        // `shadow_views`, so `cascade_count` indexes it in both.
        let cascade_view_projs: Vec<Mat4> = cascades
            .iter()
            .map(|c| c.view_proj)
            .chain(occlusion_view.map(|view| view.view_proj))
            .collect();
        let (terrain_draws, terrain_nodes, terrain_shadow_nodes) = self.terrain.prepare(
            &self.device,
            &self.queue,
            &self.drawn.terrains,
            &content.terrains,
            (camera.position, &view_proj),
            &cascade_view_projs,
        );
        // The GPU-driven path: this frame's draws, their buckets, and the parameters the
        // culling passes read. The pyramid, where there is one, holds the previous frame's
        // depth; the deferred pass later in the frame is what makes that safe.
        // Occlusion culling needs a depth pyramid, which is built from the depth and motion
        // pre-pass: that pass draws every static mesh, so the pyramid it gives is this frame's
        // whole opaque depth rather than a phase of it. Without the pre-pass — no temporal
        // filter, no ambient occlusion, no reflections — the frustum and the cones cull alone.
        let gpu_driven = self.gpu_driven();
        let occlusion = gpu_driven && pre_pass && self.caps.float_render_targets;
        self.meshlet_frame = match self.meshlets.as_mut().filter(|_| gpu_driven) {
            Some(meshlets) => {
                if occlusion {
                    meshlets.ensure_pyramid(
                        &self.device,
                        &self.queue,
                        (self.width, self.height),
                        self.screen_space.depth_view(),
                        self.screen_space.generation,
                    );
                }
                let path = if self.caps.mesh_shaders {
                    crate::meshlets::MeshletPath::MeshShader
                } else {
                    crate::meshlets::MeshletPath::Compute
                };
                // The camera first, then each cascade. Every view culls the same way and
                // draws through the same path; what differs is the frustum, and two things a
                // cascade does not do. Its cones are not tested: a shadow caster is drawn from
                // both sides, so a cluster whose triangles all face away from the light still
                // writes the depth the far side would, and dropping it would let light through
                // a wall. And it has no pyramid of its own to be occluded against.
                let mut views = vec![MeshletView {
                    frustum: camera_frustum,
                    view_proj,
                    camera: camera.position,
                    cone_culling: true,
                    occlusion,
                    show_occluded: self.debug_view == DebugView::Occlusion,
                    receivers: None,
                }];
                views.extend(
                    cascade_view_projs
                        .iter()
                        .enumerate()
                        .map(|(index, view_proj)| MeshletView {
                            frustum: Frustum::new(view_proj),
                            view_proj: *view_proj,
                            camera: camera.position,
                            cone_culling: false,
                            occlusion: false,
                            show_occluded: false,
                            // The rain occlusion map, after the cascades, has none.
                            receivers: receivers
                                .get(index)
                                .copied()
                                .flatten()
                                .map(|slice| (slice, sweep)),
                        }),
                );
                meshlets.prepare(
                    &self.device,
                    &self.queue,
                    &meshlet_draws,
                    meshlet_buckets.len() as u32,
                    &views,
                    path,
                )
            }
            None => MeshletFrame::default(),
        };
        self.meshlet_buckets = meshlet_buckets;
        let meshlet_counts = self.meshlets.as_ref().map(MeshletRenderer::counts);
        let virtual_counts = self
            .virtual_culler
            .as_ref()
            .map(VirtualCuller::counts)
            .unwrap_or_default();
        if let (Some(meshlets), Some(arena)) = (
            self.meshlets.as_mut().filter(|_| gpu_driven),
            self.geometry.as_ref(),
        ) {
            meshlets.ensure_groups(&self.device, arena, &self.objects);
        }
        // Virtual geometry rides on the same GPU-driven machinery the meshlet path does,
        // including the object matrices as one storage buffer: a tier toggled down to Downlevel
        // puts them in uniform chunks instead, and there is nothing to traverse with.
        self.virtual_frame = match gpu_driven {
            true => self.prepare_virtual_geometry(
                &virtual_draws,
                camera,
                &view_proj,
                &cascade_view_projs,
            ),
            false => VirtualFrame::default(),
        };
        // The camera's entry is never read — the frame uniform carries its matrix — so the
        // identity stands in for it and the cascades follow.
        let virtual_view_projs: Vec<Mat4> = std::iter::once(Mat4::IDENTITY)
            .chain(cascade_view_projs.iter().copied())
            .collect();
        self.virtual_raster_frame = self.prepare_virtual_raster(
            &virtual_view_projs,
            &MotionMatrices {
                jittered: draw_view_proj,
                current: view_proj,
                previous: self.screen_space.history.view_proj.unwrap_or(view_proj),
            },
        );
        self.virtual_software_frame = self.prepare_virtual_software(&view_proj);
        let virtual_raster_path = self
            .virtual_rasterer
            .as_ref()
            .filter(|_| !self.virtual_raster_frame.is_empty())
            .map_or(crate::RasterPath::Vertex, VirtualRasterer::path);
        self.foliage_layers.retain_live(&self.drawn.foliage_sets);
        let foliage_frame = self.foliage.prepare(
            &self.device,
            &self.queue,
            &self.drawn.foliage_sets,
            &mut self.foliage_layers,
            &content.foliage,
            &self.foliage_sway,
            &self.drawn.meshes,
            (camera.position, &view_proj),
            &cascade_view_projs,
            &self.scalability,
        );
        // Hair, decided before the statistics and before the graph: what the passes will draw
        // is laid out here, on the CPU, and the passes below only record it. A frame with no
        // grooms lays out nothing and adds no passes at all, which is what keeps a scene
        // without hair the frame it always was.
        let hair_entries = self.hair_entries(&content.hair, &content.skinned, camera);
        let hair_inputs = HairFrameInputs {
            view_proj: draw_view_proj,
            motion_view_proj: view_proj,
            previous_view_proj: self.screen_space.history.view_proj.unwrap_or(view_proj),
            camera_position,
            // World units one pixel covers a metre from the camera, which is what a strand's
            // width is clamped against so a fibre thinner than a pixel still draws.
            pixel_scale: 2.0 / (camera.projection.y_axis.y * self.height.max(1) as f32),
            light_direction: light_transform.forward(),
            light_colour: surface_light,
            ambient: light.ambient,
            width: self.width,
            height: self.height,
            // The dither follows the temporal filter's own jitter phase rather than a frame
            // counter of its own, so eight frames of a card average to its alpha.
            frame: u64::from(self.screen_space.frame_counter()),
            settings: self.hair_settings,
            delta: self.hair_step.take().unwrap_or(self.frame_delta),
        };
        self.hair.prepare(
            &self.device,
            &self.queue,
            &hair_inputs,
            &hair_entries,
            &self.drawn.grooms,
        );
        self.stats = RenderStats {
            hair: self.hair.stats(),
            cloth: self.cloth_stats(),
            terrain_nodes,
            terrain_shadow_nodes,
            foliage_candidates: foliage_frame.candidates,
            foliage_instances: foliage_frame.drawn,
            foliage_shadow_instances: foliage_frame.shadow_instances,
            visible: forward.len() as u32,
            culled,
            skinned_draws,
            skinned_culled,
            skinning_dispatches: skinning_counts.dispatches,
            skinned_instances: skinning_counts.instances,
            morph_records: skinning_counts.morph_records,
            posed_bytes: skinning_counts.posed_bytes,
            gpu_driven: self.meshlet_frame.instances > 0,
            mesh_shader_draws: self.meshlet_frame.instances > 0
                && self.meshlet_frame.path == crate::meshlets::MeshletPath::MeshShader,
            meshlets: self.meshlet_frame.meshlets,
            // The GPU counted what it kept; what it dropped is the rest. Both come from a
            // frame or two ago, so the subtraction is clamped rather than trusted.
            meshlets_culled: meshlet_counts.map_or(0, |counts| {
                self.meshlet_frame.meshlets.saturating_sub(counts.visible)
            }),
            meshlets_occluded: meshlet_counts.map_or(0, |counts| counts.occluded),
            vg_pages_resident: self
                .virtual_geometry
                .as_ref()
                .map_or(0, VirtualGeometryRenderer::resident),
            vg_pages_requested: self
                .virtual_geometry
                .as_ref()
                .map_or(0, VirtualGeometryRenderer::requested),
            vg_page_budget: self
                .virtual_geometry
                .as_ref()
                .map_or(0, VirtualGeometryRenderer::budget),
            vg_instances: self.virtual_frame.instances,
            vg_clusters: virtual_counts.drawn,
            vg_clusters_coarse: virtual_counts.wanted,
            vg_clusters_hardware: virtual_counts.hardware,
            vg_clusters_software: virtual_counts.software,
            vg_raster_mesh: virtual_raster_path != crate::RasterPath::Vertex,
            vg_raster_amplified: virtual_raster_path == crate::RasterPath::MeshAmplified,
            vg_shadow_clusters: virtual_counts.shadow,
            forward_draws: forward_batches.len() as u32,
            // Decided with the depth target, below.
            depth_reused: false,
            shadow_casters: shadow_casters.iter().map(|c| c.len() as u32).sum(),
            shadow_draws: shadow_batches.iter().map(|b| b.len() as u32).sum(),
            shadow_cascades: cascades.len() as u32,
            local_shadows: shadowed.len() as u32,
            indirect,
            local_lights: local_lights.len() as u32,
            particles: content
                .particles
                .iter()
                .map(|e| e.particles.len() as u32)
                .sum(),
            gpu_particles: self.particle_compute.is_some(),
            debug_lines: 0,
            // Filled in below, once the ray scene has been laid out for the frame.
            ray_instances: 0,
            blas_builds: 0,
            ray_skinned: 0,
            ray_terrain_tiles: 0,
            mega_geometry: Default::default(),
            opacity_micromaps: Default::default(),
        };
        let (sprite_vertices, sprite_batches) = crate::overlay::build_sprites(&mut content.sprites);
        // Precipitation, before the particles: on the Downlevel tier its drops go down the
        // tier's own particle path and have to be there when the instances are built.
        self.precipitation.poll_occlusion(&self.device);
        self.precipitation.prepare(
            &self.device,
            &self.queue,
            camera.position,
            view_proj,
            (self.width, self.height),
            pre_pass.then(|| self.screen_space.depth_view()),
        );
        // Full tier: a compute pass places, sizes and fades the particles; Downlevel builds the
        // instances on the CPU.
        let simulate_particles = self.particle_compute.is_some();
        let particle_batches = if simulate_particles {
            let upload = crate::overlay::build_particle_states(&content.particles, camera.position);
            self.overlay
                .upload(&self.device, &self.queue, &sprite_vertices, &[]);
            self.overlay
                .reserve_particles(&self.device, upload.states.len().max(1));
            let generation = self.overlay.particle_generation;
            self.particle_compute
                .as_mut()
                .expect("checked above")
                .prepare(
                    &self.device,
                    &self.queue,
                    &self.overlay.particle_buffer,
                    generation,
                    &upload.states,
                    &upload.params,
                    &upload.curves,
                );
            upload.batches
        } else {
            let (mut instances, mut batches) =
                crate::overlay::build_particles(&content.particles, camera.position);
            // The Downlevel tier's precipitation: soft dots down the same path, in one batch
            // of their own after every emitter's, so they blend over the scene last.
            let drops = self.precipitation.cpu_drops();
            if !drops.is_empty() {
                let first = instances.len() as u32;
                instances.extend_from_slice(drops);
                batches.push(crate::overlay::ParticleBatch {
                    texture: OverlayTexture::SoftDot,
                    additive: false,
                    lit: false,
                    instances: first..instances.len() as u32,
                });
            }
            self.overlay
                .upload(&self.device, &self.queue, &sprite_vertices, &instances);
            batches
        };
        let mut overlay_groups: std::collections::HashMap<OverlayTexture, wgpu::BindGroup> =
            std::collections::HashMap::new();
        for texture in sprite_batches
            .iter()
            .map(|b| b.texture)
            .chain(particle_batches.iter().map(|b| b.texture))
        {
            overlay_groups.entry(texture).or_insert_with(|| {
                crate::ui::bind_texture(
                    &self.device,
                    &self.overlay.texture_layout,
                    self.overlay_texture_view(texture),
                    &self.overlay.sampler,
                )
            });
        }

        // An upscaler's frame: its inputs' textures at this frame's sizes, the post-processing
        // pointed at what it writes, and whether its history is still worth anything. Without
        // one the textures go and the post-processing reads the scene target, as it always did.
        let upscale_frame = match upscaling {
            true => {
                let mut frame = self.prepare_upscale(
                    camera,
                    clip_jitter.unwrap_or(Vec2::ZERO),
                    jitter_phases,
                    !ray_reconstruction,
                );
                // Ray Reconstruction and Super Resolution keep histories of their own, and the
                // one that did not draw the last frame has none of it.
                frame.reset |= ray_reconstruction != self.ray_reconstructed;
                self.upscaler_resets += u64::from(frame.reset);
                Some(frame)
            }
            false => {
                self.upscale.release_targets();
                self.post.set_upscaled(&self.device, None);
                self.upscale_key = None;
                None
            }
        };
        // A generating frame's numbers: the upscaler's sizes and jitter, the camera without the
        // jitter, and whether the generator starts over (see `frame_generation.rs`).
        let generation_frame = generating.then(|| {
            let numbers = crate::frame_generation::FrameNumbers {
                render_size: [self.width, self.height],
                // Clip space is two across the frame, so a pixel is two over the size.
                jitter: clip_jitter.map_or([0.0; 2], |jitter| {
                    [
                        jitter.x * self.width as f32 * 0.5,
                        jitter.y * self.height as f32 * 0.5,
                    ]
                }),
                near: camera.near,
                far: camera.far,
                vertical_fov: 2.0 * (1.0 / camera.projection.y_axis.y).atan(),
                delta_seconds: self.frame_real_delta,
                world_to_view: camera.projection.inverse() * view_proj,
                view_to_clip: camera.projection,
                cut: self.screen_space.history.view_proj.is_none()
                    || upscale_frame.is_some_and(|frame| frame.reset),
                continuing: generation_continues,
            };
            let transfer =
                crate::frame_generation::transfer_function(self.color_format, self.post.brightness);
            self.frame_generation.prepare(
                numbers,
                [self.output_width, self.output_height],
                transfer,
                generation_targets_made,
            )
        });
        // FSR 1 in place of the composite's stretch, where an upscaling mode is drawn without a
        // temporal upscaler and below the output's size. Nowhere else: every other mode's frame
        // is composited exactly as it always was.
        let spatial = self.spatial_upscaling()
            && (self.width, self.height) != (self.output_width, self.output_height);
        self.post.set_spatial(
            &self.device,
            spatial.then_some([self.output_width, self.output_height]),
        );
        // The sky's motion and the debug views reproject by the camera alone: last frame's
        // unjittered view-projection times the inverse of this frame's, as TAA does.
        if upscaling || upscale_debug.is_some() {
            let previous = self.screen_space.history.view_proj.unwrap_or(view_proj);
            self.upscale.prepare(
                &self.queue,
                previous * view_proj.inverse(),
                upscale_debug.unwrap_or(crate::upscaling::UpscaleDebug::MotionVectors),
            );
        }
        let surface_view = surface_texture
            .as_ref()
            .map(|t| t.texture().create_view(&Default::default()));
        // A generating frame draws the HUD-less frame into a texture of its own: the window's
        // texture takes the generated frame, and the real one is put together when presented.
        let generation_targets = self
            .frame_generation
            .targets()
            .filter(|_| generation_frame.is_some());
        let color_view = match (&self.target, &surface_view, generation_targets) {
            (_, _, Some(targets)) => targets.hudless_view(),
            (Target::Offscreen { view, .. }, _, None) => view,
            (Target::Surface { .. } | Target::Recording { .. }, Some(view), None) => view,
            (Target::Surface { .. } | Target::Recording { .. }, None, None) => {
                unreachable!("presented frames are acquired above")
            }
        };

        let ui_images = std::mem::take(&mut content.ui_images);
        let ui_fonts = std::mem::take(&mut content.ui_fonts);
        // The terrain's ground goes into the clipmap from its height samples, not from the
        // draw list: it has no vertex buffer for the voxelizer to read.
        let voxel_tiles: Vec<(usize, Vec<crate::voxel::TileSlot>)> = match voxelize {
            true => content
                .terrains
                .iter()
                .enumerate()
                .filter_map(|(index, &(_, handle))| {
                    Some((index, self.drawn.terrains.get(handle)?.tile_slots()))
                })
                .collect(),
            false => Vec::new(),
        };
        let voxel_grounds: Vec<VoxelGround<'_>> = voxel_tiles
            .iter()
            .filter_map(|(index, tiles)| {
                let (origin, handle) = content.terrains[*index];
                let terrain = self.drawn.terrains.get(handle)?;
                let layout = terrain.desc().layout();
                let [min_x, min_z] = layout.tile_min(0, 0);
                Some(VoxelGround {
                    bind_group: &terrain.bind_group,
                    origin: ackee_core::math::Vec2::new(origin.x + min_x, origin.z + min_z),
                    tile_size: layout.tile_size(),
                    heights: (origin.y, origin.y + layout.height_scale),
                    tiles,
                })
            })
            .collect();
        // The probes' uniform is written whether or not they trace, since the shading reads
        // the flag in it: a frame that stops tracing stops reading them too.
        if let Some(probes) = self.probes.as_mut() {
            probes.prepare(&self.queue, camera_position, trace_probes);
        }
        if let Some(reflection_probes) = self.reflection_probes.as_mut().filter(|_| voxelize) {
            // A ray may travel as far as the coarsest cascade reaches.
            let reach = self
                .voxels
                .as_ref()
                .map_or(64.0, |clipmap| clipmap.settings().extent_of(2) * 0.5);
            reflection_probes.prepare(
                &self.queue,
                &content.reflection_probes,
                camera_position,
                reach,
            );
        }
        if let Some(clipmap) = self.voxels.as_mut().filter(|_| voxelize) {
            clipmap.prepare(
                &self.device,
                &self.queue,
                VoxelView {
                    camera: camera_position,
                    inverse_view_proj: view_proj.inverse(),
                    sun: light_transform.forward(),
                },
                &voxel_objects,
                &voxel_grounds,
                (
                    crate::frame_meshes::Meshes::new(&self.drawn.meshes, &self.cloth_meshes),
                    self.geometry.as_ref(),
                ),
            );
        }
        // Foliage: the trees of every layer that casts shadows, as ordinary instances of their
        // coarsest level of detail. They stand still in the ray scene the way they do in the
        // clipmap — the wind is a vertex-shader effect and the arena holds the mesh as it was
        // uploaded — so a reflected tree does not sway.
        if ray_traced {
            for handle in &content.foliage {
                let Some(foliage) = self.drawn.foliage_sets.get(*handle) else {
                    continue;
                };
                for (mesh, material, model) in foliage.ray_instances(camera.position, ray_distance)
                {
                    let desc = self
                        .drawn
                        .materials
                        .get(material)
                        .map_or(MaterialDesc::default(), |m| *m.desc());
                    ray_instances.push(RayInstance {
                        mesh,
                        material,
                        model,
                        previous_model: model,
                        masked: desc.template == MaterialTemplate::Masked,
                        double_sided: desc.double_sided,
                    });
                }
            }
        }
        // The ground a ray can meet: the tiles resident within the ray distance, each with the
        // version its heights were last written at, so an edited tile is rebuilt and a still
        // one is left alone.
        let mut ray_terrain: Vec<crate::ray_scene::RayTerrainTile> = Vec::new();
        if ray_traced {
            for &(origin, handle) in &content.terrains {
                let Some(terrain) = self.drawn.terrains.get(handle) else {
                    continue;
                };
                let layout = terrain.desc().layout();
                let size = layout.tile_size();
                // A tile is a square of `size`, so its centre within the ray distance plus its
                // half-diagonal is near enough for a ray to reach some corner of it.
                let reach = ray_distance + size * std::f32::consts::SQRT_2 * 0.5;
                for ((x, z), slot) in terrain.tile_slots() {
                    let [min_x, min_z] = layout.tile_min(x, z);
                    let corner = Vec3::new(origin.x + min_x, origin.y, origin.z + min_z);
                    let centre = corner + Vec3::new(size * 0.5, 0.0, size * 0.5);
                    let flat = Vec3::new(
                        centre.x - camera.position.x,
                        0.0,
                        centre.z - camera.position.z,
                    );
                    if flat.length() > reach {
                        continue;
                    }
                    ray_terrain.push(crate::ray_scene::RayTerrainTile {
                        key: (handle.to_bits(), x, z),
                        bind_group: terrain.bind_group.clone(),
                        origin: corner,
                        cell: layout.cell_size(),
                        slot,
                        version: terrain.tile_version(x, z),
                    });
                }
            }
        }
        // The ray scene: the material table where it has moved, a structure per mesh, per posed
        // character and per tile, and this frame's TLAS instances. Only in a frame that traces.
        let cluster_address = self
            .cluster_rays
            .as_ref()
            .filter(|_| cluster_frame)
            .map(|rays| move |blas: &wgpu::Blas| rays.blas_address(blas));
        let ray_build = match (
            self.ray_scene.as_mut().filter(|_| ray_traced),
            self.geometry.as_mut(),
        ) {
            (Some(scene), Some(arena)) => {
                let build = scene.prepare(
                    &self.device,
                    &self.queue,
                    arena,
                    &crate::ray_scene::RayFrame {
                        meshes: &self.drawn.meshes,
                        materials: &self.drawn.materials,
                        textures: &self.drawn.textures,
                        table_stale: self.material_table_dirty,
                        instances: &ray_instances,
                        skinned: &ray_skinned,
                        terrain: &ray_terrain,
                        camera: camera.position,
                        frame: self.frame_number,
                        clusters: &ray_clusters,
                        micromaps: self.opacity_micromaps_on,
                        raw_address: cluster_address
                            .as_ref()
                            .map(|address| address as &dyn Fn(&wgpu::Blas) -> u64),
                    },
                );
                self.material_table_dirty = false;
                Some(build)
            }
            _ => None,
        };
        // RTX Mega Geometry builds the TLAS: its instances, and the upload of everything its
        // encoder reads.
        if cluster_frame
            && ray_build.is_some()
            && let (Some(rays), Some(scene)) = (self.cluster_rays.as_mut(), self.ray_scene.as_mut())
        {
            let (instances, structures) = scene.take_raw_instances();
            rays.prepare_tlas(
                &self.device,
                &self.queue,
                scene.tlas(),
                &instances,
                structures,
            );
        }
        self.stats.mega_geometry = self
            .cluster_rays
            .as_ref()
            .map_or_else(Default::default, crate::mega_geometry::ClusterRays::stats);
        self.stats.opacity_micromaps = match (ray_build, self.ray_scene.as_ref()) {
            (Some(_), Some(scene)) => scene.micromap_stats(),
            _ => Default::default(),
        };
        // A bindless array that grew is a new scene layout, and the pipelines that trace were
        // built against the old one: they follow it before anything below binds it.
        if ray_build.is_some_and(|build| build.layout_changed) {
            Self::rebuild_ray_scene_pipelines(
                &self.device,
                RayScenePipelines {
                    caps: &self.caps,
                    shader_sources: &self.shader_sources,
                    cache: self.pipeline_cache.as_ref().map(|file| &file.cache),
                    frame_layout: self.frame_layout_full.as_ref(),
                    scene: self.ray_scene.as_ref(),
                    reflections: self.ray_reflections.as_mut(),
                    probes: self.probes.as_mut(),
                },
            );
        }
        self.frame_number = self.frame_number.wrapping_add(1);
        self.stats.ray_instances = ray_build.map_or(0, |build| build.instances);
        self.stats.blas_builds = ray_build.map_or(0, |build| build.blas_builds);
        self.stats.ray_skinned = ray_build.map_or(0, |build| build.skinned);
        self.stats.ray_terrain_tiles = ray_build.map_or(0, |build| build.terrain_tiles);
        // The texture views the bindless array binds, and this frame's trace parameters.
        let ray_textures: Vec<&wgpu::TextureView> = match self.ray_scene.as_ref() {
            Some(scene) if ray_traced => scene.materials().texture_views(
                &self.drawn.textures,
                &self
                    .drawn
                    .textures
                    .get(self.white_texture)
                    .expect("uploaded first")
                    .view,
            ),
            _ => Vec::new(),
        };
        if let Some(traced) = self.ray_reflections.as_mut().filter(|_| traced_reflections) {
            let settings = reflections.expect("tracing implies reflections");
            traced.prepare(
                &self.queue,
                crate::ray_reflections::ReflectionFrame {
                    view_proj,
                    distance: settings.distance,
                    max_roughness: settings.cut(true),
                },
            );
            if let Some(guides) = self
                .ray_reconstruction_guides
                .as_ref()
                .filter(|_| ray_reconstruction)
            {
                guides.prepare(
                    &self.queue,
                    crate::ray_reconstruction::GuideFrame {
                        view_proj,
                        camera_position: camera.position,
                        ray_distance: settings.distance,
                    },
                );
            }
        }
        // Ray Reconstruction's camera: world to view, and the projection without the jitter.
        let ray_reconstruction_matrices =
            ray_reconstruction.then(|| ackee_upscale::dlss::RayReconstructionMatrices {
                world_to_view: (camera.projection.inverse() * view_proj).to_cols_array(),
                view_to_clip: camera.projection.to_cols_array(),
            });
        // The UI is laid out in, and drawn at, the output's size.
        let size = (self.output_width, self.output_height);
        let native_scale = size == (self.width, self.height);
        // The fog's beams stop where the scene does, which they read from the depth target
        // itself (`fs_beams` in `fog.wgsl`). Drawn in the frame and in the fog's own debug view,
        // which is the air's light and nothing else; every other view is something else.
        let fog_beams_drawn = fog_on
            && self.caps.tier == Tier::Full
            && !fog_beams.is_empty()
            && matches!(self.debug_view, DebugView::None | DebugView::Fog);
        let depth_desc = TextureDesc {
            label: "ackee depth",
            width: self.width,
            height: self.height,
            format: DEPTH_FORMAT,
            usage: match fog_beams_drawn {
                true => {
                    wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING
                }
                false => wgpu::TextureUsages::RENDER_ATTACHMENT,
            },
        };
        drop(cpu_scope);
        // What goes to the GPU ahead of the graph: dynamic resolution's first timestamp and the
        // cluster traversal. The graph's groups record into encoders of their own, and what
        // follows it -- the readbacks, the timer's resolve -- into one more (Phase 23).
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("ackee frame"),
            });
        // Dynamic resolution's clock starts with the frame's first command.
        let frame_timed = self.dynamic.controller.is_some() && self.dynamic.source.is_none();
        if frame_timed && let Some(timer) = self.dynamic.timer.as_mut() {
            timer.begin(&mut encoder);
        }
        self.stats.debug_lines = self.debug_lines.prepare(
            &self.device,
            &self.queue,
            view_proj,
            &self.queued_debug_lines,
        ) as u32;
        self.queued_debug_lines.clear();
        // The camera's photographic settings and the frame's step: the exposure the composite
        // applies follows both, and neither is known when the settings were last written.
        self.post
            .write_frame_params(&self.queue, self.frame_camera_physical.as_ref());
        // Real time: exposure adapts by it, so a paused frame does not darken, and the upscalers
        // are told how long the frame really was.
        let delta = self.frame_real_delta;
        // Whether the forward pass tests against the pre-pass's depth rather than drawing its
        // own (`Renderer::set_depth_reuse`): where the pre-pass drew everything opaque the
        // forward pass draws, with the same levels of detail, dither and cut-outs. Not where
        // hair or virtual geometry write into either depth first, where Ray Reconstruction's
        // guides split the pre-pass, or where a morphing draw on the vertex path has no pipeline
        // that reuses it. The pre-pass's depth is then the frame's.
        let depth_reuse = self.depth_reuse_on
            && pre_pass
            && self.caps.tier == Tier::Full
            && self.debug_view == DebugView::None
            && self.screen_space.target_size() == Some((self.width, self.height))
            && self.hair.is_empty()
            && !ray_reconstruction
            && self
                .virtual_rasterer
                .as_ref()
                .is_none_or(|_| self.virtual_raster_frame.is_empty())
            && forward_batches
                .iter()
                .all(|b| b.key.0.template == MaterialTemplate::Transparent || !b.key.0.morphing);
        self.stats.depth_reused = depth_reuse;
        let Self {
            ref device,
            ref queue,
            ref mut graph_pool,
            ref mut ui,
            ref post,
            ref upscale,
            ref upscaler,
            ray_reconstruction: ref ray_reconstruction_upscaler,
            ref ray_reconstruction_failed,
            ref ray_reconstruction_guides,
            ref camera_effects,
            subsurface: ref mut subsurface_gpu,
            ref drawn,
            ref cloth_meshes,
            ref shadow_maps,
            ref shadow_bind_group,
            shadow_view_stride,
            ref scene,
            ref frame_bind_group,
            ref clusters,
            ref objects,
            ref virtual_culler,
            ref virtual_rasterer,
            ref virtual_software,
            virtual_raster_frame,
            virtual_software_frame,
            ref virtual_buckets,
            ref indirect_buffer,
            ref skin_bind_group,
            ref morph_groups,
            ref overlay,
            ref particle_compute,
            ref precipitation,
            ref clouds,
            ref mut gpu_timer,
            ref environment,
            ref fog,
            atmosphere: ref atmosphere_gpu,
            ref screen_space,
            ref debug_lines,
            ref terrain,
            ref foliage,
            ref foliage_layers,
            ref voxels,
            ref probes,
            ref reflection_probes,
            ref geometry,
            ref skinning,
            ref meshlets,
            ref meshlet_frame,
            ref meshlet_buckets,
            ref meshlet_views,
            ref ray_scene,
            ref ray_reflections,
            ref cluster_rays,
            ref hair,
            ref cloth,
            ref frame_generation,
            ref dynamic,
            ref outline_gpu,
            ..
        } = *self;
        // Every pass below that reaches into the arena also needs the ray scene, which only
        // exists on a device that has one.
        let arena = geometry.as_ref();
        // The pools as the packet has them.
        let FramePools {
            meshes: ref asset_meshes,
            ref materials,
            ref terrains,
            ref foliage_sets,
            grooms: ref hair_grooms,
            ..
        } = *drawn;
        // What a draw names: an asset, or a copy the frame made (a garment's).
        let meshes = crate::frame_meshes::Meshes::new(asset_meshes, cloth_meshes);
        // RTX Mega Geometry's page buffer and cluster table, for the scene groups below, and
        // where the frame's recording is cut in two around its raw encoder.
        let ray_cluster_buffers = cluster_rays
            .as_ref()
            .zip(self.virtual_geometry.as_ref())
            .map(|(rays, virtual_geometry)| (virtual_geometry.buffers().pages, rays.entries()));
        let cluster_recording = cluster_rays.as_ref().filter(|_| cluster_frame);
        // Whether the upscaler and the frame generator submit the encoder they are handed:
        // DLSS's did until 28e and still do with an older shim on D3D12 or with
        // `ACKEE_DLSS_SPLICE=off`, and the graph then submits everything before them first.
        // Otherwise they splice their work into the frame and nothing is submitted early.
        let upscaler_submits = upscale_frame.is_some()
            && ((ray_reconstruction
                && ray_reconstruction_upscaler
                    .lock()
                    .expect("not poisoned")
                    .as_ref()
                    .is_some_and(|rr| rr.submits()))
                || upscaler
                    .lock()
                    .expect("not poisoned")
                    .as_ref()
                    .is_some_and(|(_, active)| active.submits()));
        let generator_submits = generation_frame.is_some() && frame_generation.submits();

        // The frame's recording groups (Phase 23): each records into an encoder of its own, the
        // pool's at once on the worker pool, and the GPU is handed them in this order.
        let mut graph = RenderGraph::new();
        graph.begin_group(RecordingGroup::pool("record setup"));
        // The frame's one skinning pass, before anything that draws or traces: every pass
        // below reads the copies it writes.
        let posed_geometry = skinning
            .as_ref()
            .filter(|pass| !pass.is_empty())
            .map(|pass| {
                let posed = graph.declare("posed geometry");
                graph.add_pass("skinning", &[], &[posed], move |ctx| {
                    pass.record(ctx.encoder)
                });
                posed
            });
        // Cloth, immediately after: it reads the skinned pose out of the copies the pass wrote
        // and writes the simulated one back into them, so everything below reads the copies as
        // it always did and none of it has to know that a cape moved further than a skin.
        let posed_geometry = match posed_geometry.filter(|_| !cloth.is_empty()) {
            Some(posed) => {
                let simulated = graph.declare("cloth");
                graph.add_pass("cloth", &[posed], &[simulated], move |ctx| {
                    cloth.record(ctx.encoder);
                });
                Some(simulated)
            }
            None => posed_geometry,
        };
        // The GPU-driven cull, before anything that draws: it writes the arguments the forward
        // pass's meshlet draws are issued with.
        let meshlets = meshlets.as_ref().filter(|_| !meshlet_frame.is_empty());
        let mut recovered_meshlets = None;
        let visible_meshlets = meshlets.map(|meshlets| {
            let visible = graph.declare("visible meshlets");
            graph.add_pass("meshlet cull", &[], &[visible], move |ctx| {
                meshlets.record_cull(ctx.encoder, meshlet_frame);
            });
            visible
        });
        // Hair, before anything that reads it: the guides are stepped, the strands are grown
        // into the points every later pass draws ribbons over, and the main light's deep
        // opacity maps are built from the guides alone.
        let hair_drawn = !hair.is_empty();
        let hair_points = graph.declare("hair points");
        let mut hair_reads: Vec<crate::graph::TextureId> = Vec::new();
        if hair_drawn && hair.has_strands() {
            if hair.has_live() {
                let guides = graph.declare("hair guides");
                graph.add_pass("hair simulation", &[], &[guides], move |ctx| {
                    hair.record_simulate(ctx.encoder);
                });
                graph.add_pass("hair expansion", &[guides], &[hair_points], move |ctx| {
                    hair.record_expand(ctx.encoder);
                });
            } else {
                graph.add_pass("hair expansion", &[], &[hair_points], move |ctx| {
                    hair.record_expand(ctx.encoder);
                });
            }
            hair_reads.push(hair_points);
            if let (true, Some(front), Some(layers)) = (
                hair.deep_opacity(),
                hair.opacity_front_view(),
                hair.opacity_layers_view(),
            ) {
                let front = graph.import("hair opacity depth", front);
                let layers = graph.import("hair opacity layers", layers);
                graph.add_pass(
                    "hair opacity",
                    &[hair_points],
                    &[front, layers],
                    move |ctx| {
                        hair.record_opacity(ctx.encoder);
                    },
                );
                hair_reads.push(front);
                hair_reads.push(layers);
            }
        }
        let shadow_map = graph.import("cascade shadow maps", &shadow_maps.cascade_array);
        let local_shadow_maps =
            graph.import("spot and point shadow maps", &shadow_maps.local_array);
        let hdr = graph.import("hdr scene", &post.hdr_view);
        let output = graph.import("output", color_view);
        let depth = match depth_reuse {
            true => graph.import("pre-pass depth", screen_space.depth_buffer_view()),
            false => graph.create(depth_desc),
        };
        // An upscaler's textures: the opaque scene the forward pass keeps, the two masks made
        // from it, and the output the upscaler writes.
        let upscale_targets = upscale_frame.and_then(|_| upscale.targets());
        let upscale_ids = upscale_targets.map(|targets| {
            (
                graph.import("opaque colour", &targets.opaque_view),
                graph.import("reactive mask", &targets.reactive_view),
                graph.import("transparency mask", &targets.transparency_view),
                graph.import("upscaled", &targets.output_view),
            )
        });
        // The scene target, and where the forward pass keeps the opaque scene before it draws
        // anything over it.
        let opaque_copy = upscale_targets.zip(post.hdr_texture.as_ref());
        // Virtual geometry, before the forward pass: the raster clears the depth buffer and
        // writes ids, the resolve clears the colour target and shades them, and the forward
        // pass then loads both. Everything on the vertex path draws over the top with its
        // ordinary depth test, so a wall in front of a statue covers it and one behind it does
        // not — no comparison between the two paths, just the one depth buffer they share.
        let virtual_rasterer = virtual_rasterer
            .as_ref()
            .filter(|_| !virtual_raster_frame.is_empty());
        let virtual_drew = virtual_rasterer.is_some();
        if let Some((rasterer, visibility)) =
            virtual_rasterer.zip(virtual_rasterer.and_then(VirtualRasterer::visibility))
        {
            let seen = graph.import("visibility", visibility);
            // The compute rasterizer takes the small bin when it is on, and the hardware
            // pipeline draws one bin instead of two.
            // A frame that dithers a virtual model leaves it to the hardware raster, whose
            // fragment stage is where the dither is.
            let software = virtual_software
                .as_ref()
                .filter(|_| !virtual_software_frame.is_empty())
                .filter(|_| !rasterer.dithered())
                .zip(virtual_culler.as_ref());
            let bins = if software.is_some() { 1 } else { 2 };
            graph.add_pass("virtual raster", &[], &[seen, depth], move |ctx| {
                rasterer.record_raster(ctx.encoder, ctx.view(depth), frame_bind_group, bins);
            });
            if let Some((software, culler)) = software {
                // Declared rather than a texture: the pixels live in a storage buffer. It is
                // here so the graph keeps the compute passes — a pass whose results nothing
                // reads is culled, and what reads these is the merge.
                let pixels = graph.declare("software pixels");
                graph.add_pass("virtual software", &[], &[pixels], move |ctx| {
                    software.record_raster(
                        ctx.encoder,
                        &virtual_software_frame,
                        culler.control(),
                        culler.bin_counters(0).1,
                    );
                });
                graph.add_pass("virtual merge", &[pixels], &[seen, depth], move |ctx| {
                    software.record_merge(
                        ctx.encoder,
                        ctx.view(seen),
                        ctx.view(depth),
                        &virtual_software_frame,
                    );
                });
            }
            graph.add_pass("virtual resolve", &[seen], &[hdr], move |ctx| {
                let mut pass = ctx.encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("ackee virtual resolve"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: ctx.view(hdr),
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color {
                                r: clear_color[0],
                                g: clear_color[1],
                                b: clear_color[2],
                                a: clear_color[3],
                            }),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                rasterer.record_resolve(
                    &mut pass,
                    &virtual_raster_frame,
                    frame_bind_group,
                    virtual_buckets,
                    materials,
                );
            });
        }
        // The cluster lists compute passes fill (Full tier).
        let light_clusters = graph.declare("light clusters");
        if compute_work.cull {
            graph.add_pass("light cull", &[], &[light_clusters], |ctx| {
                clusters.run_compute(ctx.encoder, compute_work);
            });
        }
        // Views the terrain and the foliage picked nodes for: the cascades, and the rain
        // occlusion map after them.
        let occlusion_views = usize::from(occlusion_index.is_some());
        let ground_views = cascades.len() + occlusion_views;
        // One depth pass per shadow view: the cascades into their array, the rain occlusion
        // map into its own, then spot and point layers into theirs.
        let record_shadow_view = |encoder: &mut wgpu::CommandEncoder,
                                  index: usize,
                                  target: &wgpu::TextureView| {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("ackee shadow view"),
                color_attachments: &[],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: target,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            let view_offset = (index as u64 * shadow_view_stride) as u32;
            let mut current = None;
            for b in &shadow_batches[index] {
                let (masked, skinned, morphing, material, handle, skin, posed, morph) = b.key;
                if current != Some((masked, skinned, morphing)) {
                    pass.set_pipeline(scene.shadow(masked, skinned, morphing));
                    pass.set_bind_group(0, shadow_bind_group, &[view_offset]);
                    current = Some((masked, skinned, morphing));
                }
                let mesh = meshes.get(handle).expect("filtered above");
                if let Some(material) = material {
                    let material = materials.get(material).expect("filtered above");
                    pass.set_bind_group(1, &material.bind_group, &[]);
                }
                let (offset, instance) = objects.locate(b.first);
                pass.set_bind_group(2, &objects.bind_group, offset.as_slice());
                if !bind_draw_geometry(&mut pass, handle, mesh, posed, arena) {
                    continue;
                }
                if let Some(skin) = skin.filter(|_| !morphing) {
                    pass.set_bind_group(3, skin_bind_group, &[skin]);
                    let skin_buffer = mesh.skin_buffer.as_ref().expect("filtered above");
                    pass.set_vertex_buffer(1, skin_buffer.slice(..));
                }
                if morphing {
                    bind_morphing_draw(&mut pass, morph_groups, mesh, handle, skinned, skin, morph);
                }
                pass.draw_indexed(0..mesh.index_count, 0, instance..instance + b.count);
            }
            // The cascade's own meshlets, which the GPU culled for this very view. The
            // casters above are what is left on the vertex path: skinned meshes, and
            // anything whose mesh has no meshlets.
            if let (Some(meshlets), Some(pipelines), true) = (
                meshlets.as_ref().filter(|_| !meshlet_frame.is_empty()),
                meshlet_views.as_ref(),
                index < cascades.len(),
            ) {
                let tasks = meshlet_frame.path == crate::meshlets::MeshletPath::MeshShader;
                let mut current = None;
                for (bucket, &(key, material)) in meshlet_buckets.iter().enumerate() {
                    let masked = key.template == MaterialTemplate::Masked;
                    if current != Some(masked) {
                        pass.set_pipeline(pipelines.shadow(masked, tasks));
                        pass.set_bind_group(0, shadow_bind_group, &[view_offset]);
                        current = Some(masked);
                    }
                    let material = materials.get(material).expect("filtered above");
                    pass.set_bind_group(1, &material.bind_group, &[]);
                    let (offset, _) = objects.locate(0);
                    pass.set_bind_group(2, &objects.bind_group, offset.as_slice());
                    // Cascade `index` is view `index + 1`: the camera is the first.
                    let entry = crate::meshlets::MeshletRenderer::entry(
                        meshlet_frame,
                        index as u32 + 1,
                        0,
                        bucket as u32,
                    );
                    meshlets.draw_bucket(&mut pass, entry, tasks);
                }
            }
            // The cascade's own clusters, which the traversal selected for this very
            // view at its own coarser error.
            if let (Some(rasterer), true) = (
                virtual_rasterer.filter(|_| !virtual_raster_frame.is_empty()),
                index < cascades.len(),
            ) {
                rasterer.record_shadow(&mut pass, index as u32 + 1);
            }
            // The cascades and, after them, the rain occlusion map: every orthographic view
            // the terrain and the foliage picked nodes for. A spot or point layer did not ask
            // for any, and indexes past the end of the lists.
            if index < ground_views {
                terrain.draw_shadow(
                    &mut pass,
                    (shadow_bind_group, view_offset),
                    terrains,
                    &terrain_draws,
                    index,
                );
                foliage.draw_shadow(
                    &mut pass,
                    (shadow_bind_group, view_offset),
                    (foliage_sets, foliage_layers),
                    &foliage_frame,
                    index,
                    (asset_meshes, arena),
                    materials,
                );
            }
        };
        let cascade_passes = cascades.len();
        graph.begin_group(RecordingGroup::pool("record shadows"));
        if cascade_passes > 0 {
            // The cull wrote the arguments each cascade's meshlet draws are issued with.
            let reads: Vec<_> = visible_meshlets.into_iter().chain(posed_geometry).collect();
            graph.add_pass("shadow cascades", &reads, &[shadow_map], |ctx| {
                for cascade in 0..cascade_passes {
                    record_shadow_view(ctx.encoder, cascade, &shadow_maps.cascade_layers[cascade]);
                }
            });
        }
        // The rain occlusion map: the static world from straight above, drawn by the shadow
        // pipelines into a depth map of its own, every few frames rather than every frame
        // (`precipitation.rs`). The compute pass below reads it, and so does the Downlevel
        // tier's readback.
        let rain_occlusion = occlusion_index.map(|_| {
            let target = graph.import("rain occlusion", precipitation.occlusion_view());
            if precipitation.refreshes() {
                let reads: Vec<_> = posed_geometry.into_iter().collect();
                graph.add_pass("rain occlusion", &reads, &[target], |ctx| {
                    let index = occlusion_index.expect("the pass is only added where there is one");
                    record_shadow_view(ctx.encoder, index, precipitation.occlusion_view());
                });
            }
            target
        });
        if !local_views.is_empty() {
            let reads: Vec<_> = posed_geometry.into_iter().collect();
            graph.add_pass(
                "spot and point shadows",
                &reads,
                &[local_shadow_maps],
                |ctx| {
                    for (i, &(layer, _, _)) in local_views.iter().enumerate() {
                        record_shadow_view(
                            ctx.encoder,
                            cascade_passes + occlusion_views + i,
                            &shadow_maps.local_layers[layer],
                        );
                    }
                },
            );
        }
        // The acceleration structures everything that traces reads. They outlive the frame (a
        // static mesh's is built once), so the resource is declared rather than a texture; the
        // pass is kept because the probes or the reflections read it.
        graph.begin_group(RecordingGroup::pool("record ray scene"));
        let ray_structures = ray_scene.as_ref().filter(|_| ray_traced).map(|scene| {
            let structures = graph.declare("ray scene");
            let reads: Vec<_> = posed_geometry.into_iter().collect();
            graph.add_pass(
                "build acceleration structures",
                &reads,
                &[structures],
                move |ctx| {
                    // Opacity micromaps and the masked BLAS over them, in an encoder of their own
                    // that goes to the GPU before the builds below (whose TLAS names them).
                    match scene.record_micromaps(device) {
                        Ok(Some(raw)) => ctx.splice(raw),
                        Ok(None) => {}
                        Err(error) => tracing::error!(
                            %error,
                            "the ray scene could not record its opacity micromap builds"
                        ),
                    }
                    scene.record(arena.expect("the ray scene has an arena"), ctx.encoder);
                    // RTX Mega Geometry: the CLAS, the cluster BLAS and the TLAS, in an encoder
                    // of their own (a wgpu 30 encoder is wgpu's or raw, never both) that goes to
                    // the GPU between what was recorded so far and the rest of the frame.
                    if let Some(rays) = cluster_recording {
                        match rays.record(device, scene.tlas()) {
                            Ok(raw) => ctx.splice(raw),
                            Err(error) => tracing::error!(
                                %error,
                                "RTX Mega Geometry could not record the ray scene's builds"
                            ),
                        }
                    }
                },
            );
            structures
        });
        // The clipmap outlives the frame: it is imported rather than declared, so that the
        // voxelize passes run even when nothing this frame reads it (the game may still ask
        // for a cascade, and the passes past this milestone will).
        graph.begin_group(RecordingGroup::pool("record gi and fog"));
        let voxel_clipmap = voxels.as_ref().filter(|_| voxelize).map(|clipmap| {
            let imported = graph.import("voxel clipmap", clipmap.view());
            // Lighting the voxels reads the shadow maps and the frame's cluster lists, so the
            // passes that fill those come first.
            let reads = [shadow_map, local_shadow_maps, light_clusters];
            graph.add_pass("voxelize", &reads, &[imported], |ctx| {
                clipmap.record(ctx.encoder, frame_bind_group);
            });
            imported
        });
        // The probes read the scene one of two ways: the acceleration structures where the GPU
        // has them, or the voxel clipmap. Their atlases outlive the frame (each update blends
        // into the last one), so they are imported like the clipmap.
        let probe_atlas = probes
            .as_ref()
            .filter(|_| trace_probes)
            .and_then(|volumes| {
                let ray_textures = &ray_textures;
                let parameters_buffer = self.parameters.buffer();
                // A frame that traces reads the structures; one that doesn't needs a clipmap,
                // and without either there is nothing for a probe to see.
                let source = match probes_trace_rays {
                    true => ray_structures?,
                    false => voxel_clipmap?,
                };
                let atlas = graph.import("probe irradiance", volumes.view());
                let reads = [source, light_clusters, shadow_map];
                graph.add_pass("probe update", &reads, &[atlas], move |ctx| {
                    // The scene group is made here for the same reason the reflections make
                    // theirs here: the TLAS it names was built into this encoder a moment ago.
                    let scene = ray_scene
                        .as_ref()
                        .filter(|_| probes_trace_rays)
                        .map(|scene| {
                            scene.bind_group(
                                device,
                                arena.expect("the ray scene has an arena"),
                                ray_textures,
                                parameters_buffer,
                                ray_cluster_buffers,
                            )
                        });
                    volumes.record(ctx.encoder, frame_bind_group, scene.as_ref());
                });
                Some(atlas)
            });
        // The reflection probes trace the same clipmap the dynamic probes do.
        if let (Some(cubes), Some(clipmap)) = (
            reflection_probes
                .as_ref()
                .filter(|_| voxelize && !content.reflection_probes.is_empty()),
            voxel_clipmap,
        ) {
            let cube = graph.import("reflection probes", cubes.view());
            graph.add_pass("reflection probes", &[clipmap], &[cube], |ctx| {
                cubes.record(ctx.encoder);
            });
        }
        // What the cloud deck leaves of the sun over the ground, before anything that reads
        // it: the fog's froxels and the forward pass both dim the sun by it through the frame
        // group, and the debug view draws it. It depends on nothing -- the weather map is a
        // function rather than a texture -- so it goes as early as the graph allows.
        let cloud_shadow = clouds.shadows().then(|| {
            let map = graph.import("cloud shadow", clouds.shadow_map());
            graph.add_pass("cloud shadow", &[], &[map], move |ctx| {
                clouds.record_shadow(ctx.encoder);
            });
            map
        });
        let overdraw = self.debug_view == DebugView::Overdraw;
        let mut forward_reads = vec![shadow_map, local_shadow_maps, light_clusters];
        forward_reads.extend(cloud_shadow);
        forward_reads.extend(posed_geometry);
        // The fog's froxels: what scatters in each one, then the march along the view. It
        // reads the shadow maps and the cluster lists through the frame group, which is why it
        // comes after them and before the forward pass.
        let mut fog_froxels = None;
        if let (Some(fog), true) = (fog.as_ref(), fog_on && self.caps.tier == Tier::Full) {
            let froxels = graph.declare("fog froxels");
            fog_froxels = Some(froxels);
            let mut reads = vec![shadow_map, local_shadow_maps, light_clusters];
            // The froxels dim the sun by the cloud shadow too (`shadow_factor` in
            // `common/lighting.wgsl` is what they call), so a beam under a cloud is a beam
            // under a cloud.
            reads.extend(cloud_shadow);
            graph.add_pass("volumetric fog", &reads, &[froxels], |ctx| {
                fog.record(ctx.encoder, frame_bind_group);
            });
            forward_reads.push(froxels);
        }
        // The sky's four tables, in the order each depends on the one before. They come before
        // the forward pass because the sky is not only the background: it is the ambient light,
        // the reflection in a wet road and the haze over a distant hill.
        let sky_tables = atmosphere_sky.then(|| {
            let sky_tables = graph.declare("sky tables");
            graph.add_pass("atmosphere", &[], &[sky_tables], |ctx| {
                atmosphere_gpu.record(ctx.encoder);
            });
            forward_reads.push(sky_tables);
            sky_tables
        });
        // The deck itself: after the sky, whose table the march reads for its ambient light,
        // and before the forward pass, which composites it behind the scene.
        let _cloud_deck = clouds.active().then(|| {
            let deck = graph.declare("cloud deck");
            let reads: Vec<_> = sky_tables.into_iter().collect();
            graph.add_pass("clouds", &reads, &[deck], move |ctx| {
                clouds.record_march(ctx.encoder, cloud_march);
            });
            forward_reads.push(deck);
            deck
        });
        // The coloured shadow layer, one pass per cascade: cleared to white, then every
        // transparent caster the cascade can see multiplying what it transmits into it. It
        // runs even with nothing to draw, because a layer left over from last frame would
        // tint this one; a clear of a quarter-size map is what being correct costs.
        if let (Some(tints), true) = (shadow_maps.tint_array.as_ref(), cascade_passes > 0) {
            let layer_count = cascade_passes.min(shadow_maps.tint_layers.len());
            let tint_target = graph.import("coloured shadows", tints);
            graph.add_pass("coloured shadows", &[], &[tint_target], move |ctx| {
                for (cascade, casters) in tint_casters.iter().enumerate().take(layer_count) {
                    let mut pass = ctx.encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("ackee coloured shadow view"),
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: &shadow_maps.tint_layers[cascade],
                            depth_slice: None,
                            resolve_target: None,
                            ops: wgpu::Operations {
                                load: wgpu::LoadOp::Clear(wgpu::Color::WHITE),
                                store: wgpu::StoreOp::Store,
                            },
                        })],
                        depth_stencil_attachment: None,
                        timestamp_writes: None,
                        occlusion_query_set: None,
                        multiview_mask: None,
                    });
                    let view_offset = (cascade as u64 * shadow_view_stride) as u32;
                    let mut current = None;
                    for &(object, draw) in casters {
                        let (Some(pipeline), Some(mesh), Some(material)) = (
                            scene.tint(draw.key.skinned),
                            meshes.get(draw.mesh),
                            materials.get(draw.material),
                        ) else {
                            continue;
                        };
                        if current != Some(draw.key.skinned) {
                            pass.set_pipeline(pipeline);
                            pass.set_bind_group(0, shadow_bind_group, &[view_offset]);
                            current = Some(draw.key.skinned);
                        }
                        pass.set_bind_group(1, &material.bind_group, &[]);
                        let (offset, instance) = objects.locate(object);
                        pass.set_bind_group(2, &objects.bind_group, offset.as_slice());
                        if !bind_draw_geometry(
                            &mut pass,
                            draw.mesh,
                            mesh,
                            draw.posed.map(|range| range.current),
                            arena,
                        ) {
                            continue;
                        }
                        if let Some(skin) = draw.skin_offset {
                            pass.set_bind_group(3, skin_bind_group, &[skin]);
                            let skin_buffer =
                                mesh.skin_buffer.as_ref().expect("a skinned draw has one");
                            pass.set_vertex_buffer(1, skin_buffer.slice(..));
                        }
                        pass.draw_indexed(0..mesh.index_count, 0, instance..instance + 1);
                    }
                }
            });
            forward_reads.push(tint_target);
        }
        if let Some(compute) = particle_compute {
            let particles = graph.declare("particle instances");
            graph.add_pass("particle simulation", &[], &[particles], |ctx| {
                compute.run(ctx.encoder);
            });
            forward_reads.push(particles);
        }
        // One bucket of the camera view's meshlets into the pre-pass targets, in the phase
        // given. Shared by the two halves of the pre-pass, which differ only in the phase and
        // in loading rather than clearing.
        // With `guides`, through the pipelines that also write Ray Reconstruction's guides.
        let draw_meshlet_motion = |pass: &mut wgpu::RenderPass<'_>, phase: u32, guides: bool| {
            let (Some(meshlets), Some(pipelines)) = (
                meshlets.as_ref().filter(|_| !meshlet_frame.is_empty()),
                meshlet_views.as_ref(),
            ) else {
                return;
            };
            let tasks = meshlet_frame.path == crate::meshlets::MeshletPath::MeshShader;
            let mut current = None;
            for (bucket, &(key, material)) in meshlet_buckets.iter().enumerate() {
                let masked = key.template == MaterialTemplate::Masked;
                if current != Some(masked) {
                    pass.set_pipeline(match (guides, depth_reuse) {
                        (true, _) => pipelines
                            .guide_motion(masked, tasks)
                            .expect("built with the guide targets"),
                        // The forward pass shades exactly what this keeps (`depth_reuse`).
                        (false, true) => pipelines.faded_motion(masked, tasks),
                        (false, false) => pipelines.motion(masked, tasks),
                    });
                    pass.set_bind_group(0, &screen_space.view_group, &[]);
                    current = Some(masked);
                }
                let material = materials.get(material).expect("filtered above");
                pass.set_bind_group(1, &material.bind_group, &[]);
                let (group, offsets, _) = screen_space.object_group(objects, 0);
                pass.set_bind_group(2, group, &offsets);
                let entry =
                    crate::meshlets::MeshletRenderer::entry(meshlet_frame, 0, phase, bucket as u32);
                meshlets.draw_bucket(pass, entry, tasks);
            }
        };
        let motion_targets = pre_pass.then(|| {
            (
                graph.import("scene depth", screen_space.depth_view()),
                graph.import("motion vectors", screen_space.velocity_view()),
                graph.import("normals and roughness", screen_space.normal_view()),
                graph.import("scatter albedo", screen_space.scatter_view()),
            )
        });
        // Soft particles read the pre-pass's depth in the forward pass (Phase 41b).
        if content.particles.iter().any(|e| e.desc.soft > 0.0) {
            forward_reads.extend(motion_targets.map(|(scene_depth, ..)| scene_depth));
        }
        // A frame Ray Reconstruction denoises also writes its guides from the pre-pass: the
        // vertex-path and meshlet draws' albedos, reflectance and depth, into three targets
        // more.
        let guide_targets = ray_reconstruction_guides
            .as_ref()
            .filter(|_| ray_reconstruction && motion_targets.is_some())
            .and_then(crate::ray_reconstruction::RayReconstructionGuides::drawn_views)
            .map(|[diffuse, f0, depth]| {
                [
                    graph.import("pre-pass diffuse albedo", diffuse),
                    graph.import("pre-pass reflectance", f0),
                    graph.import("pre-pass guide depth", depth),
                ]
            });
        // The traced reflections' target, which Ray Reconstruction's guides read too.
        let mut traced_target = None;
        graph.begin_group(RecordingGroup::pool("record pre-pass"));
        if let Some((scene_depth, velocity, normals, scatter)) = motion_targets {
            let motion_batches = &forward_batches;
            let previous_posed = &previous_posed;
            let terrain_draws = &terrain_draws;
            let foliage_frame = &foliage_frame;
            let motion_reads: Vec<_> = visible_meshlets.into_iter().chain(posed_geometry).collect();
            let mut motion_writes = vec![scene_depth, velocity, normals, scatter];
            motion_writes.extend(guide_targets.into_iter().flatten());
            graph.add_pass(
                "depth and motion",
                &motion_reads,
                &motion_writes,
                move |ctx| {
                    let attachment = |view, load| {
                        Some(wgpu::RenderPassColorAttachment {
                            view,
                            depth_slice: None,
                            resolve_target: None,
                            ops: wgpu::Operations {
                                load,
                                store: wgpu::StoreOp::Store,
                            },
                        })
                    };
                    let target = |view, clear| attachment(view, wgpu::LoadOp::Clear(clear));
                    let depth_attachment = |load| {
                        Some(wgpu::RenderPassDepthStencilAttachment {
                            view: screen_space.depth_buffer_view(),
                            depth_ops: Some(wgpu::Operations {
                                load,
                                store: wgpu::StoreOp::Store,
                            }),
                            stencil_ops: None,
                        })
                    };
                    // The vertex path's draws and the camera view's meshlets; `guides` picks the
                    // pipelines that also write Ray Reconstruction's three targets.
                    let draw_batches = |pass: &mut wgpu::RenderPass<'_>, guides: bool| {
                        for (i, b) in motion_batches.iter().enumerate() {
                            let (key, material, handle, skin, posed, morph) = b.key;
                            if key.template == MaterialTemplate::Transparent {
                                continue;
                            }
                            let masked = key.template == MaterialTemplate::Masked;
                            let path = match (key.skinned, key.morphing, posed.is_some()) {
                                (true, true, _) => crate::screen_space::MotionPath::MorphSkinned,
                                (false, true, _) => crate::screen_space::MotionPath::Morphed,
                                (true, false, _) => crate::screen_space::MotionPath::Skinned,
                                (false, false, true) => crate::screen_space::MotionPath::Posed,
                                (false, false, false) => crate::screen_space::MotionPath::Static,
                            };
                            pass.set_pipeline(match guides {
                                true => screen_space
                                    .guide_motion_pipeline(masked, path)
                                    .expect("built with the guide targets"),
                                false => screen_space.motion_pipeline(masked, path),
                            });
                            pass.set_bind_group(0, &screen_space.view_group, &[]);
                            // Every draw, not only the masked ones: the normal and roughness
                            // target reads the material's maps.
                            let material = materials.get(material).expect("filtered above");
                            pass.set_bind_group(1, &material.bind_group, &[]);
                            let (group, offsets, instance) =
                                screen_space.object_group(objects, b.first);
                            pass.set_bind_group(2, group, &offsets);
                            let mesh = meshes.get(handle).expect("filtered above");
                            if !bind_draw_geometry(pass, handle, mesh, posed, arena) {
                                continue;
                            }
                            if let Some(skin) = skin.filter(|_| !key.morphing) {
                                pass.set_bind_group(3, screen_space.skin_group(), &[skin, skin]);
                                let skin_buffer =
                                    mesh.skin_buffer.as_ref().expect("filtered above");
                                pass.set_vertex_buffer(1, skin_buffer.slice(..));
                            }
                            // The same shapes the forward pass applies, and last frame's beside
                            // them: the palettes and the pairs are both bound twice over.
                            if let (true, Some(group), Some(morph), Some(table)) = (
                                key.morphing,
                                screen_space.morph_group(handle.to_bits(), key.skinned),
                                morph,
                                mesh.vertex_morphs.as_ref(),
                            ) {
                                match (key.skinned, skin) {
                                    (true, Some(skin)) => {
                                        pass.set_bind_group(3, group, &[skin, skin, morph, morph]);
                                    }
                                    _ => pass.set_bind_group(3, group, &[morph, morph]),
                                }
                                if key.skinned
                                    && let Some(buffer) = mesh.skin_buffer.as_ref()
                                {
                                    pass.set_vertex_buffer(1, buffer.slice(..));
                                }
                                pass.set_vertex_buffer(
                                    morph_row_slot(key.skinned),
                                    table.rows.slice(..),
                                );
                            }
                            // Where the copy was last frame, which is the only place a posed
                            // character's own motion is written down.
                            if let (Some(range), Some(skinning)) = (previous_posed[i], skinning) {
                                let stride = crate::skinning::POSITION_STRIDE;
                                pass.set_vertex_buffer(
                                    1,
                                    skinning
                                        .previous_positions(range.warm)
                                        .slice(u64::from(range.current) * stride..),
                                );
                            }
                            pass.draw_indexed(0..mesh.index_count, 0, instance..instance + b.count);
                        }
                        // The camera view's meshlets, from the first cull pass. What the deferred
                        // pass recovers is drawn by the second pre-pass, once the pyramid the
                        // deferred test needs has been built from this one's depth.
                        draw_meshlet_motion(pass, 0, guides);
                    };
                    // Everything else the pre-pass draws: virtual geometry, terrain and
                    // foliage.
                    let draw_rest = |pass: &mut wgpu::RenderPass<'_>| {
                        // Virtual geometry, from the visibility buffer the top of the frame filled
                        // rather than by drawing its clusters again.
                        if let Some(rasterer) =
                            virtual_rasterer.filter(|_| !virtual_raster_frame.is_empty())
                        {
                            rasterer.record_motion(
                                pass,
                                &virtual_raster_frame,
                                virtual_buckets,
                                materials,
                            );
                        }
                        terrain.draw_motion(
                            pass,
                            &screen_space.view_group,
                            terrains,
                            terrain_draws,
                        );
                        foliage.draw_motion(
                            pass,
                            &screen_space.view_group,
                            (foliage_sets, foliage_layers),
                            foliage_frame,
                            (asset_meshes, arena),
                            materials,
                        );
                    };
                    let usual = [
                        target(ctx.view(velocity), wgpu::Color::TRANSPARENT),
                        target(ctx.view(scene_depth), wgpu::Color::WHITE),
                        target(ctx.view(normals), wgpu::Color::TRANSPARENT),
                        // White, so a pixel the pre-pass never drew multiplies by one.
                        target(ctx.view(scatter), wgpu::Color::WHITE),
                    ];
                    let Some([diffuse, f0, guide_depth]) = guide_targets else {
                        let mut pass = ctx.encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                            label: Some("ackee depth and motion"),
                            color_attachments: &usual,
                            depth_stencil_attachment: depth_attachment(wgpu::LoadOp::Clear(1.0)),
                            timestamp_writes: None,
                            occlusion_query_set: None,
                            multiview_mask: None,
                        });
                        draw_batches(&mut pass, false);
                        draw_rest(&mut pass);
                        return;
                    };
                    // With Ray Reconstruction's guides: the vertex path and the meshlets in a pass
                    // of their own with the three targets more, then the rest over it with the
                    // usual four.
                    // Where the rest draws over a vertex-path surface the guide depth no longer
                    // matches, which is how the guide pass knows.
                    {
                        let mut attachments = usual.to_vec();
                        attachments.extend([
                            target(ctx.view(diffuse), wgpu::Color::TRANSPARENT),
                            target(ctx.view(f0), wgpu::Color::TRANSPARENT),
                            // Never a depth the depth copy holds where something was drawn.
                            target(
                                ctx.view(guide_depth),
                                wgpu::Color {
                                    r: -1.0,
                                    g: 0.0,
                                    b: 0.0,
                                    a: 0.0,
                                },
                            ),
                        ]);
                        let mut pass = ctx.encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                            label: Some("ackee depth and motion with ray reconstruction guides"),
                            color_attachments: &attachments,
                            depth_stencil_attachment: depth_attachment(wgpu::LoadOp::Clear(1.0)),
                            timestamp_writes: None,
                            occlusion_query_set: None,
                            multiview_mask: None,
                        });
                        draw_batches(&mut pass, true);
                    }
                    let keep = [velocity, scene_depth, normals, scatter]
                        .map(|id| attachment(ctx.view(id), wgpu::LoadOp::Load));
                    let mut pass = ctx.encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("ackee depth and motion"),
                        color_attachments: &keep,
                        depth_stencil_attachment: depth_attachment(wgpu::LoadOp::Load),
                        timestamp_writes: None,
                        occlusion_query_set: None,
                        multiview_mask: None,
                    });
                    draw_rest(&mut pass);
                },
            );
            if hair_drawn {
                // Hair in the pre-pass, loading rather than clearing: the temporal filter, the
                // lens and the ambient occlusion all read these, and hair that was not in them
                // would be filtered around rather than filtered. Only the opaque core of a
                // groom goes in -- a fibre covering a tenth of a pixel has no business writing
                // that pixel's depth.
                let mut reads = hair_reads.clone();
                reads.push(scene_depth);
                graph.add_pass(
                    "hair depth and motion",
                    &reads,
                    &[scene_depth, velocity, normals, scatter],
                    move |ctx| {
                        let keep = |view| {
                            Some(wgpu::RenderPassColorAttachment {
                                view,
                                depth_slice: None,
                                resolve_target: None,
                                ops: wgpu::Operations {
                                    load: wgpu::LoadOp::Load,
                                    store: wgpu::StoreOp::Store,
                                },
                            })
                        };
                        let mut pass = ctx.encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                            label: Some("ackee hair depth and motion"),
                            color_attachments: &[
                                keep(ctx.view(velocity)),
                                keep(ctx.view(scene_depth)),
                                keep(ctx.view(normals)),
                                keep(ctx.view(scatter)),
                            ],
                            depth_stencil_attachment: Some(
                                wgpu::RenderPassDepthStencilAttachment {
                                    view: screen_space.depth_buffer_view(),
                                    depth_ops: Some(wgpu::Operations {
                                        load: wgpu::LoadOp::Load,
                                        store: wgpu::StoreOp::Store,
                                    }),
                                    stencil_ops: None,
                                },
                            ),
                            timestamp_writes: None,
                            occlusion_query_set: None,
                            multiview_mask: None,
                        });
                        hair.record_motion(&mut pass, hair_grooms);
                    },
                );
            }
            if let (Some(scene), Some(traced_pass), Some(structures)) = (
                ray_scene.as_ref().filter(|_| traced_reflections),
                ray_reflections.as_ref().filter(|_| traced_reflections),
                ray_structures,
            ) {
                // What the forward pass reads: the denoised rays, or the raw ones copied there
                // where Ray Reconstruction denoises them later.
                let target = graph.import("traced reflections", traced_pass.resolved_view(true));
                let ray_textures = &ray_textures;
                let parameters_buffer = self.parameters.buffer();
                graph.add_pass(
                    "ray-traced reflections",
                    &[structures, scene_depth, normals, light_clusters, shadow_map],
                    &[target],
                    move |ctx| {
                        // The group is made here rather than kept: wgpu checks that the TLAS
                        // it names has been built, and the pass above has just built it into
                        // this very encoder.
                        let scene_group = scene.bind_group(
                            device,
                            arena.expect("the ray scene has an arena"),
                            ray_textures,
                            parameters_buffer,
                            ray_cluster_buffers,
                        );
                        traced_pass.record(
                            device,
                            ctx.encoder,
                            &scene_group,
                            frame_bind_group,
                            screen_space.depth_view(),
                            screen_space.normal_view(),
                            !ray_reconstruction,
                        );
                    },
                );
                forward_reads.push(target);
                traced_target = Some(target);
            }
            if reflections.is_some() {
                let traced = graph.import("reflections", screen_space.reflection_view(true));
                // Before the forward pass, which blends them into its own specular: a forward
                // renderer has nowhere to composite reflections afterwards.
                graph.add_pass(
                    "reflections",
                    &[scene_depth, velocity, normals],
                    &[traced],
                    |ctx| {
                        screen_space.run_reflections(ctx.encoder);
                    },
                );
                forward_reads.push(traced);
            }
            if ambient_occlusion.is_some() {
                let ao = graph.import("ambient occlusion", screen_space.ao_target());
                graph.add_pass("ambient occlusion", &[scene_depth], &[ao], |ctx| {
                    screen_space.run_ao(ctx.encoder);
                });
                forward_reads.push(ao);
            }
            if contact_shadows {
                let contact = graph.import("contact shadows", screen_space.contact_view(true));
                graph.add_pass("contact shadows", &[scene_depth], &[contact], |ctx| {
                    screen_space.run_contact(ctx.encoder);
                });
                forward_reads.push(contact);
            }
            // The depth pyramid, from the depth the pre-pass has just drawn — which is every
            // static mesh, so it is this frame's whole opaque depth rather than a phase of it.
            // Then the meshlets the first cull thought were hidden, tested against it: what is
            // still hidden is gone, and what is not joins its bucket in time for the forward
            // pass. Without this second look, a wall the camera has just come round would take
            // a frame to appear.
            if let Some(meshlets) = meshlets.filter(|_| occlusion) {
                let pyramid = graph.declare("depth pyramid");
                graph.add_pass("depth pyramid", &[scene_depth], &[pyramid], move |ctx| {
                    meshlets.record_pyramid(ctx.encoder);
                });
                let recovered = graph.declare("recovered meshlets");
                graph.add_pass(
                    "deferred meshlet cull",
                    &[pyramid],
                    &[recovered],
                    move |ctx| {
                        meshlets.record_deferred(ctx.encoder, meshlet_frame);
                    },
                );
                // And into the same targets, loading rather than clearing: the pre-pass is
                // only finished once what the pyramid wrongly hid is in it too. Ambient
                // occlusion, the reflections and the temporal filter read it after this.
                let draw_meshlet_motion = &draw_meshlet_motion;
                // Ray Reconstruction's guides too, where the frame writes them.
                let mut recovery_writes = vec![scene_depth, velocity, normals, scatter];
                recovery_writes.extend(guide_targets.into_iter().flatten());
                graph.add_pass(
                    "depth and motion recovery",
                    &[recovered],
                    &recovery_writes,
                    move |ctx| {
                        let target = |view| {
                            Some(wgpu::RenderPassColorAttachment {
                                view,
                                depth_slice: None,
                                resolve_target: None,
                                ops: wgpu::Operations {
                                    load: wgpu::LoadOp::Load,
                                    store: wgpu::StoreOp::Store,
                                },
                            })
                        };
                        let mut attachments = vec![
                            target(ctx.view(velocity)),
                            target(ctx.view(scene_depth)),
                            target(ctx.view(normals)),
                            target(ctx.view(scatter)),
                        ];
                        attachments.extend(
                            guide_targets
                                .into_iter()
                                .flatten()
                                .map(|id| target(ctx.view(id))),
                        );
                        let mut pass = ctx.encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                            label: Some("ackee depth and motion recovery"),
                            color_attachments: &attachments,
                            depth_stencil_attachment: Some(
                                wgpu::RenderPassDepthStencilAttachment {
                                    view: screen_space.depth_buffer_view(),
                                    depth_ops: Some(wgpu::Operations {
                                        load: wgpu::LoadOp::Load,
                                        store: wgpu::StoreOp::Store,
                                    }),
                                    stencil_ops: None,
                                },
                            ),
                            timestamp_writes: None,
                            occlusion_query_set: None,
                            multiview_mask: None,
                        });
                        draw_meshlet_motion(&mut pass, 1, guide_targets.is_some());
                    },
                );
                recovered_meshlets = Some(recovered);
            }
        }
        forward_reads.extend(visible_meshlets);
        forward_reads.extend(recovered_meshlets);
        // Precipitation, between the pre-pass and the forward pass: the field collides against
        // the scene depth the pre-pass has just written, and the drops it places are what the
        // pass below blends over the lit frame.
        let precipitation_field = precipitation.on_gpu().then(|| {
            let field = graph.declare("precipitation field");
            let mut reads: Vec<_> = rain_occlusion.into_iter().collect();
            reads.extend(motion_targets.map(|(scene_depth, ..)| scene_depth));
            graph.add_pass("precipitation", &reads, &[field], |ctx| {
                precipitation.run(ctx.encoder);
            });
            field
        });
        // Ink outlines go in between the opaque scene and everything that blends over it: after
        // the sky, which would otherwise paint over the ink against it, and before the
        // transparent surfaces, the particles, the rain and the hair, so that each of them
        // covers the ink behind it by as much as it covers the surface the ink is on. Still
        // before the temporal filter, which resolves the lines like every other edge.
        let outline_pass = outline_gpu
            .as_ref()
            .filter(|_| outline_frame.is_some())
            .zip(motion_targets.map(|(scene_depth, _, normals, _)| (scene_depth, normals)));
        // Where the opaque batches end: the first transparent one, sorted after them all.
        let first_blended = forward_batches
            .iter()
            .position(|b| b.key.0.template == MaterialTemplate::Transparent)
            .unwrap_or(forward_batches.len());
        // `reuse` draws through the pipelines that test against the pre-pass's depth
        // (`depth_reuse`), which only the opaque batches have.
        let draw_batches = |pass: &mut wgpu::RenderPass<'_>,
                            range: std::ops::Range<usize>,
                            reuse: bool| {
            let mut current = None;
            for i in range {
                let b = &forward_batches[i];
                let (key, material, handle, skin, posed, morph) = b.key;
                if current != Some(key) {
                    let reused = key
                        .reuse_key()
                        .filter(|_| reuse)
                        .and_then(|reused| scene.forward_reuse.get(&reused));
                    pass.set_pipeline(if overdraw {
                        scene.overdraw(key.skinned, key.morphing)
                    } else if let Some(pipeline) = reused {
                        pipeline
                    } else {
                        &scene.forward[&key]
                    });
                    pass.set_bind_group(0, frame_bind_group, &[]);
                    current = Some(key);
                }
                let mesh = meshes.get(handle).expect("filtered above");
                let material = materials.get(material).expect("filtered above");
                pass.set_bind_group(1, &material.bind_group, &[]);
                let (offset, instance) = objects.locate(b.first);
                pass.set_bind_group(2, &objects.bind_group, offset.as_slice());
                if !bind_draw_geometry(pass, handle, mesh, posed, arena) {
                    continue;
                }
                if let Some(skin) = skin.filter(|_| !key.morphing) {
                    pass.set_bind_group(3, skin_bind_group, &[skin]);
                    let skin_buffer = mesh.skin_buffer.as_ref().expect("filtered above");
                    pass.set_vertex_buffer(1, skin_buffer.slice(..));
                }
                if key.morphing {
                    bind_morphing_draw(pass, morph_groups, mesh, handle, key.skinned, skin, morph);
                }
                if indirect {
                    pass.draw_indexed_indirect(indirect_buffer, i as u64 * 20);
                } else {
                    pass.draw_indexed(0..mesh.index_count, 0, instance..instance + b.count);
                }
            }
        };
        // The opaque scene: the terrain, the foliage, the GPU-driven buckets and the opaque
        // batches, and then the sky.
        let draw_opaque = |pass: &mut wgpu::RenderPass<'_>| {
            if !overdraw {
                terrain.draw_forward(
                    pass,
                    frame_bind_group,
                    terrains,
                    &terrain_draws,
                    depth_reuse,
                );
                foliage.draw_forward(
                    pass,
                    frame_bind_group,
                    (foliage_sets, foliage_layers),
                    &foliage_frame,
                    (asset_meshes, arena),
                    materials,
                    depth_reuse,
                );
            }
            // The GPU-driven buckets: one draw each, covering every mesh in the frame that
            // shares a pipeline and a material, with the counts the cull wrote. Two entries a
            // bucket — what the first cull pass kept and what the deferred pass recovered —
            // which are both empty draws when nothing was occluded.
            if let Some(meshlets) = meshlets.as_ref().filter(|_| !meshlet_frame.is_empty()) {
                let mut current = None;
                for phase in 0..2 {
                    // The first phase takes whichever path the frame chose; the second, the
                    // meshlets the deferred cull recovered, is always the compute one.
                    let tasks = phase == 0
                        && meshlet_frame.path == crate::meshlets::MeshletPath::MeshShader;
                    for (bucket, &(key, material)) in meshlet_buckets.iter().enumerate() {
                        let pipeline = match (tasks, key.reuse_key().filter(|_| depth_reuse)) {
                            (true, Some(reused)) => scene.meshlet_tasks_reuse.get(&reused),
                            (false, Some(reused)) => scene.meshlet_reuse.get(&reused),
                            (true, None) => scene.meshlet_tasks.get(&key),
                            (false, None) => scene.meshlet.get(&key),
                        };
                        let Some(pipeline) = pipeline else {
                            continue;
                        };
                        if current != Some((key, tasks)) {
                            pass.set_pipeline(pipeline);
                            pass.set_bind_group(0, frame_bind_group, &[]);
                            current = Some((key, tasks));
                        }
                        let material = materials.get(material).expect("filtered above");
                        pass.set_bind_group(1, &material.bind_group, &[]);
                        // The same objects either way: a mesh shader reads them where a vertex
                        // shader would, and the layout says so.
                        let (offset, _) = objects.locate(0);
                        pass.set_bind_group(2, &objects.bind_group, offset.as_slice());
                        let entry = crate::meshlets::MeshletRenderer::entry(
                            meshlet_frame,
                            0,
                            phase,
                            bucket as u32,
                        );
                        meshlets.draw_bucket(pass, entry, tasks);
                    }
                }
            }
            draw_batches(pass, 0..first_blended, depth_reuse);
            // The sky goes after opaque geometry (so depth rejects most of it) and before
            // transparent geometry (which blends over it).
            if environment.present || atmosphere_sky {
                match atmosphere_sky {
                    true => atmosphere_gpu.draw_background(pass),
                    false => environment.draw_sky(pass),
                }
            }
        };
        // Everything that blends over the opaque scene: the transparent batches, back to
        // front, then the sprites and the particles.
        let draw_blended = |pass: &mut wgpu::RenderPass<'_>| {
            draw_batches(pass, first_blended..forward_batches.len(), false);
            if !sprite_batches.is_empty() {
                pass.set_pipeline(&overlay.sprite_pipeline);
                pass.set_bind_group(0, &overlay.view_bind_group, &[]);
                pass.set_vertex_buffer(0, overlay.sprite_buffer.slice(..));
                for batch in &sprite_batches {
                    pass.set_bind_group(1, &overlay_groups[&batch.texture], &[]);
                    pass.draw(batch.vertices.clone(), 0..1);
                }
            }
            if !particle_batches.is_empty() {
                pass.set_vertex_buffer(0, overlay.particle_buffer.slice(..));
                for batch in &particle_batches {
                    pass.set_pipeline(overlay.particle_pipeline(batch.lit, batch.additive));
                    // Lit particles shade from the frame, unlit ones only need the view.
                    if batch.lit {
                        pass.set_bind_group(0, frame_bind_group, &[]);
                        pass.set_bind_group(2, &overlay.view_bind_group, &[]);
                    } else {
                        pass.set_bind_group(0, &overlay.view_bind_group, &[]);
                    }
                    pass.set_bind_group(1, &overlay_groups[&batch.texture], &[]);
                    pass.draw(0..6, batch.instances.clone());
                }
            }
        };
        let forward_writes: Vec<_> = [hdr, depth]
            .into_iter()
            .chain(upscale_ids.map(|(opaque, ..)| opaque))
            .collect();
        // With outlines the forward pass is the opaque scene alone, and the ink and what
        // blends over it are passes of their own after it.
        let opaque_writes: &[crate::graph::TextureId] = match outline_pass {
            Some(_) => &[hdr, depth],
            None => &forward_writes,
        };
        graph.begin_group(RecordingGroup::pool("record forward"));
        graph.add_pass("forward pass", &forward_reads, opaque_writes, |ctx| {
            let (color, depth) = (ctx.view(hdr), ctx.view(depth));
            // Virtual geometry cleared both and drew into them; without it this is the first
            // pass to touch them, and the frame is what it always was.
            let clear = (!virtual_drew).then_some(wgpu::Color {
                r: clear_color[0],
                g: clear_color[1],
                b: clear_color[2],
                a: clear_color[3],
            });
            let mut pass = match depth_reuse {
                // The pre-pass's depth, kept: the colour alone starts afresh.
                true => begin_forward_pass_over_depth(
                    ctx.encoder,
                    color,
                    depth,
                    clear.expect("no virtual geometry drew in a frame that reuses the depth"),
                ),
                false => begin_forward_pass(ctx.encoder, "ackee forward pass", color, depth, clear),
            };
            draw_opaque(&mut pass);
            if outline_pass.is_some() {
                return;
            }
            // With an upscaler, the pass is cut in two after the opaque scene and its sky, and
            // what it has drawn so far is kept for the reactive mask: everything drawn after it
            // is what has no motion vectors of its own. Without one it is one pass, as always.
            if let Some((targets, scene)) = opaque_copy {
                drop(pass);
                pass = keep_opaque(ctx.encoder, scene, &targets.opaque, color, depth);
            }
            draw_blended(&mut pass);
        });
        if let Some((outline_gpu, (scene_depth, normals))) = outline_pass {
            // The ink over the opaque scene, from the pre-pass. Not in the graph at all
            // without outlines.
            graph.add_pass(
                "outlines",
                &[hdr, scene_depth, normals],
                &[hdr],
                move |ctx| {
                    outline_gpu.record(ctx.encoder, &post.hdr_view, frame_bind_group);
                },
            );
            // Then everything that blends, over the inked scene. An upscaler keeps the scene
            // here, ink and all: the ink is part of the surface it is drawn on and moves with
            // it, and is not something the reactive mask should call reactive.
            let mut reads = forward_reads.clone();
            reads.extend([hdr, depth]);
            graph.add_pass(
                "forward pass over the ink",
                &reads,
                &forward_writes,
                |ctx| {
                    let (color, depth) = (ctx.view(hdr), ctx.view(depth));
                    let mut pass = match opaque_copy {
                        Some((targets, scene)) => {
                            keep_opaque(ctx.encoder, scene, &targets.opaque, color, depth)
                        }
                        None => begin_forward_pass(
                            ctx.encoder,
                            "ackee forward pass over the ink",
                            color,
                            depth,
                            None,
                        ),
                    };
                    draw_blended(&mut pass);
                },
            );
        }
        // The fog's beams over the lit frame (fog.rs): after everything the forward pass and the
        // ink drew, whose depth is where each view ray stops, and before the rain, the hair and
        // the temporal filter, which take them as light at the depth it scattered from.
        if let (Some(fog), Some(froxels), true) = (fog.as_ref(), fog_froxels, fog_beams_drawn) {
            graph.add_pass(
                "fog beams",
                &[hdr, depth, froxels, local_shadow_maps, light_clusters],
                &[hdr],
                move |ctx| {
                    fog.record_beams(
                        device,
                        ctx.encoder,
                        frame_bind_group,
                        ctx.view(hdr),
                        ctx.view(depth),
                    );
                },
            );
        }
        // Rain and snow over the lit frame, and the splashes over them. After the opaque pass
        // and before the temporal filter, exactly where the particles are: a drop is a
        // transparent thing at a depth, and it should go out of focus, motion-blur and be
        // averaged into the history like everything else at that depth.
        if let Some(field) = precipitation_field {
            graph.add_pass(
                "precipitation draw",
                &[field, hdr, depth],
                &[hdr],
                move |ctx| {
                    let mut pass = ctx.encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("ackee precipitation"),
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: ctx.view(hdr),
                            depth_slice: None,
                            resolve_target: None,
                            ops: wgpu::Operations {
                                load: wgpu::LoadOp::Load,
                                store: wgpu::StoreOp::Store,
                            },
                        })],
                        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                            view: ctx.view(depth),
                            depth_ops: Some(wgpu::Operations {
                                load: wgpu::LoadOp::Load,
                                store: wgpu::StoreOp::Store,
                            }),
                            stencil_ops: None,
                        }),
                        timestamp_writes: None,
                        occlusion_query_set: None,
                        multiview_mask: None,
                    });
                    precipitation.draw(&mut pass, frame_bind_group);
                },
            );
        }
        // Hair over the lit frame: the cards first, as an ordinary dithered cutout that writes
        // depth, then the strands into the transparency targets, then the resolve. All of it
        // before the temporal filter, so hair is part of the image the filter averages rather
        // than something painted on afterwards, and before the lens, so it goes out of focus
        // with everything else at its depth.
        if hair_drawn && hair.has_cards() {
            let mut reads = hair_reads.clone();
            reads.push(hdr);
            graph.add_pass("hair cards", &reads, &[hdr, depth], move |ctx| {
                let mut pass = ctx.encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("ackee hair cards"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: ctx.view(hdr),
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: ctx.view(depth),
                        depth_ops: Some(wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        }),
                        stencil_ops: None,
                    }),
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                hair.record_cards(&mut pass, hair_grooms);
            });
        }
        if let (true, Some(accumulation), Some(revealage)) = (
            hair_drawn && hair.has_strands(),
            hair.accumulation_view(),
            hair.revealage_view(),
        ) {
            let accumulation = graph.import("hair accumulation", accumulation);
            let revealage = graph.import("hair revealage", revealage);
            let mut reads = hair_reads.clone();
            reads.push(depth);
            graph.add_pass(
                "hair strands",
                &reads,
                &[accumulation, revealage],
                move |ctx| {
                    hair.record_strands(ctx.encoder, ctx.view(depth));
                },
            );
            graph.add_pass(
                "hair resolve",
                &[accumulation, revealage, hdr],
                &[hdr],
                move |ctx| {
                    hair.record_resolve(ctx.encoder, ctx.view(hdr));
                },
            );
        }
        // The reactive and transparency masks, from what the transparent passes, the rain and
        // the hair strands did to the opaque scene. Here, before the subsurface blur and the
        // lens: those change opaque pixels too, and a mask made after them would call every
        // blurred pixel reactive.
        let render_size = (self.width, self.height);
        graph.begin_group(RecordingGroup::pool("record post"));
        if let (Some((opaque, reactive, transparency, _)), Some((scene_depth, ..))) =
            (upscale_ids, motion_targets)
        {
            graph.add_pass(
                "reactive mask",
                &[hdr, opaque, scene_depth],
                &[reactive, transparency],
                move |ctx| {
                    upscale.record_masks(
                        device,
                        ctx.encoder,
                        screen_space.depth_view(),
                        &post.hdr_view,
                        render_size,
                    );
                },
            );
        }
        if let (true, Some((scene_depth, velocity, _, _))) = (taa, motion_targets) {
            graph.add_pass(
                "temporal anti-aliasing",
                &[hdr, scene_depth, velocity],
                &[hdr],
                |ctx| {
                    let reflection_motion = ray_reflections
                        .as_ref()
                        .filter(|_| traced_reflections)
                        .and_then(|traced| traced.motion_view());
                    screen_space.run_taa(device, ctx.encoder, &post.hdr_view, reflection_motion);
                },
            );
        }
        // Light that went into a surface and came out a little way away: the lit frame blurred
        // across the pixels that share a diffusion profile. It is part of what the surface looks
        // like rather than something done to the picture of it, which is why an upscaler, which
        // runs further down, reconstructs it rather than following it. (With TAA it still runs
        // after the resolve, as it always has.)
        if let (true, Some((scene_depth, _, normals, scatter))) = (subsurface, motion_targets) {
            let (width, height) = (self.width, self.height);
            let (near, far) = (camera.near, camera.far);
            // The vertical field of view, back out of the projection: the blur is in world
            // millimeters, and how many pixels one covers depends on how much world the frame
            // sees.
            let fov_y = 2.0 * (1.0 / camera.projection.y_axis.y).atan();
            let packed = screen_space.packed_depth();
            graph.add_pass(
                "subsurface scattering",
                &[hdr, scene_depth, normals, scatter],
                &[hdr],
                move |ctx| {
                    subsurface_gpu.record(
                        device,
                        queue,
                        ctx.encoder,
                        crate::subsurface::SubsurfaceView {
                            hdr: &post.hdr_view,
                            depth: screen_space.depth_view(),
                            normal: screen_space.normal_view(),
                            scatter: screen_space.scatter_view(),
                            width,
                            height,
                            near,
                            far,
                            fov_y,
                            packed_depth: packed,
                        },
                    );
                },
            );
        }
        // The lens and the shutter, after TAA so the history stays sharp, and before the
        // composite so the grade and the bloom see a blurred frame rather than making one.
        //
        // With an upscaler they run before it, at the render size, and it accumulates their
        // result. Unreal runs its depth of field before TSR as well; its motion blur it runs
        // after, at the output's size, which here would mean the effects reading render-sized
        // depth and motion from an output-sized frame, and is left for later.
        if let (true, Some((scene_depth, velocity, _, _))) = (effects.wanted(), motion_targets) {
            graph.add_pass(
                "camera effects",
                &[hdr, scene_depth, velocity],
                &[hdr],
                move |ctx| {
                    camera_effects.record(
                        device,
                        queue,
                        ctx.encoder,
                        &effects,
                        crate::camera_effects::EffectsTargets {
                            hdr: &post.hdr_view,
                            depth: screen_space.depth_view(),
                            velocity: screen_space.velocity_view(),
                        },
                    );
                },
            );
        }
        // The sky's motion, filled in where the pre-pass drew nothing, so the upscaler has a
        // vector at every pixel. After the lens, which reads the motion as the pre-pass left
        // it in every mode.
        if let (true, Some((scene_depth, velocity, _, _))) =
            (upscale_frame.is_some(), motion_targets)
        {
            graph.add_pass("sky motion", &[scene_depth], &[velocity], move |ctx| {
                upscale.record_sky_motion(
                    device,
                    ctx.encoder,
                    screen_space.depth_view(),
                    screen_space.velocity_view(),
                );
            });
        }
        if let (Some(volumes), Some(atlas)) = (
            probes
                .as_ref()
                .filter(|_| trace_probes && self.debug_view == DebugView::Probes),
            probe_atlas,
        ) {
            graph.add_pass("probe debug", &[atlas, hdr], &[hdr], |ctx| {
                volumes.draw_debug(ctx.encoder, &post.hdr_view);
            });
        }
        // The Voxels debug view replaces the finished scene, after anti-aliasing so that it
        // doesn't blend into a history of the scene it replaced.
        if let (Some(clipmap), Some(imported)) = (
            voxels
                .as_ref()
                .filter(|_| voxelize && self.debug_view == DebugView::Voxels),
            voxel_clipmap,
        ) {
            graph.add_pass("voxel debug", &[imported, hdr], &[hdr], |ctx| {
                clipmap.draw_debug(ctx.encoder, &post.hdr_view);
            });
        }
        // The rain occlusion map over the finished scene, for the same reason: it is a map of
        // the world and not a shading of it, so it replaces the picture rather than tinting it.
        if let (Some(occlusion), true) =
            (rain_occlusion, self.debug_view == DebugView::RainOcclusion)
        {
            graph.add_pass("rain occlusion debug", &[occlusion, hdr], &[hdr], |ctx| {
                precipitation.draw_debug(ctx.encoder, &post.hdr_view);
            });
        }
        // And the cloud shadow map, over the finished scene for the same reason. Drawn even
        // where there is no deck, because "no clouds" is an answer worth seeing.
        if self.debug_view == DebugView::CloudShadow {
            let reads: Vec<_> = cloud_shadow.into_iter().chain([hdr]).collect();
            let size = (self.width, self.height);
            graph.add_pass("cloud shadow debug", &reads, &[hdr], move |ctx| {
                clouds.draw_debug(queue, ctx.encoder, &post.hdr_view, size);
            });
        }
        // The motion vectors or the reactive mask over the finished scene, the way the views
        // above replace it.
        if let (Some(view), Some((scene_depth, velocity, _, _))) = (upscale_debug, motion_targets) {
            let mut reads = vec![scene_depth, velocity, hdr];
            reads.extend(
                upscale_ids
                    .map(|(_, reactive, transparency, _)| [reactive, transparency])
                    .into_iter()
                    .flatten(),
            );
            graph.add_pass("upscale debug", &reads, &[hdr], move |ctx| {
                upscale.record_debug(
                    device,
                    ctx.encoder,
                    screen_space.depth_view(),
                    screen_space.velocity_view(),
                    &post.hdr_view,
                    view,
                );
            });
        }
        // The lit frame, kept for the next frame's reflections to march. It is taken before
        // post-processing: reflections want the scene's own light, not a tonemapped image.
        if reflections.is_some()
            && let Some(texture) = post.hdr_texture.as_ref()
        {
            let kept = graph.import("kept colour", screen_space.previous_colour_view());
            graph.add_pass("keep colour", &[hdr], &[kept], |ctx| {
                screen_space.keep_colour(ctx.encoder, texture);
            });
        }
        // The upscale: the one pass where the frame changes size, in place of TAA's resolve.
        // Everything above it is at the render size and everything below it at the output's.
        // The upscaler records into the frame's encoder, so this is the one place DLSS, ray
        // reconstruction and frame generation hook in. It is handed the graph's live encoder
        // and nothing recorded from it is held across the call, so an upscaler that has to
        // submit what came before it and carry on in a fresh encoder (DLSS, whose commands are
        // raw) may replace it: everything after it records into the new one.
        // Ray Reconstruction's guides, from everything the pre-pass drew and the raw rays: after
        // the hair's and the recovered meshlets' pre-passes, whose depth decides which albedos
        // stand.
        let guide_ids = match (
            ray_reconstruction_guides
                .as_ref()
                .filter(|_| ray_reconstruction),
            guide_targets,
            traced_target,
            motion_targets,
            ray_reflections
                .as_ref()
                .and_then(|t| Some((t.traced_view()?, t.motion_view()?))),
        ) {
            (
                Some(guides),
                Some(drawn),
                Some(traced),
                Some((scene_depth, velocity, normals, _)),
                Some((traced_view, reflection_motion)),
            ) => {
                let [diffuse, specular, hit] = guides.guide_views().expect("made with the drawn");
                let motion = guides.specular_motion_view().expect("made with the others");
                let finished = [
                    graph.import("ray reconstruction diffuse albedo", diffuse),
                    graph.import("ray reconstruction specular albedo", specular),
                    graph.import("ray reconstruction hit distance", hit),
                    graph.import("ray reconstruction specular motion", motion),
                ];
                // The trace writes the reflection motion beside the rays, so reading `traced`
                // orders this after both.
                let mut reads = vec![scene_depth, velocity, normals, traced];
                reads.extend(drawn);
                graph.add_pass("ray reconstruction guides", &reads, &finished, move |ctx| {
                    guides.record(
                        device,
                        ctx.encoder,
                        screen_space.depth_view(),
                        screen_space.normal_view(),
                        screen_space.velocity_view(),
                        traced_view,
                        reflection_motion,
                    );
                });
                Some((finished, normals))
            }
            _ => None,
        };
        let guide_textures = guide_ids
            .and(ray_reconstruction_guides.as_ref())
            .and_then(crate::ray_reconstruction::RayReconstructionGuides::textures);
        // The guide buffers' debug view, over the black the debug pass above left: after the
        // guides are made and before the upscale reads the frame, like the other views.
        if let (true, Some((finished, _)), Some(guides)) = (
            self.debug_view == DebugView::GuideBuffers,
            guide_ids,
            ray_reconstruction_guides
                .as_ref()
                .and_then(crate::ray_reconstruction::RayReconstructionGuides::guide_views),
        ) {
            graph.add_pass("guide buffers debug", &finished, &[hdr], move |ctx| {
                upscale.record_guide_debug(device, ctx.encoder, guides, &post.hdr_view);
            });
        }
        let mut post_source = hdr;
        if let (
            Some(frame),
            Some(targets),
            Some((_, reactive, transparency, upscaled)),
            Some((scene_depth, velocity, _, _)),
            Some(colour),
        ) = (
            upscale_frame,
            upscale_targets,
            upscale_ids,
            motion_targets,
            post.hdr_texture.as_ref(),
        ) {
            post_source = upscaled;
            let mut reads = vec![hdr, scene_depth, velocity, reactive, transparency];
            if let Some((finished, normals)) = guide_ids {
                reads.extend(finished);
                reads.push(normals);
            }
            // On this thread, in order: DLSS splices its work into the group's commands (or, on
            // its older path, submits the encoder it is handed).
            graph.begin_group(
                RecordingGroup::in_order("record upscale").submitting(upscaler_submits),
            );
            graph.add_pass("upscale", &reads, &[upscaled], move |ctx| {
                // Pooled (dynamic resolution), the upscaler reads copies at the capacity, with
                // this frame's render size in their corner.
                let drawn = [
                    colour,
                    screen_space.depth_texture(),
                    screen_space.velocity_texture(),
                ];
                let [colour, depth, motion] = match targets.pool.as_ref() {
                    Some(pool) => {
                        pool.copy(ctx.encoder, drawn, frame.render_size);
                        [&pool.colour, &pool.depth, &pool.motion]
                    }
                    None => drawn,
                };
                let inputs = ackee_upscale::UpscaleInputs {
                    colour,
                    depth,
                    motion,
                    reactive: Some(&targets.reactive),
                    transparency: Some(&targets.transparency),
                    output: &targets.output,
                    render_size: frame.render_size,
                    output_size: frame.output_size,
                    jitter: frame.jitter,
                    jitter_phases: frame.jitter_phases,
                    reset: frame.reset,
                    sharpness: frame.sharpness,
                    delta_seconds: delta,
                    near: frame.near,
                    far: frame.far,
                    vertical_fov: frame.vertical_fov,
                    exposure: frame.exposure,
                };
                // Ray Reconstruction denoises and upscales in one, where this frame's
                // reflections were traced for it. It keeps Super Resolution's encoder
                // contract.
                if let (Some(textures), Some(rr)) = (
                    guide_textures.as_ref(),
                    ray_reconstruction_upscaler
                        .lock()
                        .expect("not poisoned")
                        .as_mut(),
                ) {
                    let guides = ackee_upscale::dlss::RayReconstructionGuides {
                        diffuse_albedo: textures.diffuse_albedo,
                        specular_albedo: textures.specular_albedo,
                        normal_roughness: ackee_upscale::dlss::NormalRoughness::Octahedral(
                            screen_space.normal_view().texture(),
                        ),
                        specular_hit_distance: Some(textures.hit_distance),
                        // How the image in each reflection moved: the trace's motion where a
                        // ray was traced, the surface's elsewhere. Without it NGX works the
                        // motion out from the hit distance, which is right for a mirror and
                        // guesswork for a rough lobe or a moving reflector.
                        specular_motion: Some(textures.specular_motion),
                        matrices: ray_reconstruction_matrices,
                    };
                    match rr.record_into(device, queue, ctx, &inputs, &guides) {
                        Ok(()) => return,
                        // Super Resolution draws this frame from the noisy colour, and the
                        // next frame turns Ray Reconstruction off for good.
                        Err(error) => {
                            tracing::error!(
                                %error,
                                "DLSS Ray Reconstruction failed; Super Resolution and the \
                                 engine's denoiser draw from the next frame on"
                            );
                            ray_reconstruction_failed
                                .store(true, std::sync::atomic::Ordering::Relaxed);
                        }
                    }
                }
                let mut slot = upscaler.lock().expect("not poisoned");
                let Some((_, active)) = slot.as_mut() else {
                    return;
                };
                // DLSS splices its evaluation in and carries on in a fresh encoder (on its older
                // path it submits the encoder it is handed and replaces it); every pass after
                // this one, and the GPU timer's closing timestamp, records into the new one.
                let result = active.upscaler().record_into(device, queue, ctx, &inputs);
                if let Err(error) = result {
                    // A frame must still come out: the bilinear stretch cannot fail, and it
                    // stands in from here on rather than failing again every frame.
                    tracing::error!(
                        upscaler = active.name(),
                        %error,
                        "the upscaler failed; the frame is stretched instead from now on"
                    );
                    *active = ActiveUpscaler::Failed(Box::new(
                        ackee_upscale::bilinear::Bilinear::new(device),
                    ));
                    let _ = active.upscaler().record_into(device, queue, ctx, &inputs);
                }
            });
        }
        graph.begin_group(RecordingGroup::pool("record output"));
        graph.add_pass("post-processing", &[post_source], &[output], |ctx| {
            let target = ctx.view(output);
            post.run(device, queue, ctx.encoder, target, delta);
        });
        if debug_lines.has_lines() && native_scale {
            graph.add_pass("debug lines", &[depth], &[output], |ctx| {
                let (target, depth) = (ctx.view(output), ctx.view(depth));
                debug_lines.draw(ctx.encoder, target, depth);
            });
        }
        match (generation_frame, generation_targets) {
            // A generating frame: the UI goes into its own layer, cleared to transparent, with
            // the pipeline and blending it always has, which leaves premultiplied colour and
            // coverage there. The generator then writes the frame halfway between the last
            // HUD-less frame and this one, with this UI over it, into the window's texture.
            (Some(frame), Some(targets)) => {
                graph.begin_group(RecordingGroup::in_order("record ui"));
                let layer = graph.import("ui layer", targets.ui_view());
                let canvas = content.ui.as_ref();
                let ui_images = &ui_images;
                let ui_fonts = &ui_fonts;
                graph.add_pass("ui", &[], &[layer], move |ctx| {
                    let target = ctx.view(layer);
                    ctx.encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("ackee ui layer clear"),
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: target,
                            depth_slice: None,
                            resolve_target: None,
                            ops: wgpu::Operations {
                                load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                                store: wgpu::StoreOp::Store,
                            },
                        })],
                        depth_stencil_attachment: None,
                        timestamp_writes: None,
                        occlusion_query_set: None,
                        multiview_mask: None,
                    });
                    if let Some(canvas) = canvas {
                        ui.draw(
                            device,
                            queue,
                            ctx.encoder,
                            target,
                            canvas,
                            ui_fonts,
                            ui_images,
                            size,
                        );
                    }
                });
                if let (Some((scene_depth, velocity, _, _)), Some(view), Some(acquired)) = (
                    motion_targets,
                    surface_view.as_ref(),
                    surface_texture.as_ref(),
                ) {
                    let generated = graph.import("generated frame", view);
                    // DLSS's generator splices its work in as its upscaler does (or submits the
                    // encoder it is handed, on the older path).
                    graph.begin_group(
                        RecordingGroup::in_order("record frame generation")
                            .submitting(generator_submits),
                    );
                    graph.add_pass(
                        "frame generation",
                        &[output, layer, scene_depth, velocity],
                        &[generated],
                        move |ctx| {
                            // Dynamic resolution holds the real frame to its budget, so its
                            // clock stops before the generated frame is drawn.
                            if let Some(timer) = dynamic.timer.as_ref() {
                                timer.end(ctx.encoder);
                            }
                            frame_generation.record(
                                device,
                                queue,
                                ctx,
                                &frame,
                                screen_space.depth_texture(),
                                screen_space.velocity_texture(),
                                acquired.texture(),
                            );
                        },
                    );
                }
            }
            _ => {
                if let Some(canvas) = content.ui.as_ref() {
                    graph.begin_group(RecordingGroup::in_order("record ui"));
                    graph.add_pass("ui", &[], &[output], |ctx| {
                        let target = ctx.view(output);
                        ui.draw(
                            device,
                            queue,
                            ctx.encoder,
                            target,
                            canvas,
                            &ui_fonts,
                            &ui_images,
                            size,
                        );
                    });
                }
            }
        }
        let timer = gpu_timer
            .as_mut()
            .filter(|timer| timer.active())
            .map(|timer| timer as &mut dyn crate::graph::PassTimer);
        // The cluster traversal, before the graph: its results are read back rather than drawn
        // with, so nothing in the graph depends on it and the graph would cull a pass that
        // wrote only its own buffers.
        if let Some(culler) = self
            .virtual_culler
            .as_ref()
            .filter(|_| !self.virtual_frame.is_empty())
        {
            culler.record(&mut encoder, &self.virtual_frame);
            if let Some(rasterer) = self
                .virtual_rasterer
                .as_ref()
                .filter(|_| !self.virtual_raster_frame.is_empty())
            {
                let counters: Vec<(u64, u64)> = (0..self.virtual_raster_frame.views)
                    .map(|view| culler.bin_counters(view))
                    .collect();
                rasterer.record_counts(&mut encoder, culler.control(), &counters);
            }
        }
        let head = encoder.finish();
        // A render thread's generating window submits around the copies the presenter has to
        // make, and times each command buffer on the GPU to know what it would hold up.
        let mut schedule = std::mem::take(&mut self.copy_schedule);
        let presenter = self.real_presenter.as_ref().filter(|_| late);
        schedule.begin_frame(device, queue, presenter.is_some());
        let recorded = graph
            .record_submitting(device, graph_pool, timer, vec![head], &mut |commands| {
                schedule.submit(device, queue, presenter, commands);
            })
            .expect("the frame graph is well formed");
        self.submitted_early = recorded.submitted_early;
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("ackee frame end"),
            });
        // The counters, copied out where the next frame can read them without waiting.
        if let Some(culler) = self
            .virtual_culler
            .as_ref()
            .filter(|_| !self.virtual_frame.is_empty())
        {
            culler.record_readback(&mut encoder);
        }
        if let Some(meshlets) = self
            .meshlets
            .as_ref()
            .filter(|_| !self.meshlet_frame.is_empty())
        {
            meshlets.record_readback(&mut encoder);
        }
        // The Downlevel tier's copy of the rain occlusion map, taken after the pass that drew
        // it and mapped after the submit: the CPU field culls against whichever copy has
        // arrived, and never waits for one that has not.
        self.precipitation.record_occlusion_readback(&mut encoder);
        // Texture streaming's feedback, after every pass that writes it, for the assets half to
        // take two frames from now (Phase 28i).
        if let (Some(ring), Some((frame, words))) =
            (self.texture_feedback.as_ref(), self.texture_feedback_frame)
        {
            ring.record(&self.device, &mut encoder, frame, words);
        }
        // A generating frame presents the generated frame now and leaves the real one waiting
        // ([`Renderer::present_pending`]), unless the generator started over -- its frame is
        // then a copy of this one -- or failed: the real frame is then drawn over the window's
        // texture and presented at once.
        let generated = match generation_frame.filter(|_| !late) {
            Some(frame) => {
                let drew = self.frame_generation.finish_frame();
                let present_generated = drew && !frame.reset;
                if !present_generated && let Some(view) = surface_view.as_ref() {
                    self.frame_generation.record_real(&mut encoder, view);
                }
                present_generated
            }
            None => false,
        };
        let timestamps = self
            .gpu_timer
            .as_mut()
            .and_then(|timer| timer.resolve(&self.device, &mut encoder));
        let drawn_scale = self.dynamic.scale();
        if let (true, Some(timer), Some(scale)) =
            (frame_timed, self.dynamic.timer.as_mut(), drawn_scale)
        {
            timer.finish(&self.device, &mut encoder, scale);
        }
        {
            // The groups' command buffers in declaration order, RTX Mega Geometry's raw one
            // among them where it was spliced, then the frame's end.
            ackee_core::profile_scope!("render submit");
            let presenter = self.real_presenter.as_ref().filter(|_| late);
            let commands = recorded.commands.into_iter().chain([encoder.finish()]);
            schedule.submit(&self.device, &self.queue, presenter, commands.collect());
            schedule.finish_frame(&self.device, &self.queue);
            self.copy_schedule = schedule;
        }
        if let Some(rays) = self.cluster_rays.as_mut() {
            rays.submitted(&self.queue);
        }
        if let Some(scene) = self.ray_scene.as_mut() {
            scene.submitted(&self.queue);
        }
        if let Some(timer) = self.dynamic.timer.as_mut() {
            timer.submitted();
        }
        // A frame time source standing in for the GPU's is asked about the frame just drawn.
        if let (Some(scale), Some(source)) = (drawn_scale, self.dynamic.source.as_mut()) {
            let ms = source([self.width, self.height]);
            self.dynamic.injected.push((scale, ms));
        }
        if let Some(meshlets) = self
            .meshlets
            .as_mut()
            .filter(|_| !self.meshlet_frame.is_empty())
        {
            meshlets.start_readback();
        }
        if let Some(culler) = self
            .virtual_culler
            .as_mut()
            .filter(|_| !self.virtual_frame.is_empty())
        {
            culler.start_readback();
        }
        self.precipitation.start_occlusion_readback();
        if let Some(ring) = self.texture_feedback.as_ref() {
            ring.submitted();
        }
        if let (Some(timer), Some(timestamps)) = (self.gpu_timer.as_mut(), timestamps) {
            timer.submitted(timestamps, self.profiler_frame);
        }
        drop(surface_view);
        let presented = match surface_texture {
            Some(texture) => {
                let presented = self.present(texture, generated);
                self.frame_generation
                    .set_pending(generated && presented.is_ok());
                presented
            }
            None => Ok(()),
        };
        // A render thread's generating frame acquires, generates and presents now.
        let presented = match generation_frame.filter(|_| late) {
            Some(frame) => {
                presented.and(self.present_generated_late(frame, motion_targets.is_some()))
            }
            None => presented,
        };
        // Whatever ran the pre-pass wants motion vectors, and a motion vector is the
        // difference between this frame's transforms and the last one's -- so the history is
        // kept for the pre-pass, not for TAA. Before the camera effects, TAA was the only
        // thing that asked, which is why this used to be inside the `taa` branch.
        if pre_pass {
            let history = &mut self.screen_space.history;
            history.models.clear();
            history.joints.clear();
            // Which eight shapes each vertex-path draw wore, keyed by draw rather than by
            // entity: a head and its lashes choose different eights from the same weights.
            history.morphs = morph_history;
            for draw in &forward {
                if let Some(entity) = draw.entity {
                    history.models.insert(entity, draw.model);
                }
            }
            for &(entity, model) in &virtual_placed {
                if let Some(entity) = entity {
                    history.models.insert(entity, model);
                }
            }
            for (entity, _, renderer, ..) in &skinned {
                if let Some(entity) = entity {
                    // Keyed by entity, not by draw: the palette is the entity's, and every
                    // primitive of the model is posed by the same one.
                    history.joints.insert(*entity, renderer.joints.clone());
                }
            }
            history.view_proj = Some(view_proj);
        }
        if taa {
            self.screen_space.finish_taa_frame();
        } else if upscaling {
            self.screen_space.advance_frame();
        }
        if reflections.is_some() {
            // The copy above is in this frame's commands, so from here on there is a previous
            // frame to march.
            self.screen_space.set_colour_valid();
        }
        self.ray_reconstructed = ray_reconstruction;
        if let Some(traced) = self.ray_reflections.as_mut() {
            if traced_reflections && !ray_reconstruction {
                traced.set_history_valid();
            } else if ray_reconstruction {
                // One Ray Reconstruction denoised left the history where it was, so the next
                // frame the engine's denoiser runs on starts over rather than reprojecting it.
                // The camera stays: the next frame's reflection motion, which Ray
                // Reconstruction reads, is measured from it.
                traced.forget_denoised_history();
            } else {
                // A frame that traced nothing leaves a history of another camera and another
                // scene.
                traced.reset_history();
            }
        }
        presented
    }
}

impl Renderer {
    /// Reads the last rendered frame back from an offscreen renderer, blocking until the GPU
    /// finishes.
    pub fn read_pixels(&self) -> Result<ImageData, RenderError> {
        let Target::Offscreen { texture, .. } = &self.frame.sync().target else {
            return Err(RenderError::NotOffscreen);
        };
        read_texture(&self.frame.sync().device, &self.frame.sync().queue, texture)
    }
}

impl RenderFrame {
    /// Builds bind group 3 for one morphing mesh, unless it is already cached.
    ///
    /// Per mesh, because it holds the mesh's own delta texture; cached, because that texture
    /// never changes. What does change -- which character, which expression -- is a dynamic
    /// offset on the palette and on the pairs, which is what a dynamic offset is for. The whole
    /// cache is dropped whenever a buffer under it is replaced or the tier moves the layouts.
    fn ensure_morph_group(&mut self, mesh: Handle<GpuMesh>, skinned: bool) {
        let key = (mesh.to_bits(), skinned);
        if self.morph_groups.contains_key(&key) {
            return;
        }
        let Some(table) = self.drawn.meshes.get(mesh).and_then(GpuMesh::vertex_morphs) else {
            return;
        };
        let mut entries = Vec::with_capacity(3);
        if skinned {
            entries.push(wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: &self.skin_buffer,
                    offset: 0,
                    size: wgpu::BufferSize::new(self.skin_window),
                }),
            });
        }
        entries.push(wgpu::BindGroupEntry {
            binding: 1,
            resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                buffer: &self.morph_pairs.buffer,
                offset: 0,
                size: wgpu::BufferSize::new(crate::morphs::MORPH_PAIRS_BYTES),
            }),
        });
        entries.push(wgpu::BindGroupEntry {
            binding: 2,
            resource: wgpu::BindingResource::TextureView(&table.view),
        });
        let group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ackee morph group"),
            layout: &self.morph_layouts[usize::from(skinned)],
            entries: &entries,
        });
        self.morph_groups.insert(key, group);
    }
}

impl Renderer {
    /// Whether skinned meshes are drawn from the copies the skinning pass poses, or skinned
    /// again in every vertex shader that draws them.
    ///
    /// On by default where there is an arena to pose into; `ACKEE_GPU_SKINNING=off` starts it
    /// off. The two paths draw the same character, which is the point of being able to ask for
    /// either: the tests render a scene both ways and compare.
    pub fn set_gpu_skinning(&mut self, on: bool) {
        self.frame.sync_mut().gpu_skinning = on;
    }

    pub fn gpu_skinning(&self) -> bool {
        self.frame.sync().gpu_skinning
            && self.frame.sync().skinning.is_some()
            && self.frame.sync().skin_storage
    }

    /// Splits the skinning pass's dispatches at `limit` copies rather than at its own bound.
    /// A limit of one is a dispatch per character, which is what a crowd is compared against.
    #[doc(hidden)]
    pub fn set_skinning_group_limit(&mut self, limit: u32) {
        if let Some(pass) = self.frame.sync_mut().skinning.as_mut() {
            pass.set_group_limit(limit);
        }
    }

    /// The posed positions of one draw, read back out of the geometry arena.
    ///
    /// `slot` names the draw within the model the way [`crate::skinning::posed_slot`] packs it:
    /// primitive zero of level zero is 0. `None` where the entity has no copy — an unskinned
    /// mesh, the Downlevel tier, or a draw nothing asked for this frame.
    ///
    /// It waits for the GPU, which is why it is here for the tests and not for a game: a frame
    /// that reads its own geometry back has given up its pipelining. The tests use it to check
    /// what the skinning pass wrote against what the arithmetic says it should have, which a
    /// picture of a character can only hint at.
    #[doc(hidden)]
    #[cfg(not(target_arch = "wasm32"))]
    pub fn read_posed_positions(&self, entity: Entity, slot: u32) -> Option<Vec<Vec3>> {
        let range = self
            .frame
            .sync()
            .skinning
            .as_ref()?
            .posed_range((entity, slot))?;
        let arena = self.frame.sync().geometry.as_ref()?;
        let stride = crate::geometry::ARENA_VERTEX_STRIDE;
        let bytes = u64::from(range.vertex_count) * stride;
        let staging = self
            .frame
            .sync()
            .device
            .create_buffer(&wgpu::BufferDescriptor {
                label: Some("ackee posed readback"),
                size: bytes,
                usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
        let mut encoder =
            self.frame
                .sync()
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("ackee posed readback"),
                });
        encoder.copy_buffer_to_buffer(
            arena.vertex_buffer(),
            u64::from(range.current) * stride,
            &staging,
            0,
            bytes,
        );
        self.frame.sync().queue.submit([encoder.finish()]);
        staging.slice(..).map_async(wgpu::MapMode::Read, |_| {});
        self.frame
            .sync()
            .device
            .poll(wgpu::PollType::wait_indefinitely())
            .ok()?;
        let view = staging.slice(..).get_mapped_range().ok()?;
        let floats: &[f32] = bytemuck::cast_slice(&view);
        let positions = floats
            .as_chunks::<{ crate::geometry::ARENA_VERTEX_FLOATS as usize }>()
            .0
            .iter()
            .map(|vertex| Vec3::new(vertex[0], vertex[1], vertex[2]))
            .collect();
        drop(view);
        staging.unmap();
        Some(positions)
    }

    /// The index run every terrain tile's ray-traced grid shares, read back out of the
    /// geometry arena. `None` before a traced frame has met a terrain tile.
    ///
    /// It waits for the GPU and is here for the tests: the run is shared by every tile and
    /// written once, so a test checks that nothing else in the arena has written over it.
    #[doc(hidden)]
    #[cfg(not(target_arch = "wasm32"))]
    pub fn read_ray_terrain_indices(&self) -> Option<Vec<u32>> {
        let range = self.frame.sync().ray_scene.as_ref()?.terrain_indices()?;
        let arena = self.frame.sync().geometry.as_ref()?;
        let bytes = u64::from(range.index_count) * 4;
        let staging = self
            .frame
            .sync()
            .device
            .create_buffer(&wgpu::BufferDescriptor {
                label: Some("ackee terrain index readback"),
                size: bytes,
                usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
        let mut encoder =
            self.frame
                .sync()
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("ackee terrain index readback"),
                });
        encoder.copy_buffer_to_buffer(
            arena.index_buffer(),
            u64::from(range.index_offset) * 4,
            &staging,
            0,
            bytes,
        );
        self.frame.sync().queue.submit([encoder.finish()]);
        staging.slice(..).map_async(wgpu::MapMode::Read, |_| {});
        self.frame
            .sync()
            .device
            .poll(wgpu::PollType::wait_indefinitely())
            .ok()?;
        let view = staging.slice(..).get_mapped_range().ok()?;
        let indices = bytemuck::cast_slice::<u8, u32>(&view).to_vec();
        drop(view);
        staging.unmap();
        Some(indices)
    }

    /// Traces `rays` against the ray scene the last frame built, through the functions every
    /// traced pass uses (`ray_trace` and `ray_hit_surface` in `common/ray_scene.wgsl`), and
    /// reads back what each met: the distance, the object, the triangle and its geometry index,
    /// and the hit point and face normal worked out from the triangle's own vertices. `None`
    /// where the renderer does not trace or no frame has built the scene yet. For tests and
    /// tools; it waits for the GPU, and a pipelined renderer is taken back first.
    #[doc(hidden)]
    #[cfg(not(target_arch = "wasm32"))]
    pub fn trace_rays(
        &mut self,
        rays: &[crate::mega_geometry::Ray],
    ) -> Option<Vec<crate::mega_geometry::TracedHit>> {
        if rays.is_empty() {
            return Some(Vec::new());
        }
        let textures = self.assets.textures.clone();
        let white = self.assets.white_texture;
        self.frame.sync_mut().trace_rays(rays, &textures, white)
    }

    /// Where one entity's hair guides ended up, in world space, after the last frame.
    ///
    /// The Full tier steps the guides in a compute pass and nothing else reads them back, so
    /// this is how a test compares the GPU simulation against `ackee_anim`'s CPU one. `None`
    /// where the groom was not drawn, or where nothing is moving its guides at all.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn read_hair_guides(&self, entity: Entity) -> Option<Vec<Vec3>> {
        let (buffer, bytes) = self.frame.sync().hair.guide_buffer(entity)?;
        let staging = self
            .frame
            .sync()
            .device
            .create_buffer(&wgpu::BufferDescriptor {
                label: Some("ackee hair readback"),
                size: bytes,
                usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
        let mut encoder =
            self.frame
                .sync()
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("ackee hair readback"),
                });
        encoder.copy_buffer_to_buffer(buffer, 0, &staging, 0, bytes);
        self.frame.sync().queue.submit([encoder.finish()]);
        staging.slice(..).map_async(wgpu::MapMode::Read, |_| {});
        self.frame
            .sync()
            .device
            .poll(wgpu::PollType::wait_indefinitely())
            .ok()?;
        let view = staging.slice(..).get_mapped_range().ok()?;
        let floats: &[f32] = bytemuck::cast_slice(&view);
        // The buffer holds a `vec4` per point, because that is what a storage array of
        // positions is aligned to.
        let points = floats
            .as_chunks::<4>()
            .0
            .iter()
            .map(|point| Vec3::new(point[0], point[1], point[2]))
            .collect();
        drop(view);
        staging.unmap();
        Some(points)
    }

    /// Like [`Renderer::read_pixels`], without blocking: poll or await the result (from a
    /// later frame, say). Required in browsers, where the main thread can't wait for the GPU.
    pub fn read_pixels_async(&self) -> Result<Readback, RenderError> {
        let Target::Offscreen { texture, .. } = &self.frame.sync().target else {
            return Err(RenderError::NotOffscreen);
        };
        Ok(read_texture_async(
            &self.frame.sync().device,
            &self.frame.sync().queue,
            texture,
        ))
    }
}

/// A texture copy on its way back from the GPU. Resolves to the pixels.
///
/// Each poll gives the device a chance to finish the copy without blocking and asks to be
/// polled again until it has, so it works with any executor, or polled once per frame.
pub struct Readback {
    device: wgpu::Device,
    buffer: wgpu::Buffer,
    mapped: std::sync::Arc<std::sync::Mutex<Option<Result<(), wgpu::BufferAsyncError>>>>,
    width: u32,
    height: u32,
    padded: u32,
}

impl std::fmt::Debug for Readback {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Readback")
            .field("size", &(self.width, self.height))
            .finish_non_exhaustive()
    }
}

impl std::future::Future for Readback {
    type Output = Result<ImageData, RenderError>;

    fn poll(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Self::Output> {
        let taken = || self.mapped.lock().unwrap_or_else(|e| e.into_inner()).take();
        let mut state = taken();
        if state.is_none() {
            // Runs the map callback if the copy is done; never blocks.
            if let Err(e) = self.device.poll(wgpu::PollType::Poll) {
                return std::task::Poll::Ready(Err(RenderError::Readback(e.to_string())));
            }
            state = taken();
        }
        match state {
            None => {
                cx.waker().wake_by_ref();
                std::task::Poll::Pending
            }
            Some(Err(e)) => std::task::Poll::Ready(Err(RenderError::Readback(e.to_string()))),
            Some(Ok(())) => std::task::Poll::Ready(self.copy_out()),
        }
    }
}

impl Readback {
    /// The pixels if the copy has finished (or its error), without waiting.
    #[cfg(not(target_arch = "wasm32"))]
    fn try_take(&self) -> Option<Result<ImageData, RenderError>> {
        let state = self
            .mapped
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()?;
        Some(match state {
            Ok(()) => self.copy_out(),
            Err(e) => Err(RenderError::Readback(e.to_string())),
        })
    }

    fn copy_out(&self) -> Result<ImageData, RenderError> {
        let unpadded = self.width * 4;
        let mapped = self
            .buffer
            .get_mapped_range(..)
            .map_err(|e| RenderError::Readback(e.to_string()))?;
        let mut rgba8 = Vec::with_capacity((unpadded * self.height) as usize);
        for row in mapped.chunks_exact(self.padded as usize) {
            rgba8.extend_from_slice(&row[..unpadded as usize]);
        }
        drop(mapped);
        self.buffer.unmap();
        Ok(ImageData {
            width: self.width,
            height: self.height,
            rgba8,
        })
    }
}

/// Starts copying an RGBA8 texture (created with `COPY_SRC`) back to the CPU.
pub fn read_texture_async(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
) -> Readback {
    let size = texture.size();
    let (width, height) = (size.width, size.height);
    let unpadded = width * 4;
    let padded =
        unpadded.div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("ackee readback"),
        size: u64::from(padded * height),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("ackee readback"),
    });
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(padded),
                rows_per_image: None,
            },
        },
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    );
    queue.submit([encoder.finish()]);
    let mapped = std::sync::Arc::new(std::sync::Mutex::new(None));
    let slot = std::sync::Arc::clone(&mapped);
    buffer.map_async(wgpu::MapMode::Read, .., move |result| {
        *slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(result);
    });
    Readback {
        device: device.clone(),
        buffer,
        mapped,
        width,
        height,
        padded,
    }
}

/// Reads an RGBA8 texture (created with `COPY_SRC`) back to the CPU, blocking until the GPU
/// finishes (for tests, screenshots and tools; not available in browsers).
pub fn read_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
) -> Result<ImageData, RenderError> {
    #[cfg(target_arch = "wasm32")]
    {
        let readback = read_texture_async(device, queue, texture);
        pollster::block_on(readback)
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        // Wait in slices with a deadline instead of indefinitely. Local CI has twice seen a
        // readback whose map callback never arrived, which used to spin forever; now it is
        // copied again once, and then reported.
        for attempt in 0..2 {
            let readback = read_texture_async(device, queue, texture);
            let deadline = std::time::Instant::now() + READBACK_TIMEOUT;
            loop {
                match device.poll(wgpu::PollType::Wait {
                    submission_index: None,
                    timeout: Some(std::time::Duration::from_millis(100)),
                }) {
                    Ok(_) | Err(wgpu::PollError::Timeout) => {}
                    Err(e) => return Err(RenderError::Readback(e.to_string())),
                }
                if let Some(result) = readback.try_take() {
                    return result;
                }
                if std::time::Instant::now() >= deadline {
                    break;
                }
            }
            ackee_core::log::warn!(
                attempt,
                "a frame readback didn't finish in time; copying again"
            );
        }
        Err(RenderError::Readback(format!(
            "the GPU didn't finish reading back the frame within {} s, twice",
            READBACK_TIMEOUT.as_secs()
        )))
    }
}

/// The most the device is asked to allow in one buffer and one storage binding: 2 GiB, or what
/// the adapter has where that is less. See [`request_device`].
const LARGE_BUFFER: u64 = 1 << 31;

/// The WebGPU-class storage binding every device has: what the passes that size themselves
/// from the binding limit go on sizing themselves from now that the device is asked for more
/// (the arena alone takes the larger figure), so what they draw does not change with it.
pub(crate) const CLASSIC_STORAGE_BINDING: u64 = 128 << 20;

/// How long a blocking readback waits for the GPU before giving up on that copy.
#[cfg(not(target_arch = "wasm32"))]
const READBACK_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(20);

async fn request_adapter(
    instance: &wgpu::Instance,
    surface: Option<&wgpu::Surface<'_>>,
) -> Result<wgpu::Adapter, RenderError> {
    let options = |force_fallback_adapter| wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        force_fallback_adapter,
        compatible_surface: surface,
        apply_limit_buckets: false,
    };
    match instance.request_adapter(&options(false)).await {
        Ok(adapter) => Ok(adapter),
        Err(error) => {
            tracing::warn!(%error, "no hardware adapter; trying a software fallback adapter");
            instance
                .request_adapter(&options(true))
                .await
                .map_err(RenderError::NoAdapter)
        }
    }
}

async fn request_device(
    adapter: &wgpu::Adapter,
) -> Result<(wgpu::Device, wgpu::Queue), RenderError> {
    let wanted = wgpu::Features::TEXTURE_COMPRESSION_BC
        // Texture streaming's feedback keeps the forward pass's early depth test with it
        // (`RenderCaps::early_depth_test`).
        | wgpu::Features::SHADER_EARLY_DEPTH_TEST
        | wgpu::Features::INDIRECT_FIRST_INSTANCE
        | wgpu::Features::TIMESTAMP_QUERY
        | wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS
        | wgpu::Features::PIPELINE_CACHE
        | RenderCaps::RAY_QUERY_FEATURES
        | RenderCaps::BINDLESS_FEATURES
        | RenderCaps::MESH_SHADER_FEATURES
        | wgpu::Features::EXTENDED_ACCELERATION_STRUCTURE_VERTEX_FORMATS;
    let features = adapter.features() & wanted;
    // Ray queries and bindless materials go together: the geometry arena is what a BLAS is
    // built from and the material table is what a hit reads, so half of the pair is no use.
    // Asking for neither on an adapter that has only one keeps the device as it was.
    let traced = features.contains(RenderCaps::RAY_QUERY_FEATURES)
        && features.contains(RenderCaps::BINDLESS_FEATURES)
        && !RenderCaps::ray_tracing_forced_off();
    let features = if traced {
        features
    } else {
        features
            - RenderCaps::RAY_QUERY_FEATURES
            - RenderCaps::BINDLESS_FEATURES
            - wgpu::Features::EXTENDED_ACCELERATION_STRUCTURE_VERTEX_FORMATS
    };
    // Mesh shaders come with limits of their own, all of which default to zero and would
    // refuse every mesh pipeline. Only ask for them on an adapter whose own limits reach
    // wgpu's recommended minimums: below those the pipeline compiles and is not worth having,
    // and the compute path draws the same frame.
    let mesh_shaders = features.contains(RenderCaps::MESH_SHADER_FEATURES)
        && RenderCaps::mesh_shader_limits(&adapter.limits())
        && !RenderCaps::mesh_shaders_forced_off();
    let features = if mesh_shaders {
        features
    } else {
        features - RenderCaps::MESH_SHADER_FEATURES
    };
    let mut limits = wgpu::Limits::downlevel_defaults().using_resolution(adapter.limits());
    if mesh_shaders {
        limits = limits.using_recommended_minimum_mesh_shader_values();
        // The workgroup counts a draw may launch are the adapter's, not the minimum's: the
        // minimum is Metal's 1,024 a dimension and in all, and a mesh draw launches a workgroup
        // per meshlet or cluster — a virtual geometry bin is tens of thousands of them. Taking
        // the adapter's (D3D12: 65,535 a dimension and 2^22 in all; Vulkan reports the same on
        // NVIDIA and AMD) is what lets the draws be as wide as the hardware is. Never below
        // the minimum, which `mesh_shader_limits` has already checked the adapter reaches.
        let adapter_limits = adapter.limits();
        limits.max_task_workgroup_total_count = limits
            .max_task_workgroup_total_count
            .max(adapter_limits.max_task_workgroup_total_count);
        limits.max_task_workgroups_per_dimension = limits
            .max_task_workgroups_per_dimension
            .max(adapter_limits.max_task_workgroups_per_dimension);
        limits.max_mesh_workgroup_total_count = limits
            .max_mesh_workgroup_total_count
            .max(adapter_limits.max_mesh_workgroup_total_count);
        limits.max_mesh_workgroups_per_dimension = limits
            .max_mesh_workgroups_per_dimension
            .max(adapter_limits.max_mesh_workgroups_per_dimension);
    }
    // Eight storage buffers a stage, which is what the Full tier's own detection insists the
    // adapter has ([`RenderCaps::FULL_STORAGE_BUFFERS`]) and twice the downlevel default the
    // rest of these limits start from. Three passes need them: the meshlet cull binds eight
    // tables at once, a traced frame binds the three cluster buffers beside the ray scene's
    // four, and the pre-pass's *vertex* stage binds four — the objects and their previous
    // matrices, and a skinned draw's joint palette and its previous one, which are storage
    // blocks on this tier because a skeleton-long palette fits no uniform block. The
    // pipeline layouts stay inside the four dynamic storage bindings
    // `max_dynamic_storage_buffers_per_pipeline_layout` promises: the pre-pass uses two of
    // them, the forward and shadow passes one. Asked for unconditionally rather than beside one
    // of those features, because `RenderCaps` decides both from the *adapter* — a device built
    // to the downlevel default while the caps say Full is a validation error waiting for the
    // first frame that culls, which is what it was. An adapter that has only four (WebGL2, GL)
    // keeps four and is the Downlevel tier, which binds none of them.
    //
    // Sixteen where the adapter has them (every desktop GPU of the Full tier): texture
    // streaming's feedback buffer is a ninth in the fragment stage of every material pass,
    // beside the visibility resolve's eight (Phase 28i). An adapter with eight keeps eight and
    // does not stream.
    // `Renderer::trace_rays` binds ten (the frame's group and the scene's beside its own two;
    // Phase 28h's tests count candidates through it), which sixteen covers.
    limits.max_storage_buffers_per_shader_stage = limits.max_storage_buffers_per_shader_stage.max(
        adapter
            .limits()
            .max_storage_buffers_per_shader_stage
            .min(16),
    );
    // Seven colour targets and 44 bytes of them a sample for the pre-pass that also writes
    // DLSS Ray Reconstruction's guides (`ray_reconstruction.rs`), where the downlevel defaults
    // are four and 32. Raised to what the adapter offers, up to eight and 64: an adapter with
    // less keeps what it has, and never draws with Ray Reconstruction.
    limits.max_color_attachments = limits
        .max_color_attachments
        .max(adapter.limits().max_color_attachments.min(8));
    limits.max_color_attachment_bytes_per_sample =
        limits.max_color_attachment_bytes_per_sample.max(
            adapter
                .limits()
                .max_color_attachment_bytes_per_sample
                .min(64),
        );
    if traced {
        // The acceleration-structure and binding-array limits default to zero, which would
        // refuse every BLAS and every texture array: take the adapter's.
        let adapter_limits = adapter.limits();
        limits.max_blas_primitive_count = adapter_limits.max_blas_primitive_count;
        limits.max_blas_geometry_count = adapter_limits.max_blas_geometry_count;
        limits.max_tlas_instance_count = adapter_limits.max_tlas_instance_count;
        limits.max_acceleration_structures_per_shader_stage =
            adapter_limits.max_acceleration_structures_per_shader_stage;
        limits.max_buffers_and_acceleration_structures_per_shader_stage = adapter_limits
            .max_buffers_and_acceleration_structures_per_shader_stage
            .max(limits.max_buffers_and_acceleration_structures_per_shader_stage);
        // The whole binding-array limit, which is hundreds of thousands on desktop drivers:
        // the bindless table starts at 4,096 and grows toward it only as a scene's textures
        // need (`ray_scene::bindless_texture_limit`), so asking for all of it costs nothing
        // until a scene uses it. The TLAS limit above is the whole of the adapter's for the
        // same reason.
        limits.max_binding_array_elements_per_shader_stage =
            adapter_limits.max_binding_array_elements_per_shader_stage;
    }
    // The geometry arena's buffers (ADR 0065's "Large arenas"): a second copy of every static
    // mesh, 56 bytes a vertex, which a painted level of millions of vertices takes past the
    // WebGPU-class 256 MiB buffer and 128 MiB storage binding the limits above start from.
    // The adapter's own are asked for, up to 2 GiB (D3D12 reports 2 GiB less a byte, Vulkan on
    // desktop GPUs far more). Only the arena sizes itself from them: the passes that used to
    // read the binding limit -- the fog shafts' tile lists, the ray scene's instance budget,
    // virtual geometry's page pool -- keep the WebGPU-class figure ([`CLASSIC_STORAGE_BINDING`])
    // so every frame they draw is the frame it was, and past the arena's own ceiling a mesh
    // draws from its own buffers without a second copy (`geometry.rs`).
    let adapter_limits = adapter.limits();
    limits.max_buffer_size = limits
        .max_buffer_size
        .max(adapter_limits.max_buffer_size.min(LARGE_BUFFER));
    limits.max_storage_buffer_binding_size = limits.max_storage_buffer_binding_size.max(
        adapter_limits
            .max_storage_buffer_binding_size
            .min(LARGE_BUFFER),
    );
    // The WebGPU-class guarantee is sixteen sampled textures a stage, and the forward pass is
    // past it: twenty-two in the frame group on the Full tier, eight in the material group
    // once a material can have layers over its base slab, and eleven more in virtual
    // geometry's own group. Every device that runs the Full tier has far more -- the guarantee
    // is a floor, not a ceiling -- so the limit is raised to what the adapter offers, up to
    // what the widest pipeline can use.
    //
    // Forty-eight, not thirty-two. Thirty-two was exactly what the widest pipeline (`virtual
    // resolve`, which binds the frame group and virtual geometry's) needed until 21h put the
    // cloud shadow map in the frame group, and a ceiling that is exactly the current answer is
    // a ceiling that fails the next time anything is added. The Downlevel tier's sixteen is
    // the budget that is genuinely spent, and `tests/binding_budget.rs` is where it is counted.
    limits.max_sampled_textures_per_shader_stage =
        limits.max_sampled_textures_per_shader_stage.max(
            adapter
                .limits()
                .max_sampled_textures_per_shader_stage
                .min(48),
        );
    // wgpu gates its `EXPERIMENTAL_*` features behind a token the caller constructs unsafely,
    // as an acknowledgement that the implementation may still have soundness bugs. Ray queries
    // are one of them; the token permits asking for them and nothing else.
    // SAFETY: the acknowledgement this token stands for. Ray tracing and mesh shaders are the
    // two the engine opts into knowingly ([ADR 0033](../../../docs/adr/0033-ray-scene.md) and
    // [ADR 0035](../../../docs/adr/0035-gpu-driven-meshlets.md)), and either can be turned off
    // (`ACKEE_RAY_TRACING=off`, `ACKEE_MESH_SHADERS=off`); no other one is requested.
    let experimental_features = unsafe { wgpu::ExperimentalFeatures::enabled() };
    let descriptor = wgpu::DeviceDescriptor {
        label: Some("ackee device"),
        required_features: features,
        required_limits: limits,
        experimental_features,
        ..Default::default()
    };
    // RTX Mega Geometry's extensions and opacity micromaps' (with NGX's beside them) where they
    // were asked for and the adapter has them (crate::vulkan_device).
    #[cfg(windows)]
    {
        let mut wanted = crate::vulkan_device::Wanted::default();
        let mut raised = descriptor.clone();
        if let Some((partitioned, limits)) = crate::mega_geometry::wanted(adapter, &descriptor) {
            wanted.clusters = true;
            wanted.partitioned = partitioned;
            raised.required_limits = limits;
        }
        wanted.micromaps = traced
            && crate::opacity_micromap::asked_for()
            && adapter.get_info().backend == wgpu::Backend::Vulkan
            && crate::vulkan_device::offers_micromaps(adapter)
                .inspect_err(|reason| {
                    tracing::info!(%reason, "opacity micromaps were asked for; the device is made without them");
                })
                .is_ok();
        if let Some(device) = crate::vulkan_device::request_device(adapter, &raised, wanted) {
            return Ok(device);
        }
    }
    // The same device with NGX's Vulkan extensions added, where DLSS can run on it; the plain
    // one everywhere else, and wherever that fails.
    if let Some(device) = crate::dlss_device::request_device(adapter, &descriptor) {
        return Ok(device);
    }
    adapter
        .request_device(&descriptor)
        .await
        .map_err(RenderError::RequestDevice)
}

/// Whether a mesh at `model` with local `bounds` comes within `distance` of `camera`. The
/// test is on the bounding sphere of the transformed box, so a long wall still joins the ray
/// scene while one end of it is in range.
fn within_ray_distance(model: &Mat4, bounds: &Aabb, camera: Vec3, distance: f32) -> bool {
    let centre = (bounds.min + bounds.max) * 0.5;
    let extents = (bounds.max - bounds.min) * 0.5;
    let world_centre = model.transform_point3(centre);
    // The scale the model puts on each axis, so a scaled mesh keeps its real size.
    let scale = Vec3::new(
        model.x_axis.truncate().length(),
        model.y_axis.truncate().length(),
        model.z_axis.truncate().length(),
    );
    let radius = (extents * scale).length();
    world_centre.distance(camera) <= distance + radius
}

/// How far rendering is between the last two fixed steps (only used for `Interpolated`).
fn interpolation_alpha(world: &World) -> f32 {
    world
        .resource::<ackee_core::FixedTime>()
        .map_or(1.0, ackee_core::FixedTime::alpha)
}

fn create_offscreen_target(
    device: &wgpu::Device,
    width: u32,
    height: u32,
) -> (wgpu::Texture, wgpu::TextureView) {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("ackee offscreen color"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: OFFSCREEN_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    let view = texture.create_view(&Default::default());
    (texture, view)
}

/// Whether a texture of this size can be created at all: `max_texture_dimension_2d` is a square
/// limit, so it is the larger side that decides.
fn fits_texture_limit(width: u32, height: u32, limit: u32) -> bool {
    width <= limit && height <= limit
}

/// A mip level's size, the way the graphics APIs round it: halved each level, never below one.
fn mip_size(width: u32, height: u32, level: usize) -> (u32, u32) {
    let shift = u32::try_from(level).unwrap_or(u32::MAX).min(31);
    ((width >> shift).max(1), (height >> shift).max(1))
}

/// How many of a mip chain's top levels a device of this limit cannot hold.
///
/// Dropping a level is what makes an oversized cooked texture usable: level one is half the
/// size and already in the file, so the map arrives at the resolution the device allows instead
/// of the upload failing. The answer never takes the whole chain -- a texture has to have at
/// least one level -- so a chain that stops short of a level that fits says so by leaving one
/// too large, which the caller sees and shrinks another way.
fn levels_over_limit(width: u32, height: u32, levels: usize, limit: u32) -> usize {
    let mut dropped = 0;
    while dropped + 1 < levels.max(1) {
        let (w, h) = mip_size(width, height, dropped);
        if fits_texture_limit(w, h, limit) {
            break;
        }
        dropped += 1;
    }
    dropped
}

/// The image, halved (averaging each 2x2 block) until both sides fit `limit`.
fn downsample_to_fit(image: &ImageData, space: ColorSpace, limit: u32) -> ImageData {
    let mut fitted = image.downsample(space);
    // A 1x1 image downsamples to itself, so a limit of zero would never be reached: stop when
    // there is nothing left to halve, which no real device ever gets to.
    while !fits_texture_limit(fitted.width, fitted.height, limit)
        && (fitted.width > 1 || fitted.height > 1)
    {
        fitted = fitted.downsample(space);
    }
    fitted
}

/// The smallest palette binding a shader declares. The Full tier's palette is a runtime-sized
/// storage array, which asks for one matrix; a WebGL2-class device reads a fixed uniform block,
/// and sixteen kilobytes -- all such a device promises -- rounds down to
/// [`MAX_JOINTS_DOWNLEVEL`] matrices once the rest of the group has had its share.
pub(crate) fn palette_min_bytes(storage: bool) -> u64 {
    if storage {
        64
    } else {
        (MAX_JOINTS_DOWNLEVEL * 64) as u64
    }
}

/// The window a Full-tier palette binding starts at: the 256 matrices every block was before
/// Phase 25. A frame whose characters all fit it binds exactly the range it always did, and a
/// rig past it widens the window for everyone (by powers of two, so a crowd of ever so slightly
/// larger rigs does not rebuild the groups every frame).
const PALETTE_MIN_WINDOW: u64 = 256 * 64;

/// Where each block of joint matrices sits in the frame's skin buffer, and how much of the
/// buffer one binding of it sees.
///
/// A palette used to be a fixed 256-matrix block at a fixed stride, so a character with twelve
/// joints paid for 256 of them, twice (the previous frame's for motion vectors), and one with
/// 300 could not be drawn at all. Now the blocks are packed: each as long as its own skeleton,
/// rounded up to the offset alignment, and bound at a dynamic offset with a window as long as
/// the frame's longest. The window runs on past a short block into the next one's matrices,
/// which no vertex reads -- a vertex names joints of its own skeleton -- and the buffer carries
/// one window of slack at the end so that the last block's binding fits too.
///
/// On a WebGL2-class device every block is the uniform block's [`MAX_JOINTS_DOWNLEVEL`]
/// matrices whatever the skeleton, because that is the only binding such a device has; a rig
/// larger than that is drawn there by skin sections, each with a block of its own.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct PaletteLayout {
    /// Each block's first byte.
    pub offsets: Vec<u64>,
    /// Bytes one binding sees.
    pub window: u64,
    /// Bytes the buffer must hold: every block, and a window of slack after the last.
    pub bytes: u64,
}

impl PaletteLayout {
    /// Packs blocks of `joints` matrices each. `window` is the window already bound, which the
    /// layout keeps unless a block needs a wider one.
    pub fn new(
        storage: bool,
        alignment: u64,
        window: u64,
        joints: impl IntoIterator<Item = usize>,
    ) -> Self {
        let mut offsets = Vec::new();
        let mut end = 0;
        let mut widest = if storage {
            window.max(PALETTE_MIN_WINDOW)
        } else {
            palette_min_bytes(false)
        };
        for count in joints {
            let block = if storage {
                (count.max(1) as u64 * 64).div_ceil(alignment) * alignment
            } else {
                palette_min_bytes(false).div_ceil(alignment) * alignment
            };
            if storage && block > widest {
                widest = block.next_power_of_two();
            }
            offsets.push(end);
            end += block;
        }
        Self {
            offsets,
            window: widest,
            bytes: end + widest,
        }
    }

    /// Matrices a block at `index` has room for.
    pub fn joints(&self, index: usize) -> usize {
        let end = self
            .offsets
            .get(index + 1)
            .copied()
            .unwrap_or(self.bytes - self.window);
        ((end - self.offsets[index]) / 64) as usize
    }
}

/// The alignment a palette's dynamic offset has to keep.
///
/// Both kinds, so that nothing between here and the draw has to know which one is bound: the
/// offset has to suit a uniform *and* a storage binding, since the tier can move under a
/// running renderer.
fn palette_alignment(device: &wgpu::Device) -> u64 {
    let limits = device.limits();
    u64::from(
        limits
            .min_uniform_buffer_offset_alignment
            .max(limits.min_storage_buffer_offset_alignment),
    )
}

/// Bind group 3: one character's joint palette, at a dynamic offset.
fn create_skin_layout(device: &wgpu::Device, storage: bool) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("ackee skin layout"),
        entries: &[wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::VERTEX,
            ty: wgpu::BindingType::Buffer {
                ty: skin_binding_type(storage),
                has_dynamic_offset: true,
                min_binding_size: wgpu::BufferSize::new(palette_min_bytes(storage)),
            },
            count: None,
        }],
    })
}

/// Bind group 3 for a morphing draw on the vertex path: `[unskinned, skinned]`.
///
/// A WebGL2-class device promises four bind groups and the forward pass binds all four, so the
/// delta texture has nowhere to go but the group the palette is already in. That makes the
/// group per mesh; a mesh with no blendshapes goes on binding the frame-wide one it always did,
/// against the layout it always did, which is what keeps its pipelines exactly as they were.
fn create_morph_layouts(device: &wgpu::Device, storage: bool) -> [wgpu::BindGroupLayout; 2] {
    [false, true].map(|skinned| {
        device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ackee morph layout"),
            entries: &crate::morphs::morph_layout_entries(storage, skinned),
        })
    })
}

/// How a palette is read on a tier: a read-only storage block where there are storage buffers
/// in the vertex stage, a uniform block where there are not.
pub(crate) fn skin_binding_type(storage: bool) -> wgpu::BufferBindingType {
    if storage {
        wgpu::BufferBindingType::Storage { read_only: true }
    } else {
        wgpu::BufferBindingType::Uniform
    }
}

/// What a buffer of joint palettes is used as on a tier.
pub(crate) fn skin_buffer_usage(storage: bool) -> wgpu::BufferUsages {
    let kind = if storage {
        wgpu::BufferUsages::STORAGE
    } else {
        wgpu::BufferUsages::UNIFORM
    };
    kind | wgpu::BufferUsages::COPY_DST
}

/// The frame's palettes, `bytes` long, and the group that binds `window` of them at a time.
fn create_skin_buffer(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    storage: bool,
    bytes: u64,
    window: u64,
) -> (wgpu::Buffer, wgpu::BindGroup) {
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("ackee skin palettes"),
        size: bytes,
        usage: skin_buffer_usage(storage),
        mapped_at_creation: false,
    });
    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("ackee skin bind group"),
        layout,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                buffer: &buffer,
                offset: 0,
                size: wgpu::BufferSize::new(window),
            }),
        }],
    });
    (buffer, bind_group)
}

/// What the depth and motion pre-pass reads from mesh vertex buffers.
fn motion_vertex_layouts() -> MotionVertexLayouts<'static> {
    MotionVertexLayouts {
        vertex_stride: size_of::<Vertex>() as u64,
        position: VERTEX_ATTRIBUTES[0],
        normal: VERTEX_ATTRIBUTES[1],
        uv: VERTEX_ATTRIBUTES[2],
        tangent: VERTEX_ATTRIBUTES[3],
        uv1: VERTEX_ATTRIBUTES[4],
        skin: wgpu::VertexBufferLayout {
            array_stride: size_of::<SkinVertex>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &SKIN_ATTRIBUTES,
        },
    }
}

/// The skin vertex buffer's attributes. Locations 0, 1, 2, 5 and 6 are the mesh's own, so the
/// second set of influences takes the first two free ones after them; 9 is a morphing draw's
/// row, and the third set takes 10 and 11. The Downlevel tier's shaders read only the first two
/// sets, and an attribute the shader does not read costs a WebGL2-class device nothing: twelve
/// declared is within the sixteen it promises.
const SKIN_ATTRIBUTES: [wgpu::VertexAttribute; 6] = wgpu::vertex_attr_array![
    3 => Uint16x4, 4 => Float32x4, 7 => Uint16x4, 8 => Float32x4, 10 => Uint16x4, 11 => Float32x4
];

fn create_indirect_buffer(device: &wgpu::Device, batches: usize) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("ackee indirect draws"),
        size: batches as u64 * 20,
        usage: wgpu::BufferUsages::INDIRECT | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

/// Begins the forward pass over the depth the pre-pass drew (`Renderer::set_depth_reuse`): the
/// colour cleared to `clear`, the depth loaded.
fn begin_forward_pass_over_depth<'e>(
    encoder: &'e mut wgpu::CommandEncoder,
    color: &wgpu::TextureView,
    depth: &wgpu::TextureView,
    clear: wgpu::Color,
) -> wgpu::RenderPass<'e> {
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("ackee forward pass over the pre-pass depth"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: color,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(clear),
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
            view: depth,
            depth_ops: Some(wgpu::Operations {
                load: wgpu::LoadOp::Load,
                store: wgpu::StoreOp::Store,
            }),
            stencil_ops: None,
        }),
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    })
}

/// Begins the forward pass (or, with `clear` at `None`, its continuation over what is already
/// in the targets).
fn begin_forward_pass<'e>(
    encoder: &'e mut wgpu::CommandEncoder,
    label: &str,
    color: &wgpu::TextureView,
    depth: &wgpu::TextureView,
    clear: Option<wgpu::Color>,
) -> wgpu::RenderPass<'e> {
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some(label),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: color,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: clear.map_or(wgpu::LoadOp::Load, wgpu::LoadOp::Clear),
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
            view: depth,
            depth_ops: Some(wgpu::Operations {
                load: match clear {
                    Some(_) => wgpu::LoadOp::Clear(1.0),
                    None => wgpu::LoadOp::Load,
                },
                store: wgpu::StoreOp::Store,
            }),
            stencil_ops: None,
        }),
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    })
}

/// Copies the opaque scene out of the scene target and carries on the forward pass over it:
/// the cut an upscaler's reactive mask is made at.
fn keep_opaque<'e>(
    encoder: &'e mut wgpu::CommandEncoder,
    scene: &wgpu::Texture,
    opaque: &wgpu::Texture,
    color: &wgpu::TextureView,
    depth: &wgpu::TextureView,
) -> wgpu::RenderPass<'e> {
    // The scene's size: pooled (dynamic resolution), the copy is bigger and keeps the scene in
    // its corner.
    encoder.copy_texture_to_texture(scene.as_image_copy(), opaque.as_image_copy(), scene.size());
    begin_forward_pass(
        encoder,
        "ackee forward pass over the opaque scene",
        color,
        depth,
        None,
    )
}

/// Preprocessed WGSL for every pipeline, for one tier.
struct BuiltShaders {
    forward: String,
    shadow: String,
    cluster_bounds: String,
    cluster_cull: String,
    contact_shadows: String,
    fog: String,
    /// `atmosphere.wgsl` four times over: each pass may read the tables above it and no
    /// others, which is what keeps one from sampling the target it is writing.
    atmosphere_transmittance: String,
    atmosphere_multiscatter: String,
    atmosphere_sky: String,
    atmosphere_background: String,
    post: String,
    exposure: String,
    camera_effects: String,
    subsurface: String,
    /// The sky's motion, the reactive masks and their debug views, for an upscaler.
    upscale_inputs: String,
    overlay: String,
    ui: String,
    debug_lines: String,
    sky: String,
    motion: String,
    ao: String,
    ssr: String,
    taa: String,
    particles: String,
    lit_particles: String,
    /// The precipitation field: its simulation and its draw where the tier has compute and
    /// storage buffers, and the occlusion map's debug view, which both tiers draw.
    precipitation_sim: Option<String>,
    precipitation: Option<String>,
    precipitation_debug: String,
    /// The clouds: the noise volumes, the deck (whichever of the two entry points the tier
    /// draws), the shadow map and its debug view. All four on both tiers -- the tier is in
    /// which entry point the deck's pipeline is built from, not in which shaders exist.
    cloud_noise: String,
    clouds: String,
    cloud_shadow: String,
    cloud_debug: String,
    terrain: String,
    terrain_shadow: String,
    terrain_motion: String,
    foliage: String,
    foliage_shadow: String,
    foliage_motion: String,
    foliage_cull: String,
    probe_rays: String,
    probe_blend: String,
    probe_classify: String,
    probe_debug: String,
    reflection_probe: String,
    voxel_clear: String,
    voxel_scene: String,
    voxel_terrain: String,
    voxel_resolve: String,
    voxel_inject: String,
    voxel_debug: String,
    /// The frame's skinning pass. Plain WGSL with no tier in it: it is only ever built where
    /// there is an arena to pose into.
    skin: String,
    /// The frame's cloth solve. Built only where there is a compute pass to run it.
    cloth: Option<String>,
    /// Hair: the ribbon draw on both tiers, and the two compute passes the Full tier adds.
    hair: String,
    hair_resolve: String,
    hair_expand: Option<String>,
    hair_sim: Option<String>,
    /// The ray-tracing shaders, built only where the device has ray queries: they ask for
    /// `enable wgpu_ray_query;`, which a device without the feature refuses to compile.
    ray_reflections: Option<String>,
    ray_denoise: Option<String>,
    ray_terrain: Option<String>,
    probe_rays_traced: Option<String>,
    /// The GPU-driven meshlet shaders, built only where the device drives itself.
    meshlet_cull: Option<String>,
    meshlet_draw: Option<String>,
    meshlet_hzb: Option<String>,
    meshlet_mesh: Option<String>,
    meshlet_motion: Option<String>,
    meshlet_shadow: Option<String>,
    /// Virtual geometry's traversal and its rasterizer, built only where the device drives
    /// itself.
    virtual_cull: Option<String>,
    virtual_raster: Option<String>,
    /// Its raster through mesh shaders, built only where the device has them.
    virtual_mesh: Option<String>,
    virtual_software: Option<String>,
    /// Built with `DEPTH_PACKED`: the pre-pass depth goes into 8-bit channels.
    packed_depth: bool,
    /// Whether the forward shaders have the entry points that force the depth test first
    /// (`EARLY_FEEDBACK`), which the pipelines drawing over the pre-pass's depth then use.
    early_feedback: bool,
}

/// A define list with more added: the atmosphere builds one shader four ways, and each way is
/// the tier's own defines plus the tables that pass is allowed to read.
fn with_defines<'a>(base: &[&'a str], extra: &[&'a str]) -> Vec<&'a str> {
    let mut all = base.to_vec();
    all.extend_from_slice(extra);
    all
}

/// The defines every shader is preprocessed with for `caps`: the tier, and the capability axes
/// on top of it.
fn shader_defines(caps: &RenderCaps) -> Vec<&'static str> {
    let mut define_list = vec![caps.tier.define()];
    if !caps.float_render_targets {
        define_list.push("DEPTH_PACKED");
    }
    if caps.ray_query {
        define_list.push("RAY_QUERY");
    }
    // The ray scene's cluster bindings and hit lookup (RTX Mega Geometry), only where the
    // device has them: every other device's shaders are the text they were.
    if caps.mega_geometry {
        define_list.push("MEGA_GEOMETRY");
    }
    if caps.mesh_shaders {
        define_list.push("MESH_SHADERS");
    }
    // The metering has a compute path and a fragment path, and which one is built is the
    // one thing about it that is not the same on both tiers.
    if caps.compute_shaders {
        define_list.push("EXPOSURE_COMPUTE");
    }
    // Texture streaming's feedback in the material shaders (Phase 28i), only once something
    // streams: a renderer that streams nothing builds the shaders it always did.
    if caps.texture_feedback && caps.tier == Tier::Full {
        define_list.push("TEXTURE_FEEDBACK");
        // And the forward pass's entry points that force the depth test first, for the
        // pipelines that draw over the pre-pass's depth (`BuiltShaders::early_feedback`).
        if caps.early_depth_test {
            define_list.push("EARLY_FEEDBACK");
        }
    }
    define_list
}

/// The forward pass's fragment entry point for a material template: with `early`, the one that
/// forces the depth test before it runs (`EARLY_FEEDBACK`, for a pipeline drawing over the
/// pre-pass's depth while texture streaming's feedback is built in).
fn forward_entry(template: MaterialTemplate, early: bool) -> &'static str {
    match (template, early) {
        (MaterialTemplate::Unlit, false) => "fs_unlit",
        (MaterialTemplate::Unlit, true) => "fs_unlit_early",
        (MaterialTemplate::Masked, false) => "fs_masked",
        (MaterialTemplate::Masked, true) => "fs_masked_early",
        (MaterialTemplate::Transparent, _) => "fs_transparent",
        (_, false) => "fs_main",
        (_, true) => "fs_main_early",
    }
}

/// What [`Renderer::rebuild_ray_scene_pipelines`] rebuilds and builds from.
struct RayScenePipelines<'a> {
    caps: &'a RenderCaps,
    shader_sources: &'a ShaderSources,
    cache: Option<&'a wgpu::PipelineCache>,
    frame_layout: Option<&'a wgpu::BindGroupLayout>,
    scene: Option<&'a RayScene>,
    reflections: Option<&'a mut crate::ray_reflections::RayReflections>,
    probes: Option<&'a mut ProbeVolumes>,
}

impl BuiltShaders {
    fn build(sources: &ShaderSources, caps: &RenderCaps) -> Result<Self, ShaderError> {
        let packed_depth = !caps.float_render_targets;
        let define_list = shader_defines(caps);
        let defines: &[&str] = &define_list;
        // The precipitation field is stepped by a compute pass into storage buffers and drawn
        // from them indirectly; a tier without all three draws the CPU field instead, and its
        // shaders are never built.
        let precipitation = caps.compute_shaders && caps.storage_buffers && caps.indirect_draws;
        Ok(Self {
            forward: sources.build("forward.wgsl", defines)?,
            shadow: sources.build("shadow.wgsl", defines)?,
            cluster_bounds: sources.build("clustered/bounds.wgsl", defines)?,
            cluster_cull: sources.build("clustered/cull.wgsl", defines)?,
            contact_shadows: sources.build("contact_shadows.wgsl", defines)?,
            fog: sources.build("fog.wgsl", defines)?,
            atmosphere_transmittance: sources.build("atmosphere.wgsl", defines)?,
            atmosphere_multiscatter: sources.build(
                "atmosphere.wgsl",
                &with_defines(defines, &["ATMOSPHERE_TRANSMITTANCE"]),
            )?,
            atmosphere_sky: sources.build(
                "atmosphere.wgsl",
                &with_defines(
                    defines,
                    &["ATMOSPHERE_TRANSMITTANCE", "ATMOSPHERE_MULTISCATTER"],
                ),
            )?,
            atmosphere_background: sources.build(
                "atmosphere.wgsl",
                &with_defines(
                    defines,
                    &["ATMOSPHERE_TRANSMITTANCE", "ATMOSPHERE_SKY_VIEW"],
                ),
            )?,
            post: sources.build("post.wgsl", defines)?,
            exposure: sources.build("exposure.wgsl", defines)?,
            camera_effects: sources.build("camera_effects.wgsl", defines)?,
            subsurface: sources.build("subsurface.wgsl", defines)?,
            upscale_inputs: sources.build("upscale_inputs.wgsl", defines)?,
            overlay: sources.build("overlay.wgsl", defines)?,
            ui: sources.build("ui.wgsl", defines)?,
            debug_lines: sources.build("debug_lines.wgsl", defines)?,
            sky: sources.build("sky.wgsl", defines)?,
            motion: sources.build("motion.wgsl", defines)?,
            ao: sources.build("ao.wgsl", defines)?,
            ssr: sources.build("ssr.wgsl", defines)?,
            taa: sources.build("taa.wgsl", defines)?,
            particles: sources.build("particles.wgsl", defines)?,
            precipitation_sim: precipitation
                .then(|| sources.build("precipitation_sim.wgsl", defines))
                .transpose()?,
            precipitation: precipitation
                .then(|| sources.build("precipitation.wgsl", defines))
                .transpose()?,
            precipitation_debug: sources.build("precipitation_debug.wgsl", defines)?,
            cloud_noise: sources.build("cloud_noise.wgsl", defines)?,
            clouds: sources.build("clouds.wgsl", defines)?,
            cloud_shadow: sources.build("cloud_shadow.wgsl", defines)?,
            cloud_debug: sources.build("cloud_debug.wgsl", defines)?,
            terrain: sources.build("terrain.wgsl", defines)?,
            terrain_shadow: sources.build("terrain_shadow.wgsl", defines)?,
            terrain_motion: sources.build("terrain_motion.wgsl", defines)?,
            foliage: sources.build("foliage.wgsl", defines)?,
            foliage_shadow: sources.build("foliage_shadow.wgsl", defines)?,
            foliage_motion: sources.build("foliage_motion.wgsl", defines)?,
            foliage_cull: sources.build("foliage_cull.wgsl", defines)?,
            lit_particles: sources.build("lit_particles.wgsl", defines)?,
            probe_rays: sources.build("probe_rays.wgsl", defines)?,
            probe_blend: sources.build("probe_blend.wgsl", defines)?,
            probe_classify: sources.build("probe_classify.wgsl", defines)?,
            probe_debug: sources.build("probe_debug.wgsl", defines)?,
            reflection_probe: sources.build("reflection_probe.wgsl", defines)?,
            voxel_clear: sources.build("voxel_clear.wgsl", defines)?,
            voxel_scene: sources.build("voxel_scene.wgsl", defines)?,
            voxel_terrain: sources.build("voxel_terrain.wgsl", defines)?,
            voxel_resolve: sources.build("voxel_resolve.wgsl", defines)?,
            voxel_inject: sources.build("voxel_inject.wgsl", defines)?,
            voxel_debug: sources.build("voxel_debug.wgsl", defines)?,
            skin: sources.build("skin.wgsl", defines)?,
            cloth: caps
                .compute_shaders
                .then(|| sources.build("cloth_sim.wgsl", defines))
                .transpose()?,
            hair: sources.build("hair.wgsl", defines)?,
            hair_resolve: sources.build("hair_resolve.wgsl", defines)?,
            hair_expand: caps
                .compute_shaders
                .then(|| sources.build("hair_expand.wgsl", defines))
                .transpose()?,
            hair_sim: caps
                .compute_shaders
                .then(|| sources.build("hair_sim.wgsl", defines))
                .transpose()?,
            ray_reflections: caps
                .ray_query
                .then(|| sources.build("ray_reflections.wgsl", defines))
                .transpose()?,
            ray_denoise: caps
                .ray_query
                .then(|| sources.build("ray_denoise.wgsl", defines))
                .transpose()?,
            ray_terrain: caps
                .ray_query
                .then(|| sources.build("ray_terrain.wgsl", defines))
                .transpose()?,
            probe_rays_traced: caps
                .ray_query
                .then(|| sources.build("probe_rays_traced.wgsl", defines))
                .transpose()?,
            meshlet_cull: caps
                .gpu_driven
                .then(|| sources.build("meshlet_cull.wgsl", defines))
                .transpose()?,
            meshlet_draw: caps
                .gpu_driven
                .then(|| sources.build("meshlet_draw.wgsl", defines))
                .transpose()?,
            meshlet_hzb: caps
                .gpu_driven
                .then(|| sources.build("hzb.wgsl", defines))
                .transpose()?,
            meshlet_mesh: caps
                .mesh_shaders
                .then(|| sources.build("meshlet_mesh.wgsl", defines))
                .transpose()?,
            meshlet_motion: caps
                .gpu_driven
                .then(|| sources.build("meshlet_motion.wgsl", defines))
                .transpose()?,
            meshlet_shadow: caps
                .gpu_driven
                .then(|| sources.build("meshlet_shadow.wgsl", defines))
                .transpose()?,
            virtual_cull: caps
                .gpu_driven
                .then(|| sources.build("virtual_cull.wgsl", defines))
                .transpose()?,
            virtual_raster: caps
                .gpu_driven
                .then(|| sources.build("virtual_raster.wgsl", defines))
                .transpose()?,
            virtual_mesh: (caps.gpu_driven && caps.mesh_shaders)
                .then(|| sources.build("virtual_mesh.wgsl", defines))
                .transpose()?,
            virtual_software: caps
                .gpu_driven
                .then(|| sources.build("virtual_software.wgsl", defines))
                .transpose()?,
            packed_depth,
            early_feedback: define_list.contains(&"EARLY_FEEDBACK"),
        })
    }

    fn atmosphere(&self) -> crate::atmosphere::AtmosphereShaders<'_> {
        crate::atmosphere::AtmosphereShaders {
            transmittance: &self.atmosphere_transmittance,
            multiscatter: &self.atmosphere_multiscatter,
            sky: &self.atmosphere_sky,
            background: &self.atmosphere_background,
        }
    }

    fn clouds(&self) -> crate::clouds::CloudShaders<'_> {
        crate::clouds::CloudShaders {
            noise: &self.cloud_noise,
            march: &self.clouds,
            shadow: &self.cloud_shadow,
            debug: &self.cloud_debug,
        }
    }

    fn screen(&self) -> ScreenShaders<'_> {
        ScreenShaders {
            contact_shadows: &self.contact_shadows,
            motion: &self.motion,
            ao: &self.ao,
            ssr: &self.ssr,
            taa: &self.taa,
            packed_depth: self.packed_depth,
        }
    }

    /// The ray-tracing shaders. Only called where [`RenderCaps::ray_query`] is on, which is
    /// the same condition that built them.
    fn ray(&self) -> crate::ray_reflections::RayShaders<'_> {
        crate::ray_reflections::RayShaders {
            reflections: self
                .ray_reflections
                .as_deref()
                .expect("built where ray queries are"),
            denoise: self
                .ray_denoise
                .as_deref()
                .expect("built where ray queries are"),
        }
    }

    /// The ray scene's own compute shaders, built under the same condition as the rest.
    fn ray_scene(&self) -> crate::ray_scene::RaySceneShaders<'_> {
        crate::ray_scene::RaySceneShaders {
            terrain: self
                .ray_terrain
                .as_deref()
                .expect("built where ray queries are"),
        }
    }

    fn hair(&self) -> crate::hair_pass::HairShaders<'_> {
        crate::hair_pass::HairShaders {
            draw: &self.hair,
            resolve: &self.hair_resolve,
            // The compute passes are the Full tier's; without them `HairGpu` builds the card
            // pipelines and nothing else, and the strings it is handed are never compiled.
            expand: self.hair_expand.as_deref().unwrap_or(""),
            simulate: self.hair_sim.as_deref().unwrap_or(""),
        }
    }

    fn clusters(&self) -> ClusterShaders<'_> {
        ClusterShaders {
            bounds: &self.cluster_bounds,
            cull: &self.cluster_cull,
        }
    }

    fn probes(&self) -> ProbeShaders<'_> {
        ProbeShaders {
            rays: &self.probe_rays,
            traced_rays: self.probe_rays_traced.as_deref(),
            blend: &self.probe_blend,
            classify: &self.probe_classify,
            debug: &self.probe_debug,
        }
    }

    fn reflection_probes(&self) -> ReflectionShaders<'_> {
        ReflectionShaders {
            probe: &self.reflection_probe,
        }
    }

    fn voxels(&self) -> VoxelShaders<'_> {
        VoxelShaders {
            clear: &self.voxel_clear,
            scene: &self.voxel_scene,
            terrain: &self.voxel_terrain,
            resolve: &self.voxel_resolve,
            inject: &self.voxel_inject,
            debug: &self.voxel_debug,
        }
    }
}

/// A mesh buffer's usages: also a storage buffer where the voxelizer can read it.
/// The cloth on `entity` that answers for draw `slot`, if any.
///
/// [`ClothRenderer::part`](crate::ClothRenderer::part) names a primitive of the model: `None` is
/// the entity's own mesh and `Some(i)` is [`MeshParts`] entry `i`, which is part `i + 1` of the
/// draw list because the model's own mesh comes first. The level of detail is the other half of
/// the slot and says nothing about which garment this is: one cape is one cape at every level.
fn cloth_for(
    cloth: &[(Entity, Mat4, crate::cloth::ClothRenderer)],
    entity: Entity,
    slot: u32,
) -> Option<&crate::cloth::ClothRenderer> {
    let wanted = &cloth.iter().find(|(e, ..)| *e == entity)?.2;
    let part = wanted.part.map_or(0, |part| part as u32 + 1);
    (slot & 0xffff == part).then_some(wanted)
}

fn mesh_usage(usage: wgpu::BufferUsages, storage: bool) -> wgpu::BufferUsages {
    if storage {
        usage | wgpu::BufferUsages::STORAGE
    } else {
        usage
    }
}

/// Whether foliage culls in a compute pass (Full tier) or on the CPU.
fn foliage_compute(caps: &RenderCaps) -> bool {
    caps.compute_shaders && caps.storage_buffers && caps.indirect_draws
}

/// The inputs foliage pipelines are built from.
fn foliage_inputs<'a>(
    shaders: &'a BuiltShaders,
    frame_layout: &'a wgpu::BindGroupLayout,
    material_layout: &'a wgpu::BindGroupLayout,
    shadow_light_layout: &'a wgpu::BindGroupLayout,
    screen_space: &'a ScreenSpace,
    cache: Option<&'a wgpu::PipelineCache>,
) -> crate::foliage::FoliagePipelineInputs<'a> {
    crate::foliage::FoliagePipelineInputs {
        forward_shader: &shaders.foliage,
        shadow_shader: &shaders.foliage_shadow,
        motion_shader: &shaders.foliage_motion,
        cull_shader: &shaders.foliage_cull,
        frame_layout,
        material_layout,
        shadow_light_layout,
        motion_view_layout: screen_space.view_layout(),
        hdr_format: crate::post::HDR_FORMAT,
        depth_format: DEPTH_FORMAT,
        velocity_format: crate::screen_space::VELOCITY_FORMAT,
        normal_format: crate::screen_space::NORMAL_FORMAT,
        scatter_format: crate::screen_space::SCATTER_FORMAT,
        depth_copy_format: screen_space.depth_copy_format(),
        early_feedback: shaders.early_feedback,
        cache,
    }
}

/// The inputs terrain pipelines are built from.
fn terrain_inputs<'a>(
    shaders: &'a BuiltShaders,
    frame_layout: &'a wgpu::BindGroupLayout,
    shadow_light_layout: &'a wgpu::BindGroupLayout,
    screen_space: &'a ScreenSpace,
    cache: Option<&'a wgpu::PipelineCache>,
) -> crate::terrain::TerrainPipelineInputs<'a> {
    crate::terrain::TerrainPipelineInputs {
        forward_shader: &shaders.terrain,
        shadow_shader: &shaders.terrain_shadow,
        motion_shader: &shaders.terrain_motion,
        frame_layout,
        shadow_light_layout,
        motion_view_layout: screen_space.view_layout(),
        hdr_format: crate::post::HDR_FORMAT,
        depth_format: DEPTH_FORMAT,
        velocity_format: crate::screen_space::VELOCITY_FORMAT,
        normal_format: crate::screen_space::NORMAL_FORMAT,
        scatter_format: crate::screen_space::SCATTER_FORMAT,
        depth_copy_format: screen_space.depth_copy_format(),
        cache,
    }
}

/// The meshlet path's pipelines for the views that are not the forward pass: the depth and
/// motion pre-pass, and the shadow cascades. Built apart from [`ScenePipelines`] because they
/// need the screen-space pass's own layouts, which exist later.
#[derive(Debug)]
struct MeshletViewPipelines {
    /// `[opaque, masked]` for the depth and motion pre-pass.
    motion: [wgpu::RenderPipeline; 2],
    /// `[opaque, masked]` for a shadow cascade.
    shadow: [wgpu::RenderPipeline; 2],
    /// The same two through a mesh shader, where the adapter has one. A depth-only pass is
    /// where that matters most: it is vertex-bound, and the compute path runs 372 vertex
    /// invocations per meshlet against the mesh path's 64.
    motion_mesh: Option<[wgpu::RenderPipeline; 2]>,
    shadow_mesh: Option<[wgpu::RenderPipeline; 2]>,
    /// What the pre-pass pipelines were built against, for their guide-writing permutation.
    motion_layout: wgpu::PipelineLayout,
    mesh_shaders: bool,
    /// The pre-pass pipelines built with `RR_GUIDES`, which also write DLSS Ray
    /// Reconstruction's guides: `[opaque, masked]`, and through a mesh shader where the others
    /// are. Made the first time a frame asks for them.
    guide_motion: Option<([wgpu::RenderPipeline; 2], Option<[wgpu::RenderPipeline; 2]>)>,
    /// The pre-pass pipelines for a frame whose forward pass tests against the pre-pass's depth
    /// ([`Renderer::set_depth_reuse`]): a model crossing between two levels of detail keeps
    /// only the pixels the forward pass keeps of each, `[opaque, masked]`, and through a mesh
    /// shader where the others are.
    faded_motion: ([wgpu::RenderPipeline; 2], Option<[wgpu::RenderPipeline; 2]>),
}

impl MeshletViewPipelines {
    /// The pre-pass pipeline for a frame that reuses its depth ([`Self::faded_motion`]).
    fn faded_motion(&self, masked: bool, tasks: bool) -> &wgpu::RenderPipeline {
        let (motion, motion_mesh) = &self.faded_motion;
        let set = motion_mesh.as_ref().filter(|_| tasks).unwrap_or(motion);
        &set[usize::from(masked)]
    }

    /// The pre-pass pipeline for a material, on the path `tasks` asks for.
    fn motion(&self, masked: bool, tasks: bool) -> &wgpu::RenderPipeline {
        let set = self
            .motion_mesh
            .as_ref()
            .filter(|_| tasks)
            .unwrap_or(&self.motion);
        &set[usize::from(masked)]
    }

    /// The pre-pass pipeline that also writes Ray Reconstruction's guides, once
    /// [`MeshletViewPipelines::ensure_guides`] has built it.
    fn guide_motion(&self, masked: bool, tasks: bool) -> Option<&wgpu::RenderPipeline> {
        let (motion, motion_mesh) = self.guide_motion.as_ref()?;
        let set = motion_mesh.as_ref().filter(|_| tasks).unwrap_or(motion);
        Some(&set[usize::from(masked)])
    }

    /// Builds the pre-pass pipelines that also write Ray Reconstruction's guides, unless they
    /// are built. `source` is `meshlet_motion.wgsl` preprocessed with `RR_GUIDES` as well.
    fn ensure_guides(
        &mut self,
        device: &wgpu::Device,
        source: &str,
        targets: &[Option<wgpu::ColorTargetState>],
        cache: Option<&wgpu::PipelineCache>,
    ) {
        if self.guide_motion.is_some() {
            return;
        }
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("ackee meshlet motion shader with ray reconstruction guides"),
            source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(source)),
        });
        self.guide_motion = Some(meshlet_motion_pipelines(
            device,
            &module,
            &self.motion_layout,
            targets,
            (self.mesh_shaders, false),
            cache,
        ));
    }

    /// The shadow pipeline for a material, on the path `tasks` asks for.
    fn shadow(&self, masked: bool, tasks: bool) -> &wgpu::RenderPipeline {
        let set = self
            .shadow_mesh
            .as_ref()
            .filter(|_| tasks)
            .unwrap_or(&self.shadow);
        &set[usize::from(masked)]
    }
}

/// The bind group layouts a pre-pass or cascade meshlet pipeline binds, which travel
/// together because they are always found together.
#[derive(Debug, Clone, Copy)]
struct MeshletViewLayouts<'a> {
    material: &'a wgpu::BindGroupLayout,
    shadow_light: &'a wgpu::BindGroupLayout,
    object: &'a wgpu::BindGroupLayout,
    /// `None` where the device does not drive itself, which is what makes the whole thing
    /// `None`.
    meshlet: Option<&'a wgpu::BindGroupLayout>,
}

/// Builds them. `None` where the device does not drive itself.
fn create_meshlet_view_pipelines(
    device: &wgpu::Device,
    shaders: &BuiltShaders,
    layouts: &MeshletViewLayouts<'_>,
    screen_space: &ScreenSpace,
    mesh_shaders: bool,
    cache: Option<&wgpu::PipelineCache>,
) -> Option<MeshletViewPipelines> {
    let MeshletViewLayouts {
        material: material_layout,
        shadow_light: shadow_light_layout,
        object: object_layout,
        meshlet: meshlet_layout,
    } = *layouts;
    let meshlet_layout = meshlet_layout?;
    let motion_source = shaders.meshlet_motion.as_ref()?;
    let shadow_source = shaders.meshlet_shadow.as_ref()?;
    let module = |label, source: &str| {
        device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some(label),
            source: wgpu::ShaderSource::Wgsl(Cow::Owned(source.to_owned())),
        })
    };
    let motion_shader = module("ackee meshlet motion shader", motion_source);
    let shadow_shader = module("ackee meshlet shadow shader", shadow_source);
    let motion_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("ackee meshlet motion layout"),
        bind_group_layouts: &[
            Some(screen_space.view_layout()),
            Some(material_layout),
            Some(screen_space.object_layout()),
            Some(meshlet_layout),
        ],
        immediate_size: 0,
    });
    let targets = crate::screen_space::motion_targets(screen_space.packed_depth());
    let (motion, motion_mesh) = meshlet_motion_pipelines(
        device,
        &motion_shader,
        &motion_layout,
        &targets,
        (mesh_shaders, false),
        cache,
    );
    let faded_motion = meshlet_motion_pipelines(
        device,
        &motion_shader,
        &motion_layout,
        &targets,
        (mesh_shaders, true),
        cache,
    );
    let shadow_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("ackee meshlet shadow layout"),
        bind_group_layouts: &[
            Some(shadow_light_layout),
            Some(material_layout),
            Some(object_layout),
            Some(meshlet_layout),
        ],
        immediate_size: 0,
    });
    let shadow = [false, true].map(|masked| {
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("ackee meshlet shadow pipeline"),
            layout: Some(&shadow_layout),
            vertex: wgpu::VertexState {
                module: &shadow_shader,
                entry_point: Some("vs_meshlet_shadow"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            // Casters are drawn from both sides, as on the vertex path.
            primitive: wgpu::PrimitiveState {
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Less),
                stencil: Default::default(),
                bias: wgpu::DepthBiasState {
                    constant: 2,
                    slope_scale: 2.0,
                    clamp: 0.0,
                },
            }),
            multisample: Default::default(),
            fragment: masked.then(|| wgpu::FragmentState {
                module: &shadow_shader,
                entry_point: Some("fs_meshlet_shadow_masked"),
                compilation_options: Default::default(),
                targets: &[],
            }),
            multiview_mask: None,
            cache,
        })
    });
    let shadow_mesh = mesh_shaders.then(|| {
        [false, true].map(|masked| {
            device.create_mesh_pipeline(&wgpu::MeshPipelineDescriptor {
                label: Some("ackee meshlet shadow mesh pipeline"),
                layout: Some(&shadow_layout),
                task: None,
                mesh: wgpu::MeshState {
                    module: &shadow_shader,
                    entry_point: Some("ms_meshlet_shadow"),
                    compilation_options: crate::shader::mesh_stage_options(),
                },
                primitive: wgpu::PrimitiveState {
                    cull_mode: None,
                    ..Default::default()
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: DEPTH_FORMAT,
                    depth_write_enabled: Some(true),
                    depth_compare: Some(wgpu::CompareFunction::Less),
                    stencil: Default::default(),
                    bias: wgpu::DepthBiasState {
                        constant: 2,
                        slope_scale: 2.0,
                        clamp: 0.0,
                    },
                }),
                multisample: Default::default(),
                fragment: masked.then(|| wgpu::FragmentState {
                    module: &shadow_shader,
                    entry_point: Some("fs_meshlet_shadow_masked"),
                    compilation_options: Default::default(),
                    targets: &[],
                }),
                multiview: None,
                cache,
            })
        })
    });
    Some(MeshletViewPipelines {
        motion,
        shadow,
        motion_mesh,
        shadow_mesh,
        motion_layout,
        mesh_shaders,
        guide_motion: None,
        faded_motion,
    })
}

/// The meshlet path's pre-pass pipelines, `[opaque, masked]`, from `module` (`meshlet_motion.wgsl`
/// built for the tier, or with `RR_GUIDES` as well) into the colour `targets` it writes; and the
/// same two through a mesh shader where `mesh_shaders` says the adapter has one. `faded` takes
/// the fragment stages that keep only the pixels a crossfading draw keeps in the forward pass
/// ([`MeshletViewPipelines::faded_motion`]).
fn meshlet_motion_pipelines(
    device: &wgpu::Device,
    motion_shader: &wgpu::ShaderModule,
    motion_layout: &wgpu::PipelineLayout,
    motion_targets: &[Option<wgpu::ColorTargetState>],
    (mesh_shaders, faded): (bool, bool),
    cache: Option<&wgpu::PipelineCache>,
) -> ([wgpu::RenderPipeline; 2], Option<[wgpu::RenderPipeline; 2]>) {
    let fragment_entry = |masked: bool| match (masked, faded) {
        (false, false) => "fs_meshlet_motion",
        (true, false) => "fs_meshlet_motion_masked",
        (false, true) => "fs_meshlet_motion_faded",
        (true, true) => "fs_meshlet_motion_masked_faded",
    };
    let motion = [false, true].map(|masked| {
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("ackee meshlet motion pipeline"),
            layout: Some(motion_layout),
            vertex: wgpu::VertexState {
                module: motion_shader,
                entry_point: Some("vs_meshlet_motion"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Less),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: motion_shader,
                entry_point: Some(fragment_entry(masked)),
                compilation_options: Default::default(),
                targets: motion_targets,
            }),
            multiview_mask: None,
            cache,
        })
    });
    // The same two again through a mesh shader. The entry points are behind `MESH_SHADERS`,
    // which the shaders are preprocessed with only where the adapter has the feature.
    let motion_mesh = mesh_shaders.then(|| {
        [false, true].map(|masked| {
            device.create_mesh_pipeline(&wgpu::MeshPipelineDescriptor {
                label: Some("ackee meshlet motion mesh pipeline"),
                layout: Some(motion_layout),
                task: None,
                mesh: wgpu::MeshState {
                    module: motion_shader,
                    entry_point: Some("ms_meshlet_motion"),
                    compilation_options: crate::shader::mesh_stage_options(),
                },
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: DEPTH_FORMAT,
                    depth_write_enabled: Some(true),
                    depth_compare: Some(wgpu::CompareFunction::Less),
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: motion_shader,
                    entry_point: Some(fragment_entry(masked)),
                    compilation_options: Default::default(),
                    targets: motion_targets,
                }),
                multiview: None,
                cache,
            })
        })
    });
    (motion, motion_mesh)
}

struct SceneLayouts<'a> {
    frame: &'a wgpu::BindGroupLayout,
    material: &'a wgpu::BindGroupLayout,
    object: &'a wgpu::BindGroupLayout,
    shadow_light: &'a wgpu::BindGroupLayout,
    skin: &'a wgpu::BindGroupLayout,
    /// Bind group 3 for a morphing draw: the delta texture beside the palette (morphs.rs).
    /// `[unskinned, skinned]`.
    morph: &'a [wgpu::BindGroupLayout; 2],
    /// The meshlet path's tables, bound as group 3 where the skinned path binds its palette.
    /// `None` on a device that does not drive itself, which then has no meshlet pipelines.
    meshlet: Option<&'a wgpu::BindGroupLayout>,
    /// Whether a mesh pipeline can be built beside every meshlet one.
    mesh_shaders: bool,
    /// Whether the tier has a coloured shadow layer to draw into.
    coloured_shadows: bool,
}

struct ScenePipelines {
    /// Every combination of material template, skinning and double-sidedness.
    forward: std::collections::HashMap<PipelineKey, wgpu::RenderPipeline>,
    /// The same, drawn from the geometry arena by the GPU-driven path: the keys it can take
    /// (static, opaque or masked) and no others.
    meshlet: std::collections::HashMap<PipelineKey, wgpu::RenderPipeline>,
    /// The same again, with a task and a mesh shader in place of the vertex one. Empty where
    /// the adapter has no mesh shaders.
    meshlet_tasks: std::collections::HashMap<PipelineKey, wgpu::RenderPipeline>,
    /// The forward, meshlet and mesh-shader pipelines a frame takes when its forward pass tests
    /// against the pre-pass's depth ([`Renderer::set_depth_reuse`]): one for each
    /// [`PipelineKey::reuse_key`], drawing both faces with no depth write.
    forward_reuse: std::collections::HashMap<PipelineKey, wgpu::RenderPipeline>,
    meshlet_reuse: std::collections::HashMap<PipelineKey, wgpu::RenderPipeline>,
    meshlet_tasks_reuse: std::collections::HashMap<PipelineKey, wgpu::RenderPipeline>,
    /// The overdraw debug view: `[static, skinned]`, additive with no depth test.
    overdraw: [wgpu::RenderPipeline; 2],
    /// Shadow pipelines: `[opaque, masked, dithered]` × `[static, skinned]`, where dithered
    /// is an opaque material under an appearance override's opacity ([`Draw::shadow_mode`]).
    shadows: [[wgpu::RenderPipeline; 2]; 3],
    /// The coloured shadow layer's, `[static, skinned]`. Empty on Downlevel, which has no
    /// layer to draw into.
    tints: Vec<wgpu::RenderPipeline>,
    /// The morphing halves of the shadow and overdraw sets, built on demand: `(shadow mode,
    /// skinned)` and `skinned`. The forward ones go into `forward` beside the rest.
    shadows_morphing: std::collections::HashMap<(u8, bool), wgpu::RenderPipeline>,
    overdraw_morphing: std::collections::HashMap<bool, wgpu::RenderPipeline>,
    /// What a morphing pipeline is built from, kept because the first frame that needs one is
    /// not the frame the renderer started on.
    morph_parts: MorphPipelineParts,
}

/// The shaders and layouts a morphing pipeline is built from.
///
/// Morphing pipelines are built lazily and the rest eagerly, because the tier that needs them
/// is the one that is least likely to be running: a Full-tier frame poses its faces in a
/// compute pass and never asks for one of these at all. Building the whole set at startup would
/// double the renderer's pipeline count on every device to serve the ones that morph in a
/// vertex shader.
struct MorphPipelineParts {
    forward: wgpu::ShaderModule,
    shadow: wgpu::ShaderModule,
    frame: wgpu::BindGroupLayout,
    material: wgpu::BindGroupLayout,
    object: wgpu::BindGroupLayout,
    shadow_light: wgpu::BindGroupLayout,
    /// Bind group 3 for a morphing draw: `[unskinned, skinned]`.
    morph: [wgpu::BindGroupLayout; 2],
    cache: Option<wgpu::PipelineCache>,
}

impl MorphPipelineParts {
    /// The pipeline layout a morphing draw takes: the usual three groups, and the morph group
    /// where a skinned draw's palette would be.
    fn layout(&self, device: &wgpu::Device, skinned: bool) -> wgpu::PipelineLayout {
        device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ackee morphing layout"),
            bind_group_layouts: &[
                Some(&self.frame),
                Some(&self.material),
                Some(&self.object),
                Some(&self.morph[usize::from(skinned)]),
            ],
            immediate_size: 0,
        })
    }

    fn shadow_layout(
        &self,
        device: &wgpu::Device,
        masked: bool,
        skinned: bool,
    ) -> wgpu::PipelineLayout {
        // `masked` here is whether the material is bound: a masked caster's, and a dithered
        // one's, whose vertex stage is the masked one.
        device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ackee morphing shadow layout"),
            bind_group_layouts: &[
                Some(&self.shadow_light),
                masked.then_some(&self.material),
                Some(&self.object),
                Some(&self.morph[usize::from(skinned)]),
            ],
            immediate_size: 0,
        })
    }
}

impl ScenePipelines {
    fn shadow(&self, mode: u8, skinned: bool, morphing: bool) -> &wgpu::RenderPipeline {
        match morphing {
            true => self
                .shadows_morphing
                .get(&(mode, skinned))
                .expect("the frame asked for this before it recorded"),
            false => &self.shadows[usize::from(mode)][usize::from(skinned)],
        }
    }

    fn tint(&self, skinned: bool) -> Option<&wgpu::RenderPipeline> {
        self.tints.get(usize::from(skinned))
    }

    fn overdraw(&self, skinned: bool, morphing: bool) -> &wgpu::RenderPipeline {
        match morphing {
            true => self
                .overdraw_morphing
                .get(&skinned)
                .expect("the frame asked for this before it recorded"),
            false => &self.overdraw[usize::from(skinned)],
        }
    }

    /// Builds the forward pipeline for a morphing key, if it is not there already.
    fn ensure_forward(&mut self, device: &wgpu::Device, key: PipelineKey) {
        if !key.morphing || self.forward.contains_key(&key) {
            return;
        }
        let parts = &self.morph_parts;
        let transparent = key.template == MaterialTemplate::Transparent;
        let layout = parts.layout(device, key.skinned);
        let buffers = morph_vertex_buffers(&MORPH_MESH_LAYOUT, key.skinned);
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("ackee morphing forward pipeline"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &parts.forward,
                entry_point: Some(morph_vertex_entry(key.skinned)),
                compilation_options: Default::default(),
                buffers: &buffers[..2 + usize::from(key.skinned)],
            },
            primitive: wgpu::PrimitiveState {
                cull_mode: (!key.double_sided).then_some(wgpu::Face::Back),
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(!transparent),
                depth_compare: Some(wgpu::CompareFunction::Less),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &parts.forward,
                entry_point: Some(match key.template {
                    MaterialTemplate::Unlit => "fs_unlit",
                    MaterialTemplate::Masked => "fs_masked",
                    MaterialTemplate::Transparent => "fs_transparent",
                    _ => "fs_main",
                }),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: crate::post::HDR_FORMAT,
                    blend: Some(if transparent {
                        wgpu::BlendState::ALPHA_BLENDING
                    } else {
                        wgpu::BlendState::REPLACE
                    }),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: parts.cache.as_ref(),
        });
        self.forward.insert(key, pipeline);
    }

    /// The overdraw debug view's morphing pipeline: the same vertex stage, drawn additively
    /// with no depth test.
    fn ensure_overdraw(&mut self, device: &wgpu::Device, skinned: bool) {
        if self.overdraw_morphing.contains_key(&skinned) {
            return;
        }
        let parts = &self.morph_parts;
        let layout = parts.layout(device, skinned);
        let buffers = morph_vertex_buffers(&MORPH_MESH_LAYOUT, skinned);
        let additive = wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::One,
            dst_factor: wgpu::BlendFactor::One,
            operation: wgpu::BlendOperation::Add,
        };
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("ackee morphing overdraw pipeline"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &parts.forward,
                entry_point: Some(morph_vertex_entry(skinned)),
                compilation_options: Default::default(),
                buffers: &buffers[..2 + usize::from(skinned)],
            },
            primitive: wgpu::PrimitiveState {
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(false),
                depth_compare: Some(wgpu::CompareFunction::Always),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &parts.forward,
                entry_point: Some("fs_overdraw"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: crate::post::HDR_FORMAT,
                    blend: Some(wgpu::BlendState {
                        color: additive,
                        alpha: additive,
                    }),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: parts.cache.as_ref(),
        });
        self.overdraw_morphing.insert(skinned, pipeline);
    }

    /// A cascade's morphing casters, in a shadow mode ([`Draw::shadow_mode`]).
    fn ensure_shadow(&mut self, device: &wgpu::Device, mode: u8, skinned: bool) {
        if self.shadows_morphing.contains_key(&(mode, skinned)) {
            return;
        }
        // A dithered caster takes the masked vertex stage, which hands on the coverage.
        let masked = mode != 0;
        let parts = &self.morph_parts;
        let layout = parts.shadow_layout(device, masked, skinned);
        let attributes: &[wgpu::VertexAttribute] = if masked {
            &SHADOW_MASKED_ATTRIBUTES
        } else {
            &SHADOW_POSITION_ATTRIBUTE
        };
        let mesh = wgpu::VertexBufferLayout {
            array_stride: size_of::<Vertex>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes,
        };
        let buffers = morph_vertex_buffers(&mesh, skinned);
        let entry = match (masked, skinned) {
            (false, false) => "vs_shadow_morphed",
            (false, true) => "vs_shadow_skinned_morphed",
            (true, false) => "vs_shadow_masked_morphed",
            (true, true) => "vs_shadow_masked_skinned_morphed",
        };
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("ackee morphing shadow pipeline"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &parts.shadow,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                buffers: &buffers[..2 + usize::from(skinned)],
            },
            primitive: wgpu::PrimitiveState {
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Less),
                stencil: Default::default(),
                bias: wgpu::DepthBiasState {
                    constant: 2,
                    slope_scale: 2.0,
                    clamp: 0.0,
                },
            }),
            multisample: Default::default(),
            fragment: masked.then(|| wgpu::FragmentState {
                module: &parts.shadow,
                entry_point: Some(match mode {
                    2 => "fs_shadow_dithered",
                    _ => "fs_shadow_masked",
                }),
                compilation_options: Default::default(),
                targets: &[],
            }),
            multiview_mask: None,
            cache: parts.cache.as_ref(),
        });
        self.shadows_morphing.insert((mode, skinned), pipeline);
    }
}

/// The mesh vertex buffer a morphing forward or overdraw draw reads.
const MORPH_MESH_LAYOUT: wgpu::VertexBufferLayout<'static> = wgpu::VertexBufferLayout {
    array_stride: size_of::<Vertex>() as u64,
    step_mode: wgpu::VertexStepMode::Vertex,
    attributes: &VERTEX_ATTRIBUTES,
};

/// Opaque shadows only need positions; masked ones also read UVs.
const SHADOW_POSITION_ATTRIBUTE: [wgpu::VertexAttribute; 1] =
    wgpu::vertex_attr_array![0 => Float32x3];
const SHADOW_MASKED_ATTRIBUTES: [wgpu::VertexAttribute; 3] =
    wgpu::vertex_attr_array![0 => Float32x3, 2 => Float32x2, 6 => Float32x2];

/// The vertex buffers a morphing draw binds: the mesh, the rows, and the influences between
/// them where it is skinned. The rows go last for an unskinned draw and third for a skinned
/// one, which is why the slot a draw binds them at is not a constant.
fn morph_vertex_buffers<'a>(
    mesh: &wgpu::VertexBufferLayout<'a>,
    skinned: bool,
) -> [Option<wgpu::VertexBufferLayout<'a>>; 3] {
    let rows = crate::morphs::row_vertex_layout();
    let skin = wgpu::VertexBufferLayout {
        array_stride: size_of::<SkinVertex>() as u64,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &SKIN_ATTRIBUTES,
    };
    match skinned {
        true => [Some(mesh.clone()), Some(skin), Some(rows)],
        false => [Some(mesh.clone()), Some(rows), None],
    }
}

/// Which vertex buffer slot a morphing draw binds its rows at.
pub(crate) fn morph_row_slot(skinned: bool) -> u32 {
    1 + u32::from(skinned)
}

fn morph_vertex_entry(skinned: bool) -> &'static str {
    match skinned {
        true => "vs_skinned_morphed",
        false => "vs_morphed",
    }
}

/// The forward and shadow pipelines. Skinned meshes use the same shaders' skinned entry
/// points, with joint matrices in bind group 3 and joints and weights in a second vertex
/// buffer. Material templates differ in fragment entry point (`fs_main`, `fs_unlit`,
/// `fs_masked`), blending and depth writes; double-sided materials don't cull.
/// The lowest world-space point of a model's bounds.
fn world_lowest(model: &Mat4, bounds: &Aabb) -> f32 {
    let center = model.transform_point3((bounds.min + bounds.max) * 0.5);
    let half = (bounds.max - bounds.min) * 0.5;
    // How far the box reaches along world y: each local axis's half-extent times how much of
    // world y that axis carries.
    let reach = model.x_axis.y.abs() * half.x
        + model.y_axis.y.abs() * half.y
        + model.z_axis.y.abs() * half.z;
    center.y - reach
}

/// A sphere round a model's bounds, in world space.
fn world_sphere(model: &Mat4, bounds: &Aabb) -> (Vec3, f32) {
    let center = model.transform_point3((bounds.min + bounds.max) * 0.5);
    let half = (bounds.max - bounds.min) * 0.5;
    let scale = model
        .x_axis
        .truncate()
        .length()
        .max(model.y_axis.truncate().length())
        .max(model.z_axis.truncate().length());
    (center, half.length() * scale)
}

/// The forward pass's depth state: the usual test, writing `write`; or, with `reuse`, the
/// pre-pass's depth tested and left as it is (a surface passes where it is the one the pre-pass
/// kept, and its fragment shader runs nowhere else).
fn forward_depth(write: bool, reuse: bool) -> wgpu::DepthStencilState {
    wgpu::DepthStencilState {
        format: DEPTH_FORMAT,
        depth_write_enabled: Some(write && !reuse),
        depth_compare: Some(match reuse {
            true => wgpu::CompareFunction::LessEqual,
            false => wgpu::CompareFunction::Less,
        }),
        stencil: Default::default(),
        bias: Default::default(),
    }
}

/// One pipeline of the scene's set ([`create_scene_pipelines`]): what it is, so the set can be
/// built in any order and collected in its own.
#[derive(Debug, Clone, Copy)]
enum SceneJob {
    /// A forward pipeline, and whether it is the depth-reuse permutation.
    Forward(PipelineKey, bool),
    Meshlet(PipelineKey, bool),
    /// The mesh-shader one.
    Task(PipelineKey, bool),
    /// Whether skinned.
    Overdraw(bool),
    /// `Draw::shadow_mode`, and whether skinned.
    Shadow(u8, bool),
    Tint(bool),
}

/// Whether pipelines built at start are built on the worker pool (Phase 33b): on unless
/// `ACKEE_PARALLEL_PIPELINES=off`, which builds them one after another on the calling thread.
pub(crate) fn parallel_pipelines() -> bool {
    if SERIAL_HERE.with(std::cell::Cell::get) {
        return false;
    }
    match PARALLEL_PIPELINES.load(std::sync::atomic::Ordering::Relaxed) {
        1 => false,
        2 => true,
        _ => !std::env::var("ACKEE_PARALLEL_PIPELINES").is_ok_and(|value| value == "off"),
    }
}

thread_local! {
    /// Whether this thread builds its pipelines itself ([`SerialPipelines`]).
    static SERIAL_HERE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// While alive, the pipelines this thread builds are built on it alone: for a rebuild inside a
/// validation error scope (shader hot reload), which wgpu keeps per thread.
struct SerialPipelines(bool);

impl SerialPipelines {
    fn begin() -> Self {
        Self(SERIAL_HERE.with(|serial| serial.replace(true)))
    }
}

impl Drop for SerialPipelines {
    fn drop(&mut self) {
        SERIAL_HERE.with(|serial| serial.set(self.0));
    }
}

/// [`set_parallel_pipelines`]: 0 for the environment's say, 1 off, 2 on.
static PARALLEL_PIPELINES: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// Builds the next renderers' pipelines on the worker pool (`Some(true)`), one after another
/// (`Some(false)`), or as `ACKEE_PARALLEL_PIPELINES` says (`None`, the default): for a test
/// that compares the two in one process, where setting the variable would be `unsafe`.
#[doc(hidden)]
pub fn set_parallel_pipelines(parallel: Option<bool>) {
    let value = match parallel {
        None => 0,
        Some(false) => 1,
        Some(true) => 2,
    };
    PARALLEL_PIPELINES.store(value, std::sync::atomic::Ordering::Relaxed);
}

/// Builds one pipeline (or anything else) per job, on the worker pool with the calling thread
/// taking its share, and hands them back in the jobs' order (Phase 33b): a start's pipelines are
/// the same set whichever thread built which. Serial where [`parallel_pipelines`] says so.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn build_in_order<J: Copy + Sync, R: Send>(
    jobs: &[J],
    build: impl Fn(J) -> R + Send + Sync,
) -> Vec<R> {
    match parallel_pipelines() {
        true => ackee_core::tasks::par_chunks_here(jobs, 1, |_, job| build(job[0])),
        false => jobs.iter().map(|&job| build(job)).collect(),
    }
}

/// Builds two things side by side on the worker pool (Phase 33b): two of the renderer's parts
/// whose pipelines do not depend on each other. One after the other where
/// [`parallel_pipelines`] says so.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn build_both<A: Send, B: Send>(
    a: impl FnOnce() -> A + Send,
    b: impl FnOnce() -> B + Send,
) -> (A, B) {
    match parallel_pipelines() {
        true => ackee_core::tasks::join(a, b),
        false => (a(), b()),
    }
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn build_both<A, B>(a: impl FnOnce() -> A, b: impl FnOnce() -> B) -> (A, B) {
    (a(), b())
}

/// wasm32 has no pool, and WebGPU's objects are not `Send`: the jobs run here, in order.
#[cfg(target_arch = "wasm32")]
pub(crate) fn build_in_order<J: Copy, R>(jobs: &[J], build: impl Fn(J) -> R) -> Vec<R> {
    jobs.iter().map(|&job| build(job)).collect()
}

fn create_scene_pipelines(
    device: &wgpu::Device,
    layouts: &SceneLayouts<'_>,
    shaders: &BuiltShaders,
    cache: Option<&wgpu::PipelineCache>,
) -> ScenePipelines {
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("ackee forward shader"),
        source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(&shaders.forward)),
    });
    let shadow_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("ackee shadow shader"),
        source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(&shaders.shadow)),
    });
    let static_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("ackee forward layout"),
        bind_group_layouts: &[
            Some(layouts.frame),
            Some(layouts.material),
            Some(layouts.object),
        ],
        immediate_size: 0,
    });
    let skinned_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("ackee skinned layout"),
        bind_group_layouts: &[
            Some(layouts.frame),
            Some(layouts.material),
            Some(layouts.object),
            Some(layouts.skin),
        ],
        immediate_size: 0,
    });
    let vertex_layout = wgpu::VertexBufferLayout {
        array_stride: size_of::<Vertex>() as u64,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &VERTEX_ATTRIBUTES,
    };
    let skin_vertex_layout = wgpu::VertexBufferLayout {
        array_stride: size_of::<SkinVertex>() as u64,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &SKIN_ATTRIBUTES,
    };

    let meshlet_shader = shaders.meshlet_draw.as_ref().map(|source| {
        device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("ackee meshlet shader"),
            source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(source)),
        })
    });
    let meshlet_layout = layouts.meshlet.map(|meshlet| {
        device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ackee meshlet layout"),
            bind_group_layouts: &[
                Some(layouts.frame),
                Some(layouts.material),
                Some(layouts.object),
                Some(meshlet),
            ],
            immediate_size: 0,
        })
    });
    // `reuse` builds the permutation a frame takes when its forward pass tests against the
    // pre-pass's depth (`Renderer::set_depth_reuse`): what is not behind it passes, nothing is
    // written, and both faces are drawn because the pre-pass drew both. A masked material still
    // cuts its texels out, which the pre-pass cut out the same way: a texel in front of the depth
    // it left there would otherwise pass.
    let forward_pipeline = |key: PipelineKey, reuse: bool| {
        let transparent = key.template == MaterialTemplate::Transparent;
        // A face is not a pipeline: `PipelineKey::all` builds these four and nothing else,
        // and a skin or eye material reaches the renderer as `Lit` or `Transparent` with a
        // `SurfaceKind` in its uniform. The arm is written the way the pre-pass and shadow
        // pipelines below write theirs.
        // Over the pre-pass's depth, with texture streaming's feedback built in, the entry
        // points that keep the depth test before the shader (`forward_entry`).
        let fragment_entry = forward_entry(key.template, reuse && shaders.early_feedback);
        let (layout, vertex_entry, buffers): (_, _, &[Option<wgpu::VertexBufferLayout<'_>>]) =
            if key.skinned {
                (
                    &skinned_layout,
                    "vs_skinned",
                    &[
                        Some(vertex_layout.clone()),
                        Some(skin_vertex_layout.clone()),
                    ],
                )
            } else {
                (&static_layout, "vs_main", &[Some(vertex_layout.clone())])
            };
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("ackee forward pipeline"),
            layout: Some(layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some(vertex_entry),
                compilation_options: Default::default(),
                buffers,
            },
            primitive: wgpu::PrimitiveState {
                cull_mode: (!key.double_sided && !reuse).then_some(wgpu::Face::Back),
                ..Default::default()
            },
            depth_stencil: Some(forward_depth(!transparent, reuse)),
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some(fragment_entry),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: crate::post::HDR_FORMAT,
                    blend: Some(if transparent {
                        wgpu::BlendState::ALPHA_BLENDING
                    } else {
                        wgpu::BlendState::REPLACE
                    }),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache,
        })
    };

    // The meshlet path draws the keys it can take and leaves the rest to the vertex path: a
    // skinned mesh is posed rather than fetched, and a transparent one has to be drawn back to
    // front, which a GPU that appends in whatever order its lanes finish cannot promise.
    let meshlet_pipeline = |key: PipelineKey, reuse: bool| {
        let (Some(shader), Some(layout)) = (meshlet_shader.as_ref(), meshlet_layout.as_ref())
        else {
            unreachable!("only asked for where the meshlet path is");
        };
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("ackee meshlet pipeline"),
            layout: Some(layout),
            vertex: wgpu::VertexState {
                module: shader,
                entry_point: Some("vs_meshlet"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState {
                cull_mode: (!key.double_sided && !reuse).then_some(wgpu::Face::Back),
                ..Default::default()
            },
            depth_stencil: Some(forward_depth(true, reuse)),
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: shader,
                entry_point: Some(forward_entry(key.template, reuse && shaders.early_feedback)),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: crate::post::HDR_FORMAT,
                    blend: Some(wgpu::BlendState::REPLACE),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache,
        })
    };

    // The same keys again through a mesh shader, where the adapter has one. The
    // fragment stages are the forward shader's either way, which is what makes the two paths
    // comparable: the same triangles reach the same shading.
    let mesh_shader = shaders.meshlet_mesh.as_ref().map(|source| {
        device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("ackee meshlet mesh shader"),
            source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(source)),
        })
    });
    // The same groups the vertex path binds: a mesh shader reads the same objects and the same
    // tables, and the layouts say so, so one bind group serves both.
    let task_layout = match (mesh_shader.as_ref(), layouts.meshlet) {
        (Some(_), Some(meshlet)) if layouts.mesh_shaders => Some(device.create_pipeline_layout(
            &wgpu::PipelineLayoutDescriptor {
                label: Some("ackee meshlet mesh layout"),
                bind_group_layouts: &[
                    Some(layouts.frame),
                    Some(layouts.material),
                    Some(layouts.object),
                    Some(meshlet),
                ],
                immediate_size: 0,
            },
        )),
        _ => None,
    };
    let task_pipeline = |key: PipelineKey, reuse: bool| {
        let (Some(shader), Some(layout)) = (mesh_shader.as_ref(), task_layout.as_ref()) else {
            unreachable!("only asked for where mesh shaders are");
        };
        device.create_mesh_pipeline(&wgpu::MeshPipelineDescriptor {
            label: Some("ackee meshlet mesh pipeline"),
            layout: Some(layout),
            task: None,
            mesh: wgpu::MeshState {
                module: shader,
                entry_point: Some("ms_meshlet"),
                compilation_options: crate::shader::mesh_stage_options(),
            },
            primitive: wgpu::PrimitiveState {
                cull_mode: (!key.double_sided && !reuse).then_some(wgpu::Face::Back),
                ..Default::default()
            },
            depth_stencil: Some(forward_depth(true, reuse)),
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: shader,
                entry_point: Some(forward_entry(key.template, reuse && shaders.early_feedback)),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: crate::post::HDR_FORMAT,
                    blend: Some(wgpu::BlendState::REPLACE),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview: None,
            cache,
        })
    };

    // Opaque shadows only need positions; masked ones also read UVs and the material.
    let masked_attributes = [
        VERTEX_ATTRIBUTES[0],
        VERTEX_ATTRIBUTES[2],
        VERTEX_ATTRIBUTES[4],
    ];
    // `mode` as `Draw::shadow_mode`: a dithered caster (2) is drawn with the masked vertex
    // stage and material, and a fragment stage that discards by the dither alone.
    let shadow = |mode: u8, skinned: bool| {
        let masked = mode != 0;
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ackee shadow layout"),
            bind_group_layouts: &[
                Some(layouts.shadow_light),
                masked.then_some(layouts.material),
                Some(layouts.object),
                skinned.then_some(layouts.skin),
            ],
            immediate_size: 0,
        });
        let position = wgpu::vertex_attr_array![0 => Float32x3];
        let vertex = wgpu::VertexBufferLayout {
            array_stride: size_of::<Vertex>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: if masked {
                &masked_attributes
            } else {
                &position
            },
        };
        let buffers = [Some(vertex), Some(skin_vertex_layout.clone())];
        let entry = match (masked, skinned) {
            (false, false) => "vs_shadow",
            (false, true) => "vs_shadow_skinned",
            (true, false) => "vs_shadow_masked",
            (true, true) => "vs_shadow_masked_skinned",
        };
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("ackee shadow pipeline"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shadow_shader,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                buffers: &buffers[..1 + usize::from(skinned)],
            },
            primitive: wgpu::PrimitiveState {
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Less),
                stencil: Default::default(),
                bias: wgpu::DepthBiasState {
                    constant: 2,
                    slope_scale: 2.0,
                    clamp: 0.0,
                },
            }),
            multisample: Default::default(),
            fragment: masked.then(|| wgpu::FragmentState {
                module: &shadow_shader,
                entry_point: Some(match mode {
                    2 => "fs_shadow_dithered",
                    _ => "fs_shadow_masked",
                }),
                compilation_options: Default::default(),
                targets: &[],
            }),
            multiview_mask: None,
            cache,
        })
    };
    // The coloured shadow layer. It reads the same vertices and material as a masked shadow
    // -- UVs and the base colour texture -- and writes a colour rather than only a depth, so
    // it borrows the masked vertex entry points and multiplies into the target.
    let tint = |skinned: bool| {
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ackee coloured shadow layout"),
            bind_group_layouts: &[
                Some(layouts.shadow_light),
                Some(layouts.material),
                Some(layouts.object),
                skinned.then_some(layouts.skin),
            ],
            immediate_size: 0,
        });
        let vertex = wgpu::VertexBufferLayout {
            array_stride: size_of::<Vertex>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &masked_attributes,
        };
        let buffers = [Some(vertex), Some(skin_vertex_layout.clone())];
        // result = source * destination: every caster in the way multiplies what it lets
        // through, and two panes tint twice.
        let multiply = wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::Dst,
            dst_factor: wgpu::BlendFactor::Zero,
            operation: wgpu::BlendOperation::Add,
        };
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("ackee coloured shadow pipeline"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shadow_shader,
                entry_point: Some(match skinned {
                    true => "vs_shadow_masked_skinned",
                    false => "vs_shadow_masked",
                }),
                compilation_options: Default::default(),
                buffers: &buffers[..1 + usize::from(skinned)],
            },
            primitive: wgpu::PrimitiveState {
                cull_mode: None,
                ..Default::default()
            },
            // No depth: the layer is half the cascade's size, and a render pass wants every
            // attachment the same. A caster hidden behind a wall tints a shadow the wall has
            // already made black, so the test buys nothing here.
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shadow_shader,
                entry_point: Some("fs_shadow_tint"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: crate::shadows::TINT_FORMAT,
                    blend: Some(wgpu::BlendState {
                        color: multiply,
                        alpha: multiply,
                    }),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache,
        })
    };
    let overdraw = |skinned: bool| {
        let (layout, vertex_entry, buffers): (_, _, &[Option<wgpu::VertexBufferLayout<'_>>]) =
            if skinned {
                (
                    &skinned_layout,
                    "vs_skinned",
                    &[
                        Some(vertex_layout.clone()),
                        Some(skin_vertex_layout.clone()),
                    ],
                )
            } else {
                (&static_layout, "vs_main", &[Some(vertex_layout.clone())])
            };
        let additive = wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::One,
            dst_factor: wgpu::BlendFactor::One,
            operation: wgpu::BlendOperation::Add,
        };
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("ackee overdraw pipeline"),
            layout: Some(layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some(vertex_entry),
                compilation_options: Default::default(),
                buffers,
            },
            primitive: wgpu::PrimitiveState {
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(false),
                depth_compare: Some(wgpu::CompareFunction::Always),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_overdraw"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: crate::post::HDR_FORMAT,
                    blend: Some(wgpu::BlendState {
                        color: additive,
                        alpha: additive,
                    }),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache,
        })
    };

    // Every pipeline of the set, in the order they were once built one after another (Phase
    // 33b): built on the worker pool, the calling thread taking its share, and collected in
    // this order, so the set is the one a serial build makes. `ACKEE_PARALLEL_PIPELINES=off`
    // builds them on this thread alone, which is how the two are compared.
    let meshlets = meshlet_shader.is_some() && meshlet_layout.is_some();
    let tasks = task_layout.is_some();
    let meshlet_keys = |reuse: bool| {
        PipelineKey::all()
            .filter(move |key| key.takes_meshlets() && (!reuse || key.reuse_key() == Some(*key)))
    };
    let mut jobs: Vec<SceneJob> = Vec::new();
    jobs.extend(PipelineKey::all().map(|key| SceneJob::Forward(key, false)));
    jobs.extend(
        PipelineKey::all()
            .filter(|key| key.reuse_key() == Some(*key))
            .map(|key| SceneJob::Forward(key, true)),
    );
    for reuse in [false, true] {
        if meshlets {
            jobs.extend(meshlet_keys(reuse).map(|key| SceneJob::Meshlet(key, reuse)));
        }
    }
    for reuse in [false, true] {
        if tasks {
            jobs.extend(meshlet_keys(reuse).map(|key| SceneJob::Task(key, reuse)));
        }
    }
    jobs.extend([false, true].map(SceneJob::Overdraw));
    for mode in 0..3 {
        jobs.extend([false, true].map(|skinned| SceneJob::Shadow(mode, skinned)));
    }
    if layouts.coloured_shadows {
        jobs.extend([false, true].map(SceneJob::Tint));
    }
    let build = |job: SceneJob| match job {
        SceneJob::Forward(key, reuse) => forward_pipeline(key, reuse),
        SceneJob::Meshlet(key, reuse) => meshlet_pipeline(key, reuse),
        SceneJob::Task(key, reuse) => task_pipeline(key, reuse),
        SceneJob::Overdraw(skinned) => overdraw(skinned),
        SceneJob::Shadow(mode, skinned) => shadow(mode, skinned),
        SceneJob::Tint(skinned) => tint(skinned),
    };
    let built = build_in_order(&jobs, build);
    let mut forward = std::collections::HashMap::new();
    let mut forward_reuse = std::collections::HashMap::new();
    let mut meshlet = std::collections::HashMap::new();
    let mut meshlet_reuse = std::collections::HashMap::new();
    let mut meshlet_tasks = std::collections::HashMap::new();
    let mut meshlet_tasks_reuse = std::collections::HashMap::new();
    let mut overdraw_pipelines = Vec::with_capacity(2);
    let mut shadow_pipelines = Vec::with_capacity(6);
    let mut tints = Vec::with_capacity(2);
    for (job, pipeline) in jobs.into_iter().zip(built) {
        match job {
            SceneJob::Forward(key, false) => drop(forward.insert(key, pipeline)),
            SceneJob::Forward(key, true) => drop(forward_reuse.insert(key, pipeline)),
            SceneJob::Meshlet(key, false) => drop(meshlet.insert(key, pipeline)),
            SceneJob::Meshlet(key, true) => drop(meshlet_reuse.insert(key, pipeline)),
            SceneJob::Task(key, false) => drop(meshlet_tasks.insert(key, pipeline)),
            SceneJob::Task(key, true) => drop(meshlet_tasks_reuse.insert(key, pipeline)),
            SceneJob::Overdraw(_) => overdraw_pipelines.push(pipeline),
            SceneJob::Shadow(..) => shadow_pipelines.push(pipeline),
            SceneJob::Tint(_) => tints.push(pipeline),
        }
    }
    let pair = |pipelines: &mut std::vec::IntoIter<wgpu::RenderPipeline>| {
        [
            pipelines.next().expect("built"),
            pipelines.next().expect("built"),
        ]
    };
    let mut shadow_pipelines = shadow_pipelines.into_iter();
    ScenePipelines {
        forward,
        meshlet,
        meshlet_tasks,
        forward_reuse,
        meshlet_reuse,
        meshlet_tasks_reuse,
        overdraw: pair(&mut overdraw_pipelines.into_iter()),
        shadows: [
            pair(&mut shadow_pipelines),
            pair(&mut shadow_pipelines),
            pair(&mut shadow_pipelines),
        ],
        tints,
        shadows_morphing: std::collections::HashMap::new(),
        overdraw_morphing: std::collections::HashMap::new(),
        morph_parts: MorphPipelineParts {
            forward: shader,
            shadow: shadow_shader,
            frame: layouts.frame.clone(),
            material: layouts.material.clone(),
            object: layouts.object.clone(),
            shadow_light: layouts.shadow_light.clone(),
            morph: layouts.morph.clone(),
            cache: cache.cloned(),
        },
    }
}

fn rgba8_format(color_space: ColorSpace) -> wgpu::TextureFormat {
    match color_space {
        ColorSpace::Srgb => wgpu::TextureFormat::Rgba8UnormSrgb,
        ColorSpace::Linear => wgpu::TextureFormat::Rgba8Unorm,
    }
}

/// The camera's view matrix, recovered from its projection and view-projection.
/// The largest a transform scales anything by: a bounding sphere scaled unevenly still has to
/// hold the model, so the biggest axis is the one that counts.
/// How much of the screen's height a model's bounding sphere covers, which is what a level of
/// detail is chosen by. An orthographic camera has no distance in it, so the sphere is simply
/// its size over the view's.
fn screen_size(view: &FrameCamera, model: &Mat4, bounds: &Aabb) -> f32 {
    let centre = model.transform_point3((bounds.min + bounds.max) * 0.5);
    let radius = ((bounds.max - bounds.min) * 0.5).length() * model_scale(model);
    match view.perspective {
        true => {
            let distance = (centre - view.position).dot(view.forward).max(view.near);
            radius / distance * view.projection.y_axis.y
        }
        // The orthographic projection's Y scale is two over the view's height.
        false => radius * view.projection.y_axis.y,
    }
}

/// The levels of detail one mesh draws at, and each one's fade: none for a mesh drawn as it
/// is (it has no levels, or its mesh is gone), the level its size on screen picks, or the two
/// either side of a crossover each dithered to a fraction. Over the mesh pool alone, so that
/// extraction's walk can call it on the worker pool (Phase 23).
fn level_choice(
    meshes: &crate::shared_pool::SharedPool<GpuMesh>,
    view: &FrameCamera,
    model: Mat4,
    renderer: MeshRenderer,
    lods: Option<&crate::components::MeshLods>,
    scalability: &crate::scalability::Scalability,
) -> Vec<(usize, f32)> {
    let Some(lods) = lods.filter(|lods| lods.levels.len() > 1) else {
        return Vec::new();
    };
    let Some(mesh) = meshes.get(renderer.mesh) else {
        return Vec::new();
    };
    let (index, fade) =
        lods.select(scalability.biased_screen_size(screen_size(view, &model, &mesh.bounds)));
    if fade >= 1.0 || index + 1 >= lods.levels.len() {
        return vec![(index, 1.0)];
    }
    // Mid-crossover: both levels. The fine one keeps the dither cells below `fade`; the
    // coarse one is given the negative of the same number, which is how it is told to keep
    // the cells the other left. Two draws each keeping "half" would otherwise keep the
    // same half, and the coarse level would never appear at all.
    vec![(index, fade), (index + 1, fade - 1.0)]
}

/// The draws of the model's own mesh at the levels [`level_choice`] picked: the mesh itself
/// where it picked none.
fn levels_at(
    chosen: &[(usize, f32)],
    entity: Option<Entity>,
    model: Mat4,
    renderer: MeshRenderer,
    lods: Option<&crate::components::MeshLods>,
) -> Vec<(Option<Entity>, Mat4, MeshRenderer, f32)> {
    let Some(lods) = lods.filter(|lods| lods.levels.len() > 1 && !chosen.is_empty()) else {
        return vec![(entity, model, renderer, 1.0)];
    };
    chosen
        .iter()
        .map(|&(index, fade)| {
            let level = &lods.levels[index];
            (
                entity,
                model,
                MeshRenderer {
                    mesh: level.mesh,
                    material: level.material.unwrap_or(renderer.material),
                },
                fade,
            )
        })
        .collect()
}

/// Whether a model's levels carry their own further primitives ([`MeshLods::level_parts`]).
///
/// [`MeshLods::level_parts`]: crate::components::MeshLods::level_parts
fn has_level_parts(lods: &crate::components::MeshLods) -> bool {
    lods.levels.len() > 1 && lods.level_parts.len() == lods.levels.len()
}

/// Binds what a morphing draw needs beyond an ordinary one: the group holding its delta texture
/// and its eight pairs, and the per-vertex rows in a vertex buffer of its own.
///
/// A draw that is skinned as well binds the palette at the same group -- there is no fifth bind
/// group to put it in on the tier this path exists for -- so the two dynamic offsets go in
/// binding order, the palette then the pairs.
#[allow(
    clippy::too_many_arguments,
    reason = "a morphing draw is exactly this many things"
)]
fn bind_morphing_draw(
    pass: &mut wgpu::RenderPass<'_>,
    groups: &std::collections::HashMap<(u64, bool), wgpu::BindGroup>,
    mesh: &GpuMesh,
    handle: Handle<GpuMesh>,
    skinned: bool,
    skin: Option<u32>,
    morph: Option<u32>,
) {
    let (Some(group), Some(morph), Some(table)) = (
        groups.get(&(handle.to_bits(), skinned)),
        morph,
        mesh.vertex_morphs.as_ref(),
    ) else {
        return;
    };
    match (skinned, skin) {
        (true, Some(skin)) => pass.set_bind_group(3, group, &[skin, morph]),
        _ => pass.set_bind_group(3, group, &[morph]),
    }
    if skinned && let Some(buffer) = mesh.skin_buffer.as_ref() {
        pass.set_vertex_buffer(1, buffer.slice(..));
    }
    pass.set_vertex_buffer(morph_row_slot(skinned), table.rows.slice(..));
}

/// Binds a draw's vertices and indices: the mesh's slices of the arena (Phase 33a) or its own
/// buffers, or for its vertices the copy the skinning pass posed into the arena. Returns
/// whether there is anything to draw.
///
/// A posed copy is an ordinary mesh by the time anything draws it -- the deformation is already
/// in the numbers -- so this is the whole of what the raster passes had to learn. The indices
/// stay the source mesh's: posing moves vertices and never re-topologises, and the arena slice
/// starts at the copy so a mesh-local index lands on the right one. A mesh drawn from the arena
/// is bound the same way, from its first vertex and its first index, so the draw that follows is
/// issued exactly as it was when every mesh had buffers of its own.
fn bind_draw_geometry(
    pass: &mut wgpu::RenderPass<'_>,
    handle: Handle<GpuMesh>,
    mesh: &GpuMesh,
    posed: Option<u32>,
    arena: Option<&GeometryArena>,
) -> bool {
    let Some(buffers) = mesh.buffers(handle, arena) else {
        return false;
    };
    let (Some(vertices), Some(indices)) = (buffers.vertex_slice(), buffers.index_slice()) else {
        return false;
    };
    match posed.zip(arena) {
        Some((offset, arena)) => pass.set_vertex_buffer(
            0,
            arena
                .vertex_buffer()
                .slice(u64::from(offset) * crate::geometry::ARENA_VERTEX_STRIDE..),
        ),
        None => pass.set_vertex_buffer(0, vertices),
    }
    pass.set_index_buffer(indices, wgpu::IndexFormat::Uint32);
    true
}

fn model_scale(model: &Mat4) -> f32 {
    model
        .x_axis
        .truncate()
        .length()
        .max(model.y_axis.truncate().length())
        .max(model.z_axis.truncate().length())
}

fn view_proj_view(camera: &FrameCamera) -> Mat4 {
    camera.projection.inverse() * camera.view_proj
}

/// A filterable 2D texture visible to fragment shaders.
/// The material group's entries.
///
/// The Downlevel tier is promised sixteen sampled textures a fragment stage, and the forward
/// pass binds this group and the frame group, so between them they have to fit. The frame
/// group spends nine of it; this spends seven, and the three maps the Full tier adds are the
/// ones it has room for.
///
/// The Downlevel tier keeps every material extension and loses only the per-texel variation of
/// four of them: without the packed layer map a material's transmission, thickness, iridescence
/// thickness and anisotropy are its factors alone, so its glass is still glass and its brushed
/// metal still stretches -- uniformly. Parallax and the detail normal go with it. That is the
/// same trade the tier makes for decals, the aerial perspective and the fog's shadows.
pub(crate) fn material_layout_entries(
    full: bool,
    texture_feedback: bool,
) -> Vec<wgpu::BindGroupLayoutEntry> {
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
    let mut entries = vec![
        uniform(0),
        material_texture_entry(1),
        wgpu::BindGroupLayoutEntry {
            binding: 2,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
            count: None,
        },
        material_texture_entry(3),
        material_texture_entry(4),
        material_texture_entry(5),
        material_texture_entry(6),
        // The global material parameters: one buffer every material points at.
        uniform(7),
        // The extension maps a material of any tier can have: clearcoat and sheen.
        material_texture_entry(8),
        material_texture_entry(9),
    ];
    if full {
        // The packed layer map, the height map parallax walks, and the detail normal over it.
        entries.extend([
            material_texture_entry(10),
            material_texture_entry(11),
            material_texture_entry(12),
        ]);
    }
    if full && texture_feedback {
        // Texture streaming's feedback (Phase 28i): one buffer every material binds, which
        // only shaders built with `TEXTURE_FEEDBACK` write.
        entries.push(wgpu::BindGroupLayoutEntry {
            binding: 13,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only: false },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        });
    }
    entries
}

fn material_texture_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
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

/// The newest modification time of any file under `dir`.
fn newest_modification(dir: &std::path::Path) -> Option<std::time::SystemTime> {
    let mut newest = None;
    let mut pending = vec![dir.to_path_buf()];
    while let Some(dir) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                pending.push(path);
            } else if let Ok(modified) = entry.metadata().and_then(|m| m.modified()) {
                newest = newest.max(Some(modified));
            }
        }
    }
    newest
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Where a frame's own work spans half the interval, the copies go by place: the first
    /// place for the generated frame that leaves one for the real frame nearly half the
    /// interval on, with DLSS's own work before a command buffer counted before its place.
    /// With room to wait for a command buffer, they go by time.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn copies_go_by_place_where_the_frame_leaves_no_room() {
        let ms = |ms: f64| Some(ms / 1000.0);
        // The villa at 1600x900 with FSR 3: its command buffers (ms), then a 2.64 ms pass.
        let mut schedule = CopySchedule {
            lasting: [0.0, 0.1, 0.0, 0.6, 1.0, 3.1, 0.7, 0.2, 0.0, 0.0]
                .map(ms)
                .to_vec(),
            before: vec![ms(0.0); 10],
            generation: ms(2.64),
            ..CopySchedule::default()
        };
        let interval = |ms: f64| Some(std::time::Duration::from_secs_f64(ms / 1000.0));
        assert_eq!(schedule.placing(interval(16.7)), None, "60 fps leaves room");
        let (generated, real) = schedule.placing(interval(8.9)).expect("placed");
        let places: [f64; 11] = [0.0, 0.0, 0.1, 0.1, 0.7, 1.7, 4.8, 5.5, 5.7, 5.7, 5.7];
        let gap = places[real] - places[generated] + 0.05;
        assert!(
            (gap - 4.45).abs() <= 8.9 * 0.05,
            "{gap} ms from place {generated} to {real}"
        );
        assert!(schedule.by_place());
        // The same places stay while they do nearly as well.
        assert_eq!(schedule.placing(interval(9.0)), Some((generated, real)));
        // DLSS's own submits before the eighth command buffer come before the copy there.
        let mut dlss = CopySchedule {
            lasting: [0.0, 0.1, 0.0, 0.6, 0.5, 1.5, 0.4, 0.2, 0.0]
                .map(ms)
                .to_vec(),
            before: [0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0]
                .map(ms)
                .to_vec(),
            generation: ms(2.2),
            ..CopySchedule::default()
        };
        let (generated, real) = dlss.placing(interval(6.7)).expect("placed");
        let places: [f64; 10] = [0.0, 0.0, 0.1, 0.1, 0.7, 1.2, 2.7, 4.1, 4.3, 4.3];
        let gap = places[real] - places[generated] + 0.05;
        assert!(
            (gap - 3.35).abs() <= 6.7 * 0.02,
            "{gap} ms from place {generated} to {real}"
        );
        assert_eq!(dlss.placing(None), None, "nothing known, nothing placed");
    }

    /// An oversized texture is a bug in an asset, not in the GPU, and the renderer's answer is
    /// to draw the biggest version of it the device can hold rather than to fail validating.
    #[test]
    fn textures_too_large_for_the_device_are_cut_down_to_it() {
        assert!(fits_texture_limit(2048, 2048, 2048));
        assert!(!fits_texture_limit(4096, 16, 2048));
        assert!(!fits_texture_limit(16, 4096, 2048));

        assert_eq!(mip_size(8192, 2048, 0), (8192, 2048));
        assert_eq!(mip_size(8192, 2048, 2), (2048, 512));
        // Never below one texel, however deep the chain goes.
        assert_eq!(mip_size(8, 1, 9), (1, 1));

        // A full chain down to 1x1: 8192 needs two levels dropped to reach 2048.
        let chain = 14;
        assert_eq!(levels_over_limit(8192, 8192, chain, 2048), 2);
        assert_eq!(levels_over_limit(8192, 128, chain, 2048), 2);
        // Already small enough: nothing is dropped, whatever the chain holds.
        assert_eq!(levels_over_limit(1024, 2048, chain, 2048), 0);
        assert_eq!(levels_over_limit(1024, 2048, 1, 2048), 0);
        // A chain that stops before a level that fits keeps its last one, and the caller can
        // see that it is still too big.
        assert_eq!(levels_over_limit(8192, 8192, 2, 2048), 1);
        assert!(!fits_texture_limit(4096, 4096, 2048));
    }

    /// A raw image has no smaller version of itself in the file, so one is averaged out of it.
    #[test]
    fn oversized_images_are_box_downsampled_until_they_fit() {
        let image = ImageData {
            width: 8,
            height: 4,
            rgba8: (0..8 * 4).flat_map(|_| [10u8, 20, 30, 255]).collect(),
        };
        let fitted = downsample_to_fit(&image, ColorSpace::Linear, 2);
        assert_eq!((fitted.width, fitted.height), (2, 1));
        assert_eq!(fitted.rgba8.len(), 2 * 4);
        // A flat image averages to itself: the filter is a box, not a blur towards black.
        assert_eq!(&fitted.rgba8[..4], &[10, 20, 30, 255]);

        // Halved at least once even when one side already fitted, because the other did not.
        let wide = downsample_to_fit(&image, ColorSpace::Linear, 4);
        assert_eq!((wide.width, wide.height), (4, 2));
    }
}

//! wgpu-based renderer.
//!
//! A forward renderer with metallic-roughness PBR (normal, metallic-roughness, occlusion
//! and emissive maps; mipmapped, anisotropic sampling), a directional light with PCF
//! shadows, and HDR post-processing (bloom, ACES tonemapping). It renders to a window
//! surface or to an offscreen texture (for tests and screenshots), and supports
//! replacing meshes and textures in place for asset hot reload.
//!
//! Each frame is a [`graph::RenderGraph`] of passes (shadow, forward, post-processing, UI).
//! Features are written against two capability tiers ([`RenderCaps`]), and shaders go
//! through a small preprocessor ([`shader`]) that also reloads them from disk in
//! development.
#![expect(unsafe_code, reason = "raw Vulkan and D3D12 through wgpu-hal")]

pub mod animation;
pub mod appearance;
mod asset_changes;
pub mod atmosphere;
pub mod backend;
mod camera_effects;
mod caps;
pub mod cloth;
mod cloth_pass;
pub mod clouds;
pub mod clustered;
pub mod color_vision;
mod components;
pub mod ddgi;
pub mod debug_lines;
pub mod decals;
pub mod deferred;
mod device_health;
pub mod device_memory;
mod dlss_device;
pub mod dynamic_resolution;
mod environment;
mod error;
pub mod exposure;
pub mod faces;
pub mod flares;
pub mod fog;
pub mod foliage;
mod frame_generation;
mod frame_meshes;
mod geometry;
pub mod gpu_breadcrumbs;
#[cfg(target_vendor = "apple")]
mod gpu_capture;
mod gpu_scene;
mod gpu_timing;
pub mod grading;
pub mod graph;
pub mod hair;
mod hair_pass;
mod hidden;
pub mod highlight;
pub mod impostor;
pub mod low_latency;
mod material_twins;
pub mod mega_geometry;
pub mod meshlets;
pub mod mobile;
mod morphs;
pub mod msdf;
pub mod native_caps;
pub mod opacity_micromap;
mod overlay;
mod parameters;
pub mod particles;
mod pipeline_cache;
mod pipeline_warm;
pub mod planar;
mod post;
pub mod post_effects;
pub mod precipitation;
mod presence;
mod present_timing;
pub mod presentation;
mod probes;
mod ray_reconstruction;
mod ray_reflections;
mod ray_scene;
pub mod reflection_probes;
mod renderer;
pub mod rooms;
pub mod scalability;
pub mod scope;
mod screen_space;
pub mod shader;
pub mod shadows;
mod shared_pool;
mod skinning;
pub mod sky_events;
pub mod smoke;
pub mod splash;
mod subsurface;
pub mod surface_state;
pub mod terrain;
pub mod testing;
pub mod text;
mod texture_feedback;
mod texture_streaming;
pub mod thermal;
pub mod thermal_view;
pub mod toon;
pub mod trails;
pub mod two_d;
pub mod ui;
mod upscaling;
pub mod vat;
mod virtual_cull;
pub mod virtual_geometry;
mod virtual_geometry_cpu;
mod virtual_raster;
mod virtual_software;
pub mod visibility;
pub mod voxel;
#[cfg(windows)]
mod vulkan_device;
#[cfg(windows)]
mod vulkan_raw;
pub mod water;
pub mod wind_volume;

pub use ackee_upscale::Quality as UpscalerQuality;
/// The network DLSS Super Resolution runs ([`Renderer::set_dlss_model`]).
pub use ackee_upscale::dlss::DlssModel;
pub use ackee_upscale::dlss::set_project_id as set_dlss_project_id;
/// How far below the output an upscaler draws ([`PostSettings::upscaler_quality`]).
pub use ackee_upscale::metalfx;
pub use appearance::Appearance;
pub use camera_effects::{DepthOfField, MotionBlur, circle_of_confusion};
pub use caps::{RenderCaps, Tier};
pub use cloth::{
    ClothCapsule, ClothConstraint, ClothParams, ClothRenderer, ClothStats, ClothTopology,
    MAX_CLOTH_CAPSULES, MAX_DOWNLEVEL_CLOTH_VERTICES, build_cloth,
};
pub use clouds::{
    CloudSettings, CloudsFrame, DEFAULT_BOTTOM as CLOUD_DEFAULT_BOTTOM,
    DEFAULT_DENSITY as CLOUD_DEFAULT_DENSITY, DEFAULT_TOP as CLOUD_DEFAULT_TOP,
    SHADOW_EXTENT as CLOUD_SHADOW_EXTENT, SHADOW_SIZE as CLOUD_SHADOW_SIZE,
};
pub use components::{
    Camera, Camera2d, Decal, DirectionalLight, DiscLight, FogVolume, HORIZON_FADE_DEGREES,
    LodLevel, MAX_DIRECTIONAL_LIGHTS, MAX_JOINTS, MAX_JOINTS_DOWNLEVEL, MaterialParameter,
    MeshLods, MeshPart, MeshParts, MeshRenderer, MorphWeights, PointLight, RectLight,
    ReflectionProbe, RenderVolume, SkinnedMeshRenderer, SpotLight, Sprite, VirtualMeshRenderer,
    horizon_fade,
};
pub use debug_lines::DebugLine;
pub use deferred::{DeferredFallback, DeferredStats, GBufferView, RenderPipeline};
pub use dlss_device::allow_dlss;
pub use dynamic_resolution::{DynamicResolution, FrameTiming, ResolutionController};
pub use environment::DOWNLEVEL_MAX_BACKDROP_SIZE;
pub use error::RenderError;
pub use exposure::{
    AutoExposure, Exposure, MIDDLE_GREY, PhysicalCamera, ev100_from_luminance, exposure_from_ev100,
};
pub use faces::{EyeParams, SkinParams, SurfaceKind, TeethParams, WRINKLE_MAPS, WrinkleDrive};
pub use flares::LensFlare;
pub use foliage::{
    FoliageDesc, FoliageGround, FoliageImpostor, FoliageInstanceDesc, FoliageLayerDesc,
    FoliageLeaf, FoliageLodDesc, FoliageRenderer, GpuFoliage, MAX_FOLIAGE_LODS,
};
pub use frame_generation::{PresentRecord, PresentedImage};
pub use gpu_scene::{OBJECT_CHUNK, RenderStats};
pub use grading::{
    ColorGrading, DisplayBrightness, DisplayOutput, FilmEffects, LiftGammaGain,
    NEUTRAL_TEMPERATURE, ShadowsMidtonesHighlights, Tonemapper, color_from_temperature,
    white_balance,
};
pub use hair::{
    BuiltGroom, GpuGroom, GroomData, HAIR_POINTS, HAIR_SEGMENTS, HairCapsule, HairCardMesh,
    HairCardVertex, HairMaterial, HairPhysics, HairRenderer, HairRoot, HairSettings, HairStats,
    MAX_CHILDREN, MAX_HAIR_CAPSULES, build_groom,
};
pub use highlight::{Highlight, HighlightMode};
pub use impostor::{GpuImpostor, ImpostorInstance, ImpostorSettings, MeshImpostor, view_axes};
pub use low_latency::{
    LatencyMarker, LatencyReport, LatencyTechnology, LowLatency, LowLatencyMode, allow_low_latency,
};
pub use morphs::VERTEX_MORPH_SLOTS;
pub use native_caps::NativeCaps;
pub use opacity_micromap::{OpacityMicromapBinding, allow_opacity_micromaps};
pub use parameters::{MAX_MATERIAL_PARAMETERS, WIND_PARAMETER};
pub use particles::{CurveTables, Particle, ParticleDepthHit, ParticleEmitter, ParticleHit};
pub use pipeline_cache::set_pipeline_cache_directory;
pub use pipeline_warm::{PipelineWarmList, WarmForward};
pub use planar::PlanarReflection;
pub use post::{
    AmbientOcclusion, AntiAliasing, DEFAULT_SHARPNESS, PostSettings, RAY_TRACED_MAX_ROUGHNESS,
    ReflectionMode, ReflectionResolution, Reflections,
};
pub use post_effects::{PostEffect, PostStage};
pub use precipitation::{
    DOWNLEVEL_DROPS, OCCLUSION_CELL, OCCLUSION_EXTENT, OCCLUSION_PERIOD, OCCLUSION_SIZE_DOWNLEVEL,
    OCCLUSION_SIZE_FULL, PrecipitationCounters, PrecipitationDropGpu, PrecipitationFrame,
    PrecipitationHit, PrecipitationKind, RAIN_DROPS, RAIN_EXTENT, RAIN_FALL_SPEED, SNOW_EXTENT,
    SNOW_FALL_SPEED, SNOW_FLAKES, SPLASH_SLOTS,
};
pub use presence::{Drawn, is_headless};
#[cfg(not(target_arch = "wasm32"))]
pub use presence::{insert_renderer, remove_renderer};
pub use presentation::VsyncMode;
pub use ray_reconstruction::RayReconstructionGuideImages;
pub use reflection_probes::{MAX_REFLECTION_PROBES, REFLECTION_PROBE_MIPS, REFLECTION_PROBE_SIZE};
#[doc(hidden)]
pub use renderer::set_parallel_pipelines;
pub use renderer::{
    ALLOCATION_KINDS, AllocatorReport, GeometryMemoryReport, GpuMemoryReport, GpuMesh, GpuTexture,
    KindUsage, Material, MaterialDesc, MaterialTexture, PassBuffer, PassImage, PassTexels,
    PassView, Readback, Renderer, RendererInfo, TextureOptions, TextureStreamingStats, WindowStart,
    allocation_kind, file_allocations, read_texture, read_texture_async,
};
pub use renderer::{CapturePassSet, CapturePasses};
pub use renderer::{
    DebugView, MAX_PHOTOMETRIC_PROFILES, MaterialTemplate, VIEW_MODEL_DEPTH, WIND_MAX_SCALE,
    WIND_REFERENCE_SPEED, WindFrame,
};
pub use renderer::{GRAPH_GLOBALS, GRAPH_PARAMETERS, GraphId, GraphMaterial, GraphShader};
pub use rooms::{Portal, Room, RoomReport};
pub use scalability::{Scalability, TextureGroupLimits};
pub use smoke::{SmokeState, SmokeVolume, smoke_state};

/// Reads a texture again from where it was first loaded, on a VFS worker: what a texture that
/// streams from memory makes its levels from rather than keeping them (ADR 0161,
/// [`Renderer::upload_texture_data_reloadable`]).
pub type TextureReload =
    std::sync::Arc<dyn Fn() -> Result<ackee_asset::TextureData, String> + Send + Sync + 'static>;
pub use scope::ScopeView;
pub use skinning::{MORPH_WEIGHT_SLOTS, SkinningMode};
pub use splash::{StartupSplash, set_startup_splash};
pub use subsurface::{DiffusionProfile, MAX_DIFFUSION_PROFILES};
pub use surface_state::{
    DOWNLEVEL_SURFACE_STEP, SURFACE_LAYERS, SURFACE_RESOLUTION, SURFACE_UPLOAD_PERIOD,
    SurfaceStateFrame,
};
pub use terrain::{
    GpuTerrain, TerrainDesc, TerrainLayerLook, TerrainLayerTextures, TerrainRenderer,
    TerrainTextureMisfit,
};
pub use thermal_view::{Heat, ThermalView};
pub use toon::{OutlineSettings, ToonSettings};
pub use trails::{Trail, TrailPoint, TrailRenderer};
pub use vat::{GpuVat, VatImpostor, VatInstance, VatRenderer};
pub use virtual_geometry::{
    MAX_VIRTUAL_MATERIALS, PAGE_BYTES, PAGE_WORDS, RasterPath, StreamingSettings, VirtualMesh,
    VirtualRasterPath, VirtualSettings,
};
pub use virtual_software::SoftwareAtomics;
pub use visibility::Visibility;
pub use wind_volume::{WIND_VOLUME_CELLS, WIND_VOLUME_SPACING, WindVolumeFrame};

pub use ddgi::{
    PROBE_CASCADES, PROBE_COUNTS, PROBE_IRRADIANCE_SIZE, PROBE_MAX_OFFSET, PROBE_RAYS,
    PROBE_UPDATE_FRACTION, ProbeCascade, ProbeSettings, ProbeSnapshot,
};
pub use voxel::{
    SETTLE_FRAMES, VOXEL_CASCADES, VOXEL_RESOLUTION, VOXELS_PER_CASCADE, VoxelCascade,
    VoxelSettings, VoxelSnapshot,
};

/// Re-exported so applications can pass wgpu surface targets without a direct dependency.
pub use ackee_asset::ColorSpace;
pub use wgpu;

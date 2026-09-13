//! wgpu-based renderer.
//!
//! A forward renderer with metallic-roughness PBR, a directional light with PCF
//! shadows, and HDR post-processing (bloom, ACES tonemapping). It renders to a window
//! surface or to an offscreen texture (for tests and screenshots), and supports
//! replacing meshes and textures in place for asset hot reload.

pub mod animation;
mod components;
mod error;
mod overlay;
pub mod particles;
mod post;
mod renderer;
pub mod ui;

pub use components::{
    Camera, Camera2d, DirectionalLight, MAX_JOINTS, MeshRenderer, SkinnedMeshRenderer, Sprite,
};
pub use error::RenderError;
pub use particles::ParticleEmitter;
pub use post::PostSettings;
pub use renderer::{
    GpuMesh, GpuTexture, Material, MaterialDesc, Renderer, RendererInfo, read_texture,
};

/// Re-exported so applications can pass wgpu surface targets without a direct dependency.
pub use wgpu;

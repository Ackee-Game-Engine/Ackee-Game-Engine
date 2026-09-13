//! wgpu-based renderer.
//!
//! A forward renderer with metallic-roughness PBR, a directional light with PCF
//! shadows, and HDR post-processing (bloom, ACES tonemapping). It renders to a window
//! surface or to an offscreen texture (for tests and screenshots), and supports
//! replacing meshes and textures in place for asset hot reload.

mod components;
mod error;
mod post;
mod renderer;

pub use components::{Camera, DirectionalLight, MeshRenderer};
pub use error::RenderError;
pub use post::PostSettings;
pub use renderer::{
    GpuMesh, GpuTexture, Material, MaterialDesc, Renderer, RendererInfo, read_texture,
};

/// Re-exported so applications can pass wgpu surface targets without a direct dependency.
pub use wgpu;

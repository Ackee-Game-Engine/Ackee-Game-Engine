//! wgpu-based renderer.
//!
//! Phase 1: a forward renderer with textured, lit meshes, rendering either to a
//! window surface or to an offscreen texture (for tests and screenshots). The
//! render graph, PBR, shadows and post-processing arrive in Phase 3.

mod components;
mod error;
mod renderer;

pub use components::{Camera, DirectionalLight, MeshRenderer};
pub use error::RenderError;
pub use renderer::{GpuMesh, GpuTexture, Material, MaterialDesc, Renderer, RendererInfo};

/// Re-exported so applications can pass wgpu surface targets without a direct dependency.
pub use wgpu;

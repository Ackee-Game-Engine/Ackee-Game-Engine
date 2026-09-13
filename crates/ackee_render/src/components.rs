//! ECS components the renderer reads each frame.

use ackee_core::Handle;
use ackee_ecs::Component;

use crate::renderer::{GpuMesh, Material};

/// A perspective camera. Uses the entity's `Transform` for its position and orientation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Camera {
    pub fov_y_radians: f32,
    pub near: f32,
    pub far: f32,
    /// Linear RGBA color the frame is cleared to.
    pub clear_color: [f64; 4],
    /// The first active camera found is used to render the frame.
    pub active: bool,
}

impl Component for Camera {}

impl Default for Camera {
    fn default() -> Self {
        Self {
            fov_y_radians: 60f32.to_radians(),
            near: 0.1,
            far: 1000.0,
            clear_color: [0.02, 0.025, 0.04, 1.0],
            active: true,
        }
    }
}

/// A light shining along the entity's forward (-Z) direction.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DirectionalLight {
    /// Linear RGB color.
    pub color: [f32; 3],
    pub intensity: f32,
    /// Linear RGB ambient light added everywhere (a stand-in for global illumination).
    pub ambient: [f32; 3],
    /// Cast shadows from meshes around the camera.
    pub shadows: bool,
}

impl Component for DirectionalLight {}

impl Default for DirectionalLight {
    fn default() -> Self {
        Self {
            color: [1.0, 0.97, 0.9],
            intensity: 1.15,
            ambient: [0.10, 0.11, 0.14],
            shadows: true,
        }
    }
}

/// Draws a mesh with a material at the entity's `Transform`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MeshRenderer {
    pub mesh: Handle<GpuMesh>,
    pub material: Handle<Material>,
}

impl Component for MeshRenderer {}

/// An orthographic camera for 2D scenes, looking down -Z at the XY plane. Used when no 3D
/// `Camera` is active.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Camera2d {
    /// Visible height in world units; the width follows the aspect ratio.
    pub height: f32,
    /// Linear RGBA color the frame is cleared to.
    pub clear_color: [f64; 4],
    pub active: bool,
}

impl Component for Camera2d {}

impl Default for Camera2d {
    fn default() -> Self {
        Self {
            height: 10.0,
            clear_color: [0.05, 0.05, 0.08, 1.0],
            active: true,
        }
    }
}

/// A textured quad in the entity's local XY plane.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sprite {
    /// `None` draws a solid quad in `color`.
    pub texture: Option<Handle<crate::renderer::GpuTexture>>,
    /// Linear RGBA tint.
    pub color: [f32; 4],
    /// Width and height in local units.
    pub size: [f32; 2],
    /// Pivot: (0, 0) bottom-left, (0.5, 0.5) center.
    pub anchor: [f32; 2],
    /// Higher layers draw on top.
    pub layer: i32,
    pub flip_x: bool,
    pub flip_y: bool,
    /// Texture region: min u, min v, max u, max v (v grows downward).
    pub uv_rect: [f32; 4],
}

impl Component for Sprite {}

impl Default for Sprite {
    fn default() -> Self {
        Self {
            texture: None,
            color: [1.0; 4],
            size: [1.0, 1.0],
            anchor: [0.5, 0.5],
            layer: 0,
            flip_x: false,
            flip_y: false,
            uv_rect: [0.0, 0.0, 1.0, 1.0],
        }
    }
}

/// The most joints a skinned mesh can use.
pub const MAX_JOINTS: usize = 64;

/// Draws a skinned mesh, deformed by joint matrices the animation system updates.
#[derive(Debug, Clone, PartialEq)]
pub struct SkinnedMeshRenderer {
    pub mesh: Handle<GpuMesh>,
    pub material: Handle<Material>,
    /// Model-space skinning matrices, one per joint (at most [`MAX_JOINTS`]).
    pub joints: Vec<ackee_core::math::Mat4>,
}

impl Component for SkinnedMeshRenderer {}

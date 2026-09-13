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

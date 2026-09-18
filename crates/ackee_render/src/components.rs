//! ECS components the renderer reads each frame.

use ackee_core::Handle;
use ackee_ecs::Component;

use crate::renderer::{GpuMesh, Material};

/// A perspective camera. Uses the entity's `Transform` for its position and orientation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Camera {
    /// The vertical field of view. `physical` overrides it where it is set, because a lens and
    /// a sensor already say what the field of view is.
    pub fov_y_radians: f32,
    pub near: f32,
    pub far: f32,
    /// Linear RGBA color the frame is cleared to.
    pub clear_color: [f64; 4],
    /// The first active camera found is used to render the frame.
    pub active: bool,
    /// Aperture, shutter, ISO, focal length and sensor height: a camera set the way a camera
    /// is set. Without it the camera has a field of view and nothing else, as before, and an
    /// [`Exposure::Physical`](crate::Exposure::Physical) scene falls back to the defaults.
    pub physical: Option<crate::exposure::PhysicalCamera>,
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
            physical: None,
        }
    }
}

impl Camera {
    /// The vertical field of view in force: the lens's where there is one.
    pub fn fov_y(&self) -> f32 {
        self.physical
            .map_or(self.fov_y_radians, |physical| physical.fov_y())
    }
}

/// A reflection probe: smooth surfaces inside its box mirror the cube map traced from the
/// entity's position, where a screen-space reflection has nothing to show.
///
/// Up to [`MAX_REFLECTION_PROBES`](crate::MAX_REFLECTION_PROBES) probes light a scene; the
/// smallest box containing a surface wins, so a probe inside another nests as expected. The
/// Full tier only.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ReflectionProbe {
    /// Half the size of the box it answers for, in meters.
    pub half_extents: ackee_core::math::Vec3,
    /// How far inside the box's edge it fades into whatever is behind it, in meters.
    pub blend: f32,
}

impl Component for ReflectionProbe {}

impl Default for ReflectionProbe {
    fn default() -> Self {
        Self {
            half_extents: ackee_core::math::Vec3::splat(5.0),
            blend: 1.0,
        }
    }
}

/// Overrides of the scene-wide rendering settings that apply where the camera is inside the
/// volume.
///
/// The scene's `environment` is the global profile every scene has; this is how a second one
/// is written. The volumes containing the camera are blended each frame by priority and by
/// how far inside them the camera is (see [`ackee_scene::volume`]), and the result is what
/// the renderer's post settings, sky intensity and probe settings are set from.
#[derive(Debug, Clone, PartialEq)]
pub struct RenderVolume {
    /// The overrides, already merged from the profile file and the entity's own.
    pub profile: ackee_scene::volume::RenderProfile,
    /// Everywhere, or inside a box or sphere centered on the entity.
    pub shape: ackee_scene::volume::VolumeShapeDesc,
    /// How far inside the shape's edge the profile fades in, in meters.
    pub blend: f32,
    /// Higher priorities are blended last, so they win where volumes overlap.
    pub priority: i32,
}

impl Component for RenderVolume {}

impl Default for RenderVolume {
    fn default() -> Self {
        Self {
            profile: Default::default(),
            shape: Default::default(),
            blend: 1.0,
            priority: 0,
        }
    }
}

/// Drives one global material parameter from gameplay.
///
/// A parameter is a named `vec4` every material shader can multiply by (see
/// [`Renderer::set_material_parameter`](crate::Renderer::set_material_parameter)); this is how
/// a script owns one. It is applied after the render volumes have blended, so a script that
/// sets `wetness` while it rains beats whatever a volume said about it.
#[derive(Debug, Clone, PartialEq)]
pub struct MaterialParameter {
    /// The parameter's name, as materials and profiles spell it.
    pub name: String,
    /// The value, as rgba or xyzw depending on what reads it.
    pub value: [f32; 4],
}

impl Component for MaterialParameter {}

impl Default for MaterialParameter {
    fn default() -> Self {
        Self {
            name: String::new(),
            value: [1.0; 4],
        }
    }
}

/// A light shining along the entity's forward (-Z) direction.
///
/// The first one with `shadows` (or else the first one) is the main light: it casts the
/// shadows and provides the ambient light. Up to [`MAX_DIRECTIONAL_LIGHTS`] light the scene.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DirectionalLight {
    /// Linear RGB color.
    pub color: [f32; 3],
    /// Illuminance in kilolux: 1.0 is an overcast day, 100 direct sunlight. The renderer's
    /// light unit is the kilolux.
    pub intensity: f32,
    /// Linear RGB ambient light added everywhere (a stand-in for global illumination).
    pub ambient: [f32; 3],
    /// Cast shadows from meshes around the camera.
    pub shadows: bool,
    /// The colour of the light in Kelvin, multiplying `color`. 6500 is white; the sun is
    /// about 5500 near noon and 2000 at the horizon.
    pub temperature: f32,
    /// How wide the sun is in the sky, in degrees. The real one is about half a degree, which
    /// is what makes a shadow soften with distance from what casts it.
    pub angular_diameter: f32,
}

impl Component for DirectionalLight {}

impl Default for DirectionalLight {
    fn default() -> Self {
        Self {
            color: [1.0, 0.97, 0.9],
            intensity: 1.15,
            ambient: [0.10, 0.11, 0.14],
            shadows: true,
            temperature: crate::grading::NEUTRAL_TEMPERATURE,
            angular_diameter: 0.5,
        }
    }
}

/// Directional lights shading a frame; more are ignored.
pub const MAX_DIRECTIONAL_LIGHTS: usize = 4;

/// A light shining in every direction from the entity's position.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PointLight {
    /// Linear RGB color.
    pub color: [f32; 3],
    /// Luminous power in lumens.
    pub intensity: f32,
    /// Distance at which the light has smoothly faded to nothing.
    pub range: f32,
    /// Cast shadows (six faces; the nearest few shadowed lights get them).
    pub shadows: bool,
    /// The colour of the light in Kelvin, multiplying `color`. 6500 is white.
    pub temperature: f32,
    /// The radius of the bulb, in meters. A point light with a radius is a sphere light: its
    /// highlight is a disc rather than a point and its shadow has a penumbra.
    pub radius: f32,
}

impl Component for PointLight {}

impl Default for PointLight {
    fn default() -> Self {
        Self {
            color: [1.0, 0.9, 0.75],
            intensity: 800.0,
            range: 10.0,
            shadows: false,
            temperature: crate::grading::NEUTRAL_TEMPERATURE,
            radius: 0.0,
        }
    }
}

/// A cone of light along the entity's forward (-Z) direction.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpotLight {
    /// Linear RGB color.
    pub color: [f32; 3],
    /// Luminous intensity in candela along the axis.
    pub intensity: f32,
    /// Distance at which the light has smoothly faded to nothing.
    pub range: f32,
    /// Half-angle (radians) inside which the light is at full strength.
    pub inner_angle: f32,
    /// Half-angle (radians) at which the light has faded to nothing.
    pub outer_angle: f32,
    /// Cast shadows (the nearest few shadowed lights get them).
    pub shadows: bool,
    /// The colour of the light in Kelvin, multiplying `color`. 6500 is white.
    pub temperature: f32,
    /// The radius of the lamp, in meters, which softens its highlight and its shadow.
    pub radius: f32,
    /// A photometric profile ([`ackee_asset::ies`]) shaping the cone into what a real
    /// luminaire throws, as the layer
    /// [`Renderer::photometric_profile`](crate::Renderer::photometric_profile) gave it.
    /// `None` is the plain cone with a soft edge.
    pub profile: Option<u32>,
}

impl Component for SpotLight {}

impl Default for SpotLight {
    fn default() -> Self {
        Self {
            color: [1.0, 0.95, 0.85],
            intensity: 400.0,
            range: 15.0,
            inner_angle: 20f32.to_radians(),
            outer_angle: 30f32.to_radians(),
            shadows: false,
            temperature: crate::grading::NEUTRAL_TEMPERATURE,
            radius: 0.0,
            profile: None,
        }
    }
}

/// A rectangle of light: a panel, a window, a softbox.
///
/// The rectangle lies in the entity's local XY plane and shines along its forward (-Z). A
/// surface it lights sees the *shape* of it, which is what a point light can never do: the
/// highlight on a kettle is a rectangle, and the shadow of a table leg is soft in proportion
/// to how much of the panel the leg hides.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RectLight {
    /// Linear RGB colour.
    pub color: [f32; 3],
    /// Luminous power in lumens over the whole rectangle.
    pub intensity: f32,
    /// Width and height in meters.
    pub size: [f32; 2],
    /// Distance at which the light has smoothly faded to nothing.
    pub range: f32,
    /// Light from the back as well as the front.
    pub two_sided: bool,
    /// The colour of the light in Kelvin, multiplying `color`. 6500 is white.
    pub temperature: f32,
}

impl Component for RectLight {}

impl Default for RectLight {
    fn default() -> Self {
        Self {
            color: [1.0; 3],
            intensity: 1200.0,
            size: [1.0, 0.5],
            range: 12.0,
            two_sided: false,
            temperature: crate::grading::NEUTRAL_TEMPERATURE,
        }
    }
}

/// A disc of light, shining along the entity's forward (-Z): a downlight, a ring, a sun
/// through a porthole.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DiscLight {
    /// Linear RGB colour.
    pub color: [f32; 3],
    /// Luminous power in lumens over the whole disc.
    pub intensity: f32,
    /// Radius in meters.
    pub radius: f32,
    /// Distance at which the light has smoothly faded to nothing.
    pub range: f32,
    /// Light from the back as well as the front.
    pub two_sided: bool,
    /// The colour of the light in Kelvin, multiplying `color`. 6500 is white.
    pub temperature: f32,
}

impl Component for DiscLight {}

impl Default for DiscLight {
    fn default() -> Self {
        Self {
            color: [1.0; 3],
            intensity: 900.0,
            radius: 0.4,
            range: 10.0,
            two_sided: false,
            temperature: crate::grading::NEUTRAL_TEMPERATURE,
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

/// Draws a virtual geometry asset with a material at the entity's `Transform`.
///
/// Where a [`MeshRenderer`] names a mesh whose every triangle is drawn, this names a cluster
/// DAG the GPU picks a cut of each frame: what is drawn is what the screen can show, and the
/// source mesh may be millions of triangles the pack never loads all of at once.
///
/// The asset carries the materials its own clusters name; `material` is what a cluster whose
/// material the asset could not load is drawn with, and is the only material a single-material
/// model — which is what a statue or a prop is — ever uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VirtualMeshRenderer {
    pub asset: Handle<crate::virtual_geometry::VirtualMesh>,
    pub material: Handle<Material>,
}

impl Component for VirtualMeshRenderer {}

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

//! Scene and prefab files (RON).
//!
//! A scene is a flat list of entity descriptions. Entities may instantiate a prefab
//! (a single entity description in its own file) and override parts of it. Script
//! components are named without their module (`"PlayerController"`), so the same
//! scene works with a C++ or a Rust gameplay module that defines those components.
//!
//! ```ron
//! (
//!     entities: [
//!         (
//!             name: Some("Crate"),
//!             prefab: Some("prefabs/crate.ron"),
//!             transform: (translation: (2.0, 1.0, 0.0)),
//!             components: [(type: "Spinner", properties: { "degrees_per_second": 45.0 })],
//!         ),
//!     ],
//! )
//! ```

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::Transform;
use ackee_core::math::{EulerRot, Quat, Vec3};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SceneFile {
    #[serde(skip_serializing_if = "is_default")]
    pub environment: EnvironmentDesc,
    /// Named numbers shared by gameplay code (score, collected count, ...).
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub globals: BTreeMap<String, f64>,
    pub entities: Vec<EntityDesc>,
}

/// Scene-wide settings: post-processing and physics.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EnvironmentDesc {
    pub exposure: f32,
    /// HDR luminance above which pixels bloom.
    pub bloom_threshold: f32,
    pub bloom_intensity: f32,
    /// Meters per second squared.
    pub gravity: [f32; 3],
    /// ACES tonemapping of the lit scene. 2D games usually turn it off to keep exact colors.
    pub tonemapping: bool,
    /// Seed for gameplay random numbers and particles, so runs repeat exactly.
    pub seed: u32,
}

impl Default for EnvironmentDesc {
    fn default() -> Self {
        Self {
            exposure: 1.0,
            bloom_threshold: 1.0,
            bloom_intensity: 0.35,
            gravity: [0.0, -9.81, 0.0],
            tonemapping: true,
            seed: 1,
        }
    }
}

fn is_default<T: Default + PartialEq>(value: &T) -> bool {
    *value == T::default()
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EntityDesc {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Prefab file. Like every asset path in scenes and prefabs, relative to the game's
    /// asset directory (the directory of the startup scene).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prefab: Option<String>,
    #[serde(skip_serializing_if = "is_default")]
    pub transform: TransformDesc,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mesh: Option<MeshDesc>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub material: Option<MaterialDesc>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub camera: Option<CameraDesc>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub directional_light: Option<LightDesc>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rigid_body: Option<RigidBodyDesc>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub collider: Option<ColliderDesc>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub character_controller: Option<CharacterControllerDesc>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sprite: Option<SpriteDesc>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub camera_2d: Option<Camera2dDesc>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub particles: Option<ParticlesDesc>,
    /// Plays the skeletal animations of a skinned glTF mesh.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub animator: Option<AnimatorDesc>,
    /// Gameplay (script) components.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub components: Vec<ComponentDesc>,
    /// Child entities. Their transforms are relative to this entity.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<EntityDesc>,
}

impl EntityDesc {
    /// This entity without its children.
    pub fn without_children(&self) -> Self {
        Self {
            children: Vec::new(),
            ..self.clone()
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TransformDesc {
    #[serde(skip_serializing_if = "is_zero")]
    pub translation: [f32; 3],
    /// Euler angles in degrees, applied Y (yaw), then X (pitch), then Z (roll).
    #[serde(skip_serializing_if = "is_zero")]
    pub rotation: [f32; 3],
    #[serde(skip_serializing_if = "is_one")]
    pub scale: [f32; 3],
    /// If set, overrides `rotation` so the entity's forward (-Z) faces this point.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub look_at: Option<[f32; 3]>,
}

fn is_zero(v: &[f32; 3]) -> bool {
    *v == [0.0; 3]
}

fn is_one(v: &[f32; 3]) -> bool {
    *v == [1.0; 3]
}

impl Default for TransformDesc {
    fn default() -> Self {
        Self {
            translation: [0.0; 3],
            rotation: [0.0; 3],
            scale: [1.0; 3],
            look_at: None,
        }
    }
}

impl TransformDesc {
    pub fn to_transform(&self) -> Transform {
        let [yaw, pitch, roll] =
            [self.rotation[1], self.rotation[0], self.rotation[2]].map(f32::to_radians);
        let mut transform = Transform {
            translation: Vec3::from(self.translation),
            rotation: Quat::from_euler(EulerRot::YXZ, yaw, pitch, roll),
            scale: Vec3::from(self.scale),
        };
        if let Some(target) = self.look_at {
            transform = transform.looking_at(Vec3::from(target), Vec3::Y);
        }
        transform
    }

    pub fn from_transform(transform: &Transform) -> Self {
        let (yaw, pitch, roll) = transform.rotation.to_euler(EulerRot::YXZ);
        Self {
            translation: transform.translation.to_array(),
            rotation: [pitch.to_degrees(), yaw.to_degrees(), roll.to_degrees()],
            scale: transform.scale.to_array(),
            look_at: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum MeshDesc {
    /// Unit cube (side 1).
    Cube,
    /// Sphere of radius 0.5.
    Sphere,
    /// Square of side 1 in the XZ plane; `uv_repeat` tiles the texture.
    Plane { uv_repeat: f32 },
    /// Capsule along Y.
    Capsule { radius: f32, half_height: f32 },
    /// First primitive of a glTF file, relative to the scene's directory.
    Gltf(String),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MaterialDesc {
    /// Linear RGBA.
    pub base_color: [f32; 4],
    /// sRGB image file, relative to the scene's directory. Unset uses the glTF texture (if any).
    pub texture: Option<String>,
    pub metallic: f32,
    pub roughness: f32,
    /// Linear RGB, added on top of lighting.
    pub emissive: [f32; 3],
}

impl Default for MaterialDesc {
    fn default() -> Self {
        Self {
            base_color: [1.0; 4],
            texture: None,
            metallic: 0.0,
            roughness: 0.6,
            emissive: [0.0; 3],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CameraDesc {
    pub fov_degrees: f32,
    pub near: f32,
    pub far: f32,
    pub clear_color: [f32; 4],
}

impl Default for CameraDesc {
    fn default() -> Self {
        Self {
            fov_degrees: 60.0,
            near: 0.1,
            far: 500.0,
            clear_color: [0.02, 0.025, 0.04, 1.0],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LightDesc {
    pub color: [f32; 3],
    pub intensity: f32,
    pub ambient: [f32; 3],
    pub shadows: bool,
}

impl Default for LightDesc {
    fn default() -> Self {
        Self {
            color: [1.0, 0.97, 0.9],
            intensity: 3.0,
            ambient: [0.08, 0.09, 0.12],
            shadows: true,
        }
    }
}

/// A textured quad in the XY plane, for 2D games (or signs and billboards in 3D).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SpriteDesc {
    /// Image file relative to the asset directory; unset draws a solid quad.
    pub texture: Option<String>,
    /// Linear RGBA tint.
    pub color: [f32; 4],
    /// Width and height in world units (multiplied by the transform's scale).
    pub size: [f32; 2],
    /// Pivot within the quad: (0, 0) bottom-left, (0.5, 0.5) center.
    pub anchor: [f32; 2],
    /// Draw order; higher layers draw on top. Equal layers draw back to front by Z.
    pub layer: i32,
    pub flip_x: bool,
    pub flip_y: bool,
    /// The texture is a grid of frames: columns and rows.
    pub sheet: [u32; 2],
    /// Frame index, left to right then top to bottom.
    pub frame: u32,
    pub animations: Vec<SpriteAnimationDesc>,
    /// Animation to start with.
    pub play: Option<String>,
}

impl Default for SpriteDesc {
    fn default() -> Self {
        Self {
            texture: None,
            color: [1.0; 4],
            size: [1.0, 1.0],
            anchor: [0.5, 0.5],
            layer: 0,
            flip_x: false,
            flip_y: false,
            sheet: [1, 1],
            frame: 0,
            animations: Vec::new(),
            play: None,
        }
    }
}

/// A named run of sprite sheet frames.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SpriteAnimationDesc {
    pub name: String,
    pub first: u32,
    pub last: u32,
    pub fps: f32,
    pub looping: bool,
}

impl Default for SpriteAnimationDesc {
    fn default() -> Self {
        Self {
            name: String::new(),
            first: 0,
            last: 0,
            fps: 10.0,
            looping: true,
        }
    }
}

/// An orthographic camera looking down -Z at the XY plane.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Camera2dDesc {
    /// Visible height in world units; the width follows the window's aspect ratio.
    pub height: f32,
    pub clear_color: [f32; 4],
}

impl Default for Camera2dDesc {
    fn default() -> Self {
        Self {
            height: 10.0,
            clear_color: [0.05, 0.05, 0.08, 1.0],
        }
    }
}

/// A particle emitter: billboards that move, shrink and fade over their lifetime.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ParticlesDesc {
    /// Particles per second while emitting.
    pub rate: f32,
    /// Particles emitted at once when the emitter starts.
    pub burst: u32,
    pub max_particles: u32,
    /// Minimum and maximum lifetime in seconds.
    pub lifetime: [f32; 2],
    /// Minimum and maximum initial speed.
    pub speed: [f32; 2],
    /// Emission direction in the entity's local space.
    pub direction: [f32; 3],
    /// Particles leave within this angle of `direction` (180 = all directions).
    pub spread_degrees: f32,
    /// Keep particles in the local XY plane (for 2D).
    pub flat: bool,
    /// Half extents of the local box particles are born in (zero: at the entity's origin).
    pub area: [f32; 3],
    /// Acceleration in world units per second squared.
    pub gravity: [f32; 3],
    /// Fraction of velocity lost per second.
    pub drag: f32,
    /// Size at birth and at death.
    pub size: [f32; 2],
    /// Linear RGBA at birth and at death.
    pub color_start: [f32; 4],
    pub color_end: [f32; 4],
    /// Image file; unset uses a soft round dot.
    pub texture: Option<String>,
    /// Add light instead of blending (sparks, fire, magic).
    pub additive: bool,
    pub emitting: bool,
    /// Stop emitting after this many seconds.
    pub duration: Option<f32>,
    /// Remove the entity once it has stopped emitting and all particles died.
    pub despawn_when_done: bool,
}

impl Default for ParticlesDesc {
    fn default() -> Self {
        Self {
            rate: 20.0,
            burst: 0,
            max_particles: 256,
            lifetime: [0.8, 1.2],
            speed: [1.0, 2.0],
            direction: [0.0, 1.0, 0.0],
            spread_degrees: 25.0,
            flat: false,
            area: [0.0; 3],
            gravity: [0.0, 0.0, 0.0],
            drag: 0.0,
            size: [0.2, 0.05],
            color_start: [1.0, 1.0, 1.0, 1.0],
            color_end: [1.0, 1.0, 1.0, 0.0],
            texture: None,
            additive: true,
            emitting: true,
            duration: None,
            despawn_when_done: false,
        }
    }
}

/// Skeletal animation playback for a skinned glTF mesh.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AnimatorDesc {
    /// Clip to play at start (by name); unset plays the first clip.
    pub clip: Option<String>,
    pub speed: f32,
    pub looping: bool,
    pub playing: bool,
}

impl Default for AnimatorDesc {
    fn default() -> Self {
        Self {
            clip: None,
            speed: 1.0,
            looping: true,
            playing: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BodyKind {
    Dynamic,
    Fixed,
    Kinematic,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RigidBodyDesc {
    pub kind: BodyKind,
    /// Overrides the mass computed from collider density.
    pub mass: Option<f32>,
    pub linear_damping: f32,
    pub angular_damping: f32,
    pub lock_rotations: bool,
    pub linear_velocity: [f32; 3],
    pub angular_velocity: [f32; 3],
}

impl Default for RigidBodyDesc {
    fn default() -> Self {
        Self {
            kind: BodyKind::Dynamic,
            mass: None,
            linear_damping: 0.0,
            angular_damping: 0.05,
            lock_rotations: false,
            linear_velocity: [0.0; 3],
            angular_velocity: [0.0; 3],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum ShapeDesc {
    Cuboid { half_extents: [f32; 3] },
    Ball { radius: f32 },
    Capsule { half_height: f32, radius: f32 },
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ColliderDesc {
    pub shape: ShapeDesc,
    pub friction: f32,
    pub restitution: f32,
    pub density: f32,
    /// Sensors detect overlaps but don't collide.
    pub sensor: bool,
}

impl Default for ColliderDesc {
    fn default() -> Self {
        Self {
            shape: ShapeDesc::Cuboid {
                half_extents: [0.5; 3],
            },
            friction: 0.7,
            restitution: 0.0,
            density: 1.0,
            sensor: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CharacterControllerDesc {
    pub max_slope_degrees: f32,
    pub step_height: f32,
    pub snap_to_ground: f32,
    /// Impulse scale applied to dynamic bodies the character walks into.
    pub push_strength: f32,
}

impl Default for CharacterControllerDesc {
    fn default() -> Self {
        Self {
            max_slope_degrees: 45.0,
            step_height: 0.3,
            snap_to_ground: 0.2,
            push_strength: 1.0,
        }
    }
}

/// A gameplay component and property overrides.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ComponentDesc {
    /// `Type` (resolved against loaded modules) or `module.Type`.
    #[serde(rename = "type")]
    pub type_name: String,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub properties: BTreeMap<String, PropertyLiteral>,
}

/// A property value as written in a scene; its exact type comes from the component.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum PropertyLiteral {
    Bool(bool),
    Number(f64),
    Vector(Vec<f64>),
}

impl PropertyLiteral {
    /// Converts to a reflected value of the given type.
    pub fn to_value(
        &self,
        ty: ackee_reflect::PropertyType,
    ) -> Option<ackee_reflect::PropertyValue> {
        use ackee_reflect::{PropertyType as T, PropertyValue as V};
        let vector = |n: usize| match self {
            Self::Vector(v) if v.len() == n => {
                Some(v.iter().map(|x| *x as f32).collect::<Vec<_>>())
            }
            _ => None,
        };
        Some(match (ty, self) {
            (T::Bool, Self::Bool(b)) => V::Bool(*b),
            (T::I32, Self::Number(n)) => V::I32(*n as i32),
            (T::I64, Self::Number(n)) => V::I64(*n as i64),
            (T::U32, Self::Number(n)) if *n >= 0.0 => V::U32(*n as u32),
            (T::U64, Self::Number(n)) if *n >= 0.0 => V::U64(*n as u64),
            (T::F32, Self::Number(n)) => V::F32(*n as f32),
            (T::F64, Self::Number(n)) => V::F64(*n),
            (T::Vec3, _) => V::Vec3(vector(3)?.try_into().ok()?),
            (T::Quat, _) => V::Quat(vector(4)?.try_into().ok()?),
            _ => return None,
        })
    }

    pub fn from_value(value: &ackee_reflect::PropertyValue) -> Self {
        use ackee_reflect::PropertyValue as V;
        match *value {
            V::Bool(b) => Self::Bool(b),
            V::I32(v) => Self::Number(f64::from(v)),
            V::I64(v) => Self::Number(v as f64),
            V::U32(v) => Self::Number(f64::from(v)),
            V::U64(v) => Self::Number(v as f64),
            V::F32(v) => Self::Number(f64::from(v)),
            V::F64(v) => Self::Number(v),
            V::Vec3(v) => Self::Vector(v.iter().map(|x| f64::from(*x)).collect()),
            V::Quat(v) => Self::Vector(v.iter().map(|x| f64::from(*x)).collect()),
        }
    }
}

#[derive(Debug)]
pub enum SceneError {
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    Parse {
        path: PathBuf,
        message: String,
    },
    Write {
        path: PathBuf,
        message: String,
    },
    PrefabCycle(PathBuf),
}

impl fmt::Display for SceneError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io { path, source } => write!(f, "cannot read `{}`: {source}", path.display()),
            Self::Parse { path, message } => {
                write!(f, "invalid scene file `{}`: {message}", path.display())
            }
            Self::Write { path, message } => {
                write!(f, "cannot write `{}`: {message}", path.display())
            }
            Self::PrefabCycle(path) => write!(f, "prefab `{}` includes itself", path.display()),
        }
    }
}

impl std::error::Error for SceneError {}

impl SceneFile {
    pub fn load(path: &Path) -> Result<Self, SceneError> {
        let text = ackee_vfs::read_to_string(path).map_err(|source| SceneError::Io {
            path: path.into(),
            source,
        })?;
        Self::parse(&text, path)
    }

    pub fn parse(text: &str, path: &Path) -> Result<Self, SceneError> {
        ron::from_str(text).map_err(|e| SceneError::Parse {
            path: path.into(),
            message: e.to_string(),
        })
    }

    pub fn to_ron(&self) -> String {
        let config = ron::ser::PrettyConfig::new()
            .depth_limit(6)
            .struct_names(false);
        ron::ser::to_string_pretty(self, config).expect("scene data always serializes")
    }

    pub fn save(&self, path: &Path) -> Result<(), SceneError> {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        std::fs::write(path, self.to_ron()).map_err(|e| SceneError::Write {
            path: path.into(),
            message: e.to_string(),
        })
    }

    /// Replaces every `prefab` reference with the merged prefab contents, so the result
    /// needs no further file access.
    pub fn resolve_prefabs(&self, base_dir: &Path) -> Result<Self, SceneError> {
        let entities = self
            .entities
            .iter()
            .map(|entity| resolve_entity(entity, base_dir, &mut Vec::new()))
            .collect::<Result<_, _>>()?;
        Ok(Self {
            entities,
            ..self.clone_settings()
        })
    }

    /// The scene without entities: environment and globals.
    pub fn clone_settings(&self) -> Self {
        Self {
            environment: self.environment,
            globals: self.globals.clone(),
            entities: Vec::new(),
        }
    }
}

fn resolve_entity(
    entity: &EntityDesc,
    base_dir: &Path,
    stack: &mut Vec<PathBuf>,
) -> Result<EntityDesc, SceneError> {
    let mut resolved = match &entity.prefab {
        None => entity.clone(),
        Some(prefab) => {
            let path = base_dir.join(prefab);
            if stack.contains(&path) {
                return Err(SceneError::PrefabCycle(path));
            }
            let text = ackee_vfs::read_to_string(&path).map_err(|source| SceneError::Io {
                path: path.clone(),
                source,
            })?;
            let template: EntityDesc = ron::from_str(&text).map_err(|e| SceneError::Parse {
                path: path.clone(),
                message: e.to_string(),
            })?;
            stack.push(path.clone());
            let template = resolve_entity(&template, base_dir, stack)?;
            stack.pop();
            merge_prefab(template, entity)
        }
    };
    resolved.children = resolved
        .children
        .iter()
        .map(|child| resolve_entity(child, base_dir, stack))
        .collect::<Result<_, _>>()?;
    Ok(resolved)
}

/// Applies an instance on top of a prefab template.
///
/// - `name`, `mesh`, `material`, `camera`, light and physics settings: the instance wins when set.
/// - Transform: the instance's placement, with scales multiplied.
/// - Components: the template's, with the instance's property overrides merged by type;
///   component types only on the instance are appended.
/// - Children: the template's, followed by the instance's.
pub fn merge_prefab(template: EntityDesc, instance: &EntityDesc) -> EntityDesc {
    let mut merged = template;
    merged.prefab = None;
    if instance.name.is_some() {
        merged.name.clone_from(&instance.name);
    }
    let prefab_scale = merged.transform.scale;
    merged.transform = instance.transform;
    merged.transform.scale = std::array::from_fn(|i| instance.transform.scale[i] * prefab_scale[i]);
    macro_rules! take {
        ($($field:ident),*) => { $( if instance.$field.is_some() { merged.$field.clone_from(&instance.$field); } )* };
    }
    take!(
        mesh,
        material,
        camera,
        directional_light,
        rigid_body,
        collider,
        character_controller,
        sprite,
        camera_2d,
        particles,
        animator
    );
    for component in &instance.components {
        match merged
            .components
            .iter_mut()
            .find(|c| c.type_name == component.type_name)
        {
            Some(existing) => existing.properties.extend(component.properties.clone()),
            None => merged.components.push(component.clone()),
        }
    }
    merged.children.extend(instance.children.iter().cloned());
    merged
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCENE: &str = r#"(
        globals: { "score": 0.0 },
        entities: [
            (
                name: Some("Ground"),
                mesh: Some(Plane(uv_repeat: 8.0)),
                material: Some((base_color: (0.4, 0.5, 0.4, 1.0), roughness: 0.9)),
                transform: (scale: (40.0, 1.0, 40.0)),
                rigid_body: Some((kind: Fixed)),
                collider: Some((shape: Cuboid(half_extents: (20.0, 0.1, 20.0)))),
            ),
            (
                name: Some("Pickup"),
                transform: (translation: (1.0, 0.5, -2.0), rotation: (0.0, 45.0, 0.0)),
                collider: Some((shape: Ball(radius: 0.4), sensor: true)),
                components: [(type: "Pickup", properties: { "value": 1, "spin": true, "axis": (0.0, 1.0, 0.0) })],
            ),
        ],
    )"#;

    #[test]
    fn parses_scene_with_defaults() {
        let scene = SceneFile::parse(SCENE, Path::new("level.ron")).unwrap();
        assert_eq!(scene.entities.len(), 2);
        assert_eq!(scene.globals["score"], 0.0);
        let ground = &scene.entities[0];
        assert_eq!(ground.mesh, Some(MeshDesc::Plane { uv_repeat: 8.0 }));
        assert_eq!(
            ground.material.as_ref().unwrap().metallic,
            0.0,
            "unspecified fields use defaults"
        );
        assert_eq!(ground.rigid_body.unwrap().kind, BodyKind::Fixed);
        let pickup = &scene.entities[1];
        assert!(pickup.collider.unwrap().sensor);
        let props = &pickup.components[0].properties;
        assert_eq!(props["value"], PropertyLiteral::Number(1.0));
        assert_eq!(props["spin"], PropertyLiteral::Bool(true));
        assert_eq!(props["axis"], PropertyLiteral::Vector(vec![0.0, 1.0, 0.0]));

        let t = pickup.transform.to_transform();
        assert!(
            (t.forward() - Vec3::new(-1.0, 0.0, -1.0).normalize()).length() < 1e-5,
            "yaw 45 degrees"
        );
    }

    #[test]
    fn nested_children_parse_round_trip_and_merge_from_prefabs() {
        let text = r#"(entities: [(
            name: Some("Cart"),
            transform: (translation: (5.0, 0.0, 0.0)),
            children: [
                (name: Some("Wheel"), transform: (translation: (1.0, 0.0, 0.0)),
                 children: [(name: Some("Hubcap"))]),
            ],
        )])"#;
        let scene = SceneFile::parse(text, Path::new("cart.ron")).unwrap();
        let cart = &scene.entities[0];
        assert_eq!(cart.children.len(), 1);
        assert_eq!(cart.children[0].children[0].name.as_deref(), Some("Hubcap"));
        assert!(cart.without_children().children.is_empty());
        let reparsed = SceneFile::parse(&scene.to_ron(), Path::new("again.ron")).unwrap();
        assert_eq!(scene, reparsed);
        assert!(
            !SceneFile::parse(SCENE, Path::new("level.ron"))
                .unwrap()
                .to_ron()
                .contains("children"),
            "flat scenes don't mention children"
        );

        let template = EntityDesc {
            children: vec![EntityDesc {
                name: Some("FromPrefab".into()),
                ..Default::default()
            }],
            ..Default::default()
        };
        let instance = EntityDesc {
            children: vec![EntityDesc {
                name: Some("FromInstance".into()),
                ..Default::default()
            }],
            ..Default::default()
        };
        let merged = merge_prefab(template, &instance);
        let names: Vec<_> = merged
            .children
            .iter()
            .map(|c| c.name.clone().unwrap())
            .collect();
        assert_eq!(names, ["FromPrefab", "FromInstance"]);
    }

    #[test]
    fn round_trips_through_ron() {
        let scene = SceneFile::parse(SCENE, Path::new("level.ron")).unwrap();
        let reparsed = SceneFile::parse(&scene.to_ron(), Path::new("again.ron")).unwrap();
        assert_eq!(scene, reparsed);
    }

    #[test]
    fn serialization_omits_defaults() {
        let scene = SceneFile {
            entities: vec![EntityDesc {
                name: Some("Box".into()),
                mesh: Some(MeshDesc::Cube),
                transform: TransformDesc {
                    translation: [1.0, 0.0, 0.0],
                    ..Default::default()
                },
                ..Default::default()
            }],
            ..Default::default()
        };
        let text = scene.to_ron();
        for absent in [
            "prefab",
            "camera",
            "rotation",
            "scale",
            "components",
            "environment",
            "globals",
        ] {
            assert!(!text.contains(absent), "`{absent}` in {text}");
        }
        assert_eq!(SceneFile::parse(&text, Path::new("x.ron")).unwrap(), scene);

        let mut tuned = scene.clone();
        tuned.environment.exposure = 1.5;
        let text = tuned.to_ron();
        assert!(text.contains("exposure: 1.5"), "{text}");
        assert_eq!(SceneFile::parse(&text, Path::new("x.ron")).unwrap(), tuned);
    }

    #[test]
    fn transform_desc_round_trips() {
        let desc = TransformDesc {
            translation: [1.0, 2.0, 3.0],
            rotation: [10.0, 70.0, -5.0],
            scale: [2.0; 3],
            look_at: None,
        };
        let back = TransformDesc::from_transform(&desc.to_transform());
        for i in 0..3 {
            assert!(
                (back.rotation[i] - desc.rotation[i]).abs() < 1e-3,
                "{back:?}"
            );
        }
    }

    #[test]
    fn property_literals_convert_by_type() {
        use ackee_reflect::{PropertyType as T, PropertyValue as V};
        assert_eq!(
            PropertyLiteral::Number(3.0).to_value(T::F32),
            Some(V::F32(3.0))
        );
        assert_eq!(
            PropertyLiteral::Number(3.0).to_value(T::I32),
            Some(V::I32(3))
        );
        assert_eq!(PropertyLiteral::Number(-1.0).to_value(T::U32), None);
        assert_eq!(PropertyLiteral::Bool(true).to_value(T::F32), None);
        assert_eq!(
            PropertyLiteral::Vector(vec![1.0, 2.0, 3.0]).to_value(T::Vec3),
            Some(V::Vec3([1.0, 2.0, 3.0]))
        );
        assert_eq!(
            PropertyLiteral::Vector(vec![1.0, 2.0]).to_value(T::Vec3),
            None
        );
        assert_eq!(
            PropertyLiteral::from_value(&V::I32(7)),
            PropertyLiteral::Number(7.0)
        );
    }

    #[test]
    fn prefabs_merge_and_detect_cycles() {
        let dir = std::env::temp_dir().join(format!("ackee-prefab-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("prefabs")).unwrap();
        std::fs::write(
            dir.join("prefabs/crate.ron"),
            r#"(name: Some("Crate"), mesh: Some(Cube), transform: (scale: (2.0, 2.0, 2.0)),
                rigid_body: Some((kind: Dynamic)),
                components: [(type: "Health", properties: { "max": 10.0, "regen": 1.0 })])"#,
        )
        .unwrap();
        std::fs::write(
            dir.join("prefabs/loop.ron"),
            r#"(prefab: Some("prefabs/loop.ron"))"#,
        )
        .unwrap();

        let scene = SceneFile::parse(
            r#"(entities: [(
                prefab: Some("prefabs/crate.ron"),
                name: Some("BigCrate"),
                transform: (translation: (5.0, 0.0, 0.0), scale: (1.5, 1.5, 1.5)),
                components: [(type: "Health", properties: { "max": 50.0 }), (type: "Glow")],
            )])"#,
            Path::new("level.ron"),
        )
        .unwrap();
        let resolved = scene.resolve_prefabs(&dir).unwrap();
        let e = &resolved.entities[0];
        assert_eq!(e.name.as_deref(), Some("BigCrate"));
        assert_eq!(e.prefab, None);
        assert_eq!(e.mesh, Some(MeshDesc::Cube));
        assert_eq!(e.transform.translation, [5.0, 0.0, 0.0]);
        assert_eq!(e.transform.scale, [3.0; 3]);
        assert_eq!(e.components.len(), 2);
        assert_eq!(
            e.components[0].properties["max"],
            PropertyLiteral::Number(50.0)
        );
        assert_eq!(
            e.components[0].properties["regen"],
            PropertyLiteral::Number(1.0)
        );

        let cyclic = SceneFile::parse(
            r#"(entities: [(prefab: Some("prefabs/loop.ron"))])"#,
            Path::new("x.ron"),
        )
        .unwrap();
        assert!(matches!(
            cyclic.resolve_prefabs(&dir),
            Err(SceneError::PrefabCycle(_))
        ));
    }
}

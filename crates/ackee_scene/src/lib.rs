//! Transform hierarchy, the Actor facade, and scene/prefab serialization.
//!
//! Provides [`Transform`], [`Name`], and the scene/prefab file format ([`format`]).
//! Spawning scenes into a world lives in `ackee_engine`, which knows every subsystem.

pub mod format;

use ackee_core::math::{Mat4, Quat, Vec3};
use ackee_ecs::Component;

/// Position, rotation and scale of an entity in world space.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Transform {
    pub translation: Vec3,
    pub rotation: Quat,
    pub scale: Vec3,
}

impl Component for Transform {}

/// A human-readable entity name, used to find entities from gameplay code and in saves.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Name(pub String);

impl Component for Name {}

/// Marks entities that belong to the loaded scene (and are saved and cleared with it).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SceneEntity {
    /// The fully resolved description the entity was spawned from.
    pub source: format::EntityDesc,
}

impl Component for SceneEntity {}

/// Named numbers shared by gameplay code (score, collected items, ...), saved with the game.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Globals(pub std::collections::BTreeMap<String, f64>);

/// Work requested by gameplay code, applied by the engine at the end of the frame.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct EngineRequests {
    /// Sound files (relative to the asset directory) and linear volumes.
    pub sounds: Vec<(String, f32)>,
    pub status_text: Option<String>,
    /// Prefabs (relative to the asset directory) to instantiate on already-spawned entities.
    pub prefabs: Vec<PrefabRequest>,
    pub save: Option<String>,
    pub load: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PrefabRequest {
    pub entity: ackee_ecs::Entity,
    pub path: String,
    pub transform: Transform,
}

impl Default for Transform {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl Transform {
    pub const IDENTITY: Self = Self {
        translation: Vec3::ZERO,
        rotation: Quat::IDENTITY,
        scale: Vec3::ONE,
    };

    pub const fn from_translation(translation: Vec3) -> Self {
        Self {
            translation,
            ..Self::IDENTITY
        }
    }

    pub const fn from_xyz(x: f32, y: f32, z: f32) -> Self {
        Self::from_translation(Vec3::new(x, y, z))
    }

    /// Rotates the transform so its forward axis (-Z) points at `target`.
    #[must_use]
    pub fn looking_at(self, target: Vec3, up: Vec3) -> Self {
        self.looking_to(target - self.translation, up)
    }

    /// Rotates the transform so its forward axis (-Z) points along `direction`.
    #[must_use]
    pub fn looking_to(mut self, direction: Vec3, up: Vec3) -> Self {
        let forward = direction.normalize_or(Vec3::NEG_Z);
        let right = up.cross(-forward).normalize_or(Vec3::X);
        let up = (-forward).cross(right);
        self.rotation = Quat::from_mat3(&ackee_core::math::Mat3::from_cols(right, up, -forward));
        self
    }

    #[must_use]
    pub fn with_scale(mut self, scale: Vec3) -> Self {
        self.scale = scale;
        self
    }

    pub fn rotate(&mut self, rotation: Quat) {
        self.rotation = (rotation * self.rotation).normalize();
    }

    pub fn rotate_x(&mut self, radians: f32) {
        self.rotate(Quat::from_rotation_x(radians));
    }

    pub fn rotate_y(&mut self, radians: f32) {
        self.rotate(Quat::from_rotation_y(radians));
    }

    pub fn rotate_z(&mut self, radians: f32) {
        self.rotate(Quat::from_rotation_z(radians));
    }

    /// Local-to-world matrix.
    pub fn matrix(&self) -> Mat4 {
        Mat4::from_scale_rotation_translation(self.scale, self.rotation, self.translation)
    }

    /// Forward direction (-Z).
    pub fn forward(&self) -> Vec3 {
        self.rotation * Vec3::NEG_Z
    }

    pub fn right(&self) -> Vec3 {
        self.rotation * Vec3::X
    }

    pub fn up(&self) -> Vec3 {
        self.rotation * Vec3::Y
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approx(a: Vec3, b: Vec3) -> bool {
        a.abs_diff_eq(b, 1e-5)
    }

    #[test]
    fn looking_at_points_forward_at_target() {
        let t = Transform::from_xyz(0.0, 0.0, 5.0).looking_at(Vec3::ZERO, Vec3::Y);
        assert!(approx(t.forward(), Vec3::NEG_Z));
        let t = Transform::from_xyz(3.0, 3.0, 3.0).looking_at(Vec3::ZERO, Vec3::Y);
        assert!(approx(t.forward(), Vec3::splat(-1.0).normalize()));
        assert!(t.up().y > 0.0, "up stays above the horizon");
    }

    #[test]
    fn matrix_applies_scale_rotation_translation() {
        let mut t = Transform::from_xyz(1.0, 2.0, 3.0).with_scale(Vec3::splat(2.0));
        t.rotate_y(std::f32::consts::FRAC_PI_2);
        let p = t.matrix().transform_point3(Vec3::X);
        assert!(approx(p, Vec3::new(1.0, 2.0, 1.0)), "got {p}");
    }
}

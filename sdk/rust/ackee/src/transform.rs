use ackee_script_api::{AckeeQuat, AckeeTransform, AckeeVec3};
use glam::{Quat, Vec3};

/// Position, rotation and scale.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Transform {
    pub translation: Vec3,
    pub rotation: Quat,
    pub scale: Vec3,
}

impl Default for Transform {
    fn default() -> Self {
        Self {
            translation: Vec3::ZERO,
            rotation: Quat::IDENTITY,
            scale: Vec3::ONE,
        }
    }
}

impl Transform {
    pub fn from_xyz(x: f32, y: f32, z: f32) -> Self {
        Self {
            translation: Vec3::new(x, y, z),
            ..Default::default()
        }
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

    /// Forward direction (-Z).
    pub fn forward(&self) -> Vec3 {
        self.rotation * Vec3::NEG_Z
    }

    pub(crate) fn to_raw(self) -> AckeeTransform {
        AckeeTransform {
            translation: AckeeVec3 {
                x: self.translation.x,
                y: self.translation.y,
                z: self.translation.z,
            },
            rotation: AckeeQuat {
                x: self.rotation.x,
                y: self.rotation.y,
                z: self.rotation.z,
                w: self.rotation.w,
            },
            scale: AckeeVec3 {
                x: self.scale.x,
                y: self.scale.y,
                z: self.scale.z,
            },
        }
    }

    pub(crate) fn from_raw(raw: &AckeeTransform) -> Self {
        Self {
            translation: Vec3::new(raw.translation.x, raw.translation.y, raw.translation.z),
            rotation: Quat::from_xyzw(
                raw.rotation.x,
                raw.rotation.y,
                raw.rotation.z,
                raw.rotation.w,
            ),
            scale: Vec3::new(raw.scale.x, raw.scale.y, raw.scale.z),
        }
    }
}

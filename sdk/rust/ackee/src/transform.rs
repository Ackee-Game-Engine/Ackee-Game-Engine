use ackee_script_api::{AckeeQuat, AckeeTransform, AckeeVec3};
use glam::{Quat, Vec3};

/// Position, rotation and scale.
///
/// `repr(C)`, laid out as the engine's own `Transform` (48 bytes, the rotation at 16): a system's
/// query hands its column over as these (ABI 1.52).
#[repr(C)]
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
    /// At `translation`, unrotated and unscaled (as the C++ SDK's `Transform::from_translation`).
    pub fn from_translation(translation: Vec3) -> Self {
        Self {
            translation,
            ..Default::default()
        }
    }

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

    /// Rotates so the forward axis (-Z) points at `target` (same math as the engine).
    #[must_use]
    pub fn looking_at(self, target: Vec3, up: Vec3) -> Self {
        self.looking_to(target - self.translation, up)
    }

    /// Rotates so the forward axis (-Z) points along `direction`.
    #[must_use]
    pub fn looking_to(mut self, direction: Vec3, up: Vec3) -> Self {
        let forward = direction.normalize_or(Vec3::NEG_Z);
        let right = up.cross(-forward).normalize_or(Vec3::X);
        let up = (-forward).cross(right);
        self.rotation = Quat::from_mat3(&glam::Mat3::from_cols(right, up, -forward));
        self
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

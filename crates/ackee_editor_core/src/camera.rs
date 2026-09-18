//! The scene view camera: orbits, pans, zooms and flies. It is not an entity, so it is
//! never saved and never seen by gameplay code.

use ackee_engine::core::math::{EulerRot, Mat4, Quat, Vec2, Vec3};
use ackee_engine::render::Camera;
use ackee_engine::scene::Transform;

use crate::picking::Ray;

/// Radians of rotation per pixel of mouse movement.
const ROTATE_SPEED: f32 = 0.006;
const MIN_DISTANCE: f32 = 0.25;
const MAX_DISTANCE: f32 = 5000.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EditorCamera {
    /// The point the camera orbits around.
    pub focus: Vec3,
    /// Rotation around Y, in radians (0 looks down -Z).
    pub yaw: f32,
    /// Rotation around the camera's X axis, in radians (negative looks down).
    pub pitch: f32,
    pub distance: f32,
    pub fov_y_degrees: f32,
    pub near: f32,
    pub far: f32,
}

impl Default for EditorCamera {
    fn default() -> Self {
        Self {
            focus: Vec3::new(0.0, 1.0, 0.0),
            yaw: 30f32.to_radians(),
            pitch: -30f32.to_radians(),
            distance: 22.0,
            fov_y_degrees: 60.0,
            near: 0.05,
            far: 2000.0,
        }
    }
}

impl EditorCamera {
    pub fn rotation(&self) -> Quat {
        Quat::from_euler(EulerRot::YXZ, self.yaw, self.pitch, 0.0)
    }

    pub fn transform(&self) -> Transform {
        let rotation = self.rotation();
        Transform {
            translation: self.focus + rotation * Vec3::new(0.0, 0.0, self.distance),
            rotation,
            scale: Vec3::ONE,
        }
    }

    /// The render camera for this viewpoint.
    pub fn camera(&self) -> Camera {
        Camera {
            fov_y_radians: self.fov_y_degrees.to_radians(),
            near: self.near,
            far: self.far,
            clear_color: [0.11, 0.12, 0.14, 1.0],
            active: true,
            // The editor's camera is an orbit, not a lens: it has a field of view and
            // nothing photographic behind it.
            physical: None,
        }
    }

    pub fn view(&self) -> Mat4 {
        self.transform().matrix().inverse()
    }

    /// The projection the renderer uses: right-handed, depth in [0, 1].
    pub fn projection(&self, aspect: f32) -> Mat4 {
        ackee_engine::core::math::camera::rh::proj::directx::perspective(
            self.fov_y_degrees.to_radians(),
            aspect.max(1e-3),
            self.near,
            self.far,
        )
    }

    pub fn view_projection(&self, aspect: f32) -> Mat4 {
        self.projection(aspect) * self.view()
    }

    /// Rotates around the focus point by a mouse movement in pixels.
    pub fn orbit(&mut self, delta: Vec2) {
        self.yaw -= delta.x * ROTATE_SPEED;
        self.pitch =
            (self.pitch - delta.y * ROTATE_SPEED).clamp(-89f32.to_radians(), 89f32.to_radians());
    }

    /// Turns the camera in place (first-person look), moving the focus point with it.
    pub fn look(&mut self, delta: Vec2) {
        let position = self.transform().translation;
        self.orbit(delta);
        self.focus = position + self.rotation() * Vec3::new(0.0, 0.0, -self.distance);
    }

    /// Slides the camera and focus point so the scene follows the mouse. `viewport_height`
    /// is in the same pixels as `delta`.
    pub fn pan(&mut self, delta: Vec2, viewport_height: f32) {
        let world_per_pixel = 2.0 * self.distance * (self.fov_y_degrees.to_radians() * 0.5).tan()
            / viewport_height.max(1.0);
        let rotation = self.rotation();
        self.focus +=
            (rotation * Vec3::NEG_X * delta.x + rotation * Vec3::Y * delta.y) * world_per_pixel;
    }

    /// Moves towards (positive steps) or away from the focus point.
    pub fn zoom(&mut self, steps: f32) {
        self.distance = (self.distance * 0.88f32.powf(steps)).clamp(MIN_DISTANCE, MAX_DISTANCE);
    }

    /// Moves camera and focus along the camera's axes: x right, y up, z forward.
    pub fn fly(&mut self, local: Vec3) {
        let rotation = self.rotation();
        self.focus += rotation * Vec3::new(local.x, local.y, -local.z);
    }

    /// Centers the view on a sphere so it fills most of the viewport.
    pub fn frame(&mut self, center: Vec3, radius: f32) {
        self.focus = center;
        let half_fov = (self.fov_y_degrees.to_radians() * 0.5).tan();
        self.distance = (radius.max(0.1) / half_fov * 1.6).clamp(MIN_DISTANCE, MAX_DISTANCE);
    }

    /// The ray through a point of the viewport, given in normalized coordinates
    /// (0,0 top-left to 1,1 bottom-right).
    pub fn ray(&self, uv: Vec2, aspect: f32) -> Ray {
        let inverse = self.view_projection(aspect).inverse();
        let ndc = Vec2::new(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
        let near = inverse.project_point3(ndc.extend(0.0));
        let far = inverse.project_point3(ndc.extend(1.0));
        Ray {
            origin: near,
            direction: (far - near).normalize_or(Vec3::NEG_Z),
        }
    }

    /// Where a world point appears in the viewport (normalized coordinates), or `None`
    /// if it is behind the camera.
    pub fn project(&self, point: Vec3, aspect: f32) -> Option<Vec2> {
        let clip = self.view_projection(aspect) * point.extend(1.0);
        if clip.w <= 1e-5 {
            return None;
        }
        let ndc = clip.truncate() / clip.w;
        Some(Vec2::new((ndc.x + 1.0) * 0.5, (1.0 - ndc.y) * 0.5))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approx(a: Vec3, b: Vec3) -> bool {
        a.abs_diff_eq(b, 1e-3)
    }

    #[test]
    fn looks_at_the_focus_point() {
        let camera = EditorCamera::default();
        let transform = camera.transform();
        let to_focus = (camera.focus - transform.translation).normalize();
        assert!(approx(transform.forward(), to_focus));
        assert!((transform.translation.distance(camera.focus) - camera.distance).abs() < 1e-3);
        assert!(
            transform.translation.y > camera.focus.y,
            "default view looks down"
        );
    }

    #[test]
    fn center_ray_hits_the_focus_and_projection_inverts() {
        let camera = EditorCamera::default();
        let ray = camera.ray(Vec2::splat(0.5), 16.0 / 9.0);
        let closest = ray.origin + ray.direction * (camera.focus - ray.origin).dot(ray.direction);
        assert!(
            approx(closest, camera.focus),
            "{closest} vs {}",
            camera.focus
        );

        let point = Vec3::new(3.0, 0.5, -2.0);
        let uv = camera.project(point, 1.5).unwrap();
        let ray = camera.ray(uv, 1.5);
        let t = (point - ray.origin).dot(ray.direction);
        assert!(approx(ray.origin + ray.direction * t, point));
        assert!(
            camera
                .project(
                    camera.transform().translation * 3.0 - camera.focus * 2.0,
                    1.5
                )
                .is_none()
        );
    }

    #[test]
    fn navigation() {
        let mut camera = EditorCamera::default();
        let position = camera.transform().translation;
        camera.look(Vec2::new(40.0, -25.0));
        assert!(
            approx(camera.transform().translation, position),
            "look keeps the position"
        );

        let focus = camera.focus;
        camera.pan(Vec2::new(100.0, 0.0), 720.0);
        let moved = camera.focus - focus;
        assert!(
            moved.dot(camera.transform().right()) < 0.0,
            "dragging right moves the view left"
        );

        let distance = camera.distance;
        camera.zoom(2.0);
        assert!(camera.distance < distance);
        camera.zoom(-1000.0);
        assert_eq!(camera.distance, MAX_DISTANCE);

        camera.orbit(Vec2::new(0.0, -100_000.0));
        assert!(camera.pitch <= 89f32.to_radians() + 1e-6);

        camera.frame(Vec3::new(5.0, 0.0, 5.0), 2.0);
        assert_eq!(camera.focus, Vec3::new(5.0, 0.0, 5.0));
        let before = camera.focus;
        camera.fly(Vec3::new(0.0, 0.0, 1.0));
        assert!(approx(camera.focus - before, camera.transform().forward()));
    }
}

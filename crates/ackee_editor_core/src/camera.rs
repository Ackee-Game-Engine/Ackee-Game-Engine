//! The scene view camera: orbits, pans, zooms and flies, in perspective or looking straight
//! along an axis with an orthographic projection (the Top, Front and Side views). It is not
//! an entity, so it is never saved and never seen by gameplay code.

use ackee_engine::core::math::{EulerRot, Mat4, Quat, Vec2, Vec3};
use ackee_engine::render::Camera;
use ackee_engine::scene::Transform;

use crate::picking::Ray;

/// Radians of rotation per pixel of mouse movement.
const ROTATE_SPEED: f32 = 0.006;
const MIN_DISTANCE: f32 = 0.25;
const MAX_DISTANCE: f32 = 5000.0;
/// How far in front of and behind the view's plane an orthographic view sees.
const ORTHO_DEPTH: f32 = 4000.0;

/// Where the scene view looks from: in perspective, or straight along one of the axes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ViewAngle {
    Perspective,
    /// Looking down (-Y).
    Top,
    /// Looking up (+Y).
    Bottom,
    /// Looking along -Z, at the scene's front.
    Front,
    /// Looking along +Z.
    Back,
    /// Looking along +X, at the scene's left side.
    Left,
    /// Looking along -X.
    Right,
}

impl ViewAngle {
    pub const ALL: [Self; 7] = [
        Self::Perspective,
        Self::Top,
        Self::Bottom,
        Self::Front,
        Self::Back,
        Self::Left,
        Self::Right,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Perspective => "Perspective",
            Self::Top => "Top",
            Self::Bottom => "Bottom",
            Self::Front => "Front",
            Self::Back => "Back",
            Self::Left => "Left",
            Self::Right => "Right",
        }
    }

    /// Yaw and pitch in radians for an axis view.
    fn angles(self) -> Option<(f32, f32)> {
        let quarter = std::f32::consts::FRAC_PI_2;
        // Just short of straight up and down, so yaw still means something.
        let pole = 89.9f32.to_radians();
        match self {
            Self::Perspective => None,
            Self::Top => Some((0.0, -pole)),
            Self::Bottom => Some((0.0, pole)),
            Self::Front => Some((0.0, 0.0)),
            Self::Back => Some((2.0 * quarter, 0.0)),
            Self::Left => Some((-quarter, 0.0)),
            Self::Right => Some((quarter, 0.0)),
        }
    }
}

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
    /// Looking along an axis with an orthographic projection, `distance` setting how much it
    /// shows: the view is as tall as the perspective view's is at the focus point.
    pub orthographic: bool,
    /// Multiplies how fast the camera flies (WASD with the right button held).
    pub speed: f32,
    /// The pipeline the scene view draws with (ADR 0069), over the project's: the viewport's
    /// Forward / Deferred toggle. `None` is the project's.
    pub pipeline: Option<ackee_engine::render::RenderPipeline>,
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
            orthographic: false,
            speed: 1.0,
            pipeline: None,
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

    /// Half the height of an orthographic view, in metres.
    pub fn ortho_half_height(&self) -> f32 {
        self.distance * (self.fov_y_degrees.to_radians() * 0.5).tan()
    }

    /// For the renderer: the orthographic view's half height, or `None` in perspective.
    pub fn render_orthographic(&self) -> Option<f32> {
        self.orthographic.then(|| self.ortho_half_height())
    }

    /// Which axis view the camera is in, if it is looking along one orthographically.
    pub fn view_angle(&self) -> ViewAngle {
        if !self.orthographic {
            return ViewAngle::Perspective;
        }
        ViewAngle::ALL
            .into_iter()
            .skip(1)
            .find(|angle| {
                angle.angles().is_some_and(|(yaw, pitch)| {
                    let turn = std::f32::consts::TAU;
                    (self.yaw - yaw)
                        .rem_euclid(turn)
                        .min((yaw - self.yaw).rem_euclid(turn))
                        < 1e-3
                        && (self.pitch - pitch).abs() < 1e-3
                })
            })
            .unwrap_or(ViewAngle::Perspective)
    }

    /// Looks along an axis orthographically, or goes back to perspective, keeping the focus
    /// point and how much of the scene is in view.
    pub fn set_view_angle(&mut self, angle: ViewAngle) {
        match angle.angles() {
            Some((yaw, pitch)) => {
                self.yaw = yaw;
                self.pitch = pitch;
                self.orthographic = true;
            }
            None => self.orthographic = false,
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
            pipeline: self.pipeline,
        }
    }

    pub fn view(&self) -> Mat4 {
        self.transform().matrix().inverse()
    }

    /// The projection the renderer uses: right-handed, depth in [0, 1].
    pub fn projection(&self, aspect: f32) -> Mat4 {
        use ackee_engine::core::math::camera::rh::proj::directx;
        if self.orthographic {
            let (half_height, half_width) = self.ortho_extent(aspect);
            return directx::orthographic(
                -half_width,
                half_width,
                -half_height,
                half_height,
                -ORTHO_DEPTH,
                ORTHO_DEPTH,
            );
        }
        directx::perspective(
            self.fov_y_degrees.to_radians(),
            aspect.max(1e-3),
            self.near,
            self.far,
        )
    }

    /// The same projection with OpenGL's depth range, for tools that expect one.
    pub fn projection_gl(&self, aspect: f32) -> Mat4 {
        use ackee_engine::core::math::camera::rh::proj::opengl;
        if self.orthographic {
            let (half_height, half_width) = self.ortho_extent(aspect);
            return opengl::orthographic(
                -half_width,
                half_width,
                -half_height,
                half_height,
                -ORTHO_DEPTH,
                ORTHO_DEPTH,
            );
        }
        opengl::perspective(
            self.fov_y_degrees.to_radians(),
            aspect.max(1e-3),
            self.near,
            self.far,
        )
    }

    fn ortho_extent(&self, aspect: f32) -> (f32, f32) {
        let half_height = self.ortho_half_height().max(1e-3);
        (half_height, half_height * aspect.max(1e-3))
    }

    /// The view-space depth (negative Z) lines have to be in front of to be drawn: the near
    /// plane in perspective; an orthographic view sees behind its plane too.
    pub fn clip_depth(&self) -> f32 {
        if self.orthographic {
            ORTHO_DEPTH
        } else {
            -self.near * 1.01
        }
    }

    pub fn view_projection(&self, aspect: f32) -> Mat4 {
        self.projection(aspect) * self.view()
    }

    /// Rotates around the focus point by a mouse movement in pixels. Turning an axis view
    /// takes it back to perspective.
    pub fn orbit(&mut self, delta: Vec2) {
        if delta != Vec2::ZERO {
            self.orthographic = false;
        }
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

    /// Looks from `transform` (its position and the way it faces), keeping the distance to
    /// the focus point: for flying the view to a camera or a light. Perspective.
    pub fn look_from(&mut self, transform: &Transform) {
        let forward = transform.forward().normalize_or(Vec3::NEG_Z);
        self.yaw = (-forward.x).atan2(-forward.z);
        self.pitch = forward
            .y
            .clamp(-1.0, 1.0)
            .asin()
            .clamp(-89f32.to_radians(), 89f32.to_radians());
        self.orthographic = false;
        self.focus = transform.translation + self.rotation() * Vec3::new(0.0, 0.0, -self.distance);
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

    #[test]
    fn axis_views_are_orthographic() {
        let mut camera = EditorCamera::default();
        for angle in ViewAngle::ALL {
            camera.set_view_angle(angle);
            assert_eq!(camera.view_angle(), angle);
            assert_eq!(camera.orthographic, angle != ViewAngle::Perspective);
        }
        camera.set_view_angle(ViewAngle::Top);
        assert!(camera.transform().forward().abs_diff_eq(Vec3::NEG_Y, 1e-2));
        // Rays are parallel, and a projected point comes back along its ray.
        let (a, b) = (
            camera.ray(Vec2::new(0.2, 0.3), 1.5),
            camera.ray(Vec2::new(0.8, 0.6), 1.5),
        );
        assert!(approx(a.direction, b.direction));
        let point = Vec3::new(3.0, -2.0, 1.0);
        let uv = camera.project(point, 1.5).unwrap();
        let ray = camera.ray(uv, 1.5);
        let t = (point - ray.origin).dot(ray.direction);
        assert!(approx(ray.origin + ray.direction * t, point));
        // The view is as tall as the perspective view is at the focus point.
        let top = camera.project(camera.focus + Vec3::Z * camera.ortho_half_height(), 1.0);
        assert!((top.unwrap().y - 1.0).abs() < 1e-3, "{top:?}");
        // Turning it goes back to perspective.
        camera.orbit(Vec2::new(10.0, 0.0));
        assert_eq!(camera.view_angle(), ViewAngle::Perspective);
    }

    #[test]
    fn looking_from_a_transform() {
        let mut camera = EditorCamera::default();
        let from = Transform::from_translation(Vec3::new(1.0, 2.0, 3.0))
            .looking_at(Vec3::new(4.0, 0.0, -2.0), Vec3::Y);
        camera.look_from(&from);
        let view = camera.transform();
        assert!(approx(view.translation, from.translation));
        assert!(approx(view.forward(), from.forward()));
    }
}

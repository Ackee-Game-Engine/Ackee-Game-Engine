//! Planar reflections: a flat mirror or a still lake that shows what stands in front of it
//! ([ADR 0153](../../../docs/adr/0153-six-things-a-game-asked-for.md)).
//!
//! The screen can reflect only what it shows and a probe only what it was baked with; a
//! mirror on a wall and a lake under a hillside want the scene itself, upside down. A
//! [`PlanarReflection`] on an entity makes the renderer draw the scene a second time each
//! frame, from the camera's mirror image in the entity's plane, into a texture; surfaces lying
//! in that plane then read it where the fallback chain would have given them the sky.
//!
//! It is a reduced view, because the renderer's history (the temporal filter, the depth
//! pyramid, the froxels, the light clusters) belongs to the one camera: opaque and masked
//! meshes through the vertex path, lit by the sun, the sky and the probes, shadowed by the
//! cascades, with no local lights, no fog, nothing that blends, and no terrain, foliage or
//! virtual geometry (which reflects as its proxy mesh does not either). One plane a frame,
//! the nearest in view; the Full tier.

use ackee_core::math::{Mat4, Vec3, Vec4};
use ackee_ecs::Component;

/// A planar reflection: the entity's local XZ plane, facing its local +Y, reflects.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlanarReflection {
    /// Half the mirror's width and depth along the entity's local X and Z, in metres before
    /// its scale: what says the mirror is in view, and so whether the frame draws it at all.
    /// The reflection itself is not cut to it; a surface takes it by lying in the plane.
    pub half_size: [f32; 2],
    /// The reflection's size as a share of the frame's, 0.1 to 1: half by default, a quarter
    /// of the pixels.
    pub resolution: f32,
    /// How far from the plane a surface can be and still take the reflection, in metres: a
    /// lake's waves rise and fall through it. It fades out over the last half.
    pub distance: f32,
    /// How much of the reflection replaces what the surface would otherwise reflect, 0 to 1.
    pub strength: f32,
    /// The roughness past which a surface stops taking it; it fades out over the last fifth.
    pub max_roughness: f32,
}

impl Default for PlanarReflection {
    fn default() -> Self {
        Self {
            half_size: [5.0, 5.0],
            resolution: 0.5,
            distance: 0.25,
            strength: 1.0,
            max_roughness: 0.35,
        }
    }
}

impl Component for PlanarReflection {}

impl PlanarReflection {
    /// The component a scene's `planar_reflection` section asks for.
    pub fn from_desc(desc: &ackee_scene::format::PlanarReflectionDesc) -> Self {
        Self {
            half_size: desc.half_size,
            resolution: desc.resolution,
            distance: desc.distance,
            strength: desc.strength,
            max_roughness: desc.max_roughness,
        }
        .sanitized()
    }
}

impl PlanarReflection {
    /// The same settings with every value in its range; anything that is not a number is the
    /// default.
    pub fn sanitized(&self) -> Self {
        let plain = Self::default();
        let or = |value: f32, default: f32| if value.is_finite() { value } else { default };
        Self {
            half_size: [
                or(self.half_size[0], plain.half_size[0]).abs(),
                or(self.half_size[1], plain.half_size[1]).abs(),
            ],
            resolution: or(self.resolution, plain.resolution).clamp(0.1, 1.0),
            distance: or(self.distance, plain.distance).clamp(1e-3, 100.0),
            strength: or(self.strength, plain.strength).clamp(0.0, 1.0),
            max_roughness: or(self.max_roughness, plain.max_roughness).clamp(0.0, 1.0),
        }
    }
}

/// A mirror as a frame has it: its settings and where it is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct PlacedMirror {
    pub settings: PlanarReflection,
    pub model: Mat4,
}

impl PlacedMirror {
    /// The mirror's plane in the world: `xyz` its unit normal, `w` such that a point `p` is on
    /// it where `dot(normal, p) + w` is zero and in front of it where that is positive. `None`
    /// for a transform flattened to nothing.
    pub fn plane(&self) -> Option<Vec4> {
        // A normal goes through the inverse transpose, so a stretched mirror still faces the
        // way it faces.
        let inverse = self.model.inverse();
        let normal = inverse.transpose().transform_vector3(Vec3::Y);
        let normal = normal.try_normalize()?;
        let point = self.model.w_axis.truncate();
        (normal.is_finite() && point.is_finite()).then(|| normal.extend(-normal.dot(point)))
    }
}

/// The matrix that reflects the world in `plane` (unit normal, offset): its own inverse.
pub(crate) fn reflection(plane: Vec4) -> Mat4 {
    let n = plane.truncate();
    let d = plane.w;
    Mat4::from_cols(
        Vec4::new(
            1.0 - 2.0 * n.x * n.x,
            -2.0 * n.x * n.y,
            -2.0 * n.x * n.z,
            0.0,
        ),
        Vec4::new(
            -2.0 * n.y * n.x,
            1.0 - 2.0 * n.y * n.y,
            -2.0 * n.y * n.z,
            0.0,
        ),
        Vec4::new(
            -2.0 * n.z * n.x,
            -2.0 * n.z * n.y,
            1.0 - 2.0 * n.z * n.z,
            0.0,
        ),
        Vec4::new(-2.0 * d * n.x, -2.0 * d * n.y, -2.0 * d * n.z, 1.0),
    )
}

/// `projection` with its near plane moved onto `plane`, a plane in view space with the camera
/// behind it (Lengyel's oblique near plane, for a depth range of 0 to 1): what is behind the
/// plane is clipped, and everything else lands on the pixel it landed on. `None` where the
/// plane cannot be one (the camera on it, or looking along it).
pub(crate) fn oblique(projection: Mat4, plane: Vec4) -> Option<Mat4> {
    // The corner of the view volume furthest along the plane's normal, in view space.
    let corner = projection.inverse() * Vec4::new(sign(plane.x), sign(plane.y), 1.0, 1.0);
    let scale = plane.dot(corner);
    if !scale.is_finite() || scale.abs() < 1e-9 {
        return None;
    }
    // Clip-space z is the third row: the plane, scaled so that corner is at depth 1 times w.
    let row = plane / scale * corner_w(projection, corner);
    let mut out = projection;
    out.x_axis.z = row.x;
    out.y_axis.z = row.y;
    out.z_axis.z = row.z;
    out.w_axis.z = row.w;
    out.is_finite().then_some(out)
}

/// What `projection` gives a view-space point for `w`.
fn corner_w(projection: Mat4, corner: Vec4) -> f32 {
    projection.row(3).dot(corner)
}

fn sign(value: f32) -> f32 {
    if value > 0.0 {
        1.0
    } else if value < 0.0 {
        -1.0
    } else {
        0.0
    }
}

/// The view a mirror is drawn from, for a camera with `view` (world to view) and `projection`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct MirrorView {
    /// What the reflection is drawn with: the camera's mirror image, the near plane on the
    /// mirror, and the picture flipped left to right so that triangles keep their winding.
    pub view_proj: Mat4,
    /// The same view with the camera's own near plane, for culling: an oblique matrix's far
    /// plane cuts through the view, and would cull what is in it.
    pub cull_view_proj: Mat4,
    /// Where the mirrored camera is and the way it looks.
    pub position: Vec3,
    pub forward: Vec3,
    /// The mirror's plane in the world.
    pub plane: Vec4,
}

impl MirrorView {
    /// `None` where the camera is behind the mirror, or so near its plane that the mirrored
    /// view has no near plane to put on it.
    pub fn new(
        plane: Vec4,
        view: Mat4,
        projection: Mat4,
        camera_position: Vec3,
        camera_forward: Vec3,
    ) -> Option<Self> {
        let height = plane.truncate().dot(camera_position) + plane.w;
        if !height.is_finite() || height <= 1e-4 {
            return None;
        }
        let mirror = reflection(plane);
        let mirrored_view = view * mirror;
        // The mirror's plane in the mirrored view's space. Planes go through the inverse
        // transpose; the mirrored camera is behind it, and what is in front of it (the side
        // the real camera is on) is what the reflection shows.
        let view_plane = mirrored_view.inverse().transpose() * plane;
        let clipped = oblique(projection, view_plane)?;
        // A mirror image has the other handedness, which would turn every triangle's winding
        // round; the picture flipped left to right turns it back, and is read flipped.
        let flip = Mat4::from_scale(Vec3::new(-1.0, 1.0, 1.0));
        let n = plane.truncate();
        Some(Self {
            view_proj: flip * clipped * mirrored_view,
            cull_view_proj: flip * projection * mirrored_view,
            position: camera_position - 2.0 * height * n,
            forward: camera_forward - 2.0 * n.dot(camera_forward) * n,
            plane,
        })
    }
}

/// Which of the frame's mirrors is drawn: the nearest to the camera of those it is in front
/// of and that `in_view` says are in view, by the distance to the mirror's middle. Ties go to
/// the first, so the choice does not flicker between two mirrors as far away as each other.
pub(crate) fn choose(
    mirrors: &[PlacedMirror],
    camera_position: Vec3,
    in_view: impl Fn(&PlacedMirror) -> bool,
) -> Option<(PlacedMirror, Vec4)> {
    let mut best: Option<(f32, PlacedMirror, Vec4)> = None;
    for mirror in mirrors {
        let Some(plane) = mirror.plane() else {
            continue;
        };
        if plane.truncate().dot(camera_position) + plane.w <= 1e-4 || !in_view(mirror) {
            continue;
        }
        let distance = mirror
            .model
            .w_axis
            .truncate()
            .distance_squared(camera_position);
        if best
            .as_ref()
            .is_none_or(|(nearest, ..)| distance < *nearest)
        {
            best = Some((distance, *mirror, plane));
        }
    }
    best.map(|(_, mirror, plane)| (mirror, plane))
}

/// What the frame uniform says of the mirror (`planar_plane` and `planar_params` in
/// `common/frame.wesl`): the plane, and x how much of the reflection a surface takes (0 for
/// no mirror this frame), y how far from the plane it still does, z the roughness past which
/// it does not.
pub(crate) fn frame_params(mirror: Option<(&PlanarReflection, Vec4)>) -> ([f32; 4], [f32; 4]) {
    match mirror {
        Some((settings, plane)) => {
            let settings = settings.sanitized();
            (
                plane.to_array(),
                [
                    settings.strength,
                    settings.distance,
                    settings.max_roughness,
                    0.0,
                ],
            )
        }
        None => ([0.0, 1.0, 0.0, 0.0], [0.0; 4]),
    }
}

/// The mirror's targets and its frame uniform: made with the renderer, since the frame bind
/// group has a binding for the reflection whether or not a scene has a mirror.
pub(crate) struct PlanarTargets {
    /// The mirror's view's frame uniform: the camera's, with the view replaced.
    pub frame_buffer: wgpu::Buffer,
    /// One black texel with no alpha: "nothing was drawn here". Bound for the reflection
    /// until a mirror is drawn, and always in the mirror's own frame group, which cannot read
    /// the texture it is drawing into.
    placeholder: wgpu::TextureView,
    /// The reflection and its depth, at the size they were last asked for.
    target: Option<(u32, u32, wgpu::TextureView, wgpu::TextureView)>,
    /// Counts the reflections made, so the frame bind group knows when to be made again.
    generation: u64,
}

impl PlanarTargets {
    pub fn new(device: &wgpu::Device, frame_uniform_size: u64) -> Self {
        let frame_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ackee planar reflection frame uniforms"),
            size: frame_uniform_size,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let (placeholder, _) = Self::make(device, 1, 1);
        Self {
            frame_buffer,
            placeholder,
            target: None,
            generation: 0,
        }
    }

    fn make(
        device: &wgpu::Device,
        width: u32,
        height: u32,
    ) -> (wgpu::TextureView, wgpu::TextureView) {
        let texture = |label, format| {
            device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some(label),
                    size: wgpu::Extent3d {
                        width: width.max(1),
                        height: height.max(1),
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                        | wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                })
                .create_view(&Default::default())
        };
        (
            texture("ackee planar reflection", crate::post::HDR_FORMAT),
            texture(
                "ackee planar reflection depth",
                crate::renderer::DEPTH_FORMAT,
            ),
        )
    }

    /// The reflection's size for a frame of `width` by `height` at a share of it.
    pub fn size(width: u32, height: u32, resolution: f32) -> (u32, u32) {
        let share =
            |pixels: u32| ((pixels as f32 * resolution).round() as u32).clamp(1, pixels.max(1));
        (share(width), share(height))
    }

    /// Makes the reflection `width` by `height`, if it is not already.
    pub fn ensure(&mut self, device: &wgpu::Device, width: u32, height: u32) {
        if self
            .target
            .as_ref()
            .is_some_and(|(w, h, ..)| (*w, *h) == (width, height))
        {
            return;
        }
        let (colour, depth) = Self::make(device, width, height);
        self.target = Some((width, height, colour, depth));
        self.generation += 1;
    }

    /// What the frame bind group binds for the reflection: the last one drawn, or nothing.
    pub fn view(&self) -> &wgpu::TextureView {
        match &self.target {
            Some((_, _, colour, _)) => colour,
            None => &self.placeholder,
        }
    }

    /// What the mirror's own frame group binds in its place.
    pub fn placeholder(&self) -> &wgpu::TextureView {
        &self.placeholder
    }

    /// The reflection and its depth, to draw into.
    pub fn attachments(&self) -> Option<(&wgpu::TextureView, &wgpu::TextureView)> {
        self.target
            .as_ref()
            .map(|(_, _, colour, depth)| (colour, depth))
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: Vec3, b: Vec3) -> bool {
        (a - b).length() < 1e-4
    }

    fn floor_at(height: f32) -> PlacedMirror {
        PlacedMirror {
            settings: PlanarReflection::default(),
            model: Mat4::from_translation(Vec3::new(0.0, height, 0.0)),
        }
    }

    #[test]
    fn a_mirrors_plane_is_where_it_is_and_faces_its_up() {
        let plane = floor_at(2.0).plane().unwrap();
        assert!(close(plane.truncate(), Vec3::Y));
        assert!((plane.w + 2.0).abs() < 1e-6, "y = 2: {plane:?}");
        // Stood up and stretched, it still faces along its own up.
        let wall = PlacedMirror {
            settings: PlanarReflection::default(),
            model: Mat4::from_scale_rotation_translation(
                Vec3::new(3.0, 1.0, 0.5),
                ackee_core::math::Quat::from_rotation_x(std::f32::consts::FRAC_PI_2),
                Vec3::new(1.0, 1.0, -4.0),
            ),
        };
        let plane = wall.plane().unwrap();
        assert!(close(plane.truncate(), Vec3::Z), "{plane:?}");
        assert!((plane.w - 4.0).abs() < 1e-5, "z = -4: {plane:?}");
        let flat = PlacedMirror {
            settings: PlanarReflection::default(),
            model: Mat4::from_scale(Vec3::new(1.0, 0.0, 1.0)),
        };
        assert!(flat.plane().is_none(), "a mirror with no up is no mirror");
    }

    #[test]
    fn a_reflection_is_its_own_inverse_and_leaves_the_plane_where_it_is() {
        let plane = Vec3::new(0.3, 0.9, -0.2).normalize().extend(1.5);
        let mirror = reflection(plane);
        let p = Vec3::new(2.0, 5.0, -1.0);
        let image = mirror.transform_point3(p);
        assert!(close(mirror.transform_point3(image), p), "twice is nothing");
        // The two are the same distance from the plane, on either side.
        let side = |q: Vec3| plane.truncate().dot(q) + plane.w;
        assert!((side(p) + side(image)).abs() < 1e-4);
        let on = p - plane.truncate() * side(p);
        assert!(
            close(mirror.transform_point3(on), on),
            "a point on it stays"
        );
        assert!(
            mirror.determinant() < 0.0,
            "a mirror turns handedness round"
        );
    }

    fn camera() -> (Mat4, Mat4, Vec3, Vec3) {
        let position = Vec3::new(1.0, 3.0, 8.0);
        let forward = (Vec3::new(0.0, 0.5, 0.0) - position).normalize();
        let view = ackee_core::math::camera::rh::view::look_to_mat4(position, forward, Vec3::Y);
        let projection = ackee_core::math::camera::rh::proj::directx::perspective(
            60f32.to_radians(),
            16.0 / 9.0,
            0.1,
            500.0,
        );
        (view, projection, position, forward)
    }

    #[test]
    fn a_thing_is_drawn_where_its_mirror_image_would_be_seen_flipped() {
        let (view, projection, position, forward) = camera();
        let plane = floor_at(0.0).plane().unwrap();
        let mirror = MirrorView::new(plane, view, projection, position, forward).unwrap();
        assert!(close(mirror.position, Vec3::new(1.0, -3.0, 8.0)));
        assert!(close(
            mirror.forward,
            Vec3::new(forward.x, -forward.y, forward.z)
        ));
        for thing in [
            Vec3::new(0.0, 1.0, 0.0),
            Vec3::new(-2.0, 4.0, -3.0),
            Vec3::new(3.0, 0.2, 2.0),
        ] {
            // Where the camera would see the thing's mirror image, under the floor.
            let image = Vec3::new(thing.x, -thing.y, thing.z);
            let seen = projection * view * image.extend(1.0);
            let drawn = mirror.view_proj * thing.extend(1.0);
            let culled = mirror.cull_view_proj * thing.extend(1.0);
            assert!(
                (drawn.x / drawn.w + seen.x / seen.w).abs() < 1e-4,
                "flipped across"
            );
            assert!(
                (drawn.y / drawn.w - seen.y / seen.w).abs() < 1e-4,
                "at its height"
            );
            assert!((drawn.w - seen.w).abs() < 1e-3, "as far away");
            // In front of the mirror: inside the depth range, however near the plane.
            let depth = drawn.z / drawn.w;
            assert!(depth > 0.0 && depth <= 1.0, "{thing:?} at depth {depth}");
            assert!((culled.x - drawn.x).abs() < 1e-4 && (culled.w - drawn.w).abs() < 1e-4);
        }
        // On the mirror, at the near plane; behind it, clipped.
        let on = mirror.view_proj * Vec3::new(1.0, 0.0, 1.0).extend(1.0);
        assert!((on.z / on.w).abs() < 1e-4, "{on:?}");
        let under = mirror.view_proj * Vec3::new(1.0, -0.5, 1.0).extend(1.0);
        assert!(
            under.z < 0.0,
            "behind the mirror is behind the near plane: {under:?}"
        );
    }

    #[test]
    fn a_camera_behind_the_mirror_has_no_reflection_to_draw() {
        let (view, projection, _, forward) = camera();
        let plane = floor_at(0.0).plane().unwrap();
        let below = Vec3::new(0.0, -2.0, 0.0);
        assert!(MirrorView::new(plane, view, projection, below, forward).is_none());
        let on = Vec3::new(0.0, 0.0, 0.0);
        assert!(MirrorView::new(plane, view, projection, on, forward).is_none());
    }

    #[test]
    fn the_nearest_mirror_in_view_that_faces_the_camera_is_the_one() {
        let eye = Vec3::new(0.0, 2.0, 0.0);
        let far = PlacedMirror {
            model: Mat4::from_translation(Vec3::new(0.0, 0.0, -30.0)),
            ..floor_at(0.0)
        };
        let near = PlacedMirror {
            model: Mat4::from_translation(Vec3::new(0.0, 0.0, -5.0)),
            ..floor_at(0.0)
        };
        let above = PlacedMirror {
            model: Mat4::from_translation(Vec3::new(0.0, 4.0, -1.0)),
            ..floor_at(0.0)
        };
        let all = [far, near, above];
        let (chosen, plane) = choose(&all, eye, |_| true).unwrap();
        assert_eq!(
            chosen, near,
            "nearer than the far one, and the camera is under the third"
        );
        assert!(close(plane.truncate(), Vec3::Y));
        let (chosen, _) = choose(&all, eye, |m| *m != near).unwrap();
        assert_eq!(chosen, far, "the near one out of view");
        assert!(choose(&all, eye, |_| false).is_none());
        assert!(choose(&[], eye, |_| true).is_none());
        let wild = PlanarReflection {
            half_size: [-2.0, f32::NAN],
            resolution: 9.0,
            distance: -1.0,
            strength: f32::INFINITY,
            max_roughness: 2.0,
        }
        .sanitized();
        assert_eq!(wild.half_size, [2.0, 5.0]);
        assert_eq!((wild.resolution, wild.distance), (1.0, 1e-3));
        assert_eq!((wild.strength, wild.max_roughness), (1.0, 1.0));
    }
}

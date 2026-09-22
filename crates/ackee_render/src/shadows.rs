//! Shadow map projections: cascades for the main directional light, and per-face projections
//! for spot and point lights.
//!
//! - **Cascades:** the view frustum up to [`SHADOW_DISTANCE`] is split into slices (practical
//!   split scheme). Each slice gets an orthographic light projection around its bounding
//!   sphere, whose radius is rounded and whose center is snapped to shadow-map texels, so
//!   shadows don't shimmer as the camera moves or turns. [`FULL_CASCADES`] on Full,
//!   [`DOWNLEVEL_CASCADES`] on Downlevel, in one depth array.
//! - **Spot and point lights:** a perspective projection along a spot light's axis, or six 90°
//!   faces for a point light, in a second depth array ([`LOCAL_SHADOW_LAYERS_PER_LIGHT`] layers
//!   per light). [`FULL_LOCAL_SHADOWS`] lights on Full, [`DOWNLEVEL_LOCAL_SHADOWS`] on Downlevel.

use ackee_core::math::camera::rh::proj::directx::{orthographic, perspective};
use ackee_core::math::camera::rh::view::look_to_mat4;
use ackee_core::math::{Mat4, Vec3, Vec4};

pub const FULL_CASCADES: usize = 4;
pub const DOWNLEVEL_CASCADES: usize = 2;
/// Width and height of each cascade's shadow map.
pub const CASCADE_SIZE: u32 = 2048;
/// How far from the camera the main light casts shadows, at most.
pub const SHADOW_DISTANCE: f32 = 80.0;
/// Blend between logarithmic (1) and even (0) cascade splits.
const SPLIT_LAMBDA: f32 = 0.8;
/// How far beyond a cascade's sphere, towards the light, casters still cast into it.
const CASTER_REACH: f32 = 60.0;

pub const FULL_LOCAL_SHADOWS: usize = 8;
pub const DOWNLEVEL_LOCAL_SHADOWS: usize = 2;
/// Layers each shadowed spot or point light owns (a spot light uses the first).
pub const LOCAL_SHADOW_LAYERS_PER_LIGHT: usize = 6;
/// Width and height of each spot or point shadow layer.
pub const LOCAL_SHADOW_SIZE: u32 = 512;
/// The near plane of spot and point shadow projections. The soft filter reads it, because a
/// perspective depth only means metres once the near and far planes are known.
pub const LOCAL_SHADOW_NEAR: f32 = 0.05;
/// What a transparent caster leaves of the light, per cascade.
pub(crate) const TINT_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

/// How far the main light's shadows reach, how finely they are sampled and how soft they are.
///
/// A scene sets this through a render profile's `shadows` section, so a volume can shorten the
/// distance indoors or turn the soft filter off on a machine that cannot afford it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ShadowSettings {
    /// How far from the camera the main light casts, in metres.
    pub distance: f32,
    /// Cascades across that distance. 0 is the tier's own count, and more than the tier has
    /// is clamped to it -- the array is allocated once, and a frame cannot grow it.
    pub cascades: u32,
    /// Width and height of each cascade's map, rounded to a multiple of 256 and clamped to
    /// 4096, so a scene cannot ask for a map the device will refuse.
    pub resolution: u32,
    /// Percentage-closer soft shadows: the penumbra widens with the distance between the
    /// surface and what casts the shadow onto it, from the sun's `angular_diameter` and a
    /// local light's `radius`. The Full tier only; Downlevel keeps its 3x3 PCF either way.
    ///
    /// Off by default. A soft shadow is a different frame from a hard one, and a scene written
    /// before this milestone should render as it did; a scene asks for soft shadows the way it
    /// asks for bloom.
    pub soft: bool,
    /// Screen-space contact shadows for the main light: a short march through the depth buffer
    /// that finds the contact a 2048-texel cascade covering eighty metres cannot resolve -- the
    /// dark line where an object meets the floor. The Full tier only, and off by default for
    /// the same reason as `soft`.
    pub contact: bool,
}

impl Default for ShadowSettings {
    fn default() -> Self {
        Self {
            distance: SHADOW_DISTANCE,
            cascades: 0,
            resolution: CASCADE_SIZE,
            soft: false,
            contact: false,
        }
    }
}

impl ShadowSettings {
    /// The cascade count this asks for, where the tier allocated `allocated` of them.
    pub fn cascade_count(&self, allocated: usize) -> usize {
        match self.cascades {
            0 => allocated,
            n => (n as usize).clamp(1, allocated),
        }
    }

    /// The map size this asks for, rounded to something a device will make.
    pub fn map_size(&self) -> u32 {
        self.resolution.clamp(256, 4096).next_multiple_of(256)
    }

    /// Whether two settings need the shadow maps rebuilt rather than only re-read.
    pub fn reallocates(&self, other: &Self) -> bool {
        self.map_size() != other.map_size() || self.cascades != other.cascades
    }
}

/// One cascade of the main light's shadow.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Cascade {
    pub view_proj: Mat4,
    /// The view depth (distance along the camera's forward axis) where the cascade ends.
    pub split: f32,
    /// World-space size of one shadow-map texel.
    pub texel: f32,
    /// World-space depth the projection covers.
    pub depth_range: f32,
}

/// Where each of `count` cascades ends, from `near` out to `far`.
pub fn cascade_splits(near: f32, far: f32, count: usize) -> Vec<f32> {
    (1..=count)
        .map(|i| {
            let t = i as f32 / count as f32;
            let logarithmic = near * (far / near).powf(t);
            let even = near + (far - near) * t;
            SPLIT_LAMBDA * logarithmic + (1.0 - SPLIT_LAMBDA) * even
        })
        .collect()
}

/// The cascades for a perspective camera (`world_from_view` is its transform) shining
/// `light_direction`.
pub fn cascades(
    world_from_view: &Mat4,
    projection: &Mat4,
    near: f32,
    far: f32,
    light_direction: Vec3,
    count: usize,
    settings: &ShadowSettings,
) -> Vec<Cascade> {
    let far = far.min(settings.distance.max(1.0)).max(near * 2.0);
    let inverse_projection = projection.inverse();
    // View-space directions through the frustum's corners, scaled to z = -1.
    let corners = [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)].map(|(x, y)| {
        let point = inverse_projection * Vec4::new(x, y, 1.0, 1.0);
        let point = point.truncate() / point.w;
        point / -point.z
    });
    let mut start = near;
    cascade_splits(near, far, count)
        .into_iter()
        .map(|split| {
            let points: Vec<Vec3> = [start, split]
                .into_iter()
                .flat_map(|depth| {
                    corners.map(|corner| world_from_view.transform_point3(corner * depth))
                })
                .collect();
            start = split;
            let center = points.iter().copied().sum::<Vec3>() / points.len() as f32;
            let radius = points
                .iter()
                .map(|p| p.distance(center))
                .fold(0.0, f32::max);
            // Round up, so the size doesn't change as the camera turns.
            let radius = (radius * 16.0).ceil() / 16.0;
            let (view_proj, texel, depth_range) =
                sphere_projection(center, radius, light_direction, settings.map_size());
            Cascade {
                view_proj,
                split,
                texel,
                depth_range,
            }
        })
        .collect()
}

/// Cascades for an orthographic camera: each covers a fixed area around `focus`.
pub fn orthographic_cascades(
    focus: Vec3,
    light_direction: Vec3,
    count: usize,
    settings: &ShadowSettings,
) -> Vec<Cascade> {
    let (view_proj, texel, depth_range) =
        sphere_projection(focus, 24.0, light_direction, settings.map_size());
    (0..count)
        .map(|_| Cascade {
            view_proj,
            split: f32::MAX,
            texel,
            depth_range,
        })
        .collect()
}

/// An orthographic light projection around a sphere, snapped to texels.
fn sphere_projection(
    center: Vec3,
    radius: f32,
    light_direction: Vec3,
    map_size: u32,
) -> (Mat4, f32, f32) {
    let direction = light_direction.normalize_or(Vec3::NEG_Y);
    let up = if direction.y.abs() > 0.99 {
        Vec3::Z
    } else {
        Vec3::Y
    };
    let rotation = look_to_mat4(Vec3::ZERO, direction, up);
    let texel = 2.0 * radius / map_size as f32;
    let mut snapped = rotation.transform_point3(center);
    snapped.x = (snapped.x / texel).round() * texel;
    snapped.y = (snapped.y / texel).round() * texel;
    let center = rotation.inverse().transform_point3(snapped);
    let depth_range = 2.0 * radius + CASTER_REACH;
    let view = look_to_mat4(center - direction * (radius + CASTER_REACH), direction, up);
    let projection = orthographic(-radius, radius, -radius, radius, 0.0, depth_range);
    (projection * view, texel, depth_range)
}

/// A spot light's shadow projection, and the world-space size of a texel at 1 m.
pub fn spot_shadow(position: Vec3, direction: Vec3, outer_angle: f32, range: f32) -> (Mat4, f32) {
    let direction = direction.normalize_or(Vec3::NEG_Z);
    let up = if direction.y.abs() > 0.99 {
        Vec3::Z
    } else {
        Vec3::Y
    };
    let fov = (2.0 * outer_angle + 0.05).clamp(0.1, 3.0);
    let view = look_to_mat4(position, direction, up);
    let projection = perspective(
        fov,
        1.0,
        LOCAL_SHADOW_NEAR,
        range.max(LOCAL_SHADOW_NEAR * 2.0),
    );
    (
        projection * view,
        2.0 * (fov * 0.5).tan() / LOCAL_SHADOW_SIZE as f32,
    )
}

/// A point light's six shadow faces, in the order the shaders pick them: +X, -X, +Y, -Y, +Z,
/// -Z. Also the world-space size of a texel at 1 m.
pub fn point_shadow_faces(position: Vec3, range: f32) -> ([Mat4; 6], f32) {
    let projection = perspective(
        std::f32::consts::FRAC_PI_2,
        1.0,
        LOCAL_SHADOW_NEAR,
        range.max(LOCAL_SHADOW_NEAR * 2.0),
    );
    let faces = [
        (Vec3::X, Vec3::NEG_Y),
        (Vec3::NEG_X, Vec3::NEG_Y),
        (Vec3::Y, Vec3::Z),
        (Vec3::NEG_Y, Vec3::NEG_Z),
        (Vec3::Z, Vec3::NEG_Y),
        (Vec3::NEG_Z, Vec3::NEG_Y),
    ]
    .map(|(direction, up)| projection * look_to_mat4(position, direction, up));
    (faces, 2.0 / LOCAL_SHADOW_SIZE as f32)
}

/// The depth arrays shadows render into, sized for a tier.
pub(crate) struct ShadowMaps {
    pub cascades: usize,
    pub local_lights: usize,
    /// Width and height of a cascade's map, which the soft filter needs to turn a penumbra in
    /// metres into a radius in texels.
    pub size: u32,
    pub cascade_array: wgpu::TextureView,
    pub cascade_layers: Vec<wgpu::TextureView>,
    pub local_array: wgpu::TextureView,
    pub local_layers: Vec<wgpu::TextureView>,
    /// What a transparent caster leaves of the light: white where nothing tinted it. One layer
    /// per cascade, the Full tier only.
    pub tint_array: Option<wgpu::TextureView>,
    pub tint_layers: Vec<wgpu::TextureView>,
}

impl ShadowMaps {
    pub fn new(device: &wgpu::Device, full: bool, settings: &ShadowSettings) -> Self {
        let (allocated, local_lights) = if full {
            (FULL_CASCADES, FULL_LOCAL_SHADOWS)
        } else {
            (DOWNLEVEL_CASCADES, DOWNLEVEL_LOCAL_SHADOWS)
        };
        let cascades = settings.cascade_count(allocated);
        let size = settings.map_size();
        let array = |label, size, layers: usize| {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width: size,
                    height: size,
                    depth_or_array_layers: layers as u32,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Depth32Float,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            });
            let whole = texture.create_view(&wgpu::TextureViewDescriptor {
                dimension: Some(wgpu::TextureViewDimension::D2Array),
                ..Default::default()
            });
            let layers = (0..layers as u32)
                .map(|layer| {
                    texture.create_view(&wgpu::TextureViewDescriptor {
                        dimension: Some(wgpu::TextureViewDimension::D2),
                        base_array_layer: layer,
                        array_layer_count: Some(1),
                        ..Default::default()
                    })
                })
                .collect();
            (whole, layers)
        };
        let (cascade_array, cascade_layers) = array("ackee cascade shadows", size, cascades);
        let (local_array, local_layers) = array(
            "ackee spot and point shadows",
            LOCAL_SHADOW_SIZE,
            local_lights * LOCAL_SHADOW_LAYERS_PER_LIGHT,
        );
        // The coloured shadow layer: a transparent caster multiplies what it lets through into
        // it, so a pane of red glass leaves a red shadow. Half the cascade's resolution, which
        // is as fine as a tint needs to be and a quarter of the memory.
        let (tint_array, tint_layers) = match full {
            true => {
                let texture = device.create_texture(&wgpu::TextureDescriptor {
                    label: Some("ackee coloured shadows"),
                    size: wgpu::Extent3d {
                        width: size / 2,
                        height: size / 2,
                        depth_or_array_layers: cascades as u32,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: TINT_FORMAT,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                        | wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                });
                let whole = texture.create_view(&wgpu::TextureViewDescriptor {
                    dimension: Some(wgpu::TextureViewDimension::D2Array),
                    ..Default::default()
                });
                let layers = (0..cascades as u32)
                    .map(|layer| {
                        texture.create_view(&wgpu::TextureViewDescriptor {
                            dimension: Some(wgpu::TextureViewDimension::D2),
                            base_array_layer: layer,
                            array_layer_count: Some(1),
                            ..Default::default()
                        })
                    })
                    .collect();
                (Some(whole), layers)
            }
            false => (None, Vec::new()),
        };
        Self {
            cascades,
            local_lights,
            size,
            cascade_array,
            cascade_layers,
            local_array,
            local_layers,
            tint_array,
            tint_layers,
        }
    }
}

/// Shadow views rendered per frame at most: cascades, the rain occlusion map, and every spot
/// and point layer.
///
/// The occlusion map ([`precipitation`](crate::precipitation)) is one more orthographic depth
/// view of the static world, drawn by the same pipelines from the same casters, so it takes a
/// slot here rather than a pass and a uniform of its own.
pub(crate) const MAX_SHADOW_VIEWS: usize =
    FULL_CASCADES + 1 + FULL_LOCAL_SHADOWS * LOCAL_SHADOW_LAYERS_PER_LIGHT;

#[cfg(test)]
mod tests {
    use super::*;

    fn projects_inside(view_proj: &Mat4, point: Vec3) -> bool {
        let clip = *view_proj * point.extend(1.0);
        let ndc = clip.truncate() / clip.w;
        ndc.x.abs() <= 1.0 && ndc.y.abs() <= 1.0 && (0.0..=1.0).contains(&ndc.z)
    }

    #[test]
    fn splits_grow_to_the_shadow_distance() {
        let splits = cascade_splits(0.1, 80.0, 4);
        assert_eq!(splits.len(), 4);
        assert!(splits.windows(2).all(|w| w[0] < w[1]));
        assert!((splits[3] - 80.0).abs() < 1e-3);
        assert!(splits[0] < 10.0, "the first cascade is close: {splits:?}");
    }

    #[test]
    fn cascades_cover_their_frustum_slices() {
        let projection = perspective(60f32.to_radians(), 16.0 / 9.0, 0.1, 500.0);
        let camera = Mat4::from_translation(Vec3::new(3.0, 2.0, 5.0)) * Mat4::from_rotation_y(0.7);
        let light = Vec3::new(-0.4, -1.0, -0.3);
        let settings = ShadowSettings::default();
        let cascades = cascades(&camera, &projection, 0.1, 500.0, light, 4, &settings);
        assert_eq!(cascades.len(), 4);
        assert!((cascades[3].split - SHADOW_DISTANCE).abs() < 1e-3);
        // Points on the camera's axis and at the frustum's edge inside each slice project into
        // that cascade.
        let mut start = 0.1;
        for cascade in &cascades {
            for depth in [
                start + 0.01,
                (start + cascade.split) * 0.5,
                cascade.split - 0.01,
            ] {
                let half_height = depth * 30f32.to_radians().tan();
                for local in [
                    Vec3::new(0.0, 0.0, -depth),
                    Vec3::new(half_height * 16.0 / 9.0 * 0.99, half_height * 0.99, -depth),
                ] {
                    let world = camera.transform_point3(local);
                    assert!(
                        projects_inside(&cascade.view_proj, world),
                        "{cascade:?} {world}"
                    );
                }
            }
            start = cascade.split;
        }
        assert!(
            cascades[0].texel < cascades[3].texel,
            "near cascades are sharper"
        );
    }

    #[test]
    fn cascade_centers_snap_to_texels_so_small_moves_keep_the_grid() {
        let projection = perspective(60f32.to_radians(), 1.0, 0.1, 100.0);
        let light = Vec3::new(0.3, -1.0, 0.2);
        let at = |x: f32| {
            cascades(
                &Mat4::from_translation(Vec3::new(x, 0.0, 0.0)),
                &projection,
                0.1,
                100.0,
                light,
                2,
                &ShadowSettings::default(),
            )[0]
        };
        let (a, b) = (at(0.0), at(0.001));
        // Moving less than a texel changes nothing, or moves the grid by whole texels.
        let origin_a = a.view_proj.transform_point3(Vec3::ZERO);
        let origin_b = b.view_proj.transform_point3(Vec3::ZERO);
        let texels = (origin_b.truncate() - origin_a.truncate()) * CASCADE_SIZE as f32 / 2.0;
        assert!((texels.x - texels.x.round()).abs() < 1e-2, "{texels}");
        assert!((texels.y - texels.y.round()).abs() < 1e-2, "{texels}");
    }

    #[test]
    fn the_shadow_distance_is_what_the_settings_say() {
        let projection = perspective(60f32.to_radians(), 16.0 / 9.0, 0.1, 500.0);
        let camera = Mat4::IDENTITY;
        let light = Vec3::new(0.0, -1.0, -0.2);
        let near = cascades(
            &camera,
            &projection,
            0.1,
            500.0,
            light,
            4,
            &ShadowSettings {
                distance: 20.0,
                ..Default::default()
            },
        );
        assert!((near[3].split - 20.0).abs() < 1e-3, "{:?}", near[3].split);
        // A shorter distance packs the same cascades into less world, so each texel covers
        // less of it.
        let far = cascades(
            &camera,
            &projection,
            0.1,
            500.0,
            light,
            4,
            &ShadowSettings::default(),
        );
        assert!(near[3].texel < far[3].texel);
        // And a bigger map divides the same sphere further.
        let big = cascades(
            &camera,
            &projection,
            0.1,
            500.0,
            light,
            4,
            &ShadowSettings {
                resolution: 4096,
                ..Default::default()
            },
        );
        assert!((big[3].texel * 2.0 - far[3].texel).abs() < 1e-4);
    }

    #[test]
    fn settings_clamp_to_what_the_tier_allocated() {
        let settings = ShadowSettings {
            cascades: 9,
            resolution: 300,
            ..Default::default()
        };
        assert_eq!(settings.cascade_count(FULL_CASCADES), FULL_CASCADES);
        assert_eq!(
            settings.cascade_count(DOWNLEVEL_CASCADES),
            DOWNLEVEL_CASCADES
        );
        assert_eq!(ShadowSettings::default().cascade_count(2), 2);
        assert_eq!(settings.map_size(), 512);
        assert_eq!(ShadowSettings::default().map_size(), CASCADE_SIZE);
    }

    #[test]
    fn local_shadow_faces_look_the_right_way() {
        let position = Vec3::new(1.0, 2.0, 3.0);
        let (faces, _) = point_shadow_faces(position, 10.0);
        for (face, direction) in faces.iter().zip([
            Vec3::X,
            Vec3::NEG_X,
            Vec3::Y,
            Vec3::NEG_Y,
            Vec3::Z,
            Vec3::NEG_Z,
        ]) {
            assert!(projects_inside(face, position + direction * 5.0));
            assert!(!projects_inside(face, position - direction * 5.0));
        }
        let (spot, _) = spot_shadow(position, Vec3::NEG_Y, 30f32.to_radians(), 10.0);
        assert!(projects_inside(&spot, position + Vec3::NEG_Y * 4.0));
        assert!(!projects_inside(&spot, position + Vec3::X * 4.0));
    }
}

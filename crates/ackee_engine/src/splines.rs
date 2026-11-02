//! Splines at run time (Phase 78b, ABI 1.51): the curve of an entity's `spline` section, kept
//! for gameplay that follows a road, a rail or a patrol path.
//!
//! The editor bakes a spline into a bent mesh and instance children; those stay as they were.
//! Beside them the entity is given a [`SplinePath`] holding the curve
//! ([`ackee_geometry::spline::Spline`], from [`spline_curve`]: the editor's own conversion), in
//! the entity's space. Gameplay asks of it in the world: [`sample`], [`length`] and [`nearest`]
//! work on the curve carried through the entity's transform (its points moved, its handles
//! turned and scaled), so distances are world metres along the curve as it stands, scaled or
//! not, and frames are upright in the world as the curve's own are.
//!
//! The world curve is kept on the component and remade by [`update_spline_paths`] after the
//! transforms whenever the entity's transform changed; a call that finds it stale (an entity
//! moved since) makes one for itself. Everything is the curve's own `f64` arithmetic, so the
//! answers are the same on every machine.

use ackee_core::math::{DQuat, DVec3, Vec3};
use ackee_ecs::{Component, Entity, World};
use ackee_geometry::spline::{Frame, Spline, SplinePoint};
use ackee_scene::level_design::SplineDesc;
use ackee_scene::{GlobalTransform, Transform};
use ackee_script_host::{ScriptHost, SplineApi, SplineFrame};

/// The curve a spline section describes, in the entity's space (the editor's conversion: the
/// points, their handles and their roll).
pub fn spline_curve(desc: &SplineDesc) -> Result<Spline, String> {
    let points = desc
        .points
        .iter()
        .map(|p| SplinePoint {
            position: DVec3::from(p.position.map(f64::from)),
            handle: p.handle.map(|h| DVec3::from(h.map(f64::from))),
            roll: p.roll.into(),
        })
        .collect();
    Spline::new(points, desc.closed)
}

/// An entity's spline at run time.
#[derive(Debug, Clone)]
pub struct SplinePath {
    /// In the entity's space.
    pub curve: Spline,
    /// The curve in the world for the transform whose bits are the key, as last made.
    world: Option<([u32; 10], Spline)>,
}

impl Component for SplinePath {}

impl SplinePath {
    pub fn new(curve: Spline) -> Self {
        Self { curve, world: None }
    }
}

/// The bits of a transform, to tell whether a world curve is still its.
fn key(transform: &Transform) -> [u32; 10] {
    let t = transform.translation;
    let r = transform.rotation;
    let s = transform.scale;
    [t.x, t.y, t.z, r.x, r.y, r.z, r.w, s.x, s.y, s.z].map(f32::to_bits)
}

/// The curve carried through a transform: points moved, handles turned and scaled, roll as it
/// was. A Bézier curve carried so is the carried curve, and its distance table is remade, so
/// distances are the world's.
pub fn world_curve(curve: &Spline, transform: &Transform) -> Result<Spline, String> {
    let translation = transform.translation.as_dvec3();
    let rotation = DQuat::from_array(transform.rotation.to_array().map(f64::from)).normalize();
    let scale = transform.scale.as_dvec3();
    let linear = |v: DVec3| rotation * (v * scale);
    let points = curve
        .points()
        .iter()
        .enumerate()
        .map(|(i, p)| SplinePoint {
            position: translation + linear(p.position),
            // The automatic handle is carried too, so a scaled curve is the same curve.
            handle: Some(linear(p.handle.unwrap_or_else(|| curve.handle(i)))),
            roll: p.roll,
        })
        .collect();
    Spline::new(points, curve.is_closed())
}

/// Where an entity is in the world: its propagated transform, else its own.
fn transform_of(world: &World, entity: Entity) -> Option<Transform> {
    match world.get::<GlobalTransform>(entity) {
        Some(global) => Some(global.0),
        None => world.get::<Transform>(entity).copied(),
    }
}

/// Runs `f` on an entity's curve in the world; `None` for an entity without a spline.
fn with_world_curve<T>(world: &World, entity: Entity, f: impl FnOnce(&Spline) -> T) -> Option<T> {
    let path = world.get::<SplinePath>(entity)?;
    let transform = transform_of(world, entity).unwrap_or(Transform::IDENTITY);
    if let Some((kept, curve)) = &path.world
        && *kept == key(&transform)
    {
        return Some(f(curve));
    }
    let curve = world_curve(&path.curve, &transform).ok()?;
    Some(f(&curve))
}

/// Remakes each spline's world curve whose entity's transform changed. A post-update system,
/// after the transforms.
pub fn update_spline_paths(world: &mut World) {
    let stale: Vec<(Entity, Transform)> = world
        .query_ref::<(Entity, &SplinePath)>()
        .filter_map(|(entity, path)| {
            let transform = transform_of(world, entity).unwrap_or(Transform::IDENTITY);
            let fresh = path
                .world
                .as_ref()
                .is_some_and(|(kept, _)| *kept == key(&transform));
            (!fresh).then_some((entity, transform))
        })
        .collect();
    for (entity, transform) in stale {
        let Some(curve) = world
            .get::<SplinePath>(entity)
            .and_then(|path| world_curve(&path.curve, &transform).ok())
        else {
            continue;
        };
        if let Some(path) = world.get_mut::<SplinePath>(entity) {
            path.world = Some((key(&transform), curve));
        }
    }
}

/// A frame on a spline in the world, in `f32`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SplineSample {
    pub position: Vec3,
    pub forward: Vec3,
    pub right: Vec3,
    pub up: Vec3,
}

impl From<Frame> for SplineSample {
    fn from(frame: Frame) -> Self {
        Self {
            position: frame.position.as_vec3(),
            forward: frame.forward.as_vec3(),
            right: frame.right.as_vec3(),
            up: frame.up.as_vec3(),
        }
    }
}

/// The frame `distance` world metres along an entity's spline (clamped to it, or wrapped round
/// a closed one); `None` for an entity without a spline or a distance that is not finite.
pub fn sample(world: &World, entity: Entity, distance: f32) -> Option<SplineSample> {
    if !distance.is_finite() {
        return None;
    }
    with_world_curve(world, entity, |curve| {
        curve.at_distance(f64::from(distance)).into()
    })
}

/// An entity's spline's length in world metres; `None` without one.
pub fn length(world: &World, entity: Entity) -> Option<f32> {
    with_world_curve(world, entity, |curve| curve.length() as f32)
}

/// How far along an entity's spline (world metres from its start) the point of it nearest
/// `point` is; `None` without one or for a point that is not finite.
pub fn nearest(world: &World, entity: Entity, point: Vec3) -> Option<f32> {
    if !point.is_finite() {
        return None;
    }
    with_world_curve(world, entity, |curve| {
        curve.nearest_distance(point.as_dvec3()) as f32
    })
}

// ----- The script bridge ----------------------------------------------------------------------

/// Splines as the ABI reaches them (`ackee_script_host`'s [`SplineApi`]).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct EngineSplines;

/// Gives `host` the bridge, unless something has already installed one.
pub fn install(host: &mut ScriptHost) {
    if host.spline_api().is_none() {
        host.set_spline_api(Some(Box::new(EngineSplines)));
    }
}

impl SplineApi for EngineSplines {
    fn sample(&self, world: &World, entity: Entity, distance: f32) -> Option<SplineFrame> {
        sample(world, entity, distance).map(|frame| SplineFrame {
            position: frame.position.to_array(),
            forward: frame.forward.to_array(),
            right: frame.right.to_array(),
            up: frame.up.to_array(),
        })
    }

    fn length(&self, world: &World, entity: Entity) -> Option<f32> {
        length(world, entity)
    }

    fn nearest(&self, world: &World, entity: Entity, point: [f32; 3]) -> Option<f32> {
        nearest(world, entity, Vec3::from_array(point))
    }
}

//! Gameplay cameras (Phase 87c): `camera_rig` sections stepped on the fixed tick, and the
//! director that blends between view targets and lays shakes and modifiers over the view.
//!
//! The rigs' arithmetic is `ackee_gameplay::cameras`. Here, once a fixed step after the physics
//! (so a rig follows where its target ended up), in entity order:
//! 1. Each [`CameraRig`] finds its target (the scene id it names, or the pawn player 0
//!    possesses), turns by its look axes, and works out its view; a spring arm's probe is a
//!    sphere cast that ignores the target.
//! 2. Without a [`CameraDirector`] resource, a rig on a camera entity moves that camera.
//! 3. With one, the director's view target's view is blended from what was shown, the
//!    modifiers and shakes are laid over it, and the result moves the director's camera.
//!
//! Nothing here reads a clock or a random number, so a replay moves the camera the same, bit for
//! bit ([`view_bits`] hashes it for tests and reports).

use ackee_core::FixedTime;
use ackee_core::math::{Quat, Vec3};
use ackee_ecs::{Component, Entity, World};
use ackee_gameplay::cameras::{BlendCurve, ModifierDesc, Rig, RigDesc, ShakeDesc, Target, View};
use ackee_physics::{LayerMask, Physics, ShapeDesc};
use ackee_scene::Transform;
use ackee_scene::gameplay::{CameraRigDesc, Possessed};

pub use ackee_gameplay::cameras;

/// A rig on an entity: its description (once loaded), its target and its state.
#[derive(Debug, Clone, Default)]
pub struct CameraRig {
    pub section: CameraRigDesc,
    desc: Option<RigDesc>,
    failed: bool,
    pub rig: Rig,
    /// The view it worked out last step.
    pub view: Option<View>,
}

impl Component for CameraRig {}

impl CameraRig {
    pub fn new(section: CameraRigDesc) -> Self {
        Self {
            section,
            ..Self::default()
        }
    }

    /// The rig's description, once loaded.
    pub fn desc(&self) -> Option<&RigDesc> {
        self.desc.as_ref()
    }
}

/// The director: which camera shows which rig, with its blend, shakes and modifiers.
#[derive(Debug, Clone, Default)]
pub struct CameraDirector {
    /// The camera entity it moves.
    pub camera: Option<Entity>,
    pub director: ackee_gameplay::cameras::CameraDirector,
}

fn asset_root(world: &World) -> std::path::PathBuf {
    world
        .resource::<crate::game::GameAssets>()
        .map(|a| a.root.clone())
        .unwrap_or_default()
}

/// The rig's description: written in the scene, or its asset loaded.
fn load(world: &World, section: &CameraRigDesc) -> Result<RigDesc, String> {
    if let Some(rig) = &section.rig {
        rig.check()?;
        return Ok(rig.clone());
    }
    let Some(path) = &section.asset else {
        return Err("a camera rig needs `rig` or `asset`".into());
    };
    let text =
        ackee_vfs::read_to_string(asset_root(world).join(path)).map_err(|e| e.to_string())?;
    RigDesc::parse(&text)
}

/// The entity a rig follows.
fn target_of(world: &World, section: &CameraRigDesc) -> Option<Entity> {
    match section.target {
        Some(id) => world
            .resource::<ackee_scene::EntityMap>()
            .and_then(|map| map.entity(world, id)),
        None => {
            let mut pawns: Vec<(Entity, u32)> = world
                .query_ref::<(Entity, &Possessed)>()
                .map(|(e, p)| (e, p.player))
                .collect();
            pawns.sort_by_key(|(e, _)| e.to_bits());
            pawns.into_iter().find(|(_, p)| *p == 0).map(|(e, _)| e)
        }
    }
}

/// Steps every rig, then the director, in entity order. A fixed-step system, after the physics.
pub fn update_cameras(world: &mut World) {
    let mut rigs: Vec<Entity> = world
        .query_ref::<(Entity, &CameraRig)>()
        .map(|(e, _)| e)
        .collect();
    if rigs.is_empty() {
        return;
    }
    rigs.sort_by_key(|e| e.to_bits());
    let step = world
        .resource::<FixedTime>()
        .map_or(1.0 / 60.0, FixedTime::step_secs);
    let directed = world.resource::<CameraDirector>().is_some();
    for entity in rigs {
        let Some(mut rig) = world.get::<CameraRig>(entity).cloned() else {
            continue;
        };
        if rig.desc.is_none() && !rig.failed {
            match load(world, &rig.section) {
                Ok(desc) => {
                    rig.rig = Rig::new(&desc);
                    rig.desc = Some(desc);
                }
                Err(error) => {
                    ackee_core::log::error!(target: "camera", %error, "a camera rig did not load");
                    rig.failed = true;
                }
            }
        }
        let Some(desc) = rig.desc.clone() else {
            if let Some(slot) = world.get_mut::<CameraRig>(entity) {
                *slot = rig;
            }
            continue;
        };
        let Some(target) = target_of(world, &rig.section) else {
            if let Some(slot) = world.get_mut::<CameraRig>(entity) {
                *slot = rig;
            }
            continue;
        };
        let Some(pose) = ackee_scene::hierarchy::world_transform(world, target) else {
            continue;
        };
        if let Some((yaw, pitch)) = &desc.look_axes {
            let (dx, dy) = match (
                world.resource::<ackee_platform::InputMap>(),
                world.resource::<ackee_platform::Input>(),
            ) {
                (Some(map), Some(input)) => (map.axis(input, yaw), map.axis(input, pitch)),
                _ => (0.0, 0.0),
            };
            let turn = desc.turn_speed * step;
            rig.rig.turn(&desc, -dx * turn, dy * turn);
        }
        let physics = world.resource::<Physics>();
        let mut probe = |from: Vec3, to: Vec3, radius: f32| -> Option<f32> {
            let physics = physics?;
            let along = to - from;
            let length = along.length();
            physics
                .shape_cast(
                    &ShapeDesc::Ball { radius },
                    from,
                    Quat::IDENTITY,
                    along,
                    length,
                    Some(target),
                    LayerMask::ALL,
                )
                .map(|hit| hit.distance)
        };
        let view = rig.rig.update(
            &desc,
            Target {
                position: pose.translation,
                rotation: pose.rotation,
            },
            &mut probe,
            step,
        );
        rig.view = Some(view);
        if let Some(slot) = world.get_mut::<CameraRig>(entity) {
            *slot = rig;
        }
        if !directed && world.get::<ackee_render::Camera>(entity).is_some() {
            show(world, entity, &view);
        }
    }
    if directed {
        direct(world, step);
    }
}

/// Moves a camera entity to a view.
fn show(world: &mut World, camera: Entity, view: &View) {
    if let Some(transform) = world.get_mut::<Transform>(camera) {
        transform.translation = view.position;
        transform.rotation = view.rotation;
    }
    if let Some(lens) = world.get_mut::<ackee_render::Camera>(camera) {
        lens.fov_y_radians = view.fov.to_radians();
    }
}

fn direct(world: &mut World, step: f32) {
    let Some(mut state) = world.resource::<CameraDirector>().cloned() else {
        return;
    };
    let target_view = state
        .director
        .target
        .map(Entity::from_bits)
        .and_then(|e| world.get::<CameraRig>(e))
        .and_then(|r| r.view);
    let Some(target_view) = target_view else {
        world.insert_resource(state);
        return;
    };
    let view = state.director.update(target_view, step);
    if let Some(camera) = state.camera {
        show(world, camera, &view);
    }
    world.insert_resource(state);
}

/// Shows `rig`'s view on `camera` from now on, blending from what it showed over `seconds`.
pub fn set_view_target(
    world: &mut World,
    camera: Entity,
    rig: Entity,
    seconds: f32,
    curve: BlendCurve,
) -> bool {
    if world.get::<CameraRig>(rig).is_none() {
        return false;
    }
    if world.resource::<CameraDirector>().is_none() {
        world.insert_resource(CameraDirector::default());
    }
    let state = world
        .resource_mut::<CameraDirector>()
        .expect("inserted above");
    state.camera = Some(camera);
    state.director.set_target(rig.to_bits(), seconds, curve);
    true
}

/// Shakes the directed camera.
pub fn shake(world: &mut World, desc: ShakeDesc, scale: f32) -> bool {
    match world.resource_mut::<CameraDirector>() {
        Some(state) => {
            state.director.shake(desc, scale);
            true
        }
        None => false,
    }
}

/// Lays a modifier over the directed camera's view; its id.
pub fn add_modifier(world: &mut World, desc: ModifierDesc) -> Option<u64> {
    world
        .resource_mut::<CameraDirector>()
        .map(|state| state.director.add_modifier(desc))
}

/// Blends a modifier out. Whether it was there.
pub fn remove_modifier(world: &mut World, id: u64) -> bool {
    world
        .resource_mut::<CameraDirector>()
        .is_some_and(|state| state.director.remove_modifier(id))
}

/// Turns a rig by degrees, as its look axes would.
pub fn turn_rig(world: &mut World, rig: Entity, yaw: f32, pitch: f32) -> bool {
    let Some(state) = world.get_mut::<CameraRig>(rig) else {
        return false;
    };
    let Some(desc) = state.desc.clone() else {
        return false;
    };
    state.rig.turn(&desc, yaw, pitch);
    true
}

/// A hash of an entity's transform, bit for bit: what a replay of camera motion compares.
pub fn view_bits(world: &World, camera: Entity) -> Option<u64> {
    let transform = world.get::<Transform>(camera)?;
    let fov = world
        .get::<ackee_render::Camera>(camera)
        .map_or(0.0, |c| c.fov_y_radians);
    let view = View {
        position: transform.translation,
        rotation: transform.rotation,
        fov,
    };
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for word in view.bits() {
        for byte in word.to_le_bytes() {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    Some(hash)
}

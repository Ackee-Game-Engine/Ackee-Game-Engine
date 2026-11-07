//! Cinematic cameras (Phase 81b): `cine_camera` sections stepped on the fixed tick.
//!
//! The rigs' arithmetic is `ackee_gameplay::cine`. Here, once a fixed step after the gameplay
//! cameras (so a rig aims at where its target ended up, and after the sequences have keyed its
//! numbers on this tick), in entity order: each [`CineCamera`] finds its look-at and focus
//! targets by path, works out where its camera goes and which way it looks, moves the entity
//! there, and focuses the camera's lens (Phase 19's physical camera) on the focus target.
//!
//! The numbers a sequence keys -- `CineCamera.rail_position`, `crane_yaw`, `crane_lift`,
//! `crane_arm`, `focus_offset`, `shake_scale` -- are reflected through the engine's component
//! registry (ADR 0013), so a dolly move is a property or curve track like any other. Nothing
//! reads a clock, so a sequence driving a rig moves the camera the same in every run.

use ackee_core::FixedTime;
use ackee_ecs::{Component, Entity, World};
use ackee_gameplay::cine::{CineControls, CineInputs, CineRig, CineRigDesc};
use ackee_scene::{Transform, hierarchy};

pub use ackee_gameplay::cine;

/// A cinematic rig on a camera entity: its description, the numbers sequences key, and its
/// state.
#[derive(Debug, Clone, Default)]
pub struct CineCamera {
    pub desc: CineRigDesc,
    pub controls: CineControls,
    pub rig: CineRig,
    checked: bool,
    failed: bool,
    warned_focus: bool,
}

impl Component for CineCamera {}

impl CineCamera {
    pub fn new(desc: CineRigDesc) -> Self {
        Self {
            controls: CineControls::of(&desc),
            rig: CineRig::new(&desc),
            desc,
            ..Self::default()
        }
    }
}

/// Where a target named by path is, with an offset in its own frame.
fn target_position(world: &World, path: &str, offset: [f32; 3]) -> Option<ackee_core::math::Vec3> {
    let entity = crate::sequences::find_path(world, path)?;
    let pose = hierarchy::world_transform(world, entity)?;
    Some(pose.translation + pose.rotation * ackee_core::math::Vec3::from_array(offset))
}

/// Steps every cinematic rig, in entity order. A fixed-step system, after the gameplay
/// cameras.
pub fn update_cine_cameras(world: &mut World) {
    let mut rigs: Vec<Entity> = world
        .query_ref::<(Entity, &CineCamera)>()
        .map(|(e, _)| e)
        .collect();
    if rigs.is_empty() {
        return;
    }
    rigs.sort_by_key(|e| e.to_bits());
    let step = world
        .resource::<FixedTime>()
        .map_or(1.0 / 60.0, FixedTime::step_secs);
    for entity in rigs {
        let Some(mut camera) = world.get::<CineCamera>(entity).cloned() else {
            continue;
        };
        if !camera.checked {
            camera.checked = true;
            if let Err(error) = camera.desc.check() {
                ackee_core::log::error!(target: "camera", %error, "a cinematic camera is not rigged");
                camera.failed = true;
            }
        }
        let Some(pose) = world.get::<Transform>(entity).copied() else {
            continue;
        };
        if camera.failed {
            if let Some(slot) = world.get_mut::<CineCamera>(entity) {
                *slot = camera;
            }
            continue;
        }
        let inputs = CineInputs {
            position: pose.translation,
            rotation: pose.rotation,
            look_target: camera
                .desc
                .look_at
                .as_ref()
                .and_then(|look| target_position(world, &look.target, look.offset)),
            focus_target: camera
                .desc
                .focus
                .as_ref()
                .and_then(|focus| target_position(world, &focus.target, [0.0; 3])),
        };
        let desc = camera.desc.clone();
        let controls = camera.controls;
        let out = camera.rig.update(&desc, &controls, inputs, step);
        if let Some(transform) = world.get_mut::<Transform>(entity) {
            transform.translation = out.position;
            transform.rotation = out.rotation;
        }
        if let Some(distance) = out.focus_distance {
            match world
                .get_mut::<ackee_render::Camera>(entity)
                .and_then(|c| c.physical.as_mut())
            {
                Some(lens) => lens.focus_distance = distance,
                None if !camera.warned_focus => {
                    camera.warned_focus = true;
                    ackee_core::log::warn!(
                        target: "camera",
                        "a cinematic camera's focus needs a physical camera (aperture, focal length)"
                    );
                }
                None => {}
            }
        }
        if let Some(slot) = world.get_mut::<CineCamera>(entity) {
            *slot = camera;
        }
    }
}

/// The keyable numbers of a rig by index (ABI 1.51's `ACKEE_CINE_*`): `rail_position`,
/// `crane_yaw`, `crane_lift`, `crane_arm`, `focus_offset`, `shake_scale`, in that order.
pub const CONTROLS: [&str; 6] = [
    "rail_position",
    "crane_yaw",
    "crane_lift",
    "crane_arm",
    "focus_offset",
    "shake_scale",
];

fn control_slot(controls: &mut CineControls, control: usize) -> Option<&mut f32> {
    Some(match control {
        0 => &mut controls.rail_position,
        1 => &mut controls.crane_yaw,
        2 => &mut controls.crane_lift,
        3 => &mut controls.crane_arm,
        4 => &mut controls.focus_offset,
        5 => &mut controls.shake_scale,
        _ => return None,
    })
}

/// Sets the rig's keyable number `control` (an index of [`CONTROLS`]), as a sequence's track
/// keys it; the rig moves on the next fixed step. False for an entity with no rig, an index past
/// the last and a value that is not finite.
pub fn set_control(world: &mut World, camera: Entity, control: usize, value: f32) -> bool {
    if !value.is_finite() {
        return false;
    }
    let Some(rig) = world.get_mut::<CineCamera>(camera) else {
        return false;
    };
    match control_slot(&mut rig.controls, control) {
        Some(slot) => {
            *slot = value;
            true
        }
        None => false,
    }
}

/// The rig's keyable number `control` now; `None` for an entity with no rig and an index past
/// the last.
pub fn control(world: &World, camera: Entity, control: usize) -> Option<f32> {
    let mut controls = world.get::<CineCamera>(camera)?.controls;
    control_slot(&mut controls, control).map(|slot| *slot)
}

/// Aims the rig at the entity at `target` (a path, as a sequence names one) from the next fixed
/// step, its aim closing most of the gap in `lag` seconds; an empty `target` stops it aiming.
/// The offset from the target an earlier look-at had is kept. False for an entity with no rig
/// and a lag that is not finite or below 0.
pub fn look_at(world: &mut World, camera: Entity, target: &str, lag: f32) -> bool {
    if !lag.is_finite() || lag < 0.0 {
        return false;
    }
    let Some(rig) = world.get_mut::<CineCamera>(camera) else {
        return false;
    };
    rig.desc.look_at = match target.is_empty() {
        true => None,
        false => Some(cine::LookAtDesc {
            target: target.to_owned(),
            offset: rig
                .desc
                .look_at
                .as_ref()
                .map_or([0.0; 3], |look| look.offset),
            lag,
        }),
    };
    true
}

/// Focuses the rig's lens on the entity at `target` from the next fixed step, `offset` metres
/// further (the `focus_offset` control, set too), closing most of the gap in `lag` seconds; an
/// empty `target` stops it focusing. False for an entity with no rig, and an offset or a lag that
/// is not finite (or a lag below 0).
pub fn focus_on(world: &mut World, camera: Entity, target: &str, offset: f32, lag: f32) -> bool {
    if !offset.is_finite() || !lag.is_finite() || lag < 0.0 {
        return false;
    }
    let Some(rig) = world.get_mut::<CineCamera>(camera) else {
        return false;
    };
    if target.is_empty() {
        rig.desc.focus = None;
        return true;
    }
    rig.desc.focus = Some(cine::FocusDesc {
        target: target.to_owned(),
        offset,
        lag,
    });
    rig.controls.focus_offset = offset;
    true
}

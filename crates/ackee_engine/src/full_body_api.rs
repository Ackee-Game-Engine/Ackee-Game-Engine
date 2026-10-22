//! The engine behind the ABI 1.46 calls (Phase 65): full-body IK on a humanoid's rig
//! ([`crate::rigs`]), reached by gameplay through `ackee_script_host`'s [`FullBodyApi`] as the
//! sequence calls are through `ActionApi`.

use ackee_core::math::{Quat, Vec3};
use ackee_ecs::{Entity, World};
use ackee_script_host::{FullBodyApi, ScriptHost};

use crate::rigs;

/// Full-body IK, as the ABI reaches it.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct EngineFullBody;

/// Gives `host` the bridge, unless something has already installed one.
pub fn install(host: &mut ScriptHost) {
    if host.full_body_api().is_none() {
        host.set_full_body_api(Some(Box::new(EngineFullBody)));
    }
}

impl FullBodyApi for EngineFullBody {
    fn set_effector(
        &self,
        world: &mut World,
        entity: Entity,
        effector: &str,
        position: Vec3,
        rotation: Option<Quat>,
        weight: f32,
    ) -> bool {
        rigs::fbik_set_effector(world, entity, effector, position, rotation, weight)
    }

    fn pin_effector(&self, world: &mut World, entity: Entity, effector: &str, weight: f32) -> bool {
        rigs::fbik_pin_effector(world, entity, effector, weight)
    }

    fn clear_effector(&self, world: &mut World, entity: Entity, effector: &str) -> bool {
        rigs::fbik_clear_effector(world, entity, effector)
    }

    fn set_joint(
        &self,
        world: &mut World,
        entity: Entity,
        joint: &str,
        stiffness: f32,
        max_degrees: f32,
    ) -> bool {
        rigs::fbik_set_joint(world, entity, joint, stiffness, max_degrees)
    }

    fn set_body(&self, world: &mut World, entity: Entity, body_pull: f32, lean: f32) -> bool {
        rigs::fbik_set_body(world, entity, body_pull, lean)
    }

    fn effector_error(&self, world: &World, entity: Entity, effector: &str) -> Option<f32> {
        rigs::fbik_effector_error(world, entity, effector)
    }
}

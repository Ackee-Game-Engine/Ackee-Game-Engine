//! Full-body IK (ABI 1.46, Phase 65).
//!
//! A humanoid with a rig can have its whole body reach for targets: a hand on a ledge pulls the
//! hips and leans the spine when the arm alone falls short. The effectors are `hips`, `head`,
//! `left_hand`, `right_hand`, `left_foot` and `right_foot`. Their targets are in world space
//! and converted into the character's space every fixed tick, so a character walking past a
//! handle keeps reaching for the handle. The body is solved on the fixed tick after the
//! animation graph and after the rig's limb targets, look-ats and feet, so an effector's joint
//! ends where it says.
//!
//! On an engine older than 1.46 no entity has a full body to solve.

use ackee_script_api::*;

use crate::{Context, Entity, Quat, Vec3};

impl Context<'_> {
    /// Whether the engine has full-body IK (ABI 1.46).
    pub fn has_full_body(&self) -> bool {
        self.api().abi_minor >= ACKEE_FULL_BODY_MINOR
    }

    /// Pulls an effector towards a world-space position, and towards a rotation when one is
    /// given (`None` keeps the joint's own). `weight` is how much of the way there it goes;
    /// zero releases it. False for an entity whose skeleton is not a humanoid with a rig and an
    /// effector that is not one of the six.
    pub fn set_effector(
        &mut self,
        entity: Entity,
        effector: &str,
        position: Vec3,
        rotation: Option<Quat>,
        weight: f32,
    ) -> bool {
        if !self.has_full_body() {
            return false;
        }
        let position = AckeeVec3 {
            x: position.x,
            y: position.y,
            z: position.z,
        };
        let rotation = rotation.map(|q| AckeeQuat {
            x: q.x,
            y: q.y,
            z: q.z,
            w: q.w,
        });
        // SAFETY: `effector` is valid for its length and both values for the call; a null
        // rotation keeps the joint's own.
        unsafe {
            (self.api().fbik_set_effector)(
                self.raw.host,
                entity.0,
                effector.as_ptr().cast(),
                effector.len(),
                &position,
                rotation.as_ref().map_or(std::ptr::null(), |q| q),
                weight,
            )
        }
    }

    /// Holds an effector's joint where the animation puts it, by `weight`, while the rest of
    /// the body reaches.
    pub fn pin_effector(&mut self, entity: Entity, effector: &str, weight: f32) -> bool {
        // SAFETY: `effector` is valid for its length.
        self.has_full_body()
            && unsafe {
                (self.api().fbik_pin_effector)(
                    self.raw.host,
                    entity.0,
                    effector.as_ptr().cast(),
                    effector.len(),
                    weight,
                )
            }
    }

    /// Releases an effector, so the animation alone decides where its joint is again.
    pub fn clear_effector(&mut self, entity: Entity, effector: &str) -> bool {
        // SAFETY: `effector` is valid for its length.
        self.has_full_body()
            && unsafe {
                (self.api().fbik_clear_effector)(
                    self.raw.host,
                    entity.0,
                    effector.as_ptr().cast(),
                    effector.len(),
                )
            }
    }

    /// How stiff a joint is, 0 to 1, and how far it may turn from the animation, in degrees
    /// (180 is no limit). False for a joint the solver does not know.
    pub fn set_ik_joint(
        &mut self,
        entity: Entity,
        joint: &str,
        stiffness: f32,
        max_degrees: f32,
    ) -> bool {
        // SAFETY: `joint` is valid for its length.
        self.has_full_body()
            && unsafe {
                (self.api().fbik_set_joint)(
                    self.raw.host,
                    entity.0,
                    joint.as_ptr().cast(),
                    joint.len(),
                    stiffness,
                    max_degrees,
                )
            }
    }

    /// How much of the gap a hand cannot reach the body closes by moving the hips
    /// (`body_pull`) and by leaning the spine (`lean`), each 0 to 1.
    pub fn set_ik_body(&mut self, entity: Entity, body_pull: f32, lean: f32) -> bool {
        // SAFETY: plain values.
        self.has_full_body()
            && unsafe { (self.api().fbik_set_body)(self.raw.host, entity.0, body_pull, lean) }
    }

    /// How far an effector ended from its target at the last solve, in metres; `None` before
    /// it has been solved.
    pub fn effector_error(&self, entity: Entity, effector: &str) -> Option<f32> {
        if !self.has_full_body() {
            return None;
        }
        let mut error = 0.0f32;
        // SAFETY: `effector` is valid for its length and `error` writable.
        let solved = unsafe {
            (self.api().fbik_effector_error)(
                self.raw.host,
                entity.0,
                effector.as_ptr().cast(),
                effector.len(),
                &mut error,
            )
        };
        solved.then_some(error)
    }
}

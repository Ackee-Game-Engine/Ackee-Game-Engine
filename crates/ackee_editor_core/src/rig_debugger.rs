//! The rig debugger (Phase 65c): what each rig node of a character's animation graph did on the
//! last tick, and what gameplay's full-body effectors did after it.
//!
//! Recording is switched on per entity ([`Editor::record_rig`]). While it is on, the graph's rig
//! nodes (Full Body IK, Spline IK, Aim, Constraint, Spring) and the full-body solve that
//! gameplay's effectors drive each write down a [`RigStep`]: the joints before and after, the
//! effectors and where they were going, and what a constraint holds a joint to.
//! [`Editor::rig_debug_steps`] lists them in the order they ran, and
//! [`Editor::rig_debug_lines`] draws one over the scene view, either before or after its step.
//! Nothing is recorded while the debugger is closed, so a game that never opens it pays nothing.

use ackee_engine::anim::RigStep;
use ackee_engine::animation_graph::AnimationGraph;
use ackee_engine::asset::animation::Skeleton;
use ackee_engine::core::math::{Mat4, Vec3};
use ackee_engine::ecs::Entity;
use ackee_engine::rigs::CharacterRig;

use crate::Editor;
use crate::gizmos::{GizmoLine, GizmoShape};

/// Which side of a step the skeleton is drawn on.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum RigView {
    /// The pose the node was given.
    Before,
    /// The pose it gave on.
    #[default]
    After,
}

/// One row of the debugger's list.
#[derive(Debug, Clone, PartialEq)]
pub struct RigStepSummary {
    /// The graph node, or 0 for gameplay's full-body solve.
    pub node: u32,
    pub kind: &'static str,
    /// How many effectors or targets it had.
    pub effectors: usize,
    /// The furthest any of them ended from where it was going, metres.
    pub worst_miss: f32,
    /// The furthest any joint moved, metres.
    pub moved: f32,
}

impl RigStepSummary {
    pub fn of(step: &RigStep) -> Self {
        let worst_miss = step
            .effectors
            .iter()
            .map(|(at, target)| at.distance(*target))
            .fold(0.0, f32::max);
        let moved = step
            .before
            .iter()
            .zip(&step.after)
            .map(|(a, b)| a.distance(*b))
            .fold(0.0, f32::max);
        Self {
            node: step.node,
            kind: step.kind,
            effectors: step.effectors.len(),
            worst_miss,
            moved,
        }
    }
}

/// How big an effector's cross is, as a share of the skeleton's height.
const CROSS: f32 = 0.025;

/// The lines of one step in world space: the skeleton on the side `view` asks for, each
/// effector's cross and the line from where its joint ended to where it was going, and each
/// constraint's line. `world` places the character.
pub fn rig_step_lines(
    world: Mat4,
    skeleton: &Skeleton,
    step: &RigStep,
    view: RigView,
) -> Vec<GizmoLine> {
    let joints = match view {
        RigView::Before => &step.before,
        RigView::After => &step.after,
    };
    let place = |point: Vec3| world.transform_point3(point);
    let mut lines = Vec::new();
    let (shape, other) = match view {
        RigView::Before => (GizmoShape::RigBefore, GizmoShape::RigAfter),
        RigView::After => (GizmoShape::RigAfter, GizmoShape::RigBefore),
    };
    for (index, joint) in skeleton.joints.iter().enumerate() {
        let (Some(parent), Some(at)) = (joint.parent, joints.get(index)) else {
            continue;
        };
        let Some(from) = joints.get(parent) else {
            continue;
        };
        lines.push(GizmoLine {
            from: place(*from),
            to: place(*at),
            shape,
        });
    }
    // The joints that moved, faintly, from the other side of the step: where the node took
    // them from, or where it took them.
    let (from, to) = match view {
        RigView::Before => (&step.before, &step.after),
        RigView::After => (&step.after, &step.before),
    };
    for (a, b) in from.iter().zip(to) {
        if a.distance(*b) > 1e-3 {
            lines.push(GizmoLine {
                from: place(*a),
                to: place(*b),
                shape: other,
            });
        }
    }
    let height = joints.iter().map(|p| p.y).fold(f32::NEG_INFINITY, f32::max)
        - joints.iter().map(|p| p.y).fold(f32::INFINITY, f32::min);
    let size = (height.max(0.5) * CROSS).max(0.01);
    for (at, target) in &step.effectors {
        let target = place(*target);
        for axis in [Vec3::X, Vec3::Y, Vec3::Z] {
            lines.push(GizmoLine {
                from: target - axis * size,
                to: target + axis * size,
                shape: GizmoShape::RigEffector,
            });
        }
        lines.push(GizmoLine {
            from: place(*at),
            to: target,
            shape: GizmoShape::RigEffector,
        });
    }
    for (from, to) in &step.lines {
        lines.push(GizmoLine {
            from: place(*from),
            to: place(*to),
            shape: GizmoShape::RigConstraint,
        });
    }
    lines
}

impl Editor {
    /// Starts or stops recording what an entity's rig nodes and full-body effectors do. False
    /// for an entity with neither an animation graph nor a rig.
    pub fn record_rig(&mut self, entity: Entity, record: bool) -> bool {
        let world = self.world_mut();
        let mut found = false;
        if let Some(graph) = world.get_mut::<AnimationGraph>(entity) {
            graph.set_record_rig(record);
            found = true;
        }
        if let Some(rig) = world.get_mut::<CharacterRig>(entity) {
            rig.record = record;
            found = true;
        }
        found
    }

    /// What the entity's rig did on the last tick: its graph's rig nodes in the order they ran,
    /// then gameplay's full-body solve. Empty unless [`Editor::record_rig`] is on.
    pub fn rig_debug_steps(&self, entity: Entity) -> Vec<RigStep> {
        let world = self.world();
        let mut steps: Vec<RigStep> = world
            .get::<AnimationGraph>(entity)
            .map(|graph| graph.rig_steps().to_vec())
            .unwrap_or_default();
        if let Some(step) = world
            .get::<CharacterRig>(entity)
            .and_then(CharacterRig::last_solve)
        {
            steps.push(step.clone());
        }
        steps
    }

    /// The debugger's list for an entity.
    pub fn rig_debug_summary(&self, entity: Entity) -> Vec<RigStepSummary> {
        self.rig_debug_steps(entity)
            .iter()
            .map(RigStepSummary::of)
            .collect()
    }

    /// The lines of the entity's `index`th step, for the scene view.
    pub fn rig_debug_lines(
        &mut self,
        entity: Entity,
        index: usize,
        view: RigView,
    ) -> Vec<GizmoLine> {
        let steps = self.rig_debug_steps(entity);
        let Some(step) = steps.get(index) else {
            return Vec::new();
        };
        let Some(transform) = self.world_transform(entity) else {
            return Vec::new();
        };
        let world = Mat4::from_scale_rotation_translation(
            transform.scale,
            transform.rotation,
            transform.translation,
        );
        let skeleton = self
            .world()
            .get::<ackee_engine::animation::Animator>(entity)
            .map(|animator| animator.skeleton().clone());
        let Some(skeleton) = skeleton else {
            return Vec::new();
        };
        rig_step_lines(world, &skeleton, step, view)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ackee_engine::asset::animation::{Joint, JointPose};

    fn chain() -> Skeleton {
        let joints = (0..3usize)
            .map(|index| Joint {
                name: format!("j{index}"),
                parent: index.checked_sub(1),
                rest: JointPose::default(),
            })
            .collect();
        Skeleton {
            joints,
            inverse_bind: Vec::new(),
            root: Mat4::IDENTITY,
        }
    }

    fn step() -> RigStep {
        RigStep {
            node: 7,
            kind: "Full Body IK",
            before: vec![Vec3::ZERO, Vec3::Y, Vec3::Y * 2.0],
            after: vec![Vec3::ZERO, Vec3::Y, Vec3::new(1.0, 1.0, 0.0)],
            effectors: vec![(Vec3::new(1.0, 1.0, 0.0), Vec3::new(1.2, 1.0, 0.0))],
            lines: vec![(Vec3::ZERO, Vec3::X)],
        }
    }

    #[test]
    fn a_step_draws_its_bones_effectors_and_constraints() {
        let lines = rig_step_lines(Mat4::IDENTITY, &chain(), &step(), RigView::After);
        let count = |shape| lines.iter().filter(|l| l.shape == shape).count();
        assert_eq!(count(GizmoShape::RigAfter), 2, "two bones after");
        assert_eq!(count(GizmoShape::RigBefore), 1, "one joint moved");
        assert_eq!(count(GizmoShape::RigEffector), 4, "a cross and the miss");
        assert_eq!(count(GizmoShape::RigConstraint), 1);
        let before = rig_step_lines(Mat4::IDENTITY, &chain(), &step(), RigView::Before);
        let tip = before
            .iter()
            .find(|l| l.shape == GizmoShape::RigBefore && l.to == Vec3::Y * 2.0);
        assert!(tip.is_some(), "the bone drawn where it was before");
    }

    #[test]
    fn lines_are_placed_in_the_world() {
        let world = Mat4::from_translation(Vec3::new(5.0, 0.0, 0.0));
        let lines = rig_step_lines(world, &chain(), &step(), RigView::After);
        assert!(lines.iter().all(|l| l.from.x >= 4.99 && l.to.x >= 4.99));
    }

    #[test]
    fn the_summary_says_how_far_it_missed_and_moved() {
        let summary = RigStepSummary::of(&step());
        assert_eq!(summary.node, 7);
        assert_eq!(summary.effectors, 1);
        assert!((summary.worst_miss - 0.2).abs() < 1e-5);
        assert!((summary.moved - 2.0f32.sqrt()).abs() < 1e-5);
    }
}

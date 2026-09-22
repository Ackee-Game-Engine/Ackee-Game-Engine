//! Applying a recipe's slider values to a base: the shape, the skeleton and the ground.
//!
//! Four things happen, in this order, and the order is the whole of it.
//!
//! 1. **The surface moves.** Each primitive's rest positions become the base's plus every
//!    slider's target at its value. A slider with no `-` target runs its `+` target backwards.
//! 2. **The joints follow.** A joint moves by the mean displacement of the vertices bound to
//!    it, weighted by how much each one is bound. Nothing else would do: a skeleton left where
//!    it was would put the knee of a short character halfway down its shin.
//! 3. **The feet go back on the ground.** The whole character is lifted so that its lowest
//!    vertex is on y = 0, which is what "1.75 m tall standing on the floor" has to mean after
//!    the height slider has had its way.
//! 4. **The rest pose is made the identity again.** Each joint's rest translation is recomputed
//!    in its parent's new space and the inverse bind matrices are inverted from the new
//!    globals, so the skinning palette at rest is the identity and the character stands in the
//!    pose the mesh is in.
//!
//! The slider targets are dropped on the way out — they have been spent — and the expression
//! targets are kept, because they are what a performance drives.

use std::collections::BTreeMap;

use ackee_asset::animation::{JointPose, Skeleton};
use ackee_asset::{ModelData, MorphTarget};
use glam::{Mat4, Vec3};

use crate::base::HumanBase;

/// A base with a recipe's sliders applied.
#[derive(Debug, Clone, PartialEq)]
pub struct Morphed {
    /// The morphed model: same primitives, same skeleton names, expressions only.
    pub model: ModelData,
    /// Each primitive's positions **before** the morph, so anything fitted to the base — an
    /// outfit, a groom's roots — can be moved by the difference.
    pub before: Vec<Vec<[f32; 3]>>,
    /// How far the character was lifted to stand on the ground.
    pub grounded_by: f32,
}

impl Morphed {
    /// The body primitive's positions before and after, which is what a proxy fit needs.
    pub fn body(&self, primitive: usize) -> (&[[f32; 3]], &[[f32; 3]]) {
        (
            &self.before[primitive],
            &self.model.primitives[primitive].mesh.positions,
        )
    }
}

/// Applies slider values (by slider name) to `base`.
///
/// Values outside a slider's range are the recipe's business, not this function's: by the time
/// anything gets here [`crate::recipe::CharacterRecipe::validate`] has refused them by name.
pub fn apply(base: &HumanBase, values: &BTreeMap<String, f32>) -> Morphed {
    let mut model = base.model.clone();
    let before: Vec<Vec<[f32; 3]>> = model
        .primitives
        .iter()
        .map(|primitive| primitive.mesh.positions.clone())
        .collect();

    for primitive in &mut model.primitives {
        for slider in &base.sliders {
            let value = values.get(&slider.name).copied().unwrap_or(0.0);
            if value == 0.0 {
                continue;
            }
            let (name, weight) = if value < 0.0 && slider.two_sided {
                (slider.target(true), -value)
            } else {
                (slider.target(false), value)
            };
            if let Some(target) = primitive
                .mesh
                .morph_targets
                .iter()
                .find(|target| target.name == name)
            {
                target.apply(weight, &mut primitive.mesh.positions);
            }
        }
    }

    // The joints go where the flesh around them went.
    let mut origins = Vec::new();
    if let Some(skeleton) = &model.skeleton {
        let globals = skeleton.global_poses(&skeleton.rest_pose());
        let mut totals = vec![(Vec3::ZERO, 0.0f32); skeleton.joints.len()];
        for (index, primitive) in model.primitives.iter().enumerate() {
            let mesh = &primitive.mesh;
            for (vertex, (moved, was)) in mesh.positions.iter().zip(&before[index]).enumerate() {
                let delta = Vec3::from(*moved) - Vec3::from(*was);
                let influences = mesh
                    .joints
                    .get(vertex)
                    .into_iter()
                    .flatten()
                    .zip(mesh.weights.get(vertex).into_iter().flatten())
                    .chain(
                        mesh.joints1
                            .get(vertex)
                            .into_iter()
                            .flatten()
                            .zip(mesh.weights1.get(vertex).into_iter().flatten()),
                    );
                for (&joint, &weight) in influences {
                    if weight <= 0.0 {
                        continue;
                    }
                    if let Some(total) = totals.get_mut(joint as usize) {
                        total.0 += delta * weight;
                        total.1 += weight;
                    }
                }
            }
        }
        origins = (0..skeleton.joints.len())
            .map(|joint| {
                let (sum, weight) = totals[joint];
                let delta = if weight > 0.0 {
                    sum / weight
                } else {
                    Vec3::ZERO
                };
                globals[joint].transform_point3(Vec3::ZERO) + delta
            })
            .collect();
    }

    // Back on the ground.
    let lowest = model
        .primitives
        .iter()
        .flat_map(|primitive| primitive.mesh.positions.iter().map(|p| p[1]))
        .fold(f32::MAX, f32::min);
    let grounded_by = if lowest.is_finite() { -lowest } else { 0.0 };
    if grounded_by != 0.0 {
        for primitive in &mut model.primitives {
            for position in &mut primitive.mesh.positions {
                position[1] += grounded_by;
            }
        }
        for origin in &mut origins {
            origin.y += grounded_by;
        }
    }

    if let Some(skeleton) = model.skeleton.take() {
        model.skeleton = Some(rebuild(&skeleton, &origins));
    }

    // The sliders have been spent; the expressions carry on.
    for primitive in &mut model.primitives {
        primitive
            .mesh
            .morph_targets
            .retain(|target| !is_slider_target(base, &target.name));
        crate::surface::smooth_normals(&mut primitive.mesh);
        crate::surface::finish(&mut primitive.mesh);
    }
    model
        .morph_names
        .retain(|name| !is_slider_target(base, name));
    model.morph_defaults = vec![0.0; model.morph_names.len()];

    Morphed {
        model,
        before,
        grounded_by,
    }
}

fn is_slider_target(base: &HumanBase, name: &str) -> bool {
    crate::base::parse_slider(name)
        .is_some_and(|(_, slider, _)| base.sliders.iter().any(|s| s.name == slider))
}

/// A skeleton whose joints sit at `origins`, with the same rotations and scales and a rest
/// pose that is still the identity palette.
fn rebuild(skeleton: &Skeleton, origins: &[Vec3]) -> Skeleton {
    let mut rebuilt = skeleton.clone();
    if origins.len() != skeleton.joints.len() {
        return rebuilt;
    }
    let mut globals = vec![Mat4::IDENTITY; skeleton.joints.len()];
    // Parents first, so a joint's parent is already where it is going to be.
    for joint in skeleton.depth_order() {
        let parent = rebuilt.joints[joint]
            .parent
            .map_or(skeleton.root, |p| globals[p]);
        let local = parent.inverse().transform_point3(origins[joint]);
        rebuilt.joints[joint].rest = JointPose {
            translation: local,
            ..rebuilt.joints[joint].rest
        };
        globals[joint] = parent * rebuilt.joints[joint].rest.matrix();
    }
    rebuilt.inverse_bind = globals.iter().map(Mat4::inverse).collect();
    rebuilt
}

/// The expression targets of a morphed primitive, which is what the ARKit table resolves.
pub fn expressions(model: &ModelData, primitive: usize) -> Vec<MorphTarget> {
    model.primitives[primitive].mesh.morph_targets.clone()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::base::{BaseOptions, HumanBase};
    use crate::figure::Detail;

    fn coarse() -> HumanBase {
        HumanBase::generate(&BaseOptions {
            name: "test".into(),
            detail: Detail::coarse(),
        })
    }

    fn extremes(base: &HumanBase, value: f32) -> Vec<BTreeMap<String, f32>> {
        base.sliders
            .iter()
            .map(|slider| BTreeMap::from([(slider.name.clone(), value)]))
            .collect()
    }

    #[test]
    fn every_slider_at_either_end_leaves_a_sound_figure_standing_on_the_ground() {
        let base = coarse();
        for value in [-1.0f32, 1.0] {
            for values in extremes(&base, value) {
                let name = values.keys().next().unwrap().clone();
                let morphed = apply(&base, &values);
                let mut lowest = f32::MAX;
                let mut highest = f32::MIN;
                for primitive in &morphed.model.primitives {
                    for position in &primitive.mesh.positions {
                        for k in 0..3 {
                            assert!(position[k].is_finite(), "{name}: {position:?}");
                        }
                        lowest = lowest.min(position[1]);
                        highest = highest.max(position[1]);
                    }
                    for normal in &primitive.mesh.normals {
                        let length = Vec3::from(*normal).length();
                        assert!((length - 1.0).abs() < 1e-3, "{name}: normal {length}");
                    }
                }
                assert!(lowest.abs() < 1e-4, "{name}: the feet are at {lowest}");
                assert!(
                    (1.5..2.0).contains(&highest),
                    "{name}: the figure is {highest} tall"
                );
                let skeleton = morphed.model.skeleton.as_ref().unwrap();
                for matrix in skeleton.palette(&skeleton.rest_pose()) {
                    assert!(
                        matrix.abs_diff_eq(Mat4::IDENTITY, 1e-4),
                        "{name}: the rest palette is not the identity"
                    );
                }
            }
        }
    }

    #[test]
    fn region_blending_leaves_the_seams_shut() {
        let base = coarse();
        let head = base
            .model
            .primitives
            .iter()
            .position(|p| p.name.as_deref() == Some("Head"))
            .unwrap();
        // Vertices of the head that share a position: the neck seam, twice over, and the wrap
        // column of every chart.
        let mut shared: BTreeMap<[i32; 3], Vec<usize>> = BTreeMap::new();
        for (vertex, position) in base.model.primitives[head]
            .mesh
            .positions
            .iter()
            .enumerate()
        {
            shared
                .entry(crate::surface::weld_key(Vec3::from(*position)))
                .or_default()
                .push(vertex);
        }
        let groups: Vec<Vec<usize>> = shared.into_values().filter(|g| g.len() > 1).collect();
        assert!(
            groups.len() > 10,
            "there are seams to test: {}",
            groups.len()
        );

        // Every slider at once, at both ends, and the shared positions are still shared.
        for value in [-1.0f32, 1.0] {
            let values: BTreeMap<String, f32> = base
                .sliders
                .iter()
                .map(|slider| (slider.name.clone(), value))
                .collect();
            let morphed = apply(&base, &values);
            let positions = &morphed.model.primitives[head].mesh.positions;
            for group in &groups {
                let first = Vec3::from(positions[group[0]]);
                for &vertex in &group[1..] {
                    assert_eq!(
                        crate::surface::weld_key(first),
                        crate::surface::weld_key(Vec3::from(positions[vertex])),
                        "a seam opened between {} and {vertex}",
                        group[0]
                    );
                }
            }
        }
    }

    #[test]
    fn the_sliders_are_spent_and_the_expressions_remain() {
        let base = coarse();
        let values = BTreeMap::from([("height".to_owned(), 0.5), ("jawWidth".to_owned(), -1.0)]);
        let morphed = apply(&base, &values);
        assert_eq!(morphed.model.morph_names.len(), 52);
        assert!(
            morphed
                .model
                .morph_names
                .iter()
                .all(|name| ackee_asset::face::arkit_index(name).is_some())
        );
        // Half a step of height is half the shape, which is the point of a slider.
        let full = apply(&base, &BTreeMap::from([("height".to_owned(), 1.0)]));
        let none = apply(&base, &BTreeMap::new());
        let top = |m: &Morphed| {
            m.model
                .primitives
                .iter()
                .flat_map(|p| p.mesh.positions.iter().map(|p| p[1]))
                .fold(f32::MIN, f32::max)
        };
        let (a, b, c) = (top(&none), top(&morphed), top(&full));
        assert!(a < b && b < c, "{a} {b} {c}");
        // Applying nothing changes nothing but the grounding.
        assert!(none.grounded_by.abs() < 1e-4);
    }
}

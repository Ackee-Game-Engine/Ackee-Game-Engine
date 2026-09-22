//! The one thing the skirt needs that a fitted garment does not come with: skin weights that
//! do not tear it in half when she walks.
//!
//! The creator fits a garment to a body by proxy -- every cloth vertex is tied to the body
//! vertices nearest it and takes their skin weights, merged ([`ackee_character::proxy`]). For a
//! shirt that is exactly right: a shirt is an offset shell a few millimetres off the skin, and
//! the skin under a given patch of it is the skin that should carry it. For the piece of a
//! dress that **leaves** the body it is wrong, and wrong in a way that only shows once she
//! moves.
//!
//! The skirt hangs 20 cm out from her at the hem. The body vertices nearest a point on it are
//! not the hips above it but the thigh inside it -- and which thigh depends on which side of
//! the skirt the point is on. The measurements, which the generator prints every run: every one
//! of this skirt's 256 vertices had weight on a leg, some of them the whole of it, and the
//! left-leg half and the right-leg half meet down the front of the garment and down the back.
//! In the bind pose that is invisible, because the legs are together and the two halves agree.
//! In the stroll the legs scissor 26 degrees apart and the two halves go with them: mid-stride,
//! **skinning alone pulled an edge of the skirt to 6.3 times its length** -- 26 mm of cloth
//! across a 218 mm gap -- and the solver, which holds every particle within `max_distance` of
//! where skinning puts it, had no choice but to open a 100 mm hole down the front of the skirt
//! at each stride.
//!
//! The fix is the one any rigger would make, and it is a fix to the asset rather than to the
//! solver, so the CPU and the compute simulations are handed the same garment as before: a
//! skirt is carried by the pelvis. Every gram of weight this piece has on a leg is moved onto
//! the hips. What is left follows the pelvis rigidly, the cloth solver and the ragdoll's leg
//! capsules do the rest, and the hem swings on its leash instead of being dragged by a knee.
//!
//! It is done here rather than in the creator because it is a property of *this* piece: the
//! creator's proxy fit is right for everything that lies on the body, and which pieces hang is
//! something the garment's own cloth region says. Widening it -- "a piece with cloth paint on it
//! is carried by the bone its pinned edge is carried by, not by whatever it hangs over" -- is
//! a change to `ackee_character::bake`, and the note is there for whoever makes it.

use ackee_anim::humanoid::{HumanoidRole as Role, Side};
use ackee_anim::retarget::RetargetProfile;
use ackee_asset::ModelData;
use ackee_asset::animation::{JointPose, Skeleton};
use ackee_core::math::Vec3;

/// Moves every leg influence of the named primitive onto the hips, and says what it moved.
///
/// Returns the number of vertices that changed and the largest share of one vertex that was on
/// a leg, so the generator can print it and a change in the fit cannot pass unnoticed.
pub fn carry_from_the_hips(model: &mut ModelData, piece: &str) -> (usize, f32) {
    let Some(skeleton) = model.skeleton.clone() else {
        return (0, 0.0);
    };
    let roles = RetargetProfile::detect(&skeleton);
    let joint = |role: Role| {
        roles
            .roles
            .get(&role.to_string())
            .and_then(|name| skeleton.joint_index(name))
    };
    let (Some(hips), legs) = (
        joint(Role::Hips),
        [Side::Left, Side::Right]
            .into_iter()
            .filter_map(|side| joint(Role::UpperLeg(side)))
            .collect::<Vec<_>>(),
    ) else {
        return (0, 0.0);
    };
    if legs.is_empty() {
        return (0, 0.0);
    }
    // A leg is its own joint and everything under it: the twist bone below the thigh carries
    // more of this skirt than the thigh does.
    let on_a_leg: Vec<bool> = (0..skeleton.joints.len())
        .map(|index| legs.iter().any(|&leg| skeleton.is_below(index, leg)))
        .collect();

    let Some(mesh) = model
        .primitives
        .iter_mut()
        .find(|primitive| primitive.name.as_deref() == Some(piece))
        .map(|primitive| &mut primitive.mesh)
    else {
        return (0, 0.0);
    };
    let count = mesh.positions.len();
    let (mut changed, mut worst) = (0, 0.0f32);
    for vertex in 0..count {
        // The eight influences glTF carries, as one list.
        let mut influences: Vec<(u16, f32)> = Vec::with_capacity(8);
        let mut take = |joints: Option<&[u16; 4]>, weights: Option<&[f32; 4]>| {
            if let (Some(joints), Some(weights)) = (joints, weights) {
                influences.extend((0..4).map(|k| (joints[k], weights[k].max(0.0))));
            }
        };
        take(mesh.joints.get(vertex), mesh.weights.get(vertex));
        take(mesh.joints1.get(vertex), mesh.weights1.get(vertex));
        let moved: f32 = influences
            .iter()
            .filter(|&&(joint, _)| on_a_leg.get(usize::from(joint)).copied().unwrap_or(false))
            .map(|&(_, weight)| weight)
            .sum();
        let total: f32 = influences.iter().map(|&(_, weight)| weight).sum();
        if moved <= 0.0 || total <= 0.0 {
            continue;
        }
        changed += 1;
        worst = worst.max(moved / total);
        // Merged onto the hips, and the slots the legs held left empty.
        let mut merged: Vec<(u16, f32)> = Vec::with_capacity(influences.len());
        for (joint, weight) in influences {
            let joint = match on_a_leg.get(usize::from(joint)) {
                Some(true) => hips as u16,
                _ => joint,
            };
            match merged.iter_mut().find(|(had, _)| *had == joint) {
                Some((_, sum)) => *sum += weight,
                None => merged.push((joint, weight)),
            }
        }
        // Heaviest first, so the four a renderer without the second set reads are the four that
        // matter, and renormalised, because glTF asks for weights that sum to one.
        merged.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
        let sum: f32 = merged.iter().map(|&(_, weight)| weight).sum();
        merged.resize(8, (0, 0.0));
        let slot = |k: usize| (merged[k].0, merged[k].1 / sum);
        if let Some(joints) = mesh.joints.get_mut(vertex) {
            *joints = [slot(0).0, slot(1).0, slot(2).0, slot(3).0];
        }
        if let Some(weights) = mesh.weights.get_mut(vertex) {
            *weights = [slot(0).1, slot(1).1, slot(2).1, slot(3).1];
        }
        if let Some(joints) = mesh.joints1.get_mut(vertex) {
            *joints = [slot(4).0, slot(5).0, slot(6).0, slot(7).0];
        }
        if let Some(weights) = mesh.weights1.get_mut(vertex) {
            *weights = [slot(4).1, slot(5).1, slot(6).1, slot(7).1];
        }
    }
    (changed, worst)
}

/// How far apart two vertices of one mesh that are neighbours at rest end up under a pose: the
/// measurement that found this, kept so the generator can print it.
///
/// `pose` is any local pose of the skeleton; the answer is the largest multiple of its rest
/// length that an edge of the piece is pulled to by skinning alone, with no cloth solver in it.
pub fn worst_skinned_edge(
    model: &ModelData,
    piece: &str,
    skeleton: &Skeleton,
    pose: &[JointPose],
) -> f32 {
    let Some(mesh) = model
        .primitives
        .iter()
        .find(|primitive| primitive.name.as_deref() == Some(piece))
        .map(|primitive| &primitive.mesh)
    else {
        return 0.0;
    };
    let palette = skeleton.palette(pose);
    let posed: Vec<Vec3> = (0..mesh.positions.len())
        .map(|vertex| {
            let rest = Vec3::from(mesh.positions[vertex]);
            let mut blended = Vec3::ZERO;
            let mut total = 0.0;
            let mut add = |joints: Option<&[u16; 4]>, weights: Option<&[f32; 4]>| {
                if let (Some(joints), Some(weights)) = (joints, weights) {
                    for k in 0..4 {
                        let Some(matrix) = palette.get(usize::from(joints[k])) else {
                            continue;
                        };
                        blended += matrix.transform_point3(rest) * weights[k].max(0.0);
                        total += weights[k].max(0.0);
                    }
                }
            };
            add(mesh.joints.get(vertex), mesh.weights.get(vertex));
            add(mesh.joints1.get(vertex), mesh.weights1.get(vertex));
            match total > 0.0 {
                true => blended / total,
                false => rest,
            }
        })
        .collect();
    let mut worst = 0.0f32;
    for triangle in mesh.indices.as_chunks::<3>().0 {
        for k in 0..3 {
            let (a, b) = (triangle[k] as usize, triangle[(k + 1) % 3] as usize);
            let rest = Vec3::from(mesh.positions[a]).distance(Vec3::from(mesh.positions[b]));
            if rest > 1e-6 {
                worst = worst.max(posed[a].distance(posed[b]) / rest);
            }
        }
    }
    worst
}

/// How far this skirt's hem is allowed to leave the skin, in metres.
///
/// The pack's own region says 0.22, which is the number a long skirt on a standing figure wants
/// and is not enough for this one. Ada's hem is 36 cm of cloth ending above the knee, and her
/// stroll swings each thigh 26 degrees either side of straight down: the leg the skirt is
/// nearest travels further in half a second than the leash lets the cloth follow. The solver
/// pushes a particle out of a leg capsule and then the leash hauls it back, its neighbour is
/// caught by neither, and an 83 mm edge is left spanning 220 mm -- a hole in the front of the
/// skirt at the top of every stride, which is what a skirt that cannot get out of the way looks
/// like. Half a metre is enough for the hem to ride over a knee and still nothing like enough
/// for it to leave her: what actually holds it is the distance constraints and the waist above,
/// and the leash is only the backstop.
const HEM_LEASH: f32 = 0.34;

/// The character's cloth side-car, with this sample's own leash over the pack's.
///
/// It is patched here rather than in the pack because it is a fact about *this* garment on
/// *this* figure walking at *this* speed, and the pack's dress is worn by every character the
/// creator makes.
pub fn patch_sidecar(text: &str, piece: &str) -> String {
    let path = std::path::Path::new("Ada.cloth.ron");
    let mut sidecar =
        ackee_character::outfit::ClothSidecar::parse(text, path).expect("the bake's own side-car");
    for region in &mut sidecar.regions {
        if region.mesh == piece {
            region.max_distance = HEM_LEASH;
        }
    }
    sidecar.to_ron()
}

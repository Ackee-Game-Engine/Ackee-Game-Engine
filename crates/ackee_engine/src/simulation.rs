//! What the engine's two soft-body simulations share: the wind that blows on both, the body
//! they both collide with, and the choice of who steps them.
//!
//! Hair and cloth are the same problem twice -- particles held by distance constraints, pinned
//! to a pose, pushed by weather and kept out of a body -- and they were built a milestone
//! apart. This module is the half of each that is not about strands or about triangles, so that
//! a fix to it is a fix to both: a capsule that stopped following a bone would otherwise have to
//! be found twice, and a wind that reached the hair and not the cape would be a bug nobody could
//! see the shape of.
//!
//! What is deliberately *not* here is everything that differs: hair is rooted to a joint and
//! cloth is pinned to skinning, hair resamples guides and cloth welds vertices, and the two
//! simulations are separate types in [`ackee_anim::xpbd`]. Sharing those would be sharing a
//! name rather than a mechanism.

use ackee_asset::animation::Skeleton;
use ackee_core::math::{Mat4, Quat, Vec3};
use ackee_ecs::{Entity, World};
use ackee_ragdoll::{HumanoidBone, RagdollBoneDesc, RagdollShape};
use ackee_render::Renderer;
use ackee_scene::format::SimulationModeDesc;

/// The wind every groom and every garment feels, in metres a second, world space.
///
/// A resource rather than only a scene setting because it is weather: a storm that rolls in over
/// a minute is gameplay changing one number, not a scene being reloaded. A scene's
/// `environment.wind` initialises it at load and is never read again, and [`set_wind`] is how
/// everything else moves it. Zero -- the default -- is still air, which is what every scene
/// written before there was weather gets.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Wind(pub Vec3);

/// Sets the wind the whole world's hair and cloth feel, in metres a second, world space.
///
/// Takes effect on the next fixed tick, for every groom and every garment at once: wind is
/// weather and weather is not per entity. A value that is not finite is refused rather than
/// passed on, because an infinity here would reach every particle of every simulation in one
/// tick and there is no recovering a cape from that.
pub fn set_wind(world: &mut World, wind: Vec3) {
    if !wind.is_finite() {
        ackee_core::log::warn!(?wind, "the wind has to be a finite vector; it is unchanged");
        return;
    }
    if let Some(current) = world.resource_mut::<Wind>() {
        current.0 = wind;
        return;
    }
    world.insert_resource(Wind(wind));
}

/// The wind in force, which is still air where nothing has set any.
pub fn wind(world: &World) -> Vec3 {
    world.resource::<Wind>().map_or(Vec3::ZERO, |wind| wind.0)
}

/// Whether the engine steps a simulation itself, rather than leaving it to the renderer's
/// compute pass.
///
/// `Cpu` always, `Gpu` only where there is no compute simulation to fall back from, and `Auto`
/// wherever the renderer's would not run or would not repeat: headless, on a WebGL2-class
/// device, and in a player built for deterministic physics, where a hash that two machines agree
/// on is the whole point of the build.
pub fn on_cpu(world: &World, wanted: SimulationModeDesc) -> bool {
    let compute = !ackee_render::is_headless(world) && {
        let caps = world
            .resource::<Renderer>()
            .expect("a drawn world has its renderer")
            .caps();
        caps.compute_shaders && caps.storage_buffers
    };
    match wanted {
        SimulationModeDesc::Cpu => true,
        SimulationModeDesc::Gpu => !compute,
        SimulationModeDesc::Auto => !compute || cfg!(feature = "deterministic"),
    }
}

/// Whether the renderer's own simulations have already been advanced this fixed tick.
///
/// [`Renderer::step_simulations`] advances hair and cloth together, so whichever of the two
/// engine systems runs first is the one that calls it and the other must not call it again --
/// the renderer accumulates, and a second call would step the compute solvers twice as far as
/// the tick they belong to. Set by the hair system and cleared by the cloth system, which runs
/// straight after it; a tick with no hair at all leaves it cleared, which is exactly right.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct RendererStepped(pub bool);

/// A capsule of the ragdoll, in its own bone's space.
///
/// Kept per bone rather than per groom or per garment because the pose moves every tick and the
/// shape does not: the tick multiplies these by the joint's model-space transform and has its
/// collision volumes, without going near the physics world.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct BoneCapsule {
    pub joint: usize,
    pub a: Vec3,
    pub b: Vec3,
    pub radius: f32,
}

/// The bones a simulation collides with, from the character's ragdoll file or from the one its
/// skeleton suggests, nearest first and no more than `limit` of them.
///
/// `rank` is what each caller has that the other has not: how near a humanoid bone is to the
/// thing being simulated, and `None` for a bone it never touches. Hair ranks the head first and
/// stops at the upper arms; cloth ranks the hips first and reaches the shins. Everything else --
/// finding the ragdoll, reading its shapes, matching its bones to joints and keeping the list
/// short -- is the same work, and a simulation that collided with a whole skeleton would cost
/// what the rig costs rather than what the garment costs.
///
/// A skeleton whose joints play no recognisable humanoid role gets none, and whatever is on it
/// simulates and passes through it -- which is the right answer for a creature nobody has told
/// the engine the shape of.
pub(crate) fn bone_capsules(
    world: &World,
    owner: Entity,
    skeleton: &Skeleton,
    rank: fn(HumanoidBone) -> Option<u8>,
    limit: usize,
) -> Vec<BoneCapsule> {
    let generated;
    let asset = match world.get::<ackee_ragdoll::Ragdoll>(owner) {
        Some(ragdoll) => ragdoll.asset.as_ref(),
        None => {
            generated = ackee_ragdoll::generate(skeleton, None, &Default::default());
            match &generated {
                Some(asset) => asset,
                None => return Vec::new(),
            }
        }
    };
    let mut found: Vec<(u8, BoneCapsule)> = Vec::new();
    for bone in &asset.bones {
        let Some(rank) = HumanoidBone::from_name(&bone.bone).and_then(rank) else {
            continue;
        };
        let Some(joint) = skeleton.joint_index(&bone.bone) else {
            continue;
        };
        found.push((rank, capsule_of(bone, joint)));
    }
    // Nearest first, so the truncation below keeps what matters and drops the far end of the
    // body rather than the other way about.
    found.sort_by_key(|(rank, capsule)| (*rank, capsule.joint));
    found.truncate(limit);
    found.into_iter().map(|(_, capsule)| capsule).collect()
}

/// One ragdoll bone's shape as a capsule in that bone's space.
///
/// A box (the hips, the spine and the chest are boxes) becomes a capsule along its longest
/// axis, as thick as the mean of the other two half extents: hair sliding over a chest and a
/// cape falling past a hip both want a rounded obstacle, and the corners a box would add are
/// corners nothing should catch on.
pub(crate) fn capsule_of(bone: &RagdollBoneDesc, joint: usize) -> BoneCapsule {
    let offset = Vec3::from(bone.offset);
    let [x, y, z] = bone.rotation.map(f32::to_radians);
    let rotation = Quat::from_euler(ackee_core::math::EulerRot::XYZ, x, y, z);
    let (half, radius) = match bone.shape {
        RagdollShape::Capsule {
            half_height,
            radius,
        } => (Vec3::Y * half_height, radius),
        RagdollShape::Sphere { radius } => (Vec3::ZERO, radius),
        RagdollShape::Box { half_extents } => {
            let extents = Vec3::from(half_extents);
            let axis = match (extents.x, extents.y, extents.z) {
                (x, y, z) if x >= y && x >= z => Vec3::X,
                (_, y, z) if y >= z => Vec3::Y,
                _ => Vec3::Z,
            };
            let along = extents.dot(axis);
            let across = (extents.dot(Vec3::ONE) - along) * 0.5;
            (axis * (along - across).max(0.0), across)
        }
    };
    let along = rotation * half;
    BoneCapsule {
        joint,
        a: offset - along,
        b: offset + along,
        radius,
    }
}

/// The scale a world matrix applies, for the capsule radii that go with it.
pub(crate) fn model_scale(matrix: Mat4) -> f32 {
    matrix.x_axis.truncate().length()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A box becomes a capsule that fits inside it: as long as its longest axis and as thick
    /// as the other two, so cloth slides over a hip instead of catching on a corner.
    #[test]
    fn a_boxy_bone_is_rounded_into_a_capsule() {
        let bone = RagdollBoneDesc {
            bone: "chest".into(),
            shape: RagdollShape::Box {
                half_extents: [0.1, 0.2, 0.08],
            },
            ..Default::default()
        };
        let capsule = capsule_of(&bone, 3);
        assert_eq!(capsule.joint, 3);
        assert!((capsule.radius - 0.09).abs() < 1e-6, "{}", capsule.radius);
        assert!((capsule.b.y - 0.11).abs() < 1e-6, "{}", capsule.b.y);
        assert_eq!(capsule.a, -capsule.b);

        let sphere = RagdollBoneDesc {
            shape: RagdollShape::Sphere { radius: 0.09 },
            offset: [0.0, 0.05, 0.0],
            ..Default::default()
        };
        let capsule = capsule_of(&sphere, 0);
        assert_eq!((capsule.a, capsule.b), (Vec3::Y * 0.05, Vec3::Y * 0.05));
    }

    /// The wind is one number for the world, and a broken one is refused rather than handed to
    /// every particle in it.
    #[test]
    fn the_wind_is_set_once_for_the_world_and_never_set_to_nonsense() {
        let mut world = World::new();
        assert_eq!(wind(&world), Vec3::ZERO);
        set_wind(&mut world, Vec3::new(3.0, 0.0, -1.0));
        assert_eq!(wind(&world), Vec3::new(3.0, 0.0, -1.0));
        set_wind(&mut world, Vec3::new(f32::NAN, 0.0, 0.0));
        assert_eq!(wind(&world), Vec3::new(3.0, 0.0, -1.0));
        set_wind(&mut world, Vec3::ZERO);
        assert_eq!(wind(&world), Vec3::ZERO);
    }
}

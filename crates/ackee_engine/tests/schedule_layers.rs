//! What the game schedule's layers look like: which systems the declarations let run together,
//! and which are still barriers.
//!
//! This is the visible half of Phase 15. A system that loses its declaration, or gains an
//! access that collides with a neighbour's, shows up here as a layer that split.

use ackee_ecs::World;
use ackee_engine::game::{add_game_systems, labels};
use ackee_engine::schedule::{Schedule, Stage};

fn game_schedule() -> (Schedule, World) {
    let mut schedule = Schedule::new();
    add_game_systems(&mut schedule, false);
    (schedule, World::new())
}

/// The layer `label` runs in, and everything else in that layer.
fn layer_with<'a>(layers: &'a [Vec<String>], label: &str) -> &'a [String] {
    layers
        .iter()
        .find(|layer| layer.iter().any(|name| name == label))
        .unwrap_or_else(|| panic!("no layer holds {label:?}; layers are {layers:?}"))
}

/// The roadmap's first expected pair, and the first two engine systems that actually run at
/// the same time: `interpolation` touches components only (`Transform`, `Parent`,
/// `Interpolated`) and `net input` touches resources only (the sessions, the tick replay, the
/// input), so neither can observe the other.
#[test]
fn interpolation_and_net_input_share_a_layer() {
    let (mut schedule, mut world) = game_schedule();
    let layers = schedule.run_order(Stage::FixedUpdate, &mut world);
    let layer = layer_with(&layers, labels::INTERPOLATION);
    assert!(
        layer.iter().any(|name| name == labels::NET_INPUT),
        "interpolation and net input should run together; layer is {layer:?}"
    );
}

/// The roadmap expects `animation fixed` and `terrain colliders` to run together. They cannot,
/// and this records why: `ragdoll drive` sits between them in the serial order and writes both
/// `Animator` (which animation fixed writes) and the physics world (which terrain colliders
/// writes), so it conflicts with each of them and forces three layers.
///
/// Pairing them needs `terrain colliders` moved before `ragdoll drive`, which changes the order
/// the two mutate the physics world and so can move the determinism hash. That is a change to
/// make with the parity suite running, not on the way past.
#[test]
fn ragdoll_drive_still_separates_animation_from_the_terrain_colliders() {
    let (mut schedule, mut world) = game_schedule();
    let layers = schedule.run_order(Stage::FixedUpdate, &mut world);
    let layer_index = |label: &str| {
        layers
            .iter()
            .position(|layer| layer.iter().any(|name| name == label))
            .unwrap_or_else(|| panic!("no layer holds {label:?}; layers are {layers:?}"))
    };
    let animation = layer_index(labels::ANIMATION_FIXED);
    let drive = layer_index(labels::RAGDOLL_DRIVE);
    let colliders = layer_index(labels::TERRAIN_COLLIDERS);
    assert!(
        animation < drive && drive < colliders,
        "expected animation fixed | ragdoll drive | terrain colliders in that order, \
         got layers {animation}, {drive}, {colliders}: {layers:?}"
    );
}

/// Every system that declared its access reaches only what it declared. The declarations are
/// checked when the stage runs, so running the stages is the test.
#[test]
fn the_declared_systems_stay_inside_their_declarations() {
    use ackee_core::{FixedTime, Time};

    let (mut schedule, mut world) = game_schedule();
    world.insert_resource(Time::default());
    world.insert_resource(FixedTime::new(std::time::Duration::from_millis(16)));
    for _ in 0..4 {
        world
            .resource_mut::<Time>()
            .unwrap()
            .update_with_delta(std::time::Duration::from_millis(16));
        schedule.run(&mut world);
    }
}

/// The roadmap also expects `net smooth` and `net send` to run together. They cannot, and the
/// reason is not fixable by declaring `net send` better: both write `ClientSession`, so they
/// conflict however either one is described. `net send` is exclusive on top of that, because
/// what it reads is chosen by the replication registry at runtime.
#[test]
fn net_smooth_and_net_send_do_not_share_a_layer() {
    let (mut schedule, mut world) = game_schedule();
    let layers = schedule.run_order(Stage::PostUpdate, &mut world);
    let smooth = layer_with(&layers, labels::NET_SMOOTH);
    assert!(
        !smooth.iter().any(|name| name == labels::NET_SEND),
        "both write ClientSession, so they must not share a layer; layer is {smooth:?}"
    );
    assert_eq!(
        layer_with(&layers, labels::NET_SEND),
        [labels::NET_SEND.to_owned()],
        "net send takes the whole world"
    );
}

#[test]
fn scripts_physics_and_engine_requests_are_still_barriers() {
    let (mut schedule, mut world) = game_schedule();
    for (stage, label) in [
        (Stage::FixedUpdate, labels::SCRIPTS_FIXED),
        (Stage::FixedUpdate, labels::PHYSICS),
        (Stage::Update, labels::SCRIPTS),
        (Stage::Update, labels::ENGINE_REQUESTS),
    ] {
        let layers = schedule.run_order(stage, &mut world);
        let layer = layer_with(&layers, label);
        assert_eq!(
            layer,
            [label.to_owned()],
            "{label} takes the whole world, so it runs alone"
        );
    }
}

#[test]
fn the_serial_order_still_puts_physics_after_the_colliders_and_the_drive() {
    let (mut schedule, mut world) = game_schedule();
    let order = schedule.serial_order(Stage::FixedUpdate, &mut world);
    let at = |label: &str| {
        order
            .iter()
            .position(|name| name == label)
            .unwrap_or_else(|| panic!("{label} is not in {order:?}"))
    };
    assert!(at(labels::RAGDOLL_DRIVE) < at(labels::TERRAIN_COLLIDERS));
    assert!(at(labels::TERRAIN_COLLIDERS) < at(labels::PHYSICS));
    assert!(at(labels::INTERPOLATION) < at(labels::SCRIPTS_FIXED));
    assert!(at(labels::PHYSICS) < at(labels::RAGDOLL_READBACK));
}

#[test]
fn every_stage_describes_itself() {
    let (mut schedule, mut world) = game_schedule();
    let text = schedule.describe(&mut world);
    // The declarations reach the dump, so the book's chapter can be generated from it.
    assert!(
        text.contains("Animator"),
        "animation's declaration should name what it writes:\n{text}"
    );
    assert!(text.contains(&format!("{} [exclusive]", labels::PHYSICS)));
    for stage in Stage::ALL {
        assert!(text.contains(&format!("{stage:?}")));
    }
}

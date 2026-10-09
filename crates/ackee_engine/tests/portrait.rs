//! The portrait sample, held to what it promises: a performance that opens her jaw, a look-at
//! that turns her head onto the lens, a wardrobe that changes what she wears, a stroll that
//! counts its own footsteps and keeps her soles on a slope, and a knockdown that ends with her
//! standing again.
//!
//! Builds `samples/portrait_rust` and simulates `samples/portrait_assets` without a GPU. The
//! run is stepped rather than handed to `run_simulation`, because most of what is checked here
//! is a thing that is only true for a few of the twelve hundred frames. `ackee parity` and
//! `crates/ackee_engine/tests/parity.rs` check the C++ half against this one.

mod support;

use std::path::PathBuf;
use std::sync::OnceLock;

use ackee_engine::characters::{Character, MorphNames, socket_transform};
use ackee_engine::cloth::ClothSimulation;
use ackee_engine::game::{GameAssets, GamePlugin, GameReport, InputReplay};
use ackee_engine::physics::CollisionLayers;
use ackee_engine::platform::InputRecording;
use ackee_engine::prelude::*;
use ackee_engine::ragdoll::{Ragdoll, RagdollMode};
use ackee_engine::render::MorphWeights;
use ackee_engine::script_host::terrain_sample;

/// The whole replay, at 60 Hz.
const FRAMES: u64 = 1200;
/// The frames the stroll is under way: it is started at 8 s and stops itself when she reaches
/// the end of the path, a little before the knockdown at 15 s.
const STROLL: std::ops::Range<u64> = 500..870;

fn assets() -> PathBuf {
    support::root().join("samples/portrait_assets")
}

fn replay() -> InputRecording {
    InputRecording::load(&assets().join("replays/portrait.ron")).unwrap()
}

/// Everything the tests below look at, gathered in one stepped run.
#[derive(Debug, Default)]
struct Observed {
    /// The largest `jawOpen` weight seen while the first performance plays, and when.
    jaw_peak: f32,
    jaw_peak_frame: u64,
    /// `speaking` at the frame the jaw was widest.
    speaking_at_peak: f64,
    /// Degrees between where her head points and where the lens is, at the first frame and
    /// once the look-at has eased all the way in.
    head_off_lens_first: f32,
    head_off_lens_settled: f32,
    /// The largest angle between her head and her body over the whole run, in degrees.
    head_off_body_worst: f32,
    /// Each variant she wore, in the order she wore them.
    worn: Vec<String>,
    /// How far the lower of the two soles was off the ground, one entry per frame of the
    /// stroll, in metres.
    soles: Vec<f32>,
    /// The nearest any particle of the skirt came to the axis of either shin over the stroll,
    /// in metres. The solver keeps the cloth off a capsule around that axis, so this is how far
    /// the hem stayed out of her legs.
    hem_clear_of_legs: f32,
    /// How far the stroll carried her along Z before the knockdown, in metres.
    walked: f32,
    /// Her hips above the ground under her, before the knockdown, at their lowest while she is
    /// down, and at the end. Above the ground rather than above the sea, because the ragdoll
    /// moves her while she falls and the lawn is a slope.
    hips_standing: f32,
    hips_down: f32,
    hips_recovered: f32,
    /// Whether the ragdoll was loose at any point, and whether it was back on the animation at
    /// the end.
    went_limp: bool,
    animated_at_the_end: bool,
    /// The states the machine was seen in, hashed the way the module hashes them.
    states: Vec<f64>,
    /// Her arms while she stands still, sampled once a second: how far each wrist is below the
    /// shoulder above it and how far it is from her hips horizontally, in metres.
    idle_arms: Vec<(f32, f32)>,
    /// Where each wrist is fore and aft of her hips, in her own space, once a frame through the
    /// stroll. Both, so that a swing can be told from a lean.
    stroll_wrists: Vec<(f32, f32)>,
    /// The worst the skirt was stretched and the worst it strayed from where skinning put it,
    /// over the whole run: the two numbers a garment that has torn open cannot keep down.
    skirt_stretch: f32,
    skirt_gap: f32,
    skirt_drift: f32,
    /// The frames those two were worst at, for the message when one of them is.
    skirt_stretch_frame: u64,
    skirt_drift_frame: u64,
    /// The reach (Phase 65): the most of it seen, and while it was all the way in, the worst
    /// distance between her right wrist and the point it reaches for, and how far either foot
    /// moved from where it stood when the reach began.
    reach_peak: f64,
    reach_hand_worst: f32,
    reach_feet_moved: f32,
    report: GameReport,
}

fn observed() -> &'static Observed {
    static ONCE: OnceLock<Observed> = OnceLock::new();
    ONCE.get_or_init(run)
}

/// FNV-1a, the same hash `hashed` uses in `samples/portrait_rust/src/lib.rs`.
fn hashed(name: &str) -> f64 {
    let mut hash: u32 = 0x811c_9dc5;
    for byte in name.as_bytes() {
        hash ^= u32::from(*byte);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    f64::from(hash)
}

/// The joints this scene measures, under the names the base's own rig gives them. The base is
/// MakeHuman's, so they are MakeHuman's: `root` where another rig would say `hips`, `foot.L` for
/// the ankle and `lowerleg01.L` for the knee, with a twist bone under each that takes no part.
const HIPS: &str = "root";
const KNEE: [&str; 2] = ["lowerleg01.L", "lowerleg01.R"];
const FOOT: [&str; 2] = ["foot.L", "foot.R"];
/// The shoulder and the wrist of each arm, left first. `clavicle` is the shoulder role on this
/// rig; `wrist` is the hand.
const SHOULDER: [&str; 2] = ["clavicle.L", "clavicle.R"];
const WRIST: [&str; 2] = ["wrist.L", "wrist.R"];

/// Where `Reach` puts her right hand, from where she stands (`REACH_OFFSET` in the module).
const REACH_OFFSET: Vec3 = Vec3::new(-0.3, 1.0, 0.42);

/// How far the ankle joint rides above the sole in the base's rest pose, in metres. It is what
/// `Ada.rig.ron` measured and what the foot solver plants the foot by.
const ANKLE_HEIGHT: f32 = 0.08;

/// Where along the knee-to-ankle segment the ragdoll's shin capsule begins and ends, as
/// fractions of it. `Ada.ragdoll.ron` puts a 302 mm capsule of 63 mm radius centred 211 mm
/// below the knee, which on this base's 420 mm shin reaches from the knee to past halfway down;
/// below that the foot's own body takes over.
const SHIN_CAPSULE: (f32, f32) = (0.0, 0.55);

/// How far a point is from the segment `a`-`b`.
fn distance_to_segment(point: Vec3, a: Vec3, b: Vec3) -> f32 {
    let along = b - a;
    let length_squared = along.length_squared();
    if length_squared <= 1e-9 {
        return point.distance(a);
    }
    let t = (point - a).dot(along) / length_squared;
    point.distance(a + along * t.clamp(0.0, 1.0))
}

/// Degrees between two directions.
fn between(a: Vec3, b: Vec3) -> f32 {
    let (a, b) = (a.normalize_or_zero(), b.normalize_or_zero());
    a.dot(b).clamp(-1.0, 1.0).acos().to_degrees()
}

fn run() -> Observed {
    let dir = support::scratch("portrait", "stepped");
    let assets = assets();
    let mut app = App::new();
    app.load_module(support::rust_module("portrait_rust"))
        .unwrap_or_else(|e| panic!("{e}"));
    app.add_plugin(GamePlugin {
        assets: GameAssets {
            root: assets.clone(),
            scene: assets.join("level.ron"),
            save_dir: dir,
        },
        input_map: Some(assets.join("input.ron")),
        audio_output: false,
        hot_reload: false,
        physics_layers: CollisionLayers::default(),
        net: Default::default(),
    });
    app.world_mut().insert_resource(InputReplay(replay()));
    let mut game = app.into_simulation().unwrap();

    let mut out = Observed {
        head_off_body_worst: 0.0,
        hips_down: f32::INFINITY,
        hem_clear_of_legs: f32::INFINITY,
        ..Default::default()
    };
    let mut start_z = 0.0f32;
    let mut reach_feet: Option<[Vec3; 2]> = None;
    for frame in 0..FRAMES {
        game.step().unwrap();
        let world = game.world();
        let ada = support::named(world, "Ada");
        let camera = support::named(world, "Camera");
        let here = world.get::<Transform>(ada).copied().unwrap_or_default();
        if frame == 0 {
            start_z = here.translation.z;
        }

        // The face. The jaw is one of the fifty-two, so it is a morph weight by name.
        if let (Some(names), Some(weights)) =
            (world.get::<MorphNames>(ada), world.get::<MorphWeights>(ada))
            && let Some(slot) = names.index("jawOpen")
            && let Some(&weight) = weights.weights.get(slot)
            && frame < 500
            && weight > out.jaw_peak
        {
            out.jaw_peak = weight;
            out.jaw_peak_frame = frame;
            out.speaking_at_peak = global(world, "speaking");
        }

        // The look-at. Her head's forward is -Z in its own space, and the lens is where the
        // camera is; the angle between the two is what the chains are closing.
        if let (Some((head, rotation)), Some(lens)) = (
            socket_transform(world, ada, "head"),
            world.get::<Transform>(camera).map(|t| t.translation),
        ) {
            let facing = rotation * Vec3::NEG_Z;
            let off_lens = between(facing, lens - head);
            // Only while she is on her feet: a head on a body lying face down is pointing
            // wherever the ragdoll put it, and the look-at has let go of it by then.
            if global(world, "down") < 0.5 {
                let off_body = between(facing, here.rotation * Vec3::NEG_Z);
                out.head_off_body_worst = out.head_off_body_worst.max(off_body);
            }
            if frame == 0 {
                out.head_off_lens_first = off_lens;
            }
            // Two seconds in: the ease has run and the performance is playing.
            if frame == 120 {
                out.head_off_lens_settled = off_lens;
            }
        }

        // The reach: her right hand to a point in front of her, feet pinned.
        let reach = global(world, "reach");
        if reach > 0.0 && reach_feet.is_none() {
            reach_feet = Some(
                FOOT.map(|joint| socket_transform(world, ada, joint).map_or(Vec3::ZERO, |(p, _)| p)),
            );
        }
        out.reach_peak = out.reach_peak.max(reach);
        if reach >= 1.0 {
            let target = here.translation + REACH_OFFSET;
            if let Some((wrist, _)) = socket_transform(world, ada, WRIST[1]) {
                out.reach_hand_worst = out.reach_hand_worst.max(wrist.distance(target));
            }
            if let Some(feet) = reach_feet {
                for (joint, start) in FOOT.iter().zip(feet) {
                    if let Some((foot, _)) = socket_transform(world, ada, joint) {
                        out.reach_feet_moved = out.reach_feet_moved.max(foot.distance(start));
                    }
                }
            }
        }

        // The wardrobe.
        if let Some(variant) = world.get::<Character>(ada).and_then(|c| c.variant.clone())
            && out.worn.last() != Some(&variant)
        {
            out.worn.push(variant);
        }

        // The feet, while she is walking up the slope. The lower of the two is the planted
        // one, and the ground under it is the heightfield the foot rays hit.
        if STROLL.contains(&frame) {
            let planted = FOOT
                .iter()
                .filter_map(|joint| socket_transform(world, ada, joint))
                .map(|(position, _)| position)
                .min_by(|a, b| a.y.partial_cmp(&b.y).expect("a foot is somewhere"));
            if let Some(planted) = planted
                && let Some(ground) = terrain_sample(world, planted.x, planted.z)
            {
                out.soles.push(planted.y - ground.height - ANKLE_HEIGHT);
            }

            // The skirt against her shins. The solver's capsules are the ragdoll's, so the
            // axis to measure against is the segment from each knee to the ankle below it.
            let shins: Vec<(Vec3, Vec3)> = [(KNEE[0], FOOT[0]), (KNEE[1], FOOT[1])]
                .iter()
                .filter_map(|(knee, ankle)| {
                    let (knee, _) = socket_transform(world, ada, knee)?;
                    let (ankle, _) = socket_transform(world, ada, ankle)?;
                    Some((knee, ankle))
                })
                .collect();
            if let Some(cloth) = world.get::<ClothSimulation>(ada)
                && !shins.is_empty()
            {
                for &particle in cloth.positions() {
                    for &(knee, ankle) in &shins {
                        let along = ankle - knee;
                        let d = distance_to_segment(
                            particle,
                            knee + along * SHIN_CAPSULE.0,
                            knee + along * SHIN_CAPSULE.1,
                        );
                        out.hem_clear_of_legs = out.hem_clear_of_legs.min(d);
                    }
                }
            }
        }

        // The knockdown, measured from the ground under her hips rather than from zero.
        if let Some((hips, _)) = socket_transform(world, ada, HIPS)
            && let Some(ground) = terrain_sample(world, hips.x, hips.z)
        {
            let above = hips.y - ground.height;
            if frame == 890 {
                out.hips_standing = above;
            }
            if (900..1010).contains(&frame) {
                out.hips_down = out.hips_down.min(above);
            }
            if frame == FRAMES - 1 {
                out.hips_recovered = above;
            }
        }
        if let Some(ragdoll) = world.get::<Ragdoll>(ada) {
            if *ragdoll.mode() == RagdollMode::Dynamic {
                out.went_limp = true;
            }
            if frame == FRAMES - 1 {
                out.animated_at_the_end = *ragdoll.mode() == RagdollMode::Kinematic;
            }
        }

        // Her arms. While she stands still they hang; while she strolls they swing against her
        // legs. Both are measured from her hips in her own space, so walking away from the
        // origin and up a slope does not come into it.
        let arms: Vec<(f32, f32, f32)> = SHOULDER
            .iter()
            .zip(&WRIST)
            .filter_map(|(shoulder, wrist)| {
                let (shoulder, _) = socket_transform(world, ada, shoulder)?;
                let (wrist, _) = socket_transform(world, ada, wrist)?;
                let (hips, _) = socket_transform(world, ada, HIPS)?;
                let local = here.rotation.inverse() * (wrist - hips);
                Some((
                    shoulder.y - wrist.y,
                    Vec3::new(local.x, 0.0, local.z).length(),
                    local.z,
                ))
            })
            .collect();
        if arms.len() == 2 {
            // Standing: the first eight seconds, after the cross-fade out of the bind pose.
            if (60..500).contains(&frame) && frame % 60 == 0 {
                out.idle_arms
                    .extend(arms.iter().map(|&(drop, out, _)| (drop, out)));
            }
            if STROLL.contains(&frame) {
                out.stroll_wrists.push((arms[0].2, arms[1].2));
            }
        }

        // The skirt, every frame she is on her feet. Not while she is down: a limp character's
        // legs go where the physics puts them, which for a knockdown is splayed on a slope, and
        // this garment's vertices are skinned to whichever thigh was nearest when the creator
        // fitted it -- so the pose skinning puts the skirt in is itself pulled apart, and what
        // the solver does with it is not a fact about the solver. The stroll is the honest test
        // of a skirt and is what these two measure.
        if frame < 880
            && let Some(cloth) = world.get::<ClothSimulation>(ada)
        {
            if cloth.worst_gap() > out.skirt_gap {
                out.skirt_stretch = cloth.worst_stretch();
                out.skirt_gap = cloth.worst_gap();
                out.skirt_stretch_frame = frame;
            }
            // Drift while she stands still, only: walking, the hem is *meant* to trail, and
            // how far it trails is the leash's business rather than the garment's health.
            if frame < 480 && cloth.worst_drift() > out.skirt_drift {
                out.skirt_drift = cloth.worst_drift();
                out.skirt_drift_frame = frame;
            }
        }

        let state = global(world, "state");
        if !out.states.contains(&state) {
            out.states.push(state);
        }
        // Just before the knockdown, which moves her again: this is what the stroll did.
        if frame == 890 {
            out.walked = start_z - here.translation.z;
        }
    }
    out.report = GameReport::capture(game.world());
    out
}

fn global(world: &World, name: &str) -> f64 {
    GameReport::capture(world)
        .globals
        .get(name)
        .copied()
        .unwrap_or_default()
}

#[test]
fn the_performance_opens_her_jaw_and_the_report_says_she_is_speaking() {
    let observed = observed();
    assert!(
        observed.jaw_peak > 0.2,
        "the visemes open the jaw: {} at frame {}",
        observed.jaw_peak,
        observed.jaw_peak_frame
    );
    // The performance starts at 1.2 s and lasts six, so the widest the mouth gets is inside it.
    assert!(
        (72..=432).contains(&observed.jaw_peak_frame),
        "inside the performance: frame {}",
        observed.jaw_peak_frame
    );
    assert_eq!(
        observed.speaking_at_peak, 1.0,
        "the report says she is speaking while her mouth is open"
    );
}

#[test]
fn the_look_at_turns_her_head_onto_the_lens() {
    let observed = observed();
    assert!(
        observed.head_off_lens_settled + 6.0 < observed.head_off_lens_first,
        "the head closes on the lens: {}° at the start, {}° once the ease has run",
        observed.head_off_lens_first,
        observed.head_off_lens_settled
    );
    // The rig's chains each stop at their own limit, which is what keeps this a look and not a
    // head on backwards.
    assert!(
        observed.head_off_body_worst < 75.0,
        "the head stays within the chain's limits: {}° off her body at worst",
        observed.head_off_body_worst
    );
}

#[test]
fn the_reach_puts_her_hand_on_the_point_and_keeps_her_feet() {
    let observed = observed();
    assert_eq!(observed.reach_peak, 1.0, "the reach eased all the way in");
    assert!(
        observed.reach_hand_worst < 0.03,
        "her wrist stayed within 3 cm of the point: {} m",
        observed.reach_hand_worst
    );
    assert!(
        observed.reach_feet_moved < 0.01,
        "her pinned feet stayed put: {} m",
        observed.reach_feet_moved
    );
    let miss = observed.report.globals["reach_miss"];
    assert!((0.0..0.03).contains(&miss), "the module heard the miss: {miss}");
}

#[test]
fn the_wardrobe_changes_what_she_is_wearing() {
    let observed = observed();
    assert_eq!(
        observed.worn,
        ["Ivory", "Indigo", "Ivory"],
        "she starts in the ivory dress, changes at 7 s and changes back at 19 s"
    );
}

/// And she is still drawn afterwards: every one of her slots still resolves to a material the
/// renderer holds, in both outfits and back again.
///
/// The test above asks her `Character` component, which is what the wardrobe writes; it went on
/// passing through the whole of the run in which she was invisible from frame 420 on. This one
/// asks the renderer. Ada's own model and her own two variants, because the fault was in what
/// `set_character_variant` does to shared materials and hers are shared five ways.
///
/// Skips (passing, with a message) when no GPU adapter is available, unless
/// `ACKEE_REQUIRE_GPU=1` is set; the rest of this file is headless.
#[test]
fn every_slot_she_wears_is_a_material_the_renderer_still_holds() {
    use ackee_engine::game::{set_character_variant, spawn_scene};
    use ackee_engine::render::{MeshParts, RenderError, SkinnedMeshRenderer};
    use ackee_engine::scene::format::SceneFile;

    let renderer = match pollster::block_on(Renderer::headless(64, 64)) {
        Ok(renderer) => renderer,
        Err(RenderError::NoAdapter(e)) if std::env::var_os("ACKEE_REQUIRE_GPU").is_none() => {
            eprintln!("skipping GPU test: no adapter available ({e})");
            return;
        }
        Err(e) => panic!("failed to create headless renderer: {e}"),
    };
    let assets = assets();
    let source = std::fs::read_to_string(assets.join("level.ron")).unwrap();
    let file = SceneFile::parse(&source, &assets.join("level.ron")).unwrap();
    let mut world = World::new();
    ackee_engine::render::insert_renderer(&mut world, renderer);
    spawn_scene(&mut world, &file, &assets).unwrap();
    let ada = support::named(&world, "Ada");

    let slots = |world: &World| {
        let slot0 = world.get::<SkinnedMeshRenderer>(ada).unwrap().material;
        let parts = world.get::<MeshParts>(ada).unwrap();
        let materials: Vec<_> = std::iter::once(slot0)
            .chain(parts.parts.iter().map(|part| part.material))
            .collect();
        materials
    };
    let all_held = |world: &World| {
        let renderer = world.resource::<Renderer>().unwrap();
        slots(world)
            .iter()
            .all(|&material| renderer.material_desc(material).is_some())
    };

    // Her body, her head, her eyes, her teeth and the dress: the figure the creator builds.
    assert!(slots(&world).len() >= 5, "{} slots", slots(&world).len());
    assert!(all_held(&world), "as she spawns");
    let materials = world.resource::<Renderer>().unwrap().material_count();

    assert!(set_character_variant(&mut world, ada, "Indigo"));
    assert!(
        all_held(&world),
        "after the wardrobe change the replay presses"
    );
    assert!(set_character_variant(&mut world, ada, "Ivory"));
    assert!(all_held(&world), "and after it changes back");
    assert_eq!(
        world.resource::<Renderer>().unwrap().material_count(),
        materials,
        "two changes back to where she started leave the renderer holding what it held"
    );
}

#[test]
fn the_stroll_counts_its_footsteps_and_keeps_her_soles_on_the_slope() {
    let observed = observed();
    let steps = observed.report.globals["steps"];
    // Seven metres at 1.10 m/s is six and a half seconds of a one-second cycle with two
    // notifies in it, so a dozen is the floor and there is no ceiling worth writing down.
    assert!(steps >= 10.0, "footsteps heard through the graph: {steps}");
    assert!(
        observed.walked > 6.5,
        "she walks off the flagstones and up the lawn: {} m",
        observed.walked
    );

    // Where the cycle plants a foot, the sole is on the ground. It is measured per plant
    // rather than per frame on purpose: the base's walk swings both legs a long way and has
    // one foot in the air half the time, and what foot placement promises is where a planted
    // foot goes, not how a filter tracks one that is not planted (the engine's own test in
    // `rigs.rs` stops the clip for the same reason). Every half-cycle of the walk, all the way
    // up the slope, has a frame where the sole is within two centimetres of the lawn.
    assert!(
        observed.soles.len() > 300,
        "the stroll was measured: {} frames",
        observed.soles.len()
    );
    for (index, half_cycle) in observed.soles.as_chunks::<30>().0.iter().enumerate() {
        let planted = half_cycle
            .iter()
            .map(|error| error.abs())
            .fold(f32::INFINITY, f32::min);
        assert!(
            planted < 0.02,
            "the sole reaches the lawn in half-cycle {index}: {planted} m at its nearest"
        );
    }
    // And it never floats or sinks in between, which is what a foot ray stopping somewhere it
    // should not (in her own ragdoll, say) looks like.
    let worst = observed
        .soles
        .iter()
        .map(|error| error.abs())
        .fold(0.0f32, f32::max);
    assert!(worst < 0.12, "and never leaves it: {worst} m at worst");
}

#[test]
fn the_knockdown_ends_with_her_standing() {
    let observed = observed();
    assert!(observed.went_limp, "the ragdoll took over");
    assert!(
        observed.hips_down < observed.hips_standing - 0.3,
        "she goes down: hips {} m standing, {} m at the lowest",
        observed.hips_standing,
        observed.hips_down
    );
    assert!(
        (observed.hips_recovered - observed.hips_standing).abs() < 0.12,
        "and gets back up: hips {} m standing, {} m at the end",
        observed.hips_standing,
        observed.hips_recovered
    );
    assert!(
        observed.animated_at_the_end,
        "the ragdoll is back on the animation at the end"
    );
    for state in ["Idle", "Stroll", "GetUp"] {
        assert!(
            observed.states.contains(&hashed(state)),
            "the machine reaches {state}: saw {:?}",
            observed.states
        );
    }
}

#[test]
fn the_report_carries_her_pose_and_her_hair() {
    let observed = observed();
    assert!(
        observed.report.poses.contains_key("Ada"),
        "a graph and a rig put her final pose in the report: {:?}",
        observed.report.poses.keys().collect::<Vec<_>>()
    );
    // `hair: Cpu` in the scene is what makes these numbers exist at all; the bob swings and the
    // brows and lashes hold their groomed shape, so it is the bob that is hashed.
    assert!(
        observed.report.hair.contains_key("Ada/Ada.bob"),
        "the strands are simulated on the fixed step and hashed: {:?}",
        observed.report.hair.keys().collect::<Vec<_>>()
    );
    // Her skirt is in it too, and the scene asks for `cloth: Cpu`. The creator gives a
    // garment's simulated region a primitive of its own, so what is measured against
    // `ackee_render::MAX_DOWNLEVEL_CLOTH_VERTICES` is the skirt rather than the whole dress
    // with the bodice's vertices added to it; the skirt fits several times over and simulates.
    // The bodice is a primitive of its own with no paint on it and is not in the report.
    assert!(
        observed.report.cloth.contains_key("Ada/skirt"),
        "the skirt is simulated on the fixed step and hashed: {:?}",
        observed.report.cloth.keys().collect::<Vec<_>>()
    );
}

/// Her arms hang at her sides in the idle and swing in the stroll, which is not what a bind
/// pose does.
///
/// Ada's base is MakeHuman's and MakeHuman binds a figure in an A-pose, with the upper arm
/// running out and down along its own length. The generated walk and idle she used to play were
/// written as rotations about a fixed axis, which swings a leg on any rig and *rolls* an arm in
/// its socket on this one: her legs walked, her arms never moved off the bind for the whole of
/// the replay, and she stood there with her hands out like a scarecrow. `clips.rs` now writes
/// every clip by humanoid role in her own model space (`ackee_anim::RolePose`), which is what
/// these two measurements are of.
///
/// The A-pose fails both of them and not by a little: it holds each wrist 0.35 m below the
/// shoulder and 0.55 m out from the hips, where a hanging arm is half a metre down and a
/// quarter of a metre out, and it holds them there while she walks.
#[test]
fn her_arms_hang_at_her_sides_and_swing_when_she_walks() {
    let observed = observed();
    assert_eq!(observed.idle_arms.len(), 16, "eight seconds of both arms");
    for &(drop, out) in &observed.idle_arms {
        assert!(
            drop > 0.45,
            "the wrist hangs below the shoulder while she stands: {drop} m down",
        );
        assert!(
            out < 0.35,
            "and beside her hip rather than out to the side: {out} m out",
        );
    }

    // The stroll. Each wrist travels fore and aft of her hips, and the two do it in opposite
    // phase: arms that swing together are a shuffle, and arms that do not swing at all leave
    // the difference between them at a constant.
    let swing = |pick: fn(&(f32, f32)) -> f32| {
        let (low, high) = observed
            .stroll_wrists
            .iter()
            .map(pick)
            .fold((f32::MAX, f32::MIN), |(low, high), z| {
                (low.min(z), high.max(z))
            });
        high - low
    };
    assert!(
        swing(|w| w.0) > 0.12 && swing(|w| w.1) > 0.12,
        "both arms swing through the stroll: {} m and {} m",
        swing(|w| w.0),
        swing(|w| w.1),
    );
    assert!(
        swing(|w| w.0 - w.1) > 0.2,
        "and against each other rather than together: {} m between them",
        swing(|w| w.0 - w.1),
    );
}

/// The skirt is simulation, so two runs of the scene hash it the same, and what it does while
/// she walks is stay out of her legs.
#[test]
fn the_skirt_is_hashed_the_same_twice_and_keeps_out_of_her_legs() {
    let module = support::rust_module("portrait_rust");
    let hashes: Vec<std::collections::BTreeMap<String, u64>> = ["skirt_first", "skirt_second"]
        .iter()
        .map(|which| {
            let dir = support::scratch("portrait", which);
            support::simulate(&module, &assets(), replay(), 600, &dir).cloth
        })
        .collect();
    assert!(
        hashes[0].contains_key("Ada/skirt"),
        "the skirt reaches the report: {:?}",
        hashes[0].keys().collect::<Vec<_>>()
    );
    assert_eq!(hashes[0], hashes[1], "and hashes the same on both runs");

    // And through the stroll it never sinks into a leg. The solver keeps every particle off the
    // ragdoll's capsules, and the shin's is 63 mm in radius, so the nearest the hem comes to
    // the middle of a shin is a hem resting on that surface -- a shade under 63 mm, because
    // `SHIN_CAPSULE` measures against a straight line the real capsule is slightly off. A hem
    // through the leg reads two centimetres or less, which is what this would catch.
    let observed = observed();
    // And it stayed a skirt. Two hash-free measurements, taken on every tick she is on her
    // feet, that a garment which has torn open cannot keep down:
    //
    // * **The gap**: how far past the length it was built at the most stretched edge is pulled.
    //   Cloth stretches, and a decimated mesh's shortest edges make a ratio say three where the
    //   hole it stands for is a millimetre, so the metres are what is asserted and the multiple
    //   is only printed. Thirty-six millimetres is where this sits, on an edge of eighty-three.
    // * **The drift**, while she is standing still: how far the furthest particle is from where
    //   skinning puts it. A skirt on a figure that is not moving sits on her, a few centimetres
    //   off the pose skinning gives it; one being held out by something it is colliding with
    //   has every free particle jammed against the end of its leash. (Walking, the hem is
    //   *meant* to trail, and how far it trails is the leash's business.)
    //
    // What the two of them caught, in the order they were found:
    //
    // 1. `ackee_ragdoll` sized this rig's limbs as if each were the end of its chain, because
    //    MakeHuman puts a twist bone under every one of them and a twist bone plays no humanoid
    //    role. A thigh came out as a ball 186 mm across -- wider than the hip above it -- and
    //    the two of them held the skirt out in a tutu of spikes and flaps.
    // 2. The skirt was skinned to whichever thigh the creator's proxy fit found nearest, so the
    //    stride pulled an 83 mm edge of it across a 218 mm gap before the solver saw it at all.
    //    `make_portrait_assets/skirt.rs` carries it from the hips instead.
    // 3. Its leash was then too short for it to get out of the way of her own knee, and the leg
    //    capsules punched through it once a stride. Same file, and it says why.
    assert!(
        observed.skirt_gap < 0.06,
        "no edge of the skirt is pulled far past its length: {} m ({} times) at frame {}",
        observed.skirt_gap,
        observed.skirt_stretch,
        observed.skirt_stretch_frame,
    );
    assert!(
        observed.skirt_drift < 0.12,
        "and the skirt sits on her while she stands still: {} m off the skin at frame {}",
        observed.skirt_drift,
        observed.skirt_drift_frame,
    );

    assert!(
        observed.hem_clear_of_legs > 0.045,
        "the hem stays out of the leg capsules while she strolls: {} m from the middle of a          shin at its nearest",
        observed.hem_clear_of_legs
    );
}

/// The whole point of the sample: two runs of it are the same run, down to the bytes of the
/// report. `ackee parity` says the same of C++ against Rust and of a packaged build against
/// loose files; this is the cheap half of it, and the half that runs without a GPU.
#[test]
fn two_runs_write_the_same_report() {
    let module = support::rust_module("portrait_rust");
    let reports: Vec<String> = ["first", "second"]
        .iter()
        .map(|which| {
            let dir = support::scratch("portrait", which);
            support::simulate(&module, &assets(), replay(), 600, &dir).to_json()
        })
        .collect();
    assert_eq!(reports[0], reports[1]);
    assert!(
        reports[0].contains("\"hair\""),
        "with the hair hashes in it: {}",
        reports[0]
    );
}

/// Foot placement casts one ray per foot straight down from `max_step` above the animated ankle
/// (`crates/ackee_engine/src/rigs.rs`, `ground_under_feet`), excluding the character. What that
/// exclusion covers is the whole character — its own rigid body and every bone body of its
/// ragdoll — so a ray that starts inside her own shin capsule reaches the ground under her
/// rather than answering at its origin. Before it did, the sole was planted `max_step +
/// ankle_height` (0.435 m with the rig's defaults) above the lawn she was standing on.
///
/// This stands Ada on the flat, wearing the whole ragdoll the bake writes and doing nothing
/// else, and measures the sole.
#[test]
fn a_foot_ray_should_not_stop_in_the_characters_own_ragdoll() {
    let assets = assets();
    let dir = support::scratch("portrait", "own_ragdoll");
    // The sample's own character and lawn, with her own ragdoll on her and nothing else
    // happening: no components, no replay, no walking.
    let scene = dir.join("standing.ron");
    std::fs::write(
        &scene,
        r#"(
    entities: [
        (name: Some("Camera"), transform: (translation: (0.0, 1.6, -2.5), look_at: Some((0.0, 1.5, 0.0))), camera: Some(())),
        (name: Some("Lawn"), terrain: Some((asset: "terrain/portrait.terrain.ron", world_size: 48.0, height_scale: 4.0, load_radius: 120.0, tile_budget: 4))),
        (name: Some("Ada"),
         transform: (translation: (0.0, 0.0, 0.85)),
         character: Some((asset: "Ada.character.ron", foot_placement: true)),
         ragdoll: Some((mode: Kinematic))),
    ],
)
"#,
    )
    .unwrap();

    let mut app = App::new();
    app.add_plugin(GamePlugin {
        assets: GameAssets {
            root: assets,
            scene,
            save_dir: dir,
        },
        input_map: None,
        audio_output: false,
        hot_reload: false,
        physics_layers: CollisionLayers::default(),
        net: Default::default(),
    });
    let mut game = app.into_simulation().unwrap();
    for _ in 0..90 {
        game.step().unwrap();
    }
    let world = game.world();
    let ada = support::named(world, "Ada");
    for joint in FOOT {
        let (ankle, _) = socket_transform(world, ada, joint).expect("an ankle");
        let ground = terrain_sample(world, ankle.x, ankle.z).expect("ground under her");
        let sole = ankle.y - ANKLE_HEIGHT - ground.height;
        assert!(
            sole.abs() < 0.02,
            "the {joint} sole is {sole} m off the flat lawn she is standing on"
        );
    }
}

//! Phase 63: lens flares, crowds drawn from vertex animation textures, and a game's own post
//! effects, in the engine.
//!
//! The playground's crowd plays and cheers and its dusk deepens in a headless run, with no
//! renderer at all, and the run's report keeps the crowd. With a renderer, a crowd section is
//! drawn in one instanced draw, a light's flare section reaches its entity (its `*.flare.ron`
//! read), and a scene's post effects reach the renderer, their parameters set by name. A member
//! that cannot be drawn leaves the others their motion; a crowd with a `lod` section is drawn by
//! distance bands with an impostor far away (Phase 67c); and models with an `impostor` section
//! share one bake (Phase 51g).

mod support;

use std::path::{Path, PathBuf};

use ackee_engine::game::{GameAssets, clear_scene, spawn_scene};
use ackee_engine::prelude::*;
use ackee_engine::render::RenderError;
use ackee_engine::render_extras::{
    PostEffects, VatCrowd, activate_vat_crowds, draw_vat_crowds, post_parameter,
    set_post_parameter, step_vat_crowds,
};
use ackee_engine::scene::format::SceneFile;

fn headless_renderer() -> Option<Renderer> {
    match pollster::block_on(Renderer::headless(96, 64)) {
        Ok(renderer) => Some(renderer),
        Err(RenderError::NoAdapter(e)) if std::env::var_os("ACKEE_REQUIRE_GPU").is_none() => {
            eprintln!("skipping GPU test: no adapter available ({e})");
            None
        }
        Err(e) => panic!("failed to create headless renderer: {e}"),
    }
}

const SCENE: &str = r#"(
    environment: (post_effects: ["tint.post.ron"]),
    entities: [
        (
            name: Some("Camera"),
            transform: (translation: (0.0, 2.0, 8.0), look_at: Some((0.0, 1.0, 0.0))),
            camera: Some((clear_color: (0.2, 0.3, 0.4, 1.0))),
        ),
        (
            name: Some("Sun"),
            transform: (rotation: (-50.0, 20.0, 0.0)),
            directional_light: Some((intensity: 1.0)),
            lens_flare: Some((intensity: 0.5)),
        ),
        (
            name: Some("Crowd"),
            vat_crowd: Some((vat: "robots.vat.ron", grid: Some((columns: 3, rows: 2, spacing: 1.5, clip: "Walk")))),
        ),
    ],
)"#;

const TINT: &str = r#"(
    stage: BeforeTonemap,
    shader: "tint.wgsl",
    parameters: [("tint", (1.0, 1.0, 1.0, 1.0)), ("amount", 0.5)],
)"#;

const TINT_WGSL: &str = "fn effect(input: PostInput) -> vec4<f32> {
    return vec4<f32>(mix(input.color.rgb, input.color.rgb * params.values[0].rgb, params.values[1].x), input.color.a);
}";

/// The scene's files in a scratch directory of its own, so tests running at once do not
/// rewrite each other's.
fn assets_in(name: &str) -> PathBuf {
    let dir = support::scratch("render_extras", name);
    let models = dir.join("models");
    std::fs::create_dir_all(&models).unwrap();
    std::fs::copy(
        support::root().join("samples/ragdoll_playground_assets/models/robot.gltf"),
        models.join("robot.gltf"),
    )
    .unwrap();
    std::fs::copy(
        support::root().join("samples/ragdoll_playground_assets/robots.vat.ron"),
        dir.join("robots.vat.ron"),
    )
    .unwrap();
    std::fs::write(dir.join("tint.post.ron"), TINT).unwrap();
    std::fs::write(dir.join("tint.wgsl"), TINT_WGSL).unwrap();
    dir
}

fn load(world: &mut World, dir: &Path) {
    clear_scene(world);
    world.insert_resource(GameAssets {
        root: dir.to_owned(),
        scene: dir.join("scene.ron"),
        save_dir: dir.join("saves"),
    });
    let file = SceneFile::parse(SCENE, &dir.join("scene.ron")).expect("the scene parses");
    spawn_scene(world, &file, dir).expect("the scene spawns");
    ackee_engine::scene::hierarchy::propagate_transforms(world);
}

/// The playground's crowd of twelve robots plays in a headless run: they cheer on cue and the
/// dusk effect's strength is set, with no renderer to draw either; the report keeps the crowd.
#[test]
fn the_playground_crowd_cheers_without_a_renderer() {
    let assets = support::root().join("samples/ragdoll_playground_assets");
    let run = || {
        support::simulate(
            &support::rust_module("ragdoll_playground_rust"),
            &assets,
            ackee_engine::platform::InputRecording::load(&assets.join("replays/play.ron")).unwrap(),
            300,
            &support::scratch("render_extras", "playground"),
        )
    };
    let report = run();
    assert_eq!(
        report.globals["crowd_members"], 12.0,
        "{:?}",
        report.globals
    );
    assert_eq!(report.globals["dusk"], 60.0, "{:?}", report.globals);
    assert!(report.crowds.contains_key("Crowd"));
    assert!(
        report.to_json().contains("\"crowds\""),
        "the crowd is in the report"
    );
    assert_eq!(run().crowds, report.crowds, "the same members every run");
}

/// A crowd section loads its asset, baked from the model as the scene arrives, and places its
/// grid; its members play on by the step, the same for the same steps.
#[test]
fn a_crowd_bakes_and_plays_on_by_the_step() {
    let dir = assets_in("a_crowd_bakes_and_plays_on_by_the_step");
    let mut world = World::new();
    load(&mut world, &dir);
    activate_vat_crowds(&mut world);
    let crowd = support::named(&world, "Crowd");
    let first = world.get::<VatCrowd>(crowd).expect("a crowd").clone();
    assert_eq!(first.members.len(), 6);
    assert_eq!(first.asset.clips.len(), 3);
    let walk = first.clip_index("Walk").unwrap();
    assert!(first.members.iter().all(|m| m.clip == walk));
    for _ in 0..30 {
        step_vat_crowds(&mut world);
    }
    let after = world.get::<VatCrowd>(crowd).unwrap();
    let played = after.members[0].time - first.members[0].time;
    assert!((played - 0.5).abs() < 1e-3, "{played}");
    // And a second world does the same to the bit.
    let mut again = World::new();
    load(&mut again, &dir);
    activate_vat_crowds(&mut again);
    for _ in 0..30 {
        step_vat_crowds(&mut again);
    }
    let crowd_again = support::named(&again, "Crowd");
    assert_eq!(
        again.get::<VatCrowd>(crowd_again).unwrap().hash(),
        after.hash()
    );
    // Gameplay's names reach the members.
    assert!(ackee_engine::render_extras::play(
        &mut world, crowd, 2, "Wave", 0.25, 2.0
    ));
    assert!(!ackee_engine::render_extras::play(
        &mut world, crowd, 2, "Dance", 0.0, 1.0
    ));
    assert!(!ackee_engine::render_extras::play(
        &mut world, crowd, 9, "Wave", 0.0, 1.0
    ));
    let member = world.get::<VatCrowd>(crowd).unwrap().members[2];
    assert_eq!((member.time, member.speed), (0.25, 2.0));
}

/// With a renderer the crowd is one instanced draw, the sun carries its flare, and the scene's
/// post effect is in the renderer with its parameters, set by name.
#[test]
fn crowds_flares_and_effects_reach_the_renderer() {
    let Some(renderer) = headless_renderer() else {
        return;
    };
    let dir = assets_in("crowds_flares_and_effects_reach_the_renderer");
    let mut world = World::new();
    ackee_engine::render::insert_renderer(&mut world, renderer);
    load(&mut world, &dir);
    activate_vat_crowds(&mut world);
    draw_vat_crowds(&mut world);
    let sun = support::named(&world, "Sun");
    let flare = world
        .get::<ackee_engine::render::LensFlare>(sun)
        .expect("a flare");
    assert_eq!(flare.intensity, 0.5);
    let mut renderer = world.remove_resource::<Renderer>().unwrap();
    let effect = renderer.post_effect("tint").expect("the scene's effect");
    assert_eq!(effect.parameters, [[1.0; 4], [0.5, 0.0, 0.0, 0.0]]);
    renderer.render_world(&world).unwrap();
    let stats = renderer.stats();
    world.insert_resource(renderer);
    assert_eq!(stats.vat_draws, 1);
    assert_eq!(stats.vat_instances, 6);
    // A parameter by name, in the game's copy and the renderer's.
    assert!(set_post_parameter(
        &mut world,
        "tint",
        "amount",
        [1.0, 0.0, 0.0, 0.0]
    ));
    assert!(!set_post_parameter(&mut world, "tint", "colour", [1.0; 4]));
    assert!(!set_post_parameter(&mut world, "shade", "amount", [1.0; 4]));
    assert_eq!(
        post_parameter(&world, "tint", "amount"),
        Some([1.0, 0.0, 0.0, 0.0])
    );
    assert_eq!(
        world
            .resource::<Renderer>()
            .unwrap()
            .post_effect_parameter("tint", 1),
        Some([1.0, 0.0, 0.0, 0.0])
    );
    // A scene without effects takes the last scene's away.
    clear_scene(&mut world);
    ackee_engine::game::apply_environment(&mut world, Default::default());
    assert!(
        world
            .resource::<Renderer>()
            .unwrap()
            .post_effect("tint")
            .is_none()
    );
    assert!(world.resource::<PostEffects>().unwrap().effects.is_empty());
}

/// A scene of its own in `dir`: a camera at the origin looking down -Z, the sun, and
/// `entities` after them.
fn spawn_own(world: &mut World, dir: &Path, entities: &str) {
    clear_scene(world);
    world.insert_resource(GameAssets {
        root: dir.to_owned(),
        scene: dir.join("scene.ron"),
        save_dir: dir.join("saves"),
    });
    let text = format!(
        r#"(entities: [
            (
                name: Some("Camera"),
                transform: (translation: (0.0, 1.5, 0.0), look_at: Some((0.0, 1.5, -10.0))),
                camera: Some(()),
            ),
            (
                name: Some("Sun"),
                transform: (rotation: (-50.0, 20.0, 0.0)),
                directional_light: Some((intensity: 1.0)),
            ),
            {entities}
        ])"#
    );
    let file = SceneFile::parse(&text, &dir.join("scene.ron")).expect("the scene parses");
    spawn_scene(world, &file, dir).expect("the scene spawns");
    ackee_engine::scene::hierarchy::propagate_transforms(world);
}

/// A flare section that names a `*.flare.ron` reads it: the ghosts, halo and glow the file
/// says, at the section's intensity. One that names a file that is not there is left out with
/// a warning, and the light is still there.
#[test]
fn a_flare_section_loads_its_flare_file() {
    let dir = assets_in("a_flare_section_loads_its_flare_file");
    std::fs::write(
        dir.join("sun.flare.ron"),
        "(intensity: 0.8, ghosts: [(offset: 0.4, size: 0.02), (offset: 1.4), (offset: 1.9)], \
         halo_radius: 0.3, glow_size: 0.05)",
    )
    .unwrap();
    let mut world = World::new();
    spawn_own(
        &mut world,
        &dir,
        r#"(
            name: Some("Lamp"),
            point_light: Some((intensity: 4.0)),
            lens_flare: Some((flare: Some("sun.flare.ron"), intensity: 2.0)),
        ),
        (
            name: Some("Missing"),
            point_light: Some((intensity: 4.0)),
            lens_flare: Some((flare: Some("nowhere.flare.ron"))),
        ),"#,
    );
    let lamp = support::named(&world, "Lamp");
    let flare = world
        .get::<ackee_engine::render::LensFlare>(lamp)
        .expect("the lamp flares");
    assert_eq!(flare.intensity, 2.0);
    assert_eq!(flare.flare.intensity, 0.8);
    assert_eq!(flare.flare.ghosts.len(), 3);
    assert_eq!(flare.flare.ghosts[0].size, 0.02);
    assert_eq!(flare.flare.halo_radius, 0.3);
    let missing = support::named(&world, "Missing");
    assert!(
        world
            .get::<ackee_engine::render::LensFlare>(missing)
            .is_none()
    );
    assert!(
        world
            .get::<ackee_engine::render::PointLight>(missing)
            .is_some()
    );
    // And `load_flare` says what was wrong.
    let error = ackee_engine::render_extras::load_flare(
        &dir,
        &ackee_engine::scene::render_extras::LensFlareDesc {
            flare: Some("nowhere.flare.ron".into()),
            ..Default::default()
        },
    )
    .unwrap_err();
    assert!(error.contains("nowhere.flare.ron"), "{error}");
}

/// Phase 63's crowd bug: a member whose clip is missing is not drawn, and leaves every other
/// member its own last placement for its motion, rather than the next member taking it.
#[test]
fn a_member_without_its_clip_leaves_the_others_their_motion() {
    let Some(renderer) = headless_renderer() else {
        return;
    };
    let dir = assets_in("a_member_without_its_clip_leaves_the_others_their_motion");
    let mut world = World::new();
    ackee_engine::render::insert_renderer(&mut world, renderer);
    spawn_own(
        &mut world,
        &dir,
        r#"(
            name: Some("Crowd"),
            transform: (translation: (0.0, 0.0, -8.0)),
            vat_crowd: Some((vat: "robots.vat.ron", grid: Some((columns: 3, rows: 1, spacing: 2.0, clip: "Walk")))),
        ),"#,
    );
    activate_vat_crowds(&mut world);
    let crowd = support::named(&world, "Crowd");
    // The middle member's clip is gone.
    world.get_mut::<VatCrowd>(crowd).unwrap().members[1].clip = 99;
    draw_vat_crowds(&mut world);
    let first = world
        .get::<ackee_engine::render::VatRenderer>(crowd)
        .unwrap()
        .instances
        .clone();
    assert_eq!(first.len(), 2, "the member without its clip is not drawn");
    // Everyone steps a metre to the right.
    for member in &mut world.get_mut::<VatCrowd>(crowd).unwrap().members {
        member.position.x += 1.0;
    }
    draw_vat_crowds(&mut world);
    let second = world
        .get::<ackee_engine::render::VatRenderer>(crowd)
        .unwrap()
        .instances
        .clone();
    assert_eq!(second.len(), 2);
    for (now, before) in second.iter().zip(first.iter()) {
        // Each drawn member's last placement is its own, a metre to its left.
        assert_eq!(now.previous_placement, before.placement);
        assert!((now.placement[0] - before.placement[0] - 1.0).abs() < 1e-5);
    }
    // The member comes back: it has no history to move from, so it stands still this frame,
    // and the third keeps its own.
    let walk = world
        .get::<VatCrowd>(crowd)
        .unwrap()
        .clip_index("Walk")
        .unwrap();
    world.get_mut::<VatCrowd>(crowd).unwrap().members[1].clip = walk;
    draw_vat_crowds(&mut world);
    let third = world
        .get::<ackee_engine::render::VatRenderer>(crowd)
        .unwrap()
        .instances
        .clone();
    assert_eq!(third.len(), 3);
    assert_eq!(third[1].previous_placement, third[1].placement);
    assert_eq!(third[2].previous_placement, second[1].placement);
}

/// Phase 67c: a crowd with a `lod` section is drawn by bands. Behind the camera and past the
/// cull distance nobody is drawn; near members play every frame, blended; farther ones hold a
/// frame for two or four of the clip's; past the impostor's distance members are the
/// impostor's, and through its fade both. The same frame drawn twice is drawn the same.
#[test]
fn a_crowd_is_drawn_by_distance_bands() {
    let Some(renderer) = headless_renderer() else {
        return;
    };
    let dir = assets_in("a_crowd_is_drawn_by_distance_bands");
    let mut world = World::new();
    ackee_engine::render::insert_renderer(&mut world, renderer);
    // A 9 x 30 grid three metres apart, centred 45 m ahead: from 0 to 90 m away, some behind.
    spawn_own(
        &mut world,
        &dir,
        r#"(
            name: Some("Crowd"),
            transform: (translation: (0.0, 0.0, -42.0)),
            vat_crowd: Some((
                vat: "robots.vat.ron",
                grid: Some((columns: 9, rows: 30, spacing: 3.0, clip: "Walk")),
                lod: Some((near: 15.0, mid: 30.0, cull_distance: 75.0,
                    impostor: Some((distance: 40.0, fade: 5.0, frames: 4, resolution: 32)))),
            )),
        ),"#,
    );
    activate_vat_crowds(&mut world);
    let crowd = support::named(&world, "Crowd");
    draw_vat_crowds(&mut world);
    draw_vat_crowds(&mut world);
    let drawn = world
        .get::<ackee_engine::render::VatRenderer>(crowd)
        .unwrap()
        .clone();
    let members = world.get::<VatCrowd>(crowd).unwrap().members.clone();
    let asset = world.get::<VatCrowd>(crowd).unwrap().asset.clone();
    let camera = Vec3::new(0.0, 1.5, 0.0);
    let origin = Vec3::new(0.0, 0.0, -42.0);
    let distance =
        |m: &ackee_engine::render_extras::VatMember| (origin + m.position).distance(camera);
    // Nobody past 75 m, nobody behind, the VAT short of 46 m, the impostor past 39 m.
    let far = drawn.impostor.as_ref().expect("the crowd has its impostor");
    assert!(!drawn.instances.is_empty() && !far.instances.is_empty());
    for instance in drawn.instances.iter() {
        let d = instance.position().distance(camera);
        assert!(d < 46.0, "{d}");
        assert!(instance.position().z < camera.z, "nobody behind");
    }
    for instance in far.instances.iter() {
        let d = instance.position().distance(camera);
        assert!((39.0..=75.0).contains(&d), "{d}");
    }
    let in_view = |m: &&ackee_engine::render_extras::VatMember| (origin + m.position).z < -1.0;
    let expected_vat = members
        .iter()
        .filter(in_view)
        .filter(|m| distance(m) < 46.0)
        .count();
    assert!(drawn.instances.len() <= expected_vat && drawn.instances.len() + 30 >= expected_vat);
    // Each band's frames: blended near, held to every second or fourth baked frame beyond.
    for instance in drawn.instances.iter() {
        let d = instance.position().distance(camera);
        let [a, b, t, _] = instance.frames;
        let clip = asset
            .clips
            .iter()
            .find(|c| (c.start..c.start + c.frames).contains(&(a as u32)))
            .unwrap();
        let local = a as u32 - clip.start;
        if d >= 30.0 {
            assert!(
                local.is_multiple_of(4) && a == b && t == 0.0,
                "{d}: {:?}",
                instance.frames
            );
        } else if d >= 15.0 {
            assert!(
                local.is_multiple_of(2) && a == b && t == 0.0,
                "{d}: {:?}",
                instance.frames
            );
        }
    }
    // The same frame again is the same.
    draw_vat_crowds(&mut world);
    let again = world
        .get::<ackee_engine::render::VatRenderer>(crowd)
        .unwrap()
        .clone();
    assert_eq!(
        again
            .instances
            .iter()
            .map(|i| i.placement)
            .collect::<Vec<_>>(),
        drawn
            .instances
            .iter()
            .map(|i| i.placement)
            .collect::<Vec<_>>()
    );
    // And it draws: the impostor baked on the first frame, the bands the next.
    let mut renderer = world.remove_resource::<Renderer>().unwrap();
    renderer.render_world(&world).unwrap();
    renderer.render_world(&world).unwrap();
    let stats = renderer.stats();
    assert!(stats.impostor_instances > 0, "{stats:?}");
    assert!(stats.vat_instances > 0, "{stats:?}");
    assert!((stats.vat_instances as usize) < members.len(), "{stats:?}");
}

/// Phase 51g: an `impostor` section on a model bakes its impostor once the model is in, shares
/// it with every entity drawing the same model alike, and gives it back with the last of them.
#[test]
fn models_with_an_impostor_section_share_one_bake() {
    let Some(renderer) = headless_renderer() else {
        return;
    };
    let dir = assets_in("models_with_an_impostor_section_share_one_bake");
    let mut world = World::new();
    ackee_engine::render::insert_renderer(&mut world, renderer);
    spawn_own(
        &mut world,
        &dir,
        r#"(
            name: Some("Near"),
            transform: (translation: (0.0, 0.0, -5.0)),
            mesh: Some(Cube),
            impostor: Some((distance: 20.0, fade: 4.0, frames: 4, resolution: 32)),
        ),
        (
            name: Some("Far"),
            transform: (translation: (2.0, 0.0, -60.0)),
            mesh: Some(Cube),
            impostor: Some((distance: 20.0, fade: 4.0, frames: 4, resolution: 32)),
        ),
        (
            name: Some("Other"),
            transform: (translation: (-2.0, 0.0, -60.0)),
            mesh: Some(Cube),
            impostor: Some((distance: 20.0, fade: 4.0, frames: 8, resolution: 32)),
        ),"#,
    );
    ackee_engine::impostors::bake_pending(&mut world);
    let near = support::named(&world, "Near");
    let far = support::named(&world, "Far");
    let other = support::named(&world, "Other");
    let impostor = |e| {
        world
            .get::<ackee_engine::render::MeshImpostor>(e)
            .copied()
            .expect("an impostor")
    };
    assert_eq!(impostor(near).impostor, impostor(far).impostor);
    assert_ne!(impostor(near).impostor, impostor(other).impostor);
    assert_eq!(impostor(far).distance, 20.0);
    assert_eq!(
        world
            .resource::<ackee_engine::impostors::ImpostorLibrary>()
            .unwrap()
            .len(),
        2
    );
    let mut renderer = world.remove_resource::<Renderer>().unwrap();
    renderer.render_world(&world).unwrap();
    renderer.render_world(&world).unwrap();
    assert_eq!(renderer.stats().impostor_instances, 2);
    world.insert_resource(renderer);
    // The last of a bake's users gives it back.
    ackee_engine::game::despawn_entity(&mut world, other);
    assert_eq!(
        world
            .resource::<ackee_engine::impostors::ImpostorLibrary>()
            .unwrap()
            .len(),
        1
    );
    ackee_engine::game::despawn_entity(&mut world, near);
    ackee_engine::game::despawn_entity(&mut world, far);
    assert!(
        world
            .resource::<ackee_engine::impostors::ImpostorLibrary>()
            .unwrap()
            .is_empty()
    );
}

/// Phase 51g's scattered props: a prop placed from a prefab takes its impostor from the prefab,
/// and one placed by a scatter layer that asks for one (`place_scatter_props` writes it on the
/// prop) from that, over a prefab that has none.
#[test]
fn scattered_props_take_their_impostor_from_the_prefab_or_the_layer() {
    let Some(renderer) = headless_renderer() else {
        return;
    };
    let dir = assets_in("scattered_props_take_their_impostor_from_the_prefab_or_the_layer");
    std::fs::create_dir_all(dir.join("prefabs")).unwrap();
    std::fs::write(
        dir.join("prefabs/rock.ron"),
        "(mesh: Some(Sphere), impostor: Some((distance: 30.0, fade: 5.0, frames: 4, resolution: 32)))",
    )
    .unwrap();
    std::fs::write(dir.join("prefabs/stump.ron"), "(mesh: Some(Cube))").unwrap();
    let mut world = World::new();
    ackee_engine::render::insert_renderer(&mut world, renderer);
    spawn_own(
        &mut world,
        &dir,
        r#"(
            name: Some("Rock"),
            prefab: Some("prefabs/rock.ron"),
            transform: (translation: (0.0, 0.0, -50.0)),
        ),
        (
            name: Some("Stump"),
            prefab: Some("prefabs/stump.ron"),
            transform: (translation: (3.0, 0.0, -50.0)),
            impostor: Some((distance: 40.0, fade: 2.0, frames: 4, resolution: 32)),
        ),
        (
            name: Some("Plain"),
            prefab: Some("prefabs/stump.ron"),
            transform: (translation: (-3.0, 0.0, -50.0)),
        ),"#,
    );
    ackee_engine::impostors::bake_pending(&mut world);
    let impostor = |name: &str| {
        world
            .get::<ackee_engine::render::MeshImpostor>(support::named(&world, name))
            .copied()
    };
    assert_eq!(impostor("Rock").map(|i| i.distance), Some(30.0));
    assert_eq!(impostor("Stump").map(|i| i.distance), Some(40.0));
    assert_eq!(impostor("Plain"), None);
}

/// ABI 1.49 through the engine's bridge: a crowd's distance bands read (none for a crowd whose
/// scene gave none, which plays every frame at any distance) and set, without asking for an
/// impostor; an entity's impostor set as a scene section waiting for its bake, replaced, and
/// cleared.
#[test]
fn gameplay_sets_a_crowds_bands_and_an_entitys_impostor() {
    use ackee_engine::impostors::PendingImpostor;
    use ackee_engine::render_extras_api::EngineRenderExtras;
    use ackee_script_host::RenderExtrasApi;
    let dir = assets_in("abi_1_49");
    let mut world = World::new();
    load(&mut world, &dir);
    activate_vat_crowds(&mut world);
    let crowd = support::named(&world, "Crowd");
    let camera = support::named(&world, "Camera");
    let bridge = EngineRenderExtras;
    assert_eq!(
        bridge.crowd_bands(&world, crowd),
        Some([f32::MAX, f32::MAX, 0.0])
    );
    assert_eq!(bridge.crowd_bands(&world, camera), None);
    assert!(bridge.set_crowd_bands(&mut world, crowd, [10.0, 40.0, 200.0]));
    assert!(!bridge.set_crowd_bands(&mut world, camera, [10.0, 40.0, 200.0]));
    assert_eq!(bridge.crowd_bands(&world, crowd), Some([10.0, 40.0, 200.0]));
    let lod = world.get::<VatCrowd>(crowd).unwrap().lod.clone().unwrap();
    assert!(lod.impostor.is_none(), "bands alone bake no impostor");

    let sun = support::named(&world, "Sun");
    let desc = ackee_engine::scene::render_extras::ImpostorDesc {
        distance: 30.0,
        ..Default::default()
    };
    assert!(bridge.set_impostor(&mut world, sun, desc));
    assert_eq!(
        world.get::<PendingImpostor>(sun),
        Some(&PendingImpostor(desc))
    );
    let replaced = ackee_engine::scene::render_extras::ImpostorDesc {
        distance: 80.0,
        hemisphere: false,
        ..Default::default()
    };
    assert!(bridge.set_impostor(&mut world, sun, replaced));
    assert_eq!(world.get::<PendingImpostor>(sun).unwrap().0, replaced);
    assert!(bridge.clear_impostor(&mut world, sun));
    assert!(world.get::<PendingImpostor>(sun).is_none());
    assert!(!bridge.clear_impostor(&mut world, sun), "it has none now");
    assert!(world.despawn(camera));
    assert!(
        !bridge.set_impostor(&mut world, camera, desc),
        "a dead entity"
    );
}

/// Phase 57f: with `ImpostorBaking`, a model's impostor is baked through the tool jobs from
/// its file (on the CPU here, the reference) and given to the renderer as an atlas: the atlas
/// the renderer holds is the job's to the byte, shared as a drawn bake is, and it draws.
#[test]
fn a_models_impostor_bakes_through_the_tool_jobs() {
    let Some(renderer) = headless_renderer() else {
        return;
    };
    let dir = assets_in("a_models_impostor_bakes_through_the_tool_jobs");
    // A static, textured model (a skinned one draws through its animator, not here).
    std::fs::copy(
        support::root().join("samples/demo_assets/models/cube.gltf"),
        dir.join("models/cube.gltf"),
    )
    .unwrap();
    let mut world = World::new();
    ackee_engine::render::insert_renderer(&mut world, renderer);
    world.insert_resource(ackee_engine::impostors::ImpostorBaking {
        device: ackee_gpu_jobs::ToolDevice::Cpu,
        verify: false,
    });
    spawn_own(
        &mut world,
        &dir,
        r#"(
            name: Some("Near"),
            transform: (translation: (0.0, 0.0, -5.0)),
            mesh: Some(Gltf("models/cube.gltf")),
            impostor: Some((distance: 20.0, fade: 4.0, frames: 4, resolution: 32)),
        ),
        (
            name: Some("Far"),
            transform: (translation: (2.0, 0.0, -60.0)),
            mesh: Some(Gltf("models/cube.gltf")),
            impostor: Some((distance: 20.0, fade: 4.0, frames: 4, resolution: 32)),
        ),"#,
    );
    ackee_engine::impostors::bake_pending(&mut world);
    let near = support::named(&world, "Near");
    let far = support::named(&world, "Far");
    let impostor = |e| {
        world
            .get::<ackee_engine::render::MeshImpostor>(e)
            .copied()
            .expect("an impostor")
    };
    assert_eq!(impostor(near).impostor, impostor(far).impostor);
    let model = ackee_engine::asset::load_gltf(dir.join("models/cube.gltf")).unwrap();
    let job = ackee_bake::impostor::bake_impostor(
        &ackee_bake::impostor::ImpostorSource::from_model(&model),
        ackee_bake::impostor::ImpostorLayout {
            frames: 4,
            resolution: 32,
            hemisphere: true,
        },
    );
    assert!(job.covered() > 0);
    let handle = impostor(far).impostor;
    let mut renderer = world.remove_resource::<Renderer>().unwrap();
    renderer.render_world(&world).unwrap();
    renderer.render_world(&world).unwrap();
    let [albedo, normal_depth] = renderer.read_impostor_atlas(handle).unwrap();
    assert!(albedo.rgba8 == job.albedo && normal_depth.rgba8 == job.normal_depth);
    assert_eq!(renderer.stats().impostor_instances, 1);
}

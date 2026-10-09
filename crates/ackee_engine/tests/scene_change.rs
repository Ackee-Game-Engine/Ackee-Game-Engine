//! Phase 43d: loading screens, in a real headless run.
//!
//! A scene changes to one with several models in it. A stand-in for a gameplay module draws a
//! loading screen with the change's progress whenever a change is in progress, and what the UI
//! holds at the end of each frame is recorded. With every I/O job held up and preloads left to
//! run in the background, as a wall-clock game does, the load spans many frames: the screen is
//! up on every one of them, the old scene is there until the swap, and the progress never goes
//! back. No GPU.

use std::path::{Path, PathBuf};
use std::time::Duration;

use ackee_engine::game::{GameAssets, GamePlugin, labels};
use ackee_engine::preload::BackgroundPreloads;
use ackee_engine::prelude::*;
use ackee_engine::scene::Name;
use ackee_engine::scene::ui::{TextAlign, UiCanvas, UiCommand};
use ackee_engine::schedule::{Stage, system};
use ackee_engine::{App, Simulation, scene_change};

/// Three times as many as the I/O pool's most workers (four): each model is a job of its own,
/// and with no more models than workers they are all decoded at once, so the bar would go from
/// nothing to full in one frame on a machine with four cores or more.
const MODELS: usize = 12;

fn assets(name: &str) -> PathBuf {
    let repository = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir = repository
        .join("target/ackee-test-scratch/scene_change")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("models")).unwrap();
    std::fs::create_dir_all(dir.join("saves")).unwrap();
    let mut entities = String::new();
    for i in 0..MODELS {
        std::fs::copy(
            repository.join("samples/demo_assets/models/robot.gltf"),
            dir.join(format!("models/robot{i}.gltf")),
        )
        .unwrap();
        entities += &format!(
            r#"(name: Some("Robot {i}"), transform: (translation: ({i}.0, 0.0, 0.0)),
                mesh: Some(Gltf("models/robot{i}.gltf"))),"#
        );
    }
    std::fs::write(
        dir.join("level.ron"),
        r#"(entities: [(name: Some("Old camera"), camera: Some(()))])"#,
    )
    .unwrap();
    std::fs::write(
        dir.join("next.ron"),
        format!(r#"(entities: [(name: Some("New camera"), camera: Some(())), {entities}])"#),
    )
    .unwrap();
    dir
}

/// The text the stand-in screen writes, with the progress in it.
const SCREEN: &str = "Loading";

fn run(dir: &Path, background: bool) -> Simulation {
    let mut app = App::new();
    app.add_plugin(GamePlugin {
        assets: GameAssets {
            root: dir.to_owned(),
            scene: dir.join("level.ron"),
            save_dir: dir.join("saves"),
        },
        input_map: None,
        audio_output: false,
        hot_reload: false,
        physics_layers: Default::default(),
        net: Default::default(),
    });
    // What a module's loading screen does: a bar and a line of text, while a change is on.
    app.add_system_to(
        Stage::Update,
        system(|world: &mut World| {
            let Some(progress) = scene_change::progress(world) else {
                return;
            };
            if world.resource::<UiCanvas>().is_none() {
                world.insert_resource(UiCanvas::default());
            }
            let canvas = world.resource_mut::<UiCanvas>().unwrap();
            canvas.rect([100.0, 500.0, 400.0 * progress, 20.0], [1.0; 4]);
            canvas.text(
                [100.0, 470.0],
                24.0,
                [1.0; 4],
                TextAlign::Left,
                format!("{SCREEN} {progress:.3}"),
            );
        })
        .after(labels::SCENE_CHANGE)
        .before(labels::ENGINE_REQUESTS),
    );
    // What the frame would draw: the UI at the end of the frame, before it is cleared.
    app.add_system_to(
        Stage::PostUpdate,
        system(|world: &mut World| {
            let drew = world.resource::<UiCanvas>().is_some_and(|canvas| {
                canvas.commands.iter().any(
                    |command| matches!(command, UiCommand::Text { text, .. } if text.starts_with(SCREEN)),
                )
            });
            world.insert_resource(Drew(drew));
        }),
    );
    let mut sim = app.into_simulation().expect("the scene starts");
    if background {
        sim.world_mut().insert_resource(BackgroundPreloads);
    }
    sim
}

struct Drew(bool);

fn has(world: &World, name: &str) -> bool {
    world.query_ref::<&Name>().any(|n| n.0 == name)
}

/// One frame of the change: whether the screen drew, the progress after the frame (`None`
/// once it is over), and which scene the world holds.
#[derive(Debug, Clone, PartialEq)]
struct Frame {
    drew: bool,
    progress: Option<f32>,
    old: bool,
    new: bool,
}

/// Steps from the frame the change is asked for in until the new scene is in, and one more.
///
/// Bounded by the clock rather than by a number of frames: a headless frame takes a fraction of
/// a millisecond and the load is on the I/O workers' clock, so on a busy machine a slow-disk
/// load can take many thousands of frames.
fn change(sim: &mut Simulation) -> Vec<Frame> {
    sim.step().unwrap();
    scene_change::change_scene(sim.world_mut(), "next.ron");
    let mut frames = Vec::new();
    let deadline = std::time::Instant::now() + Duration::from_secs(120);
    while std::time::Instant::now() < deadline {
        sim.step().unwrap();
        let world = sim.world();
        frames.push(Frame {
            drew: world.resource::<Drew>().is_some_and(|d| d.0),
            progress: scene_change::progress(world),
            old: has(world, "Old camera"),
            new: has(world, "New camera"),
        });
        if frames.len() > 1 && frames[frames.len() - 2].new {
            return frames;
        }
    }
    panic!("the scene never changed: {:?}", frames.last());
}

fn check(frames: &[Frame]) {
    let (after, load) = frames.split_last().unwrap();
    // The screen is up on every frame of the load, the last of which is the swap.
    assert!(load.iter().all(|f| f.drew), "{load:?}");
    let (swap, before) = load.split_last().unwrap();
    assert!(
        before.iter().all(|f| f.old && !f.new),
        "the old scene runs on: {before:?}"
    );
    assert!(
        swap.new && !swap.old,
        "replaced at the end of the last frame: {swap:?}"
    );
    // The progress never goes back, and is full by the swap.
    let progress: Vec<f32> = before.iter().map(|f| f.progress.unwrap()).collect();
    assert!(progress.windows(2).all(|w| w[0] <= w[1]), "{progress:?}");
    assert!(progress.iter().all(|&p| (0.0..=1.0).contains(&p)));
    // Over after it.
    assert_eq!(
        swap.progress, None,
        "the change is over once the scene is in"
    );
    assert!(!after.drew && after.progress.is_none() && after.new);
}

#[test]
fn a_loading_screen_is_up_on_every_frame_of_a_slow_load_and_its_progress_never_goes_back() {
    ackee_engine::vfs::set_worker_delay(Duration::from_millis(30));
    let dir = assets("slow");
    let mut sim = run(&dir, true);
    let frames = change(&mut sim);
    ackee_engine::vfs::set_worker_delay(Duration::ZERO);
    check(&frames);
    assert!(
        frames.len() > 4,
        "a slow disk makes a load of many frames: {frames:?}"
    );
    let distinct: std::collections::BTreeSet<u32> = frames
        .iter()
        .filter_map(|f| f.progress.map(f32::to_bits))
        .collect();
    assert!(distinct.len() >= 3, "the bar moves along: {frames:?}");
}

#[test]
fn in_a_fixed_step_run_a_change_takes_two_frames_whatever_the_disk() {
    let dir = assets("fixed");
    let mut sim = run(&dir, false);
    let frames = change(&mut sim);
    check(&frames);
    assert_eq!(frames.len(), 3, "{frames:?}");
}

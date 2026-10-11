//! Phase 59e in a game, driven by an input replay: the player presses Talk, gameplay starts a
//! cutscene, and the cutscene's captions -- its own caption track, and `captions.ron`'s line
//! for the sound it plays -- show in the run's locale for as long as they say, then go; and a
//! screen reader listening is given them as they show.

mod support;

use std::sync::{Arc, Mutex};

use ackee_engine::accessibility::Captions;
use ackee_engine::game::{GameAssets, GamePlugin, InputReplay};
use ackee_engine::platform::{Input, InputMap, InputRecording};
use ackee_engine::prelude::*;
use ackee_engine::scene::ui::{UiCanvas, UiCommand};
use ackee_engine::schedule::{Stage, system};
use ackee_engine::screen_reader::ScreenReaderTree;

/// The replay: Space (Talk) at frame 10.
const REPLAY: &str = r#"(
    version: 2,
    events: [
        (frame: 10, key: Space, down: true),
        (frame: 12, key: Space, down: false),
    ],
)"#;

/// Ada speaks half a second in, for a second; the door's sound at two seconds is captioned by
/// `captions.ron`, for half a second.
const SEQUENCE: &str = r#"(
    length: 3.0,
    audio: [(time: 2.0, sound: "sounds/door.wav")],
    captions: [(time: 0.5, speaker: Some("Ada"), text: "line.1", seconds: 1.0)],
)"#;

/// A frame's time and the caption lines drawn in it.
type Frame = (f64, Vec<String>);

#[test]
fn a_cutscenes_captions_show_in_a_replay() {
    let dir = support::scratch("sequence_captions", "replay");
    std::fs::create_dir_all(dir.join("strings")).unwrap();
    std::fs::write(dir.join("level.ron"), "(entities: [])").unwrap();
    std::fs::write(
        dir.join("input.ron"),
        r#"(actions: {"Talk": [Key(Space)]})"#,
    )
    .unwrap();
    std::fs::write(
        dir.join("strings/en.ron"),
        r#"{"line.1": "The bridge is out.", "door": "[a door creaks]"}"#,
    )
    .unwrap();
    std::fs::write(
        dir.join("captions.ron"),
        r#"{"sounds/door.wav": (text: "door", seconds: 0.5)}"#,
    )
    .unwrap();
    std::fs::write(dir.join("talk.sequence.ron"), SEQUENCE).unwrap();
    let mut app = App::new();
    app.add_plugin(GamePlugin {
        assets: GameAssets {
            root: dir.clone(),
            scene: dir.join("level.ron"),
            save_dir: dir.join("saves"),
        },
        input_map: Some(dir.join("input.ron")),
        audio_output: false,
        hot_reload: false,
        physics_layers: Default::default(),
        net: Default::default(),
    });
    // Gameplay: Talk starts the cutscene.
    app.add_system_to(
        Stage::Update,
        system(|world: &mut World| {
            let talk = match (world.resource::<InputMap>(), world.resource::<Input>()) {
                (Some(map), Some(input)) => map.action_pressed(input, "Talk"),
                _ => false,
            };
            if talk {
                ackee_engine::sequences::play(world, "talk.sequence.ron").unwrap();
            }
        }),
    );
    // The caption lines drawn each frame, with the frame's time.
    let seen: Arc<Mutex<Vec<Frame>>> = Arc::default();
    let record = Arc::clone(&seen);
    // What a screen reader was given, which the frame before kept.
    let read: Arc<Mutex<Vec<Vec<String>>>> = Arc::default();
    let reader = Arc::clone(&read);
    app.add_system_to(
        Stage::PostUpdate,
        system(move |world: &mut World| {
            let lines = world
                .resource::<UiCanvas>()
                .map(|canvas| {
                    canvas
                        .commands
                        .iter()
                        .filter_map(|command| match command {
                            UiCommand::TextBox { text, .. } => Some(text.clone()),
                            _ => None,
                        })
                        .collect()
                })
                .unwrap_or_default();
            let now = world
                .resource::<Time>()
                .map_or(0.0, |time| time.elapsed().as_secs_f64());
            record.lock().unwrap().push((now, lines));
            if let Some(tree) = world.resource::<ScreenReaderTree>() {
                reader.lock().unwrap().push(tree.captions.clone());
            }
        }),
    );
    let replay = ron::from_str::<InputRecording>(REPLAY).unwrap();
    app.world_mut().insert_resource(InputReplay(replay));
    // A screen reader listening, as the windowed runner says when one is.
    app.world_mut().insert_resource(ScreenReaderTree::default());
    let mut game = app.into_simulation().unwrap();
    for _ in 0..300 {
        game.step().unwrap();
    }
    let seen = seen.lock().unwrap().clone();
    let first = |line: &str| {
        seen.iter()
            .position(|(_, lines)| lines.iter().any(|l| l == line))
    };
    let last = |line: &str| {
        seen.iter()
            .rposition(|(_, lines)| lines.iter().any(|l| l == line))
    };
    let ada = "Ada: The bridge is out.";
    let door = "[a door creaks]";
    let (Some(ada_from), Some(ada_to)) = (first(ada), last(ada)) else {
        panic!("Ada's caption never showed: {seen:?}");
    };
    let (Some(door_from), Some(door_to)) = (first(door), last(door)) else {
        panic!("the door's caption never showed: {seen:?}");
    };
    assert!(
        seen[..10].iter().all(|(_, lines)| lines.is_empty()),
        "nothing is captioned before Talk"
    );
    // Ada: from half a second after Talk, for a second; the door: a second and a half after
    // her, for half a second. A frame's slack either way for when the fixed tick lands.
    let shown = |from: usize, to: usize| seen[to].0 - seen[from].0;
    let started = seen[10].0;
    assert!(
        (seen[ada_from].0 - started - 0.5).abs() < 0.05,
        "Ada starts {:.3} s after Talk",
        seen[ada_from].0 - started
    );
    assert!(
        (shown(ada_from, ada_to) - 1.0).abs() < 0.05,
        "Ada shows {:.3} s",
        shown(ada_from, ada_to)
    );
    assert!(
        (seen[door_from].0 - seen[ada_from].0 - 1.5).abs() < 0.05,
        "the door starts {:.3} s after Ada",
        seen[door_from].0 - seen[ada_from].0
    );
    assert!(
        (shown(door_from, door_to) - 0.5).abs() < 0.05,
        "the door shows {:.3} s",
        shown(door_from, door_to)
    );
    assert!(seen.last().unwrap().1.is_empty(), "both gone by the end");
    let read = read.lock().unwrap().clone();
    for line in [ada, door] {
        assert!(
            read.iter()
                .any(|captions| captions.iter().any(|c| c == line)),
            "a screen reader was not given {line:?}"
        );
    }
    assert!(read.last().unwrap().is_empty());
    assert_eq!(
        game.world().resource::<Captions>().unwrap().shown,
        [ada, door],
        "each shown once"
    );
}

//! The import gallery sample (Phase 24), held to what it shows: the plinths carry the colliders
//! their import recorded, placed the way the editor places them; the ball dropped on the
//! right-hand plinth comes to rest on the hull the FBX named, at the height the FBX's
//! centimetres and Z-up axes come to once imported; and the camera and the turntables are the
//! functions of time the report says they are.
//!
//! Builds `samples/import_gallery_rust` and simulates `samples/import_gallery_assets` without a
//! GPU. `tests/parity.rs` and `ackee parity` hold the C++ half to this one, and
//! `crates/ackee_import/tests/import_gallery.rs` checks the committed models are what the
//! import pipeline makes of the committed sources.

mod support;

use std::path::PathBuf;
use std::sync::OnceLock;

use ackee_engine::game::GameReport;
use ackee_engine::platform::InputRecording;
use ackee_engine::scene::format::{EntityDesc, MeshDesc, ModelSettings, SceneFile};

/// The whole replay, at 60 Hz: ten seconds, which takes the camera out to the right and back
/// past the middle.
const FRAMES: u64 = 600;

/// The top of the plinth, in metres: the FBX's 106 centimetres, once imported.
const PLINTH_TOP: f32 = 1.06;
/// The ball's radius, in metres.
const BALL_RADIUS: f32 = 0.2;

fn assets() -> PathBuf {
    support::root().join("samples/import_gallery_assets")
}

fn report() -> &'static GameReport {
    static ONCE: OnceLock<GameReport> = OnceLock::new();
    ONCE.get_or_init(|| {
        let dir = support::scratch("import_gallery", "rust");
        let replay = InputRecording::load(&assets().join("replays/tour.ron")).unwrap();
        support::simulate(
            &support::rust_module("import_gallery_rust"),
            &assets(),
            replay,
            FRAMES,
            &dir,
        )
    })
}

fn scene() -> SceneFile {
    SceneFile::load(&assets().join("level.ron")).unwrap()
}

#[test]
fn every_plinth_carries_the_colliders_its_import_recorded() {
    let settings = ModelSettings::load_for(&assets().join("models/plinth.glb")).unwrap();
    assert!(
        !settings.colliders.is_empty(),
        "the FBX names a `UCX_` hull, so the import records a collider"
    );
    let scene = scene();
    let plinths: Vec<&EntityDesc> = scene
        .entities
        .iter()
        .filter(|e| e.mesh == Some(MeshDesc::Gltf("models/plinth.glb".into())))
        .collect();
    assert_eq!(plinths.len(), 3);
    for plinth in plinths {
        let name = plinth.name.as_deref().unwrap_or("a plinth");
        // One child per entry, at the entry's place, with the entry's shape: what the editor
        // does with `ModelSettings::colliders` when it places the model.
        let children: Vec<&EntityDesc> = plinth
            .children
            .iter()
            .filter(|c| c.collider.is_some())
            .collect();
        assert_eq!(children.len(), settings.colliders.len(), "{name}");
        for (child, recorded) in children.iter().zip(&settings.colliders) {
            let collider = child.collider.as_ref().unwrap();
            assert_eq!(collider.shape, recorded.shape, "{name}");
            assert_eq!(child.transform.translation, recorded.translation, "{name}");
            let turned = ackee_engine::prelude::Quat::from_array(recorded.rotation);
            let placed = child.transform.to_transform().rotation;
            assert!(
                placed.abs_diff_eq(turned, 1e-6),
                "{name}: {placed} {turned}"
            );
        }
    }
}

#[test]
fn the_ball_comes_to_rest_on_the_plinths_hull() {
    let report = report();
    let ball = report.positions["Material ball"];
    let plinth = report.positions["Plinth right"];
    // Dropped half a metre above the plinth's top, it lands on the hull and stays where it
    // fell: a plinth lying on its side, or one a hundred times too big, puts it somewhere else
    // entirely.
    assert!(
        (ball.y - (PLINTH_TOP + BALL_RADIUS)).abs() < 0.01,
        "the ball is at {ball}"
    );
    assert!(
        (ball.x - plinth.x).abs() < 0.01 && (ball.z - plinth.z).abs() < 0.01,
        "the ball rolled off to {ball}"
    );
}

#[test]
fn the_camera_and_the_turntables_follow_the_clock() {
    let report = report();
    assert_eq!(report.frames, FRAMES);
    // The sweep is thirty degrees either way over twenty-four seconds.
    let orbit = report.globals["orbit"];
    assert!(orbit.abs() <= 30.0, "{orbit}");
    // Ten seconds in is five twelfths of the way round the sweep's sine, on the way back.
    let expected = 30.0 * (std::f64::consts::TAU * 10.0 / 24.0).sin();
    assert!((orbit - expected).abs() < 1.0, "{orbit} against {expected}");
    let camera = report.positions["Camera"];
    let from_centre = (camera.x.powi(2) + (camera.z + 0.8).powi(2)).sqrt();
    assert!(
        (from_centre - 3.7).abs() < 1e-3,
        "the camera is at {camera}"
    );
    // Every turn is a fraction of one.
    assert!(report.globals["turn"].abs() < 1.0);
    // Nothing that is not meant to move has.
    assert_eq!(report.positions["Knot"].to_array(), [-1.7, 1.1, -0.8]);
    assert_eq!(report.positions["Vase"].to_array(), [0.0, 1.06, -0.8]);
}

#[test]
fn two_runs_write_the_same_report() {
    let dir = support::scratch("import_gallery", "again");
    let replay = InputRecording::load(&assets().join("replays/tour.ron")).unwrap();
    let again = support::simulate(
        &support::rust_module("import_gallery_rust"),
        &assets(),
        replay,
        FRAMES,
        &dir,
    );
    assert_eq!(again.to_json(), report().to_json());
}

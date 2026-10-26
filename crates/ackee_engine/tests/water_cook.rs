//! Phase 52b: the flow painted over a river lives in its `*.water.ron` and is cooked with it. A
//! packaged game reads the same painted flow the loose files give, and a broken painting fails
//! the cook rather than the game.

use std::path::PathBuf;

use ackee_engine::cook::{CookOptions, cook_to_file};
use ackee_engine::scene::water::WaterBodyDesc;
use ackee_engine::vfs;
use ackee_engine::water::load_body;
use ackee_engine::water_core::{FlowMap, Shape, WaterBody};

fn project(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/ackee-test-scratch/water_cook")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("water")).unwrap();
    std::fs::write(
        dir.join("level.ron"),
        r#"(entities: [(name: Some("Camera"), camera: Some(()))])"#,
    )
    .unwrap();
    dir
}

fn river() -> WaterBody {
    let mut body = WaterBody::parse(
        "(shape: River(points: [(0.0, 2.0, 0.0), (80.0, 1.0, 0.0)], width: 10.0), flow_speed: 2.0)",
    )
    .unwrap();
    let mut map = FlowMap::new(1.0);
    for _ in 0..6 {
        map.paint(40.0, 0.0, 4.0, [0.0, 1.5], 0.7);
    }
    body.flow_map = Some(map);
    body
}

#[test]
fn a_rivers_painted_flow_is_cooked_with_it() {
    let dir = project("painted");
    let body = river();
    std::fs::write(dir.join("water/river.water.ron"), body.to_ron()).unwrap();
    let desc = WaterBodyDesc {
        asset: "water/river.water.ron".into(),
    };
    let loose = load_body(&dir, &desc).unwrap();
    assert_eq!(loose.body, body);
    assert!(matches!(loose.body.shape, Shape::River { .. }));
    let turned = loose.body.flow(40.0, 0.0);
    assert!(turned[1] > 1.0, "the painting turns the river: {turned:?}");

    let pack_path = dir.with_extension("ackpak");
    cook_to_file(
        &CookOptions {
            root: dir.clone(),
            cache: None,
            ..Default::default()
        },
        &pack_path,
    )
    .unwrap();
    let pack = vfs::Pack::open(&pack_path).unwrap();
    assert!(pack.contains("water/river.water.ron"));
    let root = dir.with_file_name("painted_mounted");
    vfs::mount(&root, pack);
    let packed = load_body(&root, &desc);
    vfs::unmount(&root);
    let packed = packed.unwrap();
    assert_eq!(packed.body, loose.body);
    assert_eq!(
        packed.body.flow(40.0, 0.0).map(f32::to_bits),
        turned.map(f32::to_bits)
    );
}

#[test]
fn a_broken_painting_fails_the_cook() {
    let dir = project("broken");
    std::fs::write(
        dir.join("water/river.water.ron"),
        "(shape: River(points: [(0.0, 2.0, 0.0), (80.0, 1.0, 0.0)], width: 10.0), \
         flow_map: Some((cell: -1.0, cells: [])))",
    )
    .unwrap();
    let error = cook_to_file(
        &CookOptions {
            root: dir.clone(),
            cache: None,
            ..Default::default()
        },
        &dir.with_extension("ackpak"),
    )
    .unwrap_err();
    assert!(error.contains("water/river.water.ron"), "{error}");
    assert!(error.contains("flow map"), "{error}");
}

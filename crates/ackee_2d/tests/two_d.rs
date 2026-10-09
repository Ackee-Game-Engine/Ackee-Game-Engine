//! Phase 58's done-when checks for the 2D data: autotiling picks the reference tiles, a
//! skeletal clip matches its reference poses, and a map's chains and grid agree with its tiles.

use ackee_2d::autotile::{self, BLOB_MASKS, E, N, NE, NW, S, SE, SW, W};
use ackee_2d::chains;
use ackee_2d::navgrid::NavGrid;
use ackee_2d::skeleton::Skeleton;
use ackee_2d::tilemap::{TileLayer, Tilemap};
use ackee_2d::tileset::{AutotileRule, Terrain, TileCollision, TileInfo, TileSet};

fn set() -> TileSet {
    let mut set = TileSet {
        sheet: "tiles.png".into(),
        tile_size: [16, 16],
        columns: 16,
        count: 128,
        spacing: 0,
        margin: 0,
        tiles: Default::default(),
        terrains: vec![
            Terrain {
                name: "grass".into(),
                rule: AutotileRule::Blob,
                first: 0,
            },
            Terrain {
                name: "water".into(),
                rule: AutotileRule::Wang,
                first: 64,
            },
        ],
    };
    for tile in 0..47 {
        set.tiles.insert(
            tile,
            TileInfo {
                collision: TileCollision::Full,
                ..Default::default()
            },
        );
    }
    set.validate().unwrap();
    set
}

#[test]
fn painting_a_terrain_picks_the_reference_tiles() {
    let set = set();
    let mut layer = TileLayer::new("ground");
    // A 3 × 3 block, painted one cell at a time in a scattered order.
    for (x, y) in [
        (1, 1),
        (0, 0),
        (2, 2),
        (0, 2),
        (2, 0),
        (1, 0),
        (0, 1),
        (2, 1),
        (1, 2),
    ] {
        layer.paint_terrain(&set, "grass", x, y).unwrap();
    }
    let tile = |mask: u8| BLOB_MASKS.iter().position(|&m| m == mask).unwrap() as u16;
    // The reference: each cell's tile is the blob index of its reduced neighbour mask.
    assert_eq!(layer.get(1, 1), 46, "the centre is surrounded");
    assert_eq!(layer.get(0, 0), tile(E | SE | S), "top-left corner");
    assert_eq!(layer.get(1, 0), tile(E | SE | S | SW | W), "top edge");
    assert_eq!(layer.get(2, 2), tile(N | W | NW), "bottom-right corner");
    assert_eq!(layer.get(0, 1), tile(N | NE | E | SE | S), "left edge");
    // Erasing the centre turns its neighbours' inner corners.
    layer.erase(&set, 1, 1);
    assert_eq!(layer.get(1, 0), tile(E | W), "the top edge loses its south");
    assert_eq!(layer.get(0, 0), tile(E | S));
    // Every tile is the one a full re-tile chooses.
    let before = layer.clone();
    layer.retile_all(&set);
    assert_eq!(layer, before);
    // Wang: a plus sign.
    let mut water = TileLayer::new("water");
    for (x, y) in [(5, 4), (4, 5), (5, 5), (6, 5), (5, 6)] {
        water.paint_terrain(&set, "water", x, y).unwrap();
    }
    assert_eq!(water.get(5, 5), 64 + 15);
    assert_eq!(water.get(5, 4), 64 + u16::from(autotile::wang(S)));
    assert_eq!(water.get(4, 5), 64 + u16::from(autotile::wang(E)));
}

#[test]
fn a_maps_chains_and_grid_follow_its_tiles() {
    let set = set();
    let mut map = Tilemap::new("tiles.tileset.ron");
    let mut ground = TileLayer::new("ground");
    ground.collision = true;
    ground.navigation = true;
    // A floor, a wall and a floating block, on an open map.
    ground.rect((0, 9), (19, 9), 46);
    ground.rect((8, 4), (8, 8), 46);
    ground.rect((14, 3), (15, 4), 46);
    ground.rect((0, 0), (0, 0), 46);
    map.layers.push(ground);
    map.validate(&set).unwrap();
    let layer = map.layer("ground").unwrap();
    let solid = |x: i32, y: i32| *set.collision(layer.get(x, y)) == TileCollision::Full;
    let chains = chains::chains(layer.cells().map(|(x, y, _)| (x, y)), solid);
    assert_eq!(
        chains.len(),
        3,
        "floor and wall are one chain; the block and the corner two more"
    );
    let area: i64 = chains.iter().map(chains::signed_area).sum();
    assert_eq!(area, layer.cells().count() as i64);
    let grid = NavGrid::from_tilemap(&map, &set);
    assert!(!grid.is_walkable(8, 6));
    let path = grid.path((2, 8), (12, 8)).unwrap();
    assert!(
        path.iter().any(|&(x, y)| x == 8 && y < 4),
        "over the wall: {path:?}"
    );
}

/// A DragonBones file with an arm on a shoulder: the arm swings 90° over a second, and the
/// shoulder moves 10 px right.
const ARM: &str = r#"{
    "frameRate": 10,
    "name": "arm",
    "version": "5.5",
    "armature": [{
        "type": "Armature",
        "frameRate": 10,
        "name": "figure",
        "bone": [
            {"name": "root"},
            {"name": "shoulder", "parent": "root", "transform": {"x": 0, "y": -20}},
            {"name": "arm", "parent": "shoulder", "transform": {"x": 10, "y": 0}}
        ],
        "slot": [{"name": "arm_image", "parent": "arm"}],
        "skin": [{"slot": [{"name": "arm_image", "display": [{"name": "arm.png", "transform": {"x": 5}}]}]}],
        "animation": [{
            "duration": 10,
            "playTimes": 0,
            "name": "swing",
            "bone": [
                {"name": "arm", "rotateFrame": [
                    {"duration": 10, "tweenEasing": 0, "rotate": 0},
                    {"duration": 0, "rotate": -90}
                ]},
                {"name": "shoulder", "translateFrame": [
                    {"duration": 5, "x": 0, "y": 0},
                    {"duration": 5, "x": 10, "y": 0}
                ]}
            ]
        }]
    }]
}"#;

fn close(a: [f32; 2], b: [f32; 2]) -> bool {
    (a[0] - b[0]).abs() < 1e-4 && (a[1] - b[1]).abs() < 1e-4
}

#[test]
fn a_skeletal_clip_matches_its_reference_poses() {
    let skeleton = Skeleton::from_dragonbones(ARM).unwrap();
    assert_eq!(skeleton.bones.len(), 3);
    let clip = skeleton.clip("swing").unwrap();
    assert!((clip.duration - 1.0).abs() < 1e-6 && clip.looping);
    let arm = skeleton.bone("arm").unwrap();
    let at = |seconds: f32| {
        let world = skeleton.world_pose(&skeleton.local_pose(Some(clip), seconds));
        let m = world[arm];
        // Where the arm bone is, and where the end of its image's offset is.
        let tip = [m[0] * 5.0 + m[4], m[1] * 5.0 + m[5]];
        ([m[4], m[5]], tip)
    };
    // The setup: shoulder 20 px up (DragonBones' -20 y, turned up), arm 10 px right of it.
    let (origin, tip) = at(0.0);
    assert!(close(origin, [10.0, 20.0]), "{origin:?}");
    assert!(close(tip, [15.0, 20.0]), "{tip:?}");
    // Half way: the arm has turned 45° up (DragonBones' -90° is counter-clockwise on
    // screen), and the shoulder has stepped right (a held key, not tweened).
    let (origin, tip) = at(0.5);
    assert!(close(origin, [20.0, 20.0]), "{origin:?}");
    let r = std::f32::consts::FRAC_PI_4;
    assert!(
        close(tip, [20.0 + 5.0 * r.cos(), 20.0 + 5.0 * r.sin()]),
        "{tip:?}"
    );
    // Just short of the end: almost straight up.
    let (_, tip) = at(0.999);
    assert!(
        (tip[0] - 20.0).abs() < 0.02 && (tip[1] - 25.0).abs() < 0.02,
        "{tip:?}"
    );
    // A slot's image is placed on its bone.
    let world = skeleton.world_pose(&skeleton.local_pose(None, 0.0));
    let slots = skeleton.slot_transforms(&world);
    assert_eq!(slots.len(), 1);
    assert_eq!(skeleton.slots[0].image.as_deref(), Some("arm.png"));
    assert!(close([slots[0].1[4], slots[0].1[5]], [15.0, 20.0]));
}

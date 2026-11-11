//! Writes `samples/platformer_assets` (Phase 58e): a 47-tile blob ground terrain, spikes,
//! animated coins and a backdrop in one sheet, its tile set, a hero in DragonBones JSON with
//! its part images, the input map, a replay and the level with its tilemap painted by rule.
//!
//! `cargo run -p ackee_2d --example make_platformer_assets`. Everything is drawn from code,
//! so the files are the same on every run.

use std::path::{Path, PathBuf};

use ackee_2d::autotile::{BLOB_MASKS, E, N, NE, NW, S, SE, SW, W};
use ackee_2d::tilemap::{TileLayer, Tilemap};
use ackee_2d::tileset::{AutotileRule, Terrain, TileAnimation, TileCollision, TileInfo, TileSet};
use image::{Rgba, RgbaImage};

const TILE: u32 = 16;
const COLUMNS: u32 = 8;
/// Tiles 0–46 are the ground terrain; then a spike, three coin frames and the backdrop.
const SPIKE: u16 = 47;
const COIN: u16 = 48;
const BACKDROP: u16 = 51;
const COUNT: u32 = 56;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../samples/platformer_assets")
}

fn put(image: &mut RgbaImage, tile: u16, x: u32, y: u32, color: [u8; 4]) {
    let (tx, ty) = (
        u32::from(tile) % COLUMNS * TILE,
        u32::from(tile) / COLUMNS * TILE,
    );
    image.put_pixel(tx + x, ty + y, Rgba(color));
}

/// A ground tile for a blob mask: earth, a grass lip where nothing is above, and a darker
/// rim on each open side, with the inner corners notched where the diagonal is open.
fn ground(image: &mut RgbaImage, tile: u16, mask: u8) {
    for y in 0..TILE {
        for x in 0..TILE {
            // A little pattern so the earth is not flat.
            let speck = (x * 7 + y * 13) % 11 == 0;
            let mut color = if speck {
                [96, 64, 40, 255]
            } else {
                [120, 82, 50, 255]
            };
            let edge = |open: bool, d: u32| open && d < 2;
            if edge(mask & W == 0, x)
                || edge(mask & E == 0, TILE - 1 - x)
                || edge(mask & S == 0, TILE - 1 - y)
            {
                color = [78, 52, 32, 255];
            }
            let corner = |open: bool, cx: bool, cy: bool| open && cx && cy;
            if corner(
                mask & NW == 0 && mask & N != 0 && mask & W != 0,
                x < 2,
                y < 2,
            ) || corner(
                mask & NE == 0 && mask & N != 0 && mask & E != 0,
                x >= TILE - 2,
                y < 2,
            ) || corner(
                mask & SW == 0 && mask & S != 0 && mask & W != 0,
                x < 2,
                y >= TILE - 2,
            ) || corner(
                mask & SE == 0 && mask & S != 0 && mask & E != 0,
                x >= TILE - 2,
                y >= TILE - 2,
            ) {
                color = [78, 52, 32, 255];
            }
            if mask & N == 0 && y < 4 {
                color = if y == 0 {
                    [140, 210, 90, 255]
                } else {
                    [96, 170, 64, 255]
                };
            }
            put(image, tile, x, y, color);
        }
    }
}

fn sheet() -> RgbaImage {
    let rows = COUNT.div_ceil(COLUMNS);
    let mut image = RgbaImage::new(COLUMNS * TILE, rows * TILE);
    for (i, &mask) in BLOB_MASKS.iter().enumerate() {
        ground(&mut image, i as u16, mask);
    }
    // A spike: a pale triangle pointing up.
    for y in 0..TILE {
        for x in 0..TILE {
            let half = (TILE - y) / 2;
            let inside = y >= 4 && x + half >= TILE / 2 && x <= TILE / 2 + half;
            if inside {
                put(&mut image, SPIKE, x, y, [210, 210, 220, 255]);
            }
        }
    }
    // A coin turning: a disc, an ellipse, a sliver.
    for (frame, width) in [(0u16, 6.0f32), (1, 3.5), (2, 1.2)] {
        for y in 0..TILE {
            for x in 0..TILE {
                let (dx, dy) = ((x as f32 + 0.5 - 8.0) / width, (y as f32 + 0.5 - 8.0) / 6.0);
                if dx * dx + dy * dy <= 1.0 {
                    let shine = if dx < -0.3 {
                        [255, 240, 140, 255]
                    } else {
                        [240, 190, 40, 255]
                    };
                    put(&mut image, COIN + frame, x, y, shine);
                }
            }
        }
    }
    // The backdrop: a dusky brick.
    for y in 0..TILE {
        for x in 0..TILE {
            let mortar = y % 8 == 0 || (x + if y / 8 == 0 { 0 } else { 8 }) % 16 == 0;
            let color = if mortar {
                [40, 36, 56, 255]
            } else {
                [58, 52, 80, 255]
            };
            put(&mut image, BACKDROP, x, y, color);
        }
    }
    image
}

fn tileset() -> TileSet {
    let mut tiles = std::collections::BTreeMap::new();
    for tile in 0..47 {
        tiles.insert(
            tile,
            TileInfo {
                collision: TileCollision::Full,
                tags: vec!["ground".into()],
                animation: None,
            },
        );
    }
    tiles.insert(
        SPIKE,
        TileInfo {
            // Spikes are drawn over the pit and do not hold the hero up: a fall onto them ends
            // below the level, where the hero starts again.
            collision: TileCollision::None,
            tags: vec!["hurts".into()],
            animation: None,
        },
    );
    tiles.insert(
        COIN,
        TileInfo {
            collision: TileCollision::None,
            tags: vec!["coin".into()],
            animation: Some(TileAnimation {
                frames: vec![COIN, COIN + 1, COIN + 2, COIN + 1],
                fps: 8.0,
            }),
        },
    );
    TileSet {
        sheet: "tiles.png".into(),
        tile_size: [TILE, TILE],
        columns: COLUMNS,
        count: COUNT,
        spacing: 0,
        margin: 0,
        normal_sheet: None,
        tiles,
        terrains: vec![Terrain {
            name: "ground".into(),
            rule: AutotileRule::Blob,
            first: 0,
        }],
    }
}

/// The map: 64 cells across, rows 0–19 down from the map's entity.
fn tilemap(set: &TileSet) -> Tilemap {
    let mut map = Tilemap::new("tiles.tileset.ron");
    let mut back = TileLayer::new("backdrop");
    back.layer = -5;
    back.rect((0, 0), (63, 19), BACKDROP);
    let mut ground = TileLayer::new("ground");
    ground.collision = true;
    ground.navigation = true;
    let mut paint = |from: (i32, i32), to: (i32, i32)| {
        for y in from.1..=to.1 {
            for x in from.0..=to.0 {
                ground
                    .paint_terrain(set, "ground", x, y)
                    .expect("the ground terrain");
            }
        }
    };
    paint((0, 15), (24, 19)); // the start
    paint((29, 15), (63, 19)); // past the pit
    paint((10, 12), (14, 12)); // a ledge, three rows up
    paint((18, 10), (22, 10)); // a higher ledge, two more
    paint((40, 13), (41, 14)); // a wall to jump over
    paint((-1, 0), (-1, 19)); // the left edge
    paint((64, 0), (64, 19)); // the right edge
    // Spikes in the pit, and coins over the ledges.
    for x in 25..=28 {
        ground.set(x, 19, SPIKE);
    }
    let mut pickups = TileLayer::new("pickups");
    pickups.layer = 1;
    for x in [11, 12, 13, 19, 20, 21, 33, 34, 35, 44, 45, 46] {
        // Over each ledge, and along the ground where the hero's middle passes.
        let y = if (10..=14).contains(&x) {
            11
        } else if (18..=22).contains(&x) {
            9
        } else {
            14
        };
        pickups.set(x, y, COIN);
    }
    map.layers = vec![back, ground, pickups];
    map
}

fn part(name: &str, width: u32, height: u32, color: [u8; 4]) {
    let mut image = RgbaImage::new(width, height);
    for (x, y, pixel) in image.enumerate_pixels_mut() {
        let rim = x == 0 || y == 0 || x == width - 1 || y == height - 1;
        *pixel = Rgba(if rim { [30, 30, 40, 255] } else { color });
    }
    image
        .save(root().join("hero/parts").join(format!("{name}.png")))
        .unwrap();
}

/// The hero: a body, a head and an arm that swings, in DragonBones' own coordinates (y down,
/// degrees clockwise), 100 pixels a metre.
const HERO: &str = r#"{
    "frameRate": 24,
    "name": "hero",
    "version": "5.5",
    "armature": [{
        "type": "Armature",
        "frameRate": 24,
        "name": "hero",
        "bone": [
            {"name": "root"},
            {"name": "body", "parent": "root", "transform": {"y": -10}},
            {"name": "head", "parent": "body", "transform": {"y": -38}},
            {"name": "arm", "parent": "body", "transform": {"x": 6, "y": -24}}
        ],
        "slot": [
            {"name": "body", "parent": "body"},
            {"name": "head", "parent": "head"},
            {"name": "arm", "parent": "arm"}
        ],
        "skin": [{"slot": [
            {"name": "body", "display": [{"name": "body", "transform": {"y": -15}}]},
            {"name": "head", "display": [{"name": "head", "transform": {"y": -8}}]},
            {"name": "arm", "display": [{"name": "arm", "transform": {"y": 9}}]}
        ]}],
        "animation": [
            {"duration": 24, "playTimes": 0, "name": "idle", "bone": [
                {"name": "body", "translateFrame": [
                    {"duration": 12, "tweenEasing": 0, "y": 0},
                    {"duration": 12, "tweenEasing": 0, "y": -2},
                    {"duration": 0, "y": 0}
                ]}
            ]},
            {"duration": 12, "playTimes": 0, "name": "walk", "bone": [
                {"name": "arm", "rotateFrame": [
                    {"duration": 6, "tweenEasing": 0, "rotate": -40},
                    {"duration": 6, "tweenEasing": 0, "rotate": 40},
                    {"duration": 0, "rotate": -40}
                ]},
                {"name": "body", "translateFrame": [
                    {"duration": 3, "tweenEasing": 0, "y": 0},
                    {"duration": 3, "tweenEasing": 0, "y": -3},
                    {"duration": 3, "tweenEasing": 0, "y": 0},
                    {"duration": 3, "tweenEasing": 0, "y": -3},
                    {"duration": 0, "y": 0}
                ]}
            ]},
            {"duration": 1, "playTimes": 0, "name": "jump", "bone": [
                {"name": "arm", "rotateFrame": [{"duration": 1, "rotate": -150}]}
            ]}
        ]
    }]
}"#;

const INPUT: &str = r#"// The platformer's input map, shared by platformer_rust and platformer_cpp.
(
    actions: {
        "Jump": [Key(Space), Key(KeyW), Key(ArrowUp)],
    },
    axes: {
        "MoveRight": (negative: [Key(KeyA), Key(ArrowLeft)], positive: [Key(KeyD), Key(ArrowRight)]),
    },
)
"#;

const REPLAY: &str = r#"// Scripted input for the platformer's parity run (frames at 60 Hz): run right, jump onto
// the ledges for their coins, over the pit and the wall.
(
    events: [
        (frame: 30, key: KeyD, down: true),
        (frame: 85, key: Space, down: true),
        (frame: 95, key: Space, down: false),
        (frame: 145, key: Space, down: true),
        (frame: 155, key: Space, down: false),
        (frame: 225, key: Space, down: true),
        (frame: 235, key: Space, down: false),
        (frame: 375, key: Space, down: true),
        (frame: 385, key: Space, down: false),
        (frame: 520, key: KeyD, down: false),
        (frame: 530, key: KeyA, down: true),
        (frame: 570, key: KeyA, down: false),
    ],
)
"#;

fn level(map: &Tilemap) -> String {
    let map = ron::ser::to_string(map).unwrap();
    format!(
        r#"// The platformer: Phase 58's 2D sample, shared by samples/platformer_rust and
// samples/platformer_cpp. A tilemap painted by rule, 2D physics, 2D lights and a skeletal
// hero. Written by `cargo run -p ackee_2d --example make_platformer_assets`.
(
    environment: (
        tonemapping: false,
        physics_2d: Some((gravity: (0.0, -20.0))),
        ambient_2d: Some((0.35, 0.33, 0.45)),
        seed: 58,
    ),
    globals: {{ "coins": 0.0 }},
    entities: [
        (
            name: Some("Camera"),
            transform: (translation: (8.0, -2.0, 10.0)),
            camera_2d: Some((height: 14.0, clear_color: (0.05, 0.04, 0.09, 1.0))),
        ),
        (
            name: Some("Level"),
            transform: (translation: (0.0, 10.0, 0.0)),
            tilemap: Some({map}),
        ),
        (
            name: Some("Hero"),
            transform: (translation: (3.0, -3.4, 0.0)),
            physics_2d: Some((
                body: Some((kind: Kinematic)),
                collider: Some((shape: Capsule(half_height: 0.3, radius: 0.3))),
                character: Some((snap_to_ground: 0.15)),
            )),
            skeleton_2d: Some((file: "hero/hero_ske.json", images: "hero/parts", clip: Some("idle"),
                               pixels_per_unit: 100.0, layer: 5)),
            light_2d: Some((color: (1.0, 0.85, 0.6), intensity: 0.9, radius: 5.0)),
            components: [(type: "Hero")],
        ),
        (
            name: Some("Crate"),
            transform: (translation: (16.0, -4.0, 0.0)),
            sprite: Some((size: (0.9, 0.9), color: (0.7, 0.5, 0.25, 1.0), layer: 2)),
            physics_2d: Some((body: Some(()), collider: Some((shape: Box(half_extents: (0.45, 0.45)))))),
        ),
        (
            name: Some("Lantern"),
            transform: (translation: (31.0, 0.0, 0.0)),
            light_2d: Some((color: (0.6, 0.8, 1.0), intensity: 1.2, radius: 8.0)),
        ),
        (
            name: Some("Coins"),
            components: [(type: "CoinCounter")],
        ),
    ],
)
"#
    )
}

fn main() {
    let root = root();
    std::fs::create_dir_all(root.join("hero/parts")).unwrap();
    std::fs::create_dir_all(root.join("replays")).unwrap();
    sheet().save(root.join("tiles.png")).unwrap();
    let set = tileset();
    set.validate().unwrap();
    std::fs::write(root.join("tiles.tileset.ron"), set.to_ron()).unwrap();
    part("body", 24, 30, [70, 120, 200, 255]);
    part("head", 18, 16, [240, 200, 160, 255]);
    part("arm", 8, 20, [60, 100, 180, 255]);
    std::fs::write(root.join("hero/hero_ske.json"), HERO).unwrap();
    std::fs::write(root.join("input.ron"), INPUT).unwrap();
    std::fs::write(root.join("replays/run.ron"), REPLAY).unwrap();
    let map = tilemap(&set);
    map.validate(&set).unwrap();
    std::fs::write(root.join("level.ron"), level(&map)).unwrap();
    println!("wrote {}", root.display());
}
